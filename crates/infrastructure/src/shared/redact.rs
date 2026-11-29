//! The single `Redactor` applied at every sink (`01-architecture.md` section 6).
//!
//! It removes registered secrets, `Authorization` header values, `Bearer` tokens,
//! credential-bearing query parameters (including presigned-URL signatures), Hugging Face
//! `hf_` tokens and URL userinfo from text. Behaviour is ported from the portable app.

use std::{borrow::Cow, sync::Mutex};

/// Replacement text for every redacted span.
pub const REDACTED: &str = "[REDACTED]";

/// Redacts secrets from text. Register runtime secrets with [`Redactor::register_secret`].
#[derive(Default)]
pub struct Redactor {
    secrets: Mutex<Vec<String>>,
}

impl Redactor {
    /// Registers a nonempty secret value so every later occurrence is redacted.
    pub fn register_secret(&self, value: &str) {
        if value.is_empty() {
            return;
        }
        let mut secrets = self
            .secrets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !secrets.iter().any(|secret| secret == value) {
            secrets.push(value.to_owned());
        }
    }

    /// Returns `input` with every secret-looking span replaced by `[REDACTED]`. Clean text
    /// is returned borrowed.
    pub fn redact<'a>(&self, input: &'a str) -> Cow<'a, str> {
        let mut spans = Vec::new();
        self.collect_registered_secrets(input, &mut spans);
        let lower = input.to_ascii_lowercase();
        let bytes = input.as_bytes();
        collect_authorization_values(&lower, bytes, &mut spans);
        collect_bearer_values(&lower, bytes, &mut spans);
        collect_credential_query_values(&lower, bytes, &mut spans);
        collect_hugging_face_tokens(input, bytes, &mut spans);
        collect_url_userinfo(input, bytes, &mut spans);
        if spans.is_empty() {
            return Cow::Borrowed(input);
        }
        Cow::Owned(replace_spans(input, spans))
    }

    fn collect_registered_secrets(&self, input: &str, spans: &mut Vec<(usize, usize)>) {
        let secrets = self
            .secrets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for secret in secrets.iter() {
            for (start, _) in input.match_indices(secret.as_str()) {
                spans.push((start, start + secret.len()));
            }
        }
    }
}

fn collect_authorization_values(lower: &str, bytes: &[u8], spans: &mut Vec<(usize, usize)>) {
    for (start, _) in lower.match_indices("authorization:") {
        let value_start = skip_horizontal_space(bytes, start + "authorization:".len());
        let end = bytes[value_start..]
            .iter()
            .position(|byte| matches!(byte, b'\r' | b'\n' | b'"' | b'\''))
            .map_or(bytes.len(), |offset| value_start + offset);
        if end > value_start {
            spans.push((value_start, end));
        }
    }
}

fn collect_bearer_values(lower: &str, bytes: &[u8], spans: &mut Vec<(usize, usize)>) {
    for (start, _) in lower.match_indices("bearer") {
        let after_scheme = start + "bearer".len();
        if !matches!(bytes.get(after_scheme), Some(b' ' | b'\t')) {
            continue;
        }
        let value_start = skip_horizontal_space(bytes, after_scheme);
        let end = value_end(bytes, value_start);
        if end > value_start {
            spans.push((value_start, end));
        }
    }
}

fn collect_credential_query_values(lower: &str, bytes: &[u8], spans: &mut Vec<(usize, usize)>) {
    let mut index = 0;
    while index < bytes.len() {
        if is_key_byte(bytes[index]) && (index == 0 || !is_key_byte(bytes[index - 1])) {
            let start = index;
            while index < bytes.len() && is_key_byte(bytes[index]) {
                index += 1;
            }
            if bytes.get(index) == Some(&b'=') && is_credential_key(&lower[start..index]) {
                let value_start = index + 1;
                let end = value_end(bytes, value_start);
                if end > value_start {
                    spans.push((value_start, end));
                }
            }
        } else {
            index += 1;
        }
    }
}

fn collect_hugging_face_tokens(input: &str, bytes: &[u8], spans: &mut Vec<(usize, usize)>) {
    for (start, _) in input.match_indices("hf_") {
        let mut end = start + 3;
        while end < bytes.len() && bytes[end].is_ascii_alphanumeric() {
            end += 1;
        }
        if end - start - 3 >= 20 {
            spans.push((start, end));
        }
    }
}

