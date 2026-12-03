# syntax=docker/dockerfile:1

# Stage order is fixed (FR-IMG-2, D-38). Docker's default target is the LAST stage
# (`smoke`), so every build passes `--target runtime` or `--target smoke` explicitly.

ARG UV_VERSION=0.12.3
FROM ghcr.io/astral-sh/uv:${UV_VERSION} AS uv

# ---------------------------------------------------------------------------
# web-builder: the React shell, built with the pinned Node and pnpm (FR-IMG-2).
# ---------------------------------------------------------------------------
FROM node:26.13.1-slim@sha256:abe7e5a82b61a8ef67b315b85497c9e65173387ccf2f4a029248184b8e020be5 AS web-builder

RUN npm install -g pnpm@12.23.0

WORKDIR /src/web

# Dependencies first, so a source-only change keeps the install layer.
COPY web/package.json web/pnpm-lock.yaml web/pnpm-workspace.yaml ./
RUN pnpm install --frozen-lockfile

COPY web/ ./
RUN pnpm build

# ---------------------------------------------------------------------------
# rust-chef / rust-planner / rust-builder: cargo-chef dependency cache (FR-IMG-3, D-38).
# The image never downloads toolchain-file components, so pin the toolchain by env.
# ---------------------------------------------------------------------------
FROM rust:1.100.0-bookworm@sha256:75d26c23c24cc6ea1cdabf0714a6bff8fd7bf3248716043fd7ae86dac7f41b94 AS rust-chef

ENV RUSTUP_TOOLCHAIN=1.100.0

RUN cargo install cargo-chef --locked --version 0.1.78

WORKDIR /src

FROM rust-chef AS rust-planner

COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY .cargo ./.cargo
COPY crates ./crates
COPY xtask ./xtask

RUN cargo chef prepare --recipe-path recipe.json

FROM rust-chef AS rust-builder

COPY --from=rust-planner /src/recipe.json recipe.json
RUN cargo chef cook --release --locked --recipe-path recipe.json

COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY .cargo ./.cargo
COPY crates ./crates
COPY xtask ./xtask
COPY resources ./resources

# Declared after `cargo chef cook` so a new tag or commit does not bust the dependency layer.
ARG IMAGE_TAG=unknown
ARG GIT_COMMIT=unknown
RUN IMAGE_TAG="${IMAGE_TAG}" GIT_COMMIT="${GIT_COMMIT}" \
    cargo build --release --locked -p server --bin vjump-manager

# ---------------------------------------------------------------------------
# runtime: the image users run (05-container.md §2.1). Layer order follows FR-IMG-4.
# ---------------------------------------------------------------------------
FROM nvidia/cuda:13.0.3-base-ubuntu24.04 AS runtime

ARG PYTHON_VERSION=3.12
ARG CONTAINER_TIMEZONE=UTC
ARG DEBIAN_FRONTEND=noninteractive

ENV PIP_PREFER_BINARY=1 \
    PYTHONUNBUFFERED=1 \
    CMAKE_BUILD_PARALLEL_LEVEL=8 \
    UV_LINK_MODE=copy \
    UV_PYTHON_CACHE_DIR=/root/.cache/uv/python \
    VIRTUAL_ENV=/opt/venv \
    PATH="/opt/venv/bin:${PATH}"

# Install uv from Astral's official, version-pinned distroless image.
COPY --from=uv /uv /uvx /usr/local/bin/

