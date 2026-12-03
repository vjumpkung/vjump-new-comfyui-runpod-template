#!/bin/bash
set -euo pipefail

export BRANCH_ID="${BRANCH_ID:-main}"
export PLATFORM_ID=RUNPOD
export TORCH_FORCE_WEIGHTS_ONLY_LOAD=0 PYTORCH_ENABLE_UNSAFE_LOAD=1
export PORT=8000 HOST=0.0.0.0 UI_TYPE=COMFY
export COMFY_PORT="${COMFY_PORT:-8188}"
export COMFYUI_PATH="${COMFYUI_PATH:-/notebooks/ComfyUI}"
export RESOURCE_PATH="${RESOURCE_PATH:-/notebooks/my-runpod-volume/models}"
export OUTPUT_PATH="${OUTPUT_PATH:-/notebooks/my-runpod-volume/output_images/}"
export LOG_PATH="${LOG_PATH:-/notebooks/backend.log}"
export PROGRAM_LOG="${PROGRAM_LOG:-/notebooks/comfy.log}"
export STATE_DIR="${STATE_DIR:-/notebooks/my-runpod-volume/.vjump-manager}"
export JUPYTER_LAB_PORT="${JUPYTER_LAB_PORT:-8888}"
export CMD="${CMD:-python -u main.py --listen 0.0.0.0 --disable-auto-launch --output-directory /notebooks/my-runpod-volume/output_images/ --enable-cors-header --preview-method auto --disable-partner-nodes}"
export MANAGER_INTERNAL_PORT="${MANAGER_INTERNAL_PORT:-8010}"
export RESOURCE_MANAGER_API_URL="http://127.0.0.1:${MANAGER_INTERNAL_PORT}"
export CUSTOM_SCRIPT_URL="${CUSTOM_SCRIPT_URL-https://raw.githubusercontent.com/vjumpkung/vjump-runpod-notebooks-and-script/refs/heads/${BRANCH_ID}/custom_script.sh}"

setup_logging() {
  mkdir -p "$(dirname "$LOG_PATH")" "$(dirname "$PROGRAM_LOG")"
  touch "$LOG_PATH" "$PROGRAM_LOG"
  # Tini also signals tee. Keep the pipe open until shutdown finishes logging.
  exec > >(trap '' TERM INT; exec tee -a "$PROGRAM_LOG") 2>&1
  echo "[start] logging"
}

make_directory() {
  echo "[start] directories"
  local categories=(
    LLM RMBG animatediff_models animatediff_motion_lora audio_encoders background_removal
    blip checkpoints clip clip_vision configs controlnet detection diffusers diffusion_models
    embeddings facedetection facerestore_models facexlib frame_interpolation geometry_estimation
    gligen grounding-dino hf_cache_dir hypernetworks inpaint insightface ipadapter
    latent_upscale_models loras mmdets model_patches nsfw_detector omnivoice onnx optical_flow
    photomaker pulid reactor rembg reswapper sam2 sams style_models text_encoders ultralytics
    unet upscale_models vae vae_approx yolo ckpts
  )
  mkdir -p "${categories[@]/#/"$RESOURCE_PATH"/}" "$OUTPUT_PATH" "$STATE_DIR"
}

export_env_vars() {
  echo "[start] RunPod environment"
  local name
  (
    umask 077
    while IFS= read -r name; do
      case "$name" in
      RUNPOD_* | PATH | _) printf 'export %s=%q\n' "$name" "${!name}" ;;
      esac
    done < <(compgen -e) >/etc/rp_environment
  )
  if ! grep -qxF 'source /etc/rp_environment' ~/.bashrc 2>/dev/null; then
    echo 'source /etc/rp_environment' >>~/.bashrc
  fi
}

print_nvidia_gpu() {
  echo "[start] GPU information"
  if /bin/bash /notebooks/gpu_info.sh; then
    python -c "import torch; print('CUDA AVAILABLE :', torch.cuda.is_available())" ||
      echo "[start] torch CUDA check failed"
  else
    echo "[start] skipping torch CUDA check (no NVIDIA GPU detected)"
  fi
}

configure_dns() {
  if [[ "${DNS_OVERRIDE:-1}" == 1 ]]; then
    echo "[start] DNS override"
    cp /etc/resolv.conf /etc/resolv.conf.backup
    printf 'nameserver 8.8.8.8\nnameserver 8.8.4.4\n' >/etc/resolv.conf
  else
    echo "[start] DNS override skipped"
  fi
}

