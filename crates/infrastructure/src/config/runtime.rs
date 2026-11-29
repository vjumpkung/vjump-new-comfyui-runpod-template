//! Environment configuration for the ComfyUI runtime and service discovery.

use std::{collections::BTreeMap, net::IpAddr, path::PathBuf, time::Duration};

use reqwest::Url;

use super::{Reader, parse_port};

const DEFAULT_COMFY_COMMAND: &str = concat!(
    "python -u main.py --listen 0.0.0.0 --disable-auto-launch ",
    "--output-directory /notebooks/my-runpod-volume/output_images/ ",
    "--enable-cors-header --preview-method auto --disable-partner-nodes"
);
const VAST_PORT_PREFIX: &str = "VAST_TCP_PORT_";
const NGINX_PORT: u16 = 3001;

pub(super) fn is_known_key(key: &str) -> bool {
    matches!(
        key,
        "COMFYUI_PATH"
            | "COMFY_PORT"
            | "CMD"
            | "PROGRAM_LOG"
            | "COMFY_READY_TIMEOUT_SECS"
            | "COMFY_AUTORESTART"
            | "JUPYTER_LAB_PORT"
            | "COMFY_PUBLIC_URL"
            | "JUPYTER_PUBLIC_URL"
            | "PUBLIC_IPADDR"
            | "VAST_CONTAINERLABEL"
            | "CONTAINER_ID"
            | "ENABLE_CF_TUNNEL"
            | "CF_TUNNEL_PORTS"
    ) || key
        .strip_prefix(VAST_PORT_PREFIX)
        .is_some_and(|suffix| suffix.parse::<u16>().is_ok())
}

/// ComfyUI paths, launch command and supervision settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeConfig {
    /// Working directory of the ComfyUI process.
    pub comfy_path: PathBuf,
    /// Legacy shell command.
    pub command: String,
    /// Combined boot and process log.
    pub program_log: PathBuf,
    /// Loopback port for the readiness probe.
    pub port: u16,
    /// Maximum time to wait for readiness.
    pub ready_timeout: Duration,
    /// Whether to restart crashed processes automatically.
    pub autorestart: bool,
}

impl RuntimeConfig {
    pub(super) fn read(reader: &mut Reader) -> Self {
        let ready_secs = reader.parsed("COMFY_READY_TIMEOUT_SECS", 600, |text| {
            text.parse::<u32>()
                .ok()
                .filter(|&seconds| seconds > 0)
                .ok_or_else(|| "must be a positive number of seconds".to_owned())
        });
        Self {
            comfy_path: reader.text("COMFYUI_PATH", "/notebooks/ComfyUI").into(),
            command: reader.text("CMD", DEFAULT_COMFY_COMMAND),
            program_log: reader.text("PROGRAM_LOG", "/notebooks/comfy.log").into(),
            port: reader.parsed("COMFY_PORT", 8188, parse_port),
            ready_timeout: Duration::from_secs(u64::from(ready_secs)),
            autorestart: reader.parsed("COMFY_AUTORESTART", false, parse_switch),
        }
    }
}

/// Settings that affect how service links are resolved and advertised.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServicesConfig {
    /// JupyterLab's listening port.
    pub jupyter_port: u16,
    /// Operator override for the ComfyUI link.
    pub comfy_url: Option<String>,
    /// Operator override for the JupyterLab link.
    pub jupyter_url: Option<String>,
    /// Public IP provided by the hosting platform.
    pub public_ip: Option<IpAddr>,
    /// Presence of a VastAI instance label or ID.
    pub has_vast_identity: bool,
    /// Public ports mapped by VastAI, keyed by container port.
    pub vast_ports: BTreeMap<u16, u16>,
    /// Whether to start Cloudflare quick tunnels for the selected ports.
    pub tunnels_enabled: bool,
    /// Ports eligible for quick tunnels.
    pub tunnel_ports: Vec<u16>,
}

impl ServicesConfig {
    pub(super) fn read(reader: &mut Reader, manager_port: u16, comfy_port: u16) -> Self {
        let jupyter_port = reader.parsed("JUPYTER_LAB_PORT", 8888, parse_port);
        let comfy_url = reader.parsed("COMFY_PUBLIC_URL", None, parse_link);
        let jupyter_url = reader.parsed("JUPYTER_PUBLIC_URL", None, parse_link);
        let public_ip = reader.parsed("PUBLIC_IPADDR", None, |text| {
            text.parse::<IpAddr>()
                .map(Some)
                .map_err(|_| "must be a valid IP address".to_owned())
        });
        let label = reader.get("VAST_CONTAINERLABEL");
        let instance_id = reader.get("CONTAINER_ID");
        let mut vast_ports = BTreeMap::new();
        for port in [manager_port, comfy_port, NGINX_PORT, jupyter_port] {
            if let Some(mapped) =
                reader.parsed(&format!("{VAST_PORT_PREFIX}{port}"), None, |value| {
                    parse_port(value).map(Some)
                })
            {
                vast_ports.insert(port, mapped);
            }
        }
        Self {
            jupyter_port,
            comfy_url,
            jupyter_url,
            public_ip,
            has_vast_identity: label.is_some() || (instance_id.is_some() && public_ip.is_some()),
            vast_ports,
            tunnels_enabled: reader.parsed("ENABLE_CF_TUNNEL", true, parse_switch),
            tunnel_ports: reader.parsed("CF_TUNNEL_PORTS", vec![8000, 8188, 8888], parse_ports),
        }
    }
}

