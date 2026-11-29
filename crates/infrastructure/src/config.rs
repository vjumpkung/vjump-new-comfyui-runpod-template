//! Typed configuration read once from the environment (FR-BE-CFG-2).
//!
//! Defaults come from `05-container.md` section 5. An empty value counts as unset, like
//! `${X:-default}` in the shell. Every bad key is collected into one [`ConfigError`]. No
//! `.env` file is read. PH1 reads only the keys it uses; each later phase adds its keys.

use std::{collections::HashMap, ffi::OsString, fmt, net::IpAddr, path::PathBuf};

use thiserror::Error;
use tracing::Level;

mod downloads;
mod runtime;

pub use downloads::DownloadsConfig;
pub use runtime::{RuntimeConfig, ServicesConfig};

/// Public listener address.
pub const HOST: &str = "HOST";
/// Public listener port.
pub const PORT: &str = "PORT";
/// Loopback control listener port.
pub const MANAGER_INTERNAL_PORT: &str = "MANAGER_INTERNAL_PORT";
/// Directory with the built web UI.
pub const WEB_DIST: &str = "WEB_DIST";
/// Manager log file.
pub const LOG_PATH: &str = "LOG_PATH";
/// Manager log level.
pub const LOG_LEVEL: &str = "LOG_LEVEL";
/// RunPod pod id, echoed by LEG-1.
pub const RUNPOD_POD_ID: &str = "RUNPOD_POD_ID";
/// CivitAI API token.
pub const CIVITAI_TOKEN: &str = "CIVITAI_TOKEN";
/// Hugging Face token.
pub const HF_TOKEN: &str = "HF_TOKEN";
/// Alternative name of the Hugging Face token.
pub const HUGGINGFACE_TOKEN: &str = "HUGGINGFACE_TOKEN";
/// Optional access token of the manager UI.
pub const MANAGER_AUTH_TOKEN: &str = "MANAGER_AUTH_TOKEN";
/// Directory containing ComfyUI outputs.
pub const OUTPUT_PATH: &str = "OUTPUT_PATH";

const KNOWN_KEYS: &[&str] = &[
    HOST,
    PORT,
    MANAGER_INTERNAL_PORT,
    WEB_DIST,
    LOG_PATH,
    LOG_LEVEL,
    RUNPOD_POD_ID,
    CIVITAI_TOKEN,
    HF_TOKEN,
    HUGGINGFACE_TOKEN,
    MANAGER_AUTH_TOKEN,
    OUTPUT_PATH,
];

const DEFAULT_HOST: &str = "0.0.0.0";
const DEFAULT_PORT: u16 = 8000;
const DEFAULT_INTERNAL_PORT: u16 = 8010;
const DEFAULT_WEB_DIST: &str = "/opt/vjump-manager/web";
const DEFAULT_LOG_PATH: &str = "/notebooks/backend.log";

/// A credential. Its `Debug` and `Display` output is `[REDACTED]`, so a `Config` can be
/// logged safely. Call [`Secret::expose`] only to hand the value to its consumer.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// Wraps a credential value.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The credential itself.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl fmt::Display for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

/// The manager configuration.
#[derive(Debug, Clone)]
pub struct Config {
    /// Public listener address (`HOST`).
    pub host: IpAddr,
    /// Public listener port (`PORT`).
    pub port: u16,
    /// Loopback listener port (`MANAGER_INTERNAL_PORT`).
    pub manager_internal_port: u16,
    /// Web UI directory (`WEB_DIST`).
    pub web_dist: PathBuf,
    /// Manager log file (`LOG_PATH`).
    pub log_path: PathBuf,
    /// Manager log level (`LOG_LEVEL`).
    pub log_level: Level,
    /// `RUNPOD_POD_ID`, or an empty string.
    pub runpod_pod_id: String,
    /// `CIVITAI_TOKEN`.
    pub civitai_token: Option<Secret>,
    /// `HF_TOKEN`.
    pub hf_token: Option<Secret>,
    /// `HUGGINGFACE_TOKEN`.
    pub huggingface_token: Option<Secret>,
    /// `MANAGER_AUTH_TOKEN`.
    pub manager_auth_token: Option<Secret>,
    /// Output gallery and ZIP export root (`OUTPUT_PATH`).
    pub output_path: PathBuf,
    /// ComfyUI process and readiness settings.
    pub runtime: RuntimeConfig,
    /// Service links and tunnel settings.
    pub services: ServicesConfig,
    /// Model resource paths, queue limits and catalog source.
    pub downloads: DownloadsConfig,
}