RUN ln -snf "/usr/share/zoneinfo/${CONTAINER_TIMEZONE}" /etc/localtime && \
    echo "${CONTAINER_TIMEZONE}" > /etc/timezone && \
    apt-get update && \
    apt-get install --yes --no-install-recommends \
    aria2 \
    bash \
    build-essential \
    ca-certificates \
    curl \
    ffmpeg \
    git \
    git-lfs \
    libgl1 \
    nginx \
    tini \
    wget && \
    rm -rf /var/lib/apt/lists/* /var/cache/apt/archives/* && \
    mkdir -p /notebooks/program /notebooks/ui

ARG CLOUDFLARED_VERSION=latest
RUN if [ "${CLOUDFLARED_VERSION}" = latest ]; then \
      url=https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-linux-amd64.deb; \
    else \
      url="https://github.com/cloudflare/cloudflared/releases/download/${CLOUDFLARED_VERSION}/cloudflared-linux-amd64.deb"; \
    fi && \
    aria2c --quiet --log=- --log-level=error -c -s 16 -x 16 -k 1M "${url}" -d /tmp -o cloudflared-linux-amd64.deb && \
    dpkg -i /tmp/cloudflared-linux-amd64.deb >/dev/null && \
    rm -f /tmp/cloudflared-linux-amd64.deb && \
    { [ "${CLOUDFLARED_VERSION}" = latest ] || cloudflared --version | grep -F "version ${CLOUDFLARED_VERSION} "; }

# Persist downloaded Python in the BuildKit cache while copying the environment
# files into the image, so rebuilds are fast without retaining uv's package cache.
RUN --mount=type=cache,id=uv-cache,target=/root/.cache/uv \
    uv python install "${PYTHON_VERSION}" && \
    uv venv "${VIRTUAL_ENV}" --python "${PYTHON_VERSION}" && \
    ln -sf "${VIRTUAL_ENV}/bin/python" /usr/bin/python && \
    ln -sf "${VIRTUAL_ENV}/bin/python" /usr/bin/python3 && \
    python --version && \
    uv --version

COPY docker/nginx_comfyui_conf.conf /etc/nginx/sites-available/nginx_comfyui_conf.conf
RUN ln -s /etc/nginx/sites-available/nginx_comfyui_conf.conf /etc/nginx/sites-enabled/nginx_comfyui_conf.conf

# Shallow clones retain normal pull/update support while excluding repository history.
# An empty ref is the legacy default-branch HEAD; a pinned ref is fetched by docker/clone_at_ref.sh
# (FR-IMG-8, D-51). The URLs must match the "Resolve floating inputs" step in .github/workflows/docker.yml.
ARG COMFYUI_REF=
ARG COMFYUI_MANAGER_REF=
RUN --mount=type=bind,source=docker/clone_at_ref.sh,target=/tmp/clone_at_ref.sh \
    bash /tmp/clone_at_ref.sh https://github.com/comfyanonymous/ComfyUI.git /notebooks/ComfyUI "${COMFYUI_REF}" && \
    bash /tmp/clone_at_ref.sh https://github.com/Comfy-Org/ComfyUI-Manager.git /notebooks/ComfyUI/custom_nodes/ComfyUI-Manager "${COMFYUI_MANAGER_REF}"

WORKDIR /notebooks/ComfyUI

# Keep every Python installation in one image layer. The cache and local wheel are
# BuildKit mounts, so neither download archives nor the 32 MB wheel enter the image.
RUN --mount=type=cache,id=uv-cache,target=/root/.cache/uv \
    --mount=type=bind,source=docker/wheels/sageattention-2.2.0+cu130.torch210.sm80.86.89.120-cp312-cp312-linux_x86_64.whl,target=/tmp/sageattention-2.2.0+cu130.torch210.sm80.86.89.120-cp312-cp312-linux_x86_64.whl \
    --mount=type=bind,source=docker/wheels,target=/tmp/wheels \
    (cd /tmp/wheels && sha256sum -c SHA256SUMS) && \
    uv pip install \
    comfy-cli \
    jupyterlab \
    jupyter-archive \
    nbformat \
    jupyterlab-git \
    ipywidgets \
    ipykernel \
    ipython \
    pickleshare \
    aiofiles \
    httpx \
    python-dotenv \
    uvicorn \
    rich \
    fastapi \
    websockets \
    requests \
    nvitop \
    gdown \
    "numpy<2.3" \
    imageio-ffmpeg \
    pip && \
    uv pip install \
    torch==2.10.0 \
    torchvision==0.25.0 \
    torchaudio==2.10.0 \
    --index-url https://download.pytorch.org/whl/cu130 && \
    uv pip install -r requirements.txt && \
    uv pip install -r custom_nodes/ComfyUI-Manager/requirements.txt && \
    uv pip install /tmp/sageattention-2.2.0+cu130.torch210.sm80.86.89.120-cp312-cp312-linux_x86_64.whl && \
    uv pip install https://github.com/JamePeng/llama-cpp-python/releases/download/v0.4.5-cu130-linux-20261025/llama_cpp_python-0.4.5+cu130-cp312-cp312-linux_x86_64.whl && \
    uv pip install https://github.com/mjun0812/flash-attention-prebuild-wheels/releases/download/v0.9.0/flash_attn-2.8.3+cu130torch2.10-cp312-cp312-linux_x86_64.whl && \
    uv pip install https://github.com/mjun0812/flash-attention-prebuild-wheels/releases/download/v0.8.2/flash_attn_3-3.0.0+cu130torch2.10gite2743ab-cp39-abi3-linux_x86_64.whl && \
    uv pip list

WORKDIR /notebooks

COPY docker/config.ini ./ComfyUI/user/__manager__/config.ini
# uv skips the deprecated pynvml: nvidia-ml-py (via nvitop) provides the pynvml module (D-63).
COPY docker/uv_excludes.txt /etc/uv/excludes.txt
ENV UV_EXCLUDE=/etc/uv/excludes.txt
COPY docker/extra_model_paths.yaml ./ComfyUI/extra_model_paths.yaml

COPY --chmod=755 docker/start.sh docker/gpu_info.sh docker/start_process.sh docker/stop_process.sh /notebooks/
COPY docker/scripts/gdown_driver.py /opt/vjump-manager/scripts/

COPY --from=rust-builder /src/target/release/vjump-manager /opt/vjump-manager/bin/vjump-manager
COPY --from=web-builder /src/web/dist /opt/vjump-manager/web/
RUN ln -s /opt/vjump-manager/bin/vjump-manager /usr/local/bin/vjump-manager

# Build-time checks (FR-IMG-7): the build fails if any of them fails.
RUN python --version | grep -E '^Python 3\.12\.' && \
    uv pip show torch | grep -E '^Version: 2\.10\.0(\+|$)' && \
    uv pip install --dry-run --offline --no-cache pynvml 2>&1 | grep -F 'Would make no changes' && \
    ! uv pip list --format freeze | grep -i '^pynvml==' && \
    uv pip show nvidia-ml-py && \
    /opt/venv/bin/python -I -c 'import pynvml' && \
    hf version && \
    aria2c --version && \
    git --version && \
    vjump-manager --version && \
    test -f /opt/vjump-manager/web/index.html

EXPOSE 8188 8888 3001 8000

ENTRYPOINT ["/usr/bin/tini", "-g", "--"]
CMD ["/bin/bash", "start.sh"]

# (FR-IMG-8, D-51) last, so a label change never busts layer cache; CI passes resolved values.
LABEL io.github.vjumpkung.comfyui.commit="${COMFYUI_REF}" \
      io.github.vjumpkung.comfyui-manager.commit="${COMFYUI_MANAGER_REF}" \
      io.github.vjumpkung.cloudflared.version="${CLOUDFLARED_VERSION}"

# ---------------------------------------------------------------------------
# smoke: CI only, no CUDA or torch (05-container.md §2.3, FR-CI-7).
# ---------------------------------------------------------------------------
FROM ubuntu:24.04@sha256:562111b88caa79c71391c0c4d3c2114a7d5c35915c20561fd893cb1e07929e6b AS smoke

ARG DEBIAN_FRONTEND=noninteractive
ARG VJ_SMOKE_HF=0

# Use HTTPS before Ubuntu's ca-certificates package is installed.
RUN --mount=type=bind,from=rust-chef,source=/etc/ssl/certs/ca-certificates.crt,target=/tmp/ubuntu-archive-ca.crt \
    sed -i -E 's@http://(archive|security)\.ubuntu\.com/ubuntu/?@https://azure.archive.ubuntu.com/ubuntu/@g' /etc/apt/sources.list.d/ubuntu.sources && \
    apt-get -o Acquire::https::CaInfo=/tmp/ubuntu-archive-ca.crt -o APT::Update::Error-Mode=any update && \
    apt-get -o Acquire::https::CaInfo=/tmp/ubuntu-archive-ca.crt install --yes --no-install-recommends \
    aria2 \
    ca-certificates \
    curl \
    git \
    nginx \
    procps \
    python3 \
    tini && \
    rm -rf /var/lib/apt/lists/* /var/cache/apt/archives/* && \
    mkdir -p /notebooks

# Optional CLI for the PH3 public-file check. The runtime Python layer is independent.
RUN --mount=type=bind,from=uv,source=/uv,target=/usr/local/bin/uv \
    --mount=type=cache,id=uv-cache,target=/root/.cache/uv \
    if [ "${VJ_SMOKE_HF}" = 1 ]; then \
      uv venv /opt/smoke-hf --python /usr/bin/python3 && \
      uv pip install --python /opt/smoke-hf/bin/python huggingface_hub && \
      ln -s /opt/smoke-hf/bin/hf /usr/local/bin/hf && hf version; \
    fi

COPY --from=rust-builder /src/target/release/vjump-manager /opt/vjump-manager/bin/vjump-manager
COPY --from=web-builder /src/web/dist /opt/vjump-manager/web/
RUN ln -s /opt/vjump-manager/bin/vjump-manager /usr/local/bin/vjump-manager

COPY docker/nginx_comfyui_conf.conf /etc/nginx/sites-enabled/nginx_comfyui_conf.conf
COPY --chmod=755 docker/start.sh docker/gpu_info.sh docker/start_process.sh docker/stop_process.sh /notebooks/
COPY docker/scripts/gdown_driver.py /opt/vjump-manager/scripts/
COPY docker/test/smoke.sh docker/test/fake_comfy.py docker/test/download_fixture.py /opt/smoke/
COPY docker/test/e2e_fixture.py /opt/smoke/

CMD ["/bin/bash", "/opt/smoke/smoke.sh"]