pub(super) fn parse_switch(text: &str) -> Result<bool, String> {
    match text {
        "0" => Ok(false),
        "1" => Ok(true),
        _ => Err("must be 0 or 1".to_owned()),
    }
}

fn parse_link(text: &str) -> Result<Option<String>, String> {
    let invalid = || "must be an absolute HTTP or HTTPS URL without credentials".to_owned();
    let url = Url::parse(text).map_err(|_| invalid())?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(invalid());
    }
    Ok(Some(url.to_string()))
}

fn parse_ports(text: &str) -> Result<Vec<u16>, String> {
    let mut ports = Vec::new();
    for value in text.split(',') {
        let port = parse_port(value.trim())?;
        if !ports.contains(&port) {
            ports.push(port);
        }
    }
    Ok(ports)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn defaults_match_the_container() {
        let config = Config::from_vars([] as [(&str, &str); 0]).unwrap();
        assert_eq!(
            config.runtime.comfy_path,
            PathBuf::from("/notebooks/ComfyUI")
        );
        assert_eq!(
            config.runtime.program_log,
            PathBuf::from("/notebooks/comfy.log")
        );
        assert_eq!(config.runtime.port, 8188);
        assert_eq!(config.runtime.ready_timeout, Duration::from_secs(600));
        assert!(!config.runtime.autorestart);
        assert_eq!(config.services.jupyter_port, 8888);
        assert!(config.services.tunnels_enabled);
        assert_eq!(config.services.tunnel_ports, [8000, 8188, 8888]);
    }

    #[test]
    fn overrides_and_mapped_ports_apply_to_the_configured_services() {
        let config = Config::from_vars([
            ("COMFYUI_PATH", "/fixture/comfy"),
            ("PROGRAM_LOG", "/fixture/program.log"),
            ("CMD", "python fake_comfy.py"),
            ("COMFY_PORT", "18188"),
            ("COMFY_READY_TIMEOUT_SECS", "30"),
            ("COMFY_AUTORESTART", "1"),
            ("JUPYTER_LAB_PORT", "18888"),
            ("COMFY_PUBLIC_URL", "https://comfy.example/"),
            ("JUPYTER_PUBLIC_URL", "https://jupyter.example/"),
            ("PUBLIC_IPADDR", "203.0.113.3"),
            ("CONTAINER_ID", "fixture"),
            ("VAST_TCP_PORT_18188", "27188"),
            ("VAST_TCP_PORT_18888", "27888"),
            ("ENABLE_CF_TUNNEL", "0"),
            ("CF_TUNNEL_PORTS", "18188, 18888,18188"),
        ])
        .unwrap();
        assert_eq!(config.runtime.comfy_path, PathBuf::from("/fixture/comfy"));
        assert_eq!(
            config.runtime.program_log,
            PathBuf::from("/fixture/program.log")
        );
        assert_eq!(config.runtime.command, "python fake_comfy.py");
        assert_eq!(config.runtime.port, 18188);
        assert_eq!(config.runtime.ready_timeout, Duration::from_secs(30));
        assert!(config.runtime.autorestart);
        assert_eq!(
            config.services.comfy_url.as_deref(),
            Some("https://comfy.example/")
        );
        assert_eq!(
            config.services.jupyter_url.as_deref(),
            Some("https://jupyter.example/")
        );
        assert_eq!(
            config.services.public_ip.unwrap().to_string(),
            "203.0.113.3"
        );
        assert!(config.services.has_vast_identity);
        assert_eq!(
            config.services.vast_ports,
            BTreeMap::from([(18188, 27188), (18888, 27888)])
        );
        assert!(!config.services.tunnels_enabled);
        assert_eq!(config.services.tunnel_ports, [18188, 18888]);
    }

    #[test]
    fn rejects_all_invalid_values_without_printing_the_override_url() {
        let error = Config::from_vars([
            ("COMFY_READY_TIMEOUT_SECS", "0"),
            ("COMFY_AUTORESTART", "yes"),
            ("COMFY_PUBLIC_URL", "https://name:canary@example.invalid/"),
            ("PUBLIC_IPADDR", "bad-ip"),
            ("VAST_TCP_PORT_8188", "0"),
            ("CF_TUNNEL_PORTS", "9080,,8000"),
        ])
        .unwrap_err();
        assert_eq!(error.problems.len(), 6);
        assert!(!error.to_string().contains("canary"));
    }

    #[test]
    fn manager_listeners_cannot_be_used_as_the_comfyui_port() {
        for port in ["8000", "8010"] {
            let error = Config::from_vars([("COMFY_PORT", port)]).unwrap_err();
            assert_eq!(error.problems.len(), 1);
            assert_eq!(error.problems[0].key, "COMFY_PORT");
        }
    }
}