impl Config {
    /// Reads the configuration from the process environment.
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_vars(std::env::vars_os())
    }

    /// Reads the configuration from explicit variables. Keys the manager does not know are
    /// ignored.
    pub fn from_vars<I, K, V>(vars: I) -> Result<Self, ConfigError>
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<OsString>,
        V: Into<OsString>,
    {
        let mut reader = Reader::new(vars);
        let host = reader.parsed(
            HOST,
            DEFAULT_HOST.parse().expect("valid default"),
            parse_host,
        );
        let port = reader.parsed(PORT, DEFAULT_PORT, parse_port);
        let internal = reader.parsed(MANAGER_INTERNAL_PORT, DEFAULT_INTERNAL_PORT, parse_port);
        let web_dist = reader.text(WEB_DIST, DEFAULT_WEB_DIST);
        let log_path = reader.text(LOG_PATH, DEFAULT_LOG_PATH);
        let log_level = reader.parsed(LOG_LEVEL, Level::INFO, parse_level);
        let runpod_pod_id = reader.text(RUNPOD_POD_ID, "");
        let civitai_token = reader.secret(CIVITAI_TOKEN);
        let hf_token = reader.secret(HF_TOKEN);
        let huggingface_token = reader.secret(HUGGINGFACE_TOKEN);
        let manager_auth_token = reader.secret(MANAGER_AUTH_TOKEN);
        let output_path = reader.text(OUTPUT_PATH, "/notebooks/my-runpod-volume/output_images/");
        let runtime = RuntimeConfig::read(&mut reader);
        let services = ServicesConfig::read(&mut reader, port, runtime.port);
        let downloads = DownloadsConfig::read(&mut reader);
        if port == internal
            && !reader.has_problem(PORT)
            && !reader.has_problem(MANAGER_INTERNAL_PORT)
        {
            reader.problem(
                MANAGER_INTERNAL_PORT,
                format!("must differ from {PORT} ({port})"),
            );
        }
        if !reader.has_problem("COMFY_PORT")
            && ((runtime.port == port && !reader.has_problem(PORT))
                || (runtime.port == internal && !reader.has_problem(MANAGER_INTERNAL_PORT)))
        {
            reader.problem(
                "COMFY_PORT",
                "must differ from the public and loopback manager ports".to_owned(),
            );
        }
        reader.finish()?;
        Ok(Self {
            host,
            port,
            manager_internal_port: internal,
            web_dist: PathBuf::from(web_dist),
            log_path: PathBuf::from(log_path),
            log_level,
            runpod_pod_id,
            civitai_token,
            hf_token,
            huggingface_token,
            manager_auth_token,
            output_path: output_path.into(),
            runtime,
            services,
            downloads,
        })
    }

    /// Every configured credential, for registration with the redactor.
    pub fn secrets(&self) -> impl Iterator<Item = &Secret> {
        [
            &self.civitai_token,
            &self.hf_token,
            &self.huggingface_token,
            &self.manager_auth_token,
        ]
        .into_iter()
        .flatten()
    }
}

/// Reads only `MANAGER_INTERNAL_PORT`, for the CLI clients: an unrelated bad key must not
/// break `vjump-manager comfy stop`.
pub fn manager_internal_port_from_vars<I, K, V>(vars: I) -> Result<u16, ConfigError>
where
    I: IntoIterator<Item = (K, V)>,
    K: Into<OsString>,
    V: Into<OsString>,
{
    let mut reader = Reader::new(vars);
    let port = reader.parsed(MANAGER_INTERNAL_PORT, DEFAULT_INTERNAL_PORT, parse_port);
    reader.finish()?;
    Ok(port)
}

