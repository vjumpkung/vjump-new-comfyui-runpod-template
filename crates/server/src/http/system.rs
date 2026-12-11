//! Presents cached infrastructure snapshots as v1 wire DTOs.

use axum::{Json, Router, extract::State, routing::get};
use contracts::v1::{
    DiskInfo, GpuInfo, GpuReason, LinkKind, MemoryInfo, SchemeHint, ServiceLink, ServiceName,
    SystemInfo, SystemPlatform, SystemUpdated, SystemVersions, TorchProbe, TorchState,
};
use infrastructure::system::{
    self, Disk, Gpu, Memory, Platform, SecureHint, Service, System, SystemSnapshot, Torch, Versions,
};
use infrastructure::tunnels::Tunnels;

use super::error;

#[derive(Clone)]
struct Overview {
    system: System,
    tunnels: Tunnels,
}

pub(crate) fn routes(system: System, tunnels: Tunnels) -> Router {
    Router::new()
        .route(
            "/api/v1/system",
            get(snapshot).fallback(error::method_not_allowed),
        )
        .route(
            "/api/v1/links",
            get(links).fallback(error::method_not_allowed),
        )
        .with_state(Overview { system, tunnels })
}

async fn snapshot(State(overview): State<Overview>) -> Json<SystemInfo> {
    Json(present(overview.system.snapshot()))
}

async fn links(State(overview): State<Overview>) -> Json<Vec<ServiceLink>> {
    let links = overview
        .system
        .snapshot()
        .links(&overview.tunnels.active_links());
    Json(links.into_iter().map(present_link).collect())
}

pub(crate) fn present_update(snapshot: SystemSnapshot) -> SystemUpdated {
    SystemUpdated {
        gpus: snapshot.gpus.into_iter().map(gpu).collect(),
        disks: snapshot.disks.into_iter().map(disk).collect(),
        cpu_percent: snapshot.cpu_percent,
        memory: snapshot.memory.map(memory),
        torch: torch(snapshot.torch),
    }
}

pub(crate) fn present(snapshot: SystemSnapshot) -> SystemInfo {
    SystemInfo {
        platform: match snapshot.platform {
            Platform::RunPod => SystemPlatform::Runpod,
            Platform::Vast => SystemPlatform::Vast,
            Platform::Local => SystemPlatform::Local,
        },
        pod_id: snapshot.pod_id,
        public_ip: snapshot.public_ip.map(|ip| ip.to_string()),
        gpus: snapshot.gpus.into_iter().map(gpu).collect(),
        gpu_reason: snapshot.gpu_reason.map(|reason| match reason {
            system::GpuReason::NoGpu => GpuReason::NoGpu,
        }),
        cuda_driver: snapshot.cuda_driver,
        torch: torch(snapshot.torch),
        disks: snapshot.disks.into_iter().map(disk).collect(),
        cpu_percent: snapshot.cpu_percent,
        memory: snapshot.memory.map(memory),
        versions: versions(snapshot.versions),
        secure_hint: match snapshot.secure_hint {
            SecureHint::Https => SchemeHint::Https,
            SecureHint::Http => SchemeHint::Http,
        },
    }
}

fn gpu(value: Gpu) -> GpuInfo {
    GpuInfo {
        index: value.index,
        name: value.name,
        vram_total: value.vram_total,
        vram_used: value.vram_used,
        utilization: value.utilization,
        driver: value.driver,
    }
}

fn disk(value: Disk) -> DiskInfo {
    DiskInfo {
        mount: value.mount,
        free: value.free,
        total: value.total,
    }
}

fn memory(value: Memory) -> MemoryInfo {
    MemoryInfo {
        used: value.used,
        total: value.total,
    }
}

fn torch(value: Torch) -> TorchProbe {
    TorchProbe {
        state: match value.state {
            system::TorchState::Pending => TorchState::Pending,
            system::TorchState::Ok => TorchState::Ok,
            system::TorchState::Failed => TorchState::Failed,
        },
        cuda_available: value.cuda_available,
        torch_version: value.torch_version,
        cuda_version: value.cuda_version,
        device_name: value.device_name,
    }
}

fn versions(value: Versions) -> SystemVersions {
    SystemVersions {
        manager: value.manager,
        commit: value.commit,
        image_tag: value.image_tag,
        comfyui_commit: value.comfyui_commit,
        comfyui_date_ms: value.comfyui_date_ms,
        python: value.python,
    }
}

fn present_link(value: system::ServiceLink) -> ServiceLink {
    ServiceLink {
        service: match value.service {
            Service::Comfyui => ServiceName::Comfyui,
            Service::Jupyter => ServiceName::Jupyter,
            Service::Manager => ServiceName::Manager,
            Service::Nginx => ServiceName::Nginx,
            Service::Tunnel => ServiceName::Tunnel,
        },
        label: value.label,
        port: value.port,
        url: value.url,
        kind: match value.kind {
            system::LinkKind::Absolute => LinkKind::Absolute,
            system::LinkKind::SameHost => LinkKind::SameHost,
        },
    }
}
