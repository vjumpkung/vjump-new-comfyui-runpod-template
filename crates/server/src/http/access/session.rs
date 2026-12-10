//! Signed sessions, login rate limits and proxy-aware request details.

use std::{
    collections::{HashMap, VecDeque},
    net::{IpAddr, Ipv4Addr},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use axum::http::{HeaderMap, HeaderValue, Uri, header, uri::Authority};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::hmac;

const COOKIE_NAME: &str = "vjm_session";
const MAX_AGE: u64 = 30 * 24 * 60 * 60;
const LOGIN_WINDOW: Duration = Duration::from_secs(60);
const LOGIN_FAILURES: usize = 10;

#[derive(Clone)]
pub(crate) struct Access(Option<Arc<Enabled>>);

struct Enabled {
    login_key: hmac::Key,
    verifier: hmac::Tag,
    session_key: hmac::Key,
    attempts: Mutex<Attempts>,
}

struct Attempts {
    failures: HashMap<IpAddr, VecDeque<Instant>>,
    swept: Instant,
}

pub(super) enum LoginOutcome {
    Accepted(String),
    Rejected,
    Limited(u64),
}

/// Result of checking a submitted token, shared by the login form and the bearer header.
pub(super) enum Check {
    Accepted,
    Rejected,
    Limited(u64),
}

impl Access {
    pub(crate) fn new(token: Option<&str>) -> Self {
        Self(token.map(|token| {
            let login_key = hmac::Key::new(hmac::HMAC_SHA256, token.as_bytes());
            let verifier = hmac::sign(&login_key, token.as_bytes());
            let context = hmac::sign(&login_key, COOKIE_NAME.as_bytes());
            let session_key = hmac::Key::new(hmac::HMAC_SHA256, context.as_ref());
            Arc::new(Enabled {
                login_key,
                verifier,
                session_key,
                attempts: Mutex::new(Attempts {
                    failures: HashMap::new(),
                    swept: Instant::now(),
                }),
            })
        }))
    }

    pub(crate) fn enabled(&self) -> bool {
        self.0.is_some()
    }

    pub(super) fn authenticated(&self, headers: &HeaderMap) -> bool {
        let Some(access) = &self.0 else {
            return true;
        };
        let now = now_seconds();
        headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|cookies| cookies.split(';'))
            .filter_map(|cookie| cookie.trim().split_once('='))
            .any(|(name, value)| name == COOKIE_NAME && access.valid_session(value, now))
    }

    pub(super) fn login(&self, client: IpAddr, token: &str) -> LoginOutcome {
        let Some(access) = &self.0 else {
            return LoginOutcome::Rejected;
        };
        match access.check(client, token) {
            Check::Accepted => LoginOutcome::Accepted(access.issue_session(now_seconds())),
            Check::Rejected => LoginOutcome::Rejected,
            Check::Limited(retry_after) => LoginOutcome::Limited(retry_after),
        }
    }

    /// Checks a bearer token against the manager token. A failure counts against the same
    /// per-IP limit as a failed login.
    pub(super) fn verify_bearer(&self, client: IpAddr, token: &str) -> Check {
        match &self.0 {
            Some(access) => access.check(client, token),
            None => Check::Rejected,
        }
    }
}

impl Enabled {
    fn check(&self, client: IpAddr, token: &str) -> Check {
        let mut attempts = self.attempts.lock().expect("login attempts lock");
        let now = Instant::now();
        if now.duration_since(attempts.swept) >= LOGIN_WINDOW {
            attempts.failures.retain(|_, failures| {
                failures
                    .back()
                    .is_some_and(|last| now.duration_since(*last) < LOGIN_WINDOW)
            });
            attempts.swept = now;
        }
        let failures = attempts.failures.entry(client).or_default();
        while failures
            .front()
            .is_some_and(|first| now.duration_since(*first) >= LOGIN_WINDOW)
        {
            failures.pop_front();
        }
        if failures.len() >= LOGIN_FAILURES
            && let Some(first) = failures.front()
        {
            let remaining = LOGIN_WINDOW - now.duration_since(*first);
            return Check::Limited(remaining.as_secs().max(1));
        }
        // ring verifies the fixed-length HMAC tag in constant time, regardless of the
        // supplied token's length. Keep the check and failure record atomic for each IP.
        if hmac::verify(&self.login_key, token.as_bytes(), self.verifier.as_ref()).is_err() {
            failures.push_back(now);
            return Check::Rejected;
        }
        if failures.is_empty() {
            attempts.failures.remove(&client);
        }
        Check::Accepted
    }

    fn issue_session(&self, issued: u64) -> String {
        let expires = issued + MAX_AGE;
        let payload = format!("{issued}.{expires}");
        let signature = hmac::sign(&self.session_key, payload.as_bytes());
        format!("{payload}.{}", URL_SAFE_NO_PAD.encode(signature.as_ref()))
    }

