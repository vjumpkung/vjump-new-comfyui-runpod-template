//! In-memory provider credentials (FR-BE-SET-1).

use std::{
    fmt,
    sync::{Arc, Mutex},
};

use thiserror::Error;

use crate::shared::redact::Redactor;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialKind {
    Civitai,
    HuggingFace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Unset,
    Env,
    Runtime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("provider credential must contain 1–512 visible ASCII characters")]
pub struct InvalidCredential;

#[derive(Clone)]
pub struct Credential(Arc<str>);

impl Credential {
    /// Use only when making an authorized provider request or setting the HF child environment.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Credential {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Credential([REDACTED])")
    }
}

type Entry = Option<(Credential, Presence)>;

pub struct Credentials {
    entries: Mutex<[Entry; 2]>,
    redactor: Arc<Redactor>,
}

impl Credentials {
    pub fn from_env(redactor: Arc<Redactor>) -> Self {
        let civitai = std::env::var("CIVITAI_TOKEN").ok();
        let hugging_face = std::env::var("HF_TOKEN")
            .ok()
            .filter(|token| !token.is_empty())
            .or_else(|| std::env::var("HUGGINGFACE_TOKEN").ok());
        Self::new(civitai, hugging_face, redactor)
    }

    pub fn new(
        civitai: Option<String>,
        hugging_face: Option<String>,
        redactor: Arc<Redactor>,
    ) -> Self {
        let startup = |token: Option<String>| {
            let token = token?;
            redactor.register_secret(&token);
            validate(&token).ok()?;
            Some((Credential(token.into()), Presence::Env))
        };
        Self {
            entries: Mutex::new([startup(civitai), startup(hugging_face)]),
            redactor,
        }
    }

    pub fn presence(&self, kind: CredentialKind) -> Presence {
        self.entry(kind)
            .map_or(Presence::Unset, |(_, presence)| presence)
    }

    pub fn set(
        &self,
        kind: CredentialKind,
        value: impl Into<String>,
    ) -> Result<(), InvalidCredential> {
        let value = value.into();
        validate(&value)?;
        self.redactor.register_secret(&value);
        self.entries
            .lock()
            .unwrap_or_else(|error| error.into_inner())[kind.index()] =
            Some((Credential(value.into()), Presence::Runtime));
        Ok(())
    }

    pub fn clear(&self, kind: CredentialKind) {
        self.entries
            .lock()
            .unwrap_or_else(|error| error.into_inner())[kind.index()] = None;
    }

    pub fn token(&self, kind: CredentialKind) -> Option<Credential> {
        self.entry(kind).map(|(token, _)| token)
    }

    fn entry(&self, kind: CredentialKind) -> Entry {
        self.entries
            .lock()
            .unwrap_or_else(|error| error.into_inner())[kind.index()]
        .clone()
    }
}

impl CredentialKind {
    fn index(self) -> usize {
        match self {
            Self::Civitai => 0,
            Self::HuggingFace => 1,
        }
    }
}

fn validate(value: &str) -> Result<(), InvalidCredential> {
    if value.is_empty() || value.len() > 512 || !value.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(InvalidCredential);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_runtime_and_clear_only_expose_presence_and_debug_is_redacted() {
        let redactor = Arc::new(Redactor::default());
        let store = Credentials::new(Some("CANARY_PROVIDER_TOKEN".into()), None, redactor.clone());
        let kind = CredentialKind::Civitai;
        assert_eq!(store.presence(kind), Presence::Env);
        assert_eq!(store.presence(CredentialKind::HuggingFace), Presence::Unset);
        assert_eq!(store.set(kind, "line\nbreak"), Err(InvalidCredential));
        assert_eq!(store.presence(kind), Presence::Env);
        store.set(kind, "CANARY_RUNTIME_TOKEN").unwrap();
        assert_eq!(store.presence(kind), Presence::Runtime);
        let token = store.token(kind).unwrap();
        assert_eq!(token.as_str(), "CANARY_RUNTIME_TOKEN");
        assert_eq!(format!("{token:?}"), "Credential([REDACTED])");
        store.clear(kind);
        assert_eq!(store.presence(kind), Presence::Unset);
        assert!(store.token(kind).is_none());
        assert_eq!(
            redactor.redact("CANARY_PROVIDER_TOKEN CANARY_RUNTIME_TOKEN"),
            "[REDACTED] [REDACTED]"
        );
    }
}