/// Credentials embedded in a URL authority: `https://user:password@host/`.
fn collect_url_userinfo(input: &str, bytes: &[u8], spans: &mut Vec<(usize, usize)>) {
    for (start, _) in input.match_indices("://") {
        let authority_start = start + 3;
        let authority_end = bytes[authority_start..]
            .iter()
            .position(|byte| {
                byte.is_ascii_whitespace()
                    || matches!(byte, b'/' | b'?' | b'#' | b'"' | b'\'' | b'<' | b'>')
            })
            .map_or(bytes.len(), |offset| authority_start + offset);
        if let Some(at) = input[authority_start..authority_end].rfind('@')
            && at > 0
        {
            spans.push((authority_start, authority_start + at));
        }
    }
}

fn replace_spans(input: &str, mut spans: Vec<(usize, usize)>) -> String {
    spans.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in spans {
        if let Some(last) = merged.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
        } else {
            merged.push((start, end));
        }
    }
    let mut output = String::with_capacity(input.len());
    let mut cursor = 0;
    for (start, end) in merged {
        output.push_str(&input[cursor..start]);
        output.push_str(REDACTED);
        cursor = end;
    }
    output.push_str(&input[cursor..]);
    output
}

/// Query parameters (lowercased) that carry a credential or the signature of a presigned URL:
/// plain tokens, AWS (`x-amz-*`), Google (`x-goog-*`), Alibaba (`x-oss-*`), Azure SAS (`sig`),
/// CloudFront (`signature`, `key-pair-id`, `policy`) and the legacy S3/GCS access-key forms.
fn is_credential_key(key: &str) -> bool {
    matches!(
        key,
        "token"
            | "access_token"
            | "api_key"
            | "signature"
            | "sig"
            | "key-pair-id"
            | "policy"
            | "awsaccesskeyid"
            | "googleaccessid"
    ) || key.starts_with("x-amz-")
        || key.starts_with("x-goog-")
        || key.starts_with("x-oss-")
}

fn is_key_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}

fn skip_horizontal_space(bytes: &[u8], mut index: usize) -> usize {
    while index < bytes.len() && matches!(bytes[index], b' ' | b'\t') {
        index += 1;
    }
    index
}