    fn valid_session(&self, value: &str, now: u64) -> bool {
        let Some((payload, signature)) = value.rsplit_once('.') else {
            return false;
        };
        let timestamps = payload.split_once('.').and_then(|(issued, expires)| {
            Some((issued.parse::<u64>().ok()?, expires.parse().ok()?))
        });
        let Some((issued, expires)) = timestamps else {
            return false;
        };
        let mut bytes = [0; 33];
        issued <= now
            && now < expires
            && issued.checked_add(MAX_AGE) == Some(expires)
            && URL_SAFE_NO_PAD.decode_slice(signature, &mut bytes) == Ok(32)
            && hmac::verify(&self.session_key, payload.as_bytes(), &bytes[..32]).is_ok()
    }
}

fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub(super) fn cookie(value: &str, secure: bool) -> HeaderValue {
    let max_age = if value.is_empty() { 0 } else { MAX_AGE };
    let secure_attribute = if secure { "; Secure" } else { "" };
    HeaderValue::from_str(&format!(
        "{COOKIE_NAME}={value}; Path=/; Max-Age={max_age}; HttpOnly; SameSite=Lax{secure_attribute}"
    ))
    .expect("cookie uses only ASCII token characters")
}

/// The socket peer is trusted. Only a loopback proxy may supply the client IP.
pub(super) fn request_ip(peer: Option<IpAddr>, headers: &HeaderMap) -> IpAddr {
    let peer = peer
        .unwrap_or_else(|| Ipv4Addr::UNSPECIFIED.into())
        .to_canonical();
    if peer.is_loopback()
        && let Some(forwarded) = headers.get_all("x-forwarded-for").iter().next_back()
        && let Ok(forwarded) = forwarded.to_str()
        && let Some(value) = forwarded.rsplit(',').next()
        && let Ok(ip) = value.trim().parse::<IpAddr>()
    {
        return ip.to_canonical();
    }
    peer
}

pub(super) fn secure(uri: &Uri, headers: &HeaderMap) -> bool {
    uri.scheme_str() == Some("https")
        || headers
            .get("x-forwarded-proto")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(',').next())
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("https"))
}

pub(super) fn matching_origin(uri: &Uri, headers: &HeaderMap) -> bool {
    let mut origins = headers.get_all(header::ORIGIN).iter();
    let Some(origin) = origins.next().and_then(|value| value.to_str().ok()) else {
        return false;
    };
    if origins.next().is_some() {
        return false;
    }
    let Some((scheme, authority)) = origin.split_once("://") else {
        return false;
    };
    let (expected_scheme, port) = if secure(uri, headers) {
        ("https", 443)
    } else {
        ("http", 80)
    };
    let (Some(origin), Some(request)) =
        (parse_authority(authority), request_authority(uri, headers))
    else {
        return false;
    };
    scheme == expected_scheme
        && origin.host().eq_ignore_ascii_case(request.host())
        && origin.port_u16().unwrap_or(port) == request.port_u16().unwrap_or(port)
}

pub(super) fn request_authority(uri: &Uri, headers: &HeaderMap) -> Option<Authority> {
    if let Some(authority) = uri.authority() {
        return parse_authority(authority.as_str());
    }
    let mut hosts = headers.get_all(header::HOST).iter();
    let host = hosts.next()?.to_str().ok()?;
    if hosts.next().is_some() {
        return None;
    }
    parse_authority(host)
}

fn parse_authority(value: &str) -> Option<Authority> {
    if value.contains('@') || value.ends_with(':') {
        return None;
    }
    let authority = value.parse::<Authority>().ok()?;
    if authority.host().is_empty()
        || (authority.as_str().len() > authority.host().len() && authority.port_u16().is_none())
    {
        return None;
    }
    Some(authority)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CANARY: &str = "canary-token-0123456789abcdef";

    #[test]
    fn sessions_expire_and_a_token_change_invalidates_them() {
        let access = Access::new(Some(CANARY)).0.unwrap();
        let replacement = Access::new(Some("different-canary-token")).0.unwrap();
        let value = access.issue_session(500);
        assert!(!access.valid_session(&value, 499));
        assert!(access.valid_session(&value, 500));
        assert!(access.valid_session(&value, 500 + MAX_AGE - 1));
        assert!(!access.valid_session(&value, 500 + MAX_AGE));
        assert!(!replacement.valid_session(&value, 500));
        let tampered = value.replacen("500.", "501.", 1);
        assert!(!access.valid_session(&tampered, 501));
    }

    #[test]
    fn only_loopback_peers_can_forward_an_ip() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("192.0.2.9, 192.0.2.7"),
        );
        let public = "192.0.2.8".parse::<IpAddr>().unwrap();
        let localhost = "::ffff:127.0.0.1".parse::<IpAddr>().unwrap();
        assert_eq!(request_ip(Some(public), &headers), public);
        assert_eq!(
            request_ip(Some(localhost), &headers),
            "192.0.2.7".parse::<IpAddr>().unwrap()
        );
    }
}