manager_loop() {
  local status
  while true; do
    status=0
    vjump-manager serve || status=$?
    echo "[start] manager exited $status, restarting"
    sleep 2
  done
}

wait_for_manager() {
  local deadline=$((SECONDS + 60))
  while ((SECONDS < deadline)); do
    if curl --noproxy '*' -fsS --max-time 1 -o /dev/null "$RESOURCE_MANAGER_API_URL/api/checkcuda" 2>/dev/null; then
      return 0
    fi
    if ((SECONDS < deadline)); then
      sleep 1
    fi
  done
  return 1
}

start_jupyter() {
  echo "[start] JupyterLab"
  # Jupyter's output, login URL and token included, goes to jupyter.log and the
  # boot log (D-64), so the token Jupyter really uses shows in the host's logs.
  jupyter lab \
    --allow-root \
    --ip=0.0.0.0 \
    --no-browser \
    --port "$JUPYTER_LAB_PORT" \
    --ServerApp.trust_xheaders=True \
    --ServerApp.disable_check_xsrf=False \
    --ServerApp.allow_remote_access=True \
    --ServerApp.allow_origin='*' \
    --ServerApp.allow_credentials=True \
    --FileContentsManager.delete_to_trash=False \
    --FileContentsManager.always_delete_dir=True \
    --FileContentsManager.preferred_dir=/notebooks \
    --ContentsManager.allow_hidden=True \
    --LabServerApp.copy_absolute_path=True \
    --ServerApp.token="${JUPYTER_TOKEN:-}" \
    --ServerApp.password='' > >(trap '' TERM INT; exec tee /notebooks/jupyter.log) 2>&1 &
  jupyter_pid=$!
}

import_boot_models() {
  if [[ -n "${PRE_DOWNLOAD_MODEL_URL:-}" ]]; then
    echo "[start] model import"
    if ! vjump-manager downloads import -- "$PRE_DOWNLOAD_MODEL_URL" >/dev/null 2>&1; then
      echo "[start] model import failed, continuing boot"
    fi
  fi
}

run_custom_script() {
  if [[ -z "$CUSTOM_SCRIPT_URL" ]]; then
    echo "[start] custom script skipped"
    return
  fi

  echo "[start] custom script"
  (curl -sSf "$CUSTOM_SCRIPT_URL" | bash -s -- -y) &
  custom_script_pid=$!
  if ! wait "$custom_script_pid"; then
    echo "[start] custom script failed, continuing boot"
  fi
  custom_script_pid=""
}

stop_comfyui() {
  if ! /bin/bash /notebooks/stop_process.sh; then
    echo "[start] ComfyUI stop failed"
    return
  fi

  # The CLI returns when stop is accepted. Keep its manager alive until the
  # process group is gone and the supervisor removes the pid file.
  local pid_file=/tmp/python_process.pid deadline=$((SECONDS + 12))
  while [[ -e "$pid_file" ]] && ((SECONDS < deadline)); do
    sleep 0.2
  done
  if [[ -e "$pid_file" ]]; then
    echo "[start] ComfyUI stop timed out"
  fi
}

shutdown() {
  trap '' TERM INT
  echo "[start] shutdown"
  if [[ -n "$custom_script_pid" ]]; then
    kill -TERM -- "-$custom_script_pid" 2>/dev/null || true
  fi
  if [[ -n "$manager_loop_pid" ]]; then
    stop_comfyui
    kill -TERM -- "-$manager_loop_pid" 2>/dev/null || true
    wait "$manager_loop_pid" 2>/dev/null || true
  fi
  if [[ -n "$jupyter_pid" ]]; then
    kill -TERM -- "-$jupyter_pid" 2>/dev/null || true
  fi
  exit "${1:-0}"
}

manager_loop_pid=""
jupyter_pid=""
custom_script_pid=""
trap shutdown TERM INT

# Give the background jobs separate process groups. Tini forwards signals to
# the boot shell's group, so the manager stays up until the stop request returns.
set -m
cd /notebooks
setup_logging
make_directory
export_env_vars
print_nvidia_gpu
configure_dns
echo "[start] nginx"
service nginx start

echo "[start] manager"
manager_loop &
manager_loop_pid=$!
if ! wait_for_manager; then
  echo "[start] manager did not answer /api/checkcuda within 60s"
  shutdown 1
fi

start_jupyter
import_boot_models
run_custom_script
echo "[start] ComfyUI"
/bin/bash /notebooks/start_process.sh || echo "[start] ComfyUI start failed"
echo "[start] waiting for manager"
wait "$manager_loop_pid"