fn value_end(bytes: &[u8], start: usize) -> usize {
    bytes[start..]
        .iter()
        .position(|byte| {
            byte.is_ascii_whitespace()
                || matches!(
                    byte,
                    b'&' | b'#' | b'"' | b'\'' | b',' | b';' | b'<' | b'>' | b')' | b']' | b'}'
                )
        })
        .map_or(bytes.len(), |offset| start + offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_registered_values_and_preserves_clean_borrowed_text() {
        let redactor = Redactor::default();
        redactor.register_secret("");
        redactor.register_secret("short");
        redactor.register_secret("ไทย");
        assert!(matches!(redactor.redact("clean text"), Cow::Borrowed(_)));
        assert_eq!(
            redactor.redact("ไทย and short"),
            "[REDACTED] and [REDACTED]"
        );
        redactor.register_secret("registered-secret");
        redactor.register_secret("registered-secret-longer");
        redactor.register_secret("registered-secret");
        assert_eq!(
            redactor.redact("ไทย registered-secret-longer end"),
            "[REDACTED] [REDACTED] end"
        );
        assert_eq!(
            redactor.redact("registered-secret twice registered-secret"),
            "[REDACTED] twice [REDACTED]"
        );
    }

    #[test]
    fn redacts_headers_bearer_and_hugging_face_tokens() {
        let redactor = Redactor::default();
        for input in [
            "Authorization: Basic cHJpdmF0ZQ==\r\nNext: safe",
            "authorization: Bearer private-value\n",
            "Bearer standalone-value",
            "Bearer\ttab-private-value",
            "hf_01234567890123456789",
        ] {
            let output = redactor.redact(input);
            assert!(output.contains("[REDACTED]"), "{output}");
            for value in [
                "cHJpdmF0ZQ==",
                "private-value",
                "standalone-value",
                "tab-private-value",
                "hf_01234567890123456789",
            ] {
                assert!(!output.contains(value), "{value} leaked: {output}");
            }
        }
        assert_eq!(redactor.redact("hf_short"), "hf_short");
        assert_eq!(redactor.redact("bearer"), "bearer");
        assert_eq!(redactor.redact("Bearer "), "Bearer ");
    }

    #[test]
    fn keeps_text_after_a_header_line() {
        let redactor = Redactor::default();
        assert_eq!(
            redactor.redact("Authorization: Basic abc\r\nNext: safe"),
            "Authorization: [REDACTED]\r\nNext: safe"
        );
    }

    #[test]
    fn redacts_all_signed_query_parameters_without_removing_safe_parameters() {
        let redactor = Redactor::default();
        let input = "https://example.test/?safe=yes&token=secret-one&access_token=secret-two&api_key=secret-three&X-Amz-Signature=signature-value&X-Amz-Credential=credential-value&X-Amz-Date=date-value&X-Amz-Security-Token=session-value#fragment";
        let output = redactor.redact(input);
        assert!(output.contains("safe=yes"));
        assert!(output.ends_with("#fragment"));
        assert_eq!(output.matches("[REDACTED]").count(), 7);
        for value in [
            "secret-one",
            "secret-two",
            "secret-three",
            "signature-value",
            "credential-value",
            "date-value",
            "session-value",
        ] {
            assert!(!output.contains(value), "{value} leaked: {output}");
        }
    }

    #[test]
    fn redacts_non_aws_signed_url_credentials() {
        let redactor = Redactor::default();
        for (url, secrets, safe) in [
            // Google Cloud Storage V4.
            (
                "https://storage.example.test/o?X-Goog-Algorithm=GOOG4-RSA-SHA256&X-Goog-Credential=goog-credential&X-Goog-Date=20261017T000000Z&X-Goog-Expires=3600&X-Goog-Signature=goog-signature&download=1",
                &["goog-credential", "goog-signature", "20261017T000000Z"][..],
                "download=1",
            ),
            // Azure SAS.
            (
                "https://account.blob.example.test/c/b?sv=2024-01-01&sp=r&sig=azure-signature&se=2026-10-18&name=model",
                &["azure-signature"][..],
                "name=model",
            ),
            // CloudFront, as served by the Hugging Face CDN.
            (
                "https://cdn.example.test/repos/ab/cd/blob?response-content-disposition=attachment&Expires=1792000000&Signature=cloudfront-signature&Key-Pair-Id=KEYPAIRID123&Policy=cloudfront-policy",
                &["cloudfront-signature", "KEYPAIRID123", "cloudfront-policy"][..],
                "response-content-disposition=attachment",
            ),
            // Legacy signed URLs.
            (
                "https://bucket.example.test/o?AWSAccessKeyId=legacy-key&Signature=legacy-signature&GoogleAccessId=legacy-id&keep=me",
                &["legacy-key", "legacy-signature", "legacy-id"][..],
                "keep=me",
            ),
            // Alibaba Cloud OSS.
            (
                "https://oss.example.test/o?x-oss-signature=oss-sig-value&keep=me",
                &["oss-sig-value"][..],
                "keep=me",
            ),
        ] {
            let output = redactor.redact(url);
            assert!(output.contains(safe), "{output}");
            assert!(output.contains("[REDACTED]"), "{output}");
            for secret in secrets {
                assert!(!output.contains(secret), "{secret} leaked: {output}");
            }
        }
        // A signed URL inside prose, with a trailing sentence, keeps its surroundings.
        assert_eq!(
            redactor.redact("fetching https://h.test/f?sig=abc123&x=1 (retry 2)"),
            "fetching https://h.test/f?sig=[REDACTED]&x=1 (retry 2)"
        );
    }

    #[test]
    fn redacts_url_userinfo_and_keeps_the_host() {
        let redactor = Redactor::default();
        assert_eq!(
            redactor.redact("clone https://user:p4ssw0rd@github.com/a/b.git now"),
            "clone https://[REDACTED]@github.com/a/b.git now"
        );
        assert_eq!(
            redactor.redact("https://ghp_abcdefghij@host.test/x"),
            "https://[REDACTED]@host.test/x"
        );
        // No userinfo: an `@` after the authority is not credentials.
        assert_eq!(
            redactor.redact("https://host.test/users/@me"),
            "https://host.test/users/@me"
        );
        assert_eq!(
            redactor.redact("https://@host.test/"),
            "https://@host.test/"
        );
    }

    #[test]
    fn overlapping_matches_are_merged_into_one_span() {
        let redactor = Redactor::default();
        redactor.register_secret("overlap-secret-value");
        assert_eq!(
            redactor.redact("Authorization: Bearer overlap-secret-value"),
            "Authorization: [REDACTED]"
        );
    }

    #[test]
    fn query_keys_are_matched_whole_not_as_suffixes() {
        let redactor = Redactor::default();
        assert_eq!(
            redactor.redact("notoken=visible&mytoken=visible&token=hidden"),
            "notoken=visible&mytoken=visible&token=[REDACTED]"
        );
        assert_eq!(redactor.redact("token="), "token=");
    }

    #[test]
    fn redactor_survives_a_poisoned_lock() {
        let redactor = std::sync::Arc::new(Redactor::default());
        let poisoner = std::sync::Arc::clone(&redactor);
        let _ = std::thread::spawn(move || {
            let _guard = poisoner.secrets.lock().unwrap();
            panic!("poison the lock");
        })
        .join();
        redactor.register_secret("after-poison-secret");
        assert_eq!(redactor.redact("after-poison-secret"), "[REDACTED]");
    }
}