/// One key that could not be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigProblem {
    /// The environment variable name.
    pub key: String,
    /// Why the value was rejected. Never contains a credential.
    pub reason: String,
}

/// Every bad key found while reading the configuration.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("invalid configuration: {}", describe(.problems))]
pub struct ConfigError {
    /// The rejected keys, in the order they were read.
    pub problems: Vec<ConfigProblem>,
}

fn describe(problems: &[ConfigProblem]) -> String {
    problems
        .iter()
        .map(|problem| format!("{}: {}", problem.key, problem.reason))
        .collect::<Vec<_>>()
        .join("; ")
}

struct Reader {
    values: HashMap<String, OsString>,
    problems: Vec<ConfigProblem>,
}

impl Reader {
    fn new<I, K, V>(vars: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<OsString>,
        V: Into<OsString>,
    {
        let mut values = HashMap::new();
        for (key, value) in vars {
            let key: OsString = key.into();
            if let Some(key) = key.to_str()
                && (KNOWN_KEYS.contains(&key)
                    || runtime::is_known_key(key)
                    || downloads::is_known_key(key))
            {
                values.insert(key.to_owned(), value.into());
            }
        }
        Self {
            values,
            problems: Vec::new(),
        }
    }

    fn problem(&mut self, key: &str, reason: String) {
        self.problems.push(ConfigProblem {
            key: key.to_owned(),
            reason,
        });
    }

    fn has_problem(&self, key: &str) -> bool {
        self.problems.iter().any(|problem| problem.key == key)
    }

    /// The value of `key`, or `None` when it is unset, empty or not UTF-8 (the last one is
    /// recorded as a problem without echoing the value).
    fn get(&mut self, key: &str) -> Option<String> {
        let value = self.values.get(key)?;
        match value.to_str() {
            Some("") => None,
            Some(text) => Some(text.to_owned()),
            None => {
                self.problem(key, "is not valid UTF-8".to_owned());
                None
            }
        }
    }

    fn text(&mut self, key: &str, default: &str) -> String {
        self.get(key).unwrap_or_else(|| default.to_owned())
    }

    fn secret(&mut self, key: &str) -> Option<Secret> {
        self.get(key).map(Secret::new)
    }

    fn parsed<T>(
        &mut self,
        key: &str,
        default: T,
        parse: impl FnOnce(&str) -> Result<T, String>,
    ) -> T {
        match self.get(key) {
            None => default,
            Some(text) => parse(&text).unwrap_or_else(|reason| {
                self.problem(key, reason);
                default
            }),
        }
    }

    fn finish(self) -> Result<(), ConfigError> {
        if self.problems.is_empty() {
            Ok(())
        } else {
            Err(ConfigError {
                problems: self.problems,
            })
        }
    }
}

fn parse_host(text: &str) -> Result<IpAddr, String> {
    text.parse()
        .map_err(|_| format!("must be an IP address such as 0.0.0.0, got {text:?}"))
}

fn parse_port(text: &str) -> Result<u16, String> {
    match text.parse::<u16>() {
        Ok(port) if port > 0 => Ok(port),
        _ => Err(format!("must be an integer from 1 to 65535, got {text:?}")),
    }
}

fn parse_level(text: &str) -> Result<Level, String> {
    match text.to_ascii_lowercase().as_str() {
        "trace" => Ok(Level::TRACE),
        "debug" => Ok(Level::DEBUG),
        "info" => Ok(Level::INFO),
        "warn" => Ok(Level::WARN),
        "error" => Ok(Level::ERROR),
        _ => Err(format!(
            "must be one of trace, debug, info, warn, error, got {text:?}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Canary used across the infrastructure tests (NFR-SEC-1).
    const CANARY: &str = "canary-token-0123456789abcdef";

    fn config(vars: &[(&str, &str)]) -> Result<Config, ConfigError> {
        Config::from_vars(vars.iter().copied())
    }

    fn keys(error: &ConfigError) -> Vec<&str> {
        error
            .problems
            .iter()
            .map(|problem| problem.key.as_str())
            .collect()
    }

    #[test]
    fn defaults_match_the_container_spec() {
        let config = config(&[]).unwrap();
        assert_eq!(config.host, "0.0.0.0".parse::<IpAddr>().unwrap());
        assert_eq!(config.port, 8000);
        assert_eq!(config.manager_internal_port, 8010);
        assert_eq!(config.web_dist, PathBuf::from("/opt/vjump-manager/web"));
        assert_eq!(config.log_path, PathBuf::from("/notebooks/backend.log"));
        assert_eq!(config.log_level, Level::INFO);
        assert_eq!(config.runpod_pod_id, "");
        assert_eq!(config.secrets().count(), 0);
    }

    #[test]
    fn reads_every_key() {
        let config = config(&[
            ("HOST", "127.0.0.1"),
            ("PORT", "18000"),
            ("MANAGER_INTERNAL_PORT", "18010"),
            ("WEB_DIST", "/srv/web"),
            ("LOG_PATH", "/tmp/m.log"),
            ("LOG_LEVEL", "DEBUG"),
            ("RUNPOD_POD_ID", "pod123"),
            ("CIVITAI_TOKEN", "civ"),
            ("HF_TOKEN", "hf"),
            ("HUGGINGFACE_TOKEN", "hug"),
            ("MANAGER_AUTH_TOKEN", "auth"),
            ("UNRELATED", "ignored"),
        ])
        .unwrap();
        assert_eq!(config.host, "127.0.0.1".parse::<IpAddr>().unwrap());
        assert_eq!(config.port, 18000);
        assert_eq!(config.manager_internal_port, 18010);
        assert_eq!(config.web_dist, PathBuf::from("/srv/web"));
        assert_eq!(config.log_path, PathBuf::from("/tmp/m.log"));
        assert_eq!(config.log_level, Level::DEBUG);
        assert_eq!(config.runpod_pod_id, "pod123");
        let secrets: Vec<&str> = config.secrets().map(Secret::expose).collect();
        assert_eq!(secrets, ["civ", "hf", "hug", "auth"]);
    }

    #[test]
    fn accepts_ipv6_hosts_and_every_log_level() {
        assert!(config(&[("HOST", "::")]).is_ok());
        for (name, level) in [
            ("trace", Level::TRACE),
            ("Debug", Level::DEBUG),
            ("INFO", Level::INFO),
            ("warn", Level::WARN),
            ("error", Level::ERROR),
        ] {
            assert_eq!(config(&[("LOG_LEVEL", name)]).unwrap().log_level, level);
        }
    }

    #[test]
    fn empty_values_count_as_unset() {
        let config = config(&[
            ("PORT", ""),
            ("HOST", ""),
            ("LOG_LEVEL", ""),
            ("WEB_DIST", ""),
            ("HF_TOKEN", ""),
        ])
        .unwrap();
        assert_eq!(config.port, 8000);
        assert_eq!(config.web_dist, PathBuf::from("/opt/vjump-manager/web"));
        assert!(config.hf_token.is_none());
    }

    #[test]
    fn every_bad_key_is_reported_at_once() {
        let error = config(&[
            ("HOST", "not-an-ip"),
            ("PORT", "0"),
            ("MANAGER_INTERNAL_PORT", "70000"),
            ("LOG_LEVEL", "loud"),
        ])
        .unwrap_err();
        assert_eq!(
            keys(&error),
            ["HOST", "PORT", "MANAGER_INTERNAL_PORT", "LOG_LEVEL"]
        );
        let message = error.to_string();
        assert!(
            message.starts_with("invalid configuration: HOST: "),
            "{message}"
        );
        assert!(message.contains("PORT: must be an integer from 1 to 65535, got \"0\""));
        assert!(message.contains("LOG_LEVEL: must be one of"));
    }

    #[test]
    fn ports_must_differ() {
        let error = config(&[("PORT", "9000"), ("MANAGER_INTERNAL_PORT", "9000")]).unwrap_err();
        assert_eq!(keys(&error), ["MANAGER_INTERNAL_PORT"]);
        assert_eq!(
            error.problems[0].reason,
            "must differ from PORT (9000)".to_owned()
        );
        // Default internal port collides with an explicit PORT=8010.
        assert!(config(&[("PORT", "8010")]).is_err());
        // A bad port is reported once, not twice.
        let error = config(&[("PORT", "x"), ("MANAGER_INTERNAL_PORT", "8000")]).unwrap_err();
        assert_eq!(keys(&error), ["PORT"]);
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_values_on_known_keys_are_errors_without_echoing_them() {
        use std::os::unix::ffi::OsStringExt;

        let bad = OsString::from_vec(vec![0x66, 0xff, 0x6f]);
        let error = Config::from_vars([
            (OsString::from("CIVITAI_TOKEN"), bad.clone()),
            (OsString::from("WEB_DIST"), bad.clone()),
            // An unknown key and a non-UTF-8 key name are ignored.
            (OsString::from("OTHER"), bad.clone()),
            (OsString::from_vec(vec![0xff]), OsString::from("x")),
        ])
        .unwrap_err();
        assert_eq!(keys(&error), ["WEB_DIST", "CIVITAI_TOKEN"]);
        assert!(
            error
                .problems
                .iter()
                .all(|p| p.reason == "is not valid UTF-8")
        );
    }

    #[cfg(windows)]
    #[test]
    fn non_utf8_values_on_known_keys_are_errors_without_echoing_them() {
        use std::os::windows::ffi::OsStringExt;

        let bad = OsString::from_wide(&[0x0066, 0xd800, 0x006f]);
        let error = Config::from_vars([
            (OsString::from("CIVITAI_TOKEN"), bad.clone()),
            (OsString::from("WEB_DIST"), bad.clone()),
            (OsString::from("OTHER"), bad.clone()),
            (OsString::from_wide(&[0xd800]), OsString::from("x")),
        ])
        .unwrap_err();
        assert_eq!(keys(&error), ["WEB_DIST", "CIVITAI_TOKEN"]);
        assert!(
            error
                .problems
                .iter()
                .all(|p| p.reason == "is not valid UTF-8")
        );
    }

    #[test]
    fn secrets_never_print_their_value() {
        let secret = Secret::new(CANARY);
        assert_eq!(format!("{secret:?}"), "[REDACTED]");
        assert_eq!(format!("{secret}"), "[REDACTED]");
        assert_eq!(secret.expose(), CANARY);

        let config = config(&[
            ("CIVITAI_TOKEN", CANARY),
            ("HF_TOKEN", CANARY),
            ("HUGGINGFACE_TOKEN", CANARY),
            ("MANAGER_AUTH_TOKEN", CANARY),
        ])
        .unwrap();
        let printed = format!("{config:?} {:?}", config.civitai_token);
        assert!(!printed.contains(CANARY), "{printed}");
        assert!(printed.contains("[REDACTED]"));
        assert_eq!(config.secrets().count(), 4);
    }

    #[test]
    fn config_error_never_contains_a_token_value() {
        let error = config(&[("HF_TOKEN", CANARY), ("PORT", "bad")]).unwrap_err();
        assert!(!format!("{error} {error:?}").contains(CANARY));
    }

    #[test]
    fn cli_port_ignores_unrelated_bad_keys() {
        let port = manager_internal_port_from_vars([
            ("PORT", "garbage"),
            ("LOG_LEVEL", "loud"),
            ("MANAGER_INTERNAL_PORT", "18010"),
        ])
        .unwrap();
        assert_eq!(port, 18010);
        assert_eq!(
            manager_internal_port_from_vars(Vec::<(&str, &str)>::new()).unwrap(),
            8010
        );
        let error = manager_internal_port_from_vars([("MANAGER_INTERNAL_PORT", "0")]).unwrap_err();
        assert_eq!(keys(&error), ["MANAGER_INTERNAL_PORT"]);
    }
}
