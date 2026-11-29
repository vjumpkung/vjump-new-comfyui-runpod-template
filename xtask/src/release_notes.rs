//! `cargo xtask release-notes`: prints the draft GitHub release notes for a stable tag to
//! stdout (FR-CI-10, FR-IMG-9).
//!
//! The `docker.yml` release job passes the build facts in `RELEASE_*` environment variables.
//! The delivered requirement IDs come from the specs in `docs/requirements/`: every ID whose
//! phase is `Approved` or `Awaiting approval` in the status table of `08-phases.md`.

use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

/// The specs, relative to the repository root.
const REQUIREMENTS_DIR: &str = "docs/requirements";

/// The file holding the phase status table (`08-phases.md` section 1).
const PHASES_FILE: &str = "08-phases.md";

/// Decimal gigabyte, the unit RunPod sizes its container disk in.
const GB: u64 = 1_000_000_000;

/// Headroom on top of the uncompressed image (`05-container.md` section 8).
const DISK_HEADROOM_GB: u64 = 20;

/// The validated `RELEASE_*` environment variables.
struct ReleaseInputs {
    /// The tag without its leading `v`.
    version: String,
    image: String,
    digest: String,
    compressed: u64,
    uncompressed: u64,
    comfyui_commit: String,
    manager_commit: String,
    cloudflared_version: String,
}

impl ReleaseInputs {
    /// Reads the process environment, the only place that does.
    fn from_env() -> Result<Self, String> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let tag = required(&get, "RELEASE_TAG")?;
        let version = tag
            .strip_prefix('v')
            .filter(|version| is_stable_version(version))
            .ok_or_else(|| invalid("RELEASE_TAG", "a stable tag such as v1.2.3", &tag))?
            .to_owned();
        let image = required(&get, "RELEASE_IMAGE")?;
        let digest = required(&get, "RELEASE_DIGEST")?;
        if !digest
            .strip_prefix("sha256:")
            .is_some_and(|hex| is_lower_hex(hex, 64))
        {
            return Err(invalid(
                "RELEASE_DIGEST",
                "sha256: followed by 64 lowercase hex digits",
                &digest,
            ));
        }
        let compressed = size(&get, "RELEASE_SIZE_COMPRESSED")?;
        let uncompressed = size(&get, "RELEASE_SIZE_UNCOMPRESSED")?;
        let comfyui_commit = commit(&get, "RELEASE_COMFYUI_COMMIT")?;
        let manager_commit = commit(&get, "RELEASE_MANAGER_COMMIT")?;
        let cloudflared_version = required(&get, "RELEASE_CLOUDFLARED_VERSION")?;
        if !is_cloudflared_version(&cloudflared_version) {
            return Err(invalid(
                "RELEASE_CLOUDFLARED_VERSION",
                "a version such as 2026.11.2",
                &cloudflared_version,
            ));
        }
        Ok(Self {
            version,
            image,
            digest,
            compressed,
            uncompressed,
            comfyui_commit,
            manager_commit,
            cloudflared_version,
        })
    }
}

fn required(get: &impl Fn(&str) -> Option<String>, name: &str) -> Result<String, String> {
    get(name)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("{name} is not set"))
}

fn invalid(name: &str, expected: &str, value: &str) -> String {
    format!("{name} must be {expected}, got '{value}'")
}

fn size(get: &impl Fn(&str) -> Option<String>, name: &str) -> Result<u64, String> {
    let value = required(get, name)?;
    value
        .parse::<u64>()
        .ok()
        .filter(|bytes| is_number(&value) && *bytes > 0)
        .ok_or_else(|| invalid(name, "a positive number of bytes", &value))
}

fn commit(get: &impl Fn(&str) -> Option<String>, name: &str) -> Result<String, String> {
    let value = required(get, name)?;
    if is_lower_hex(&value, 40) {
        Ok(value)
    } else {
        Err(invalid(name, "40 lowercase hex digits", &value))
    }
}

/// Digits only and not empty.
fn is_number(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_lower_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// `X.Y.Z` without leading zeros: the tag of `docker.yml` without its `v`.
fn is_stable_version(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| is_number(part) && (*part == "0" || !part.starts_with('0')))
}

/// `YYYY.M.P`, the cloudflared release scheme.
fn is_cloudflared_version(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    parts.len() == 3 && parts[0].len() == 4 && parts.iter().all(|part| is_number(part))
}

/// The cells of a markdown table row; the last cell keeps the rest of the line.
fn cells(line: &str, count: usize) -> Option<Vec<&str>> {
    let row = line.strip_prefix('|')?;
    Some(row.splitn(count, '|').map(str::trim).collect())
}

/// `PH3` gives 3.
fn phase_number(cell: &str) -> Option<u32> {
    let digits = cell.strip_prefix("PH")?;
    if is_number(digits) {
        digits.parse().ok()
    } else {
        None
    }
}

/// The rows of the phase status table: the phase number and its status without bold markers.
fn phase_statuses(phases_doc: &str) -> Vec<(u32, String)> {
    phases_doc
        .lines()
        .filter_map(|line| {
            let cells = cells(line, 4)?;
            let phase = phase_number(cells.first()?)?;
            let status = cells.get(2)?.replace("**", "");
            Some((phase, status.trim().to_owned()))
        })
        .collect()
}

/// The phases whose requirements ship: `Approved` and `Awaiting approval`.
fn delivered_phases(phases_doc: &str) -> Vec<u32> {
    phase_statuses(phases_doc)
        .into_iter()
        .filter(|(_, status)| status == "Approved" || status == "Awaiting approval")
        .map(|(phase, _)| phase)
        .collect()
}

fn is_requirement_id(id: &str) -> bool {
    id.strip_prefix("NFR-")
        .or_else(|| id.strip_prefix("FR-"))
        .is_some_and(|rest| {
            !rest.is_empty()
                && rest
                    .bytes()
                    .all(|byte| matches!(byte, b'A'..=b'Z' | b'0'..=b'9' | b'-'))
        })
}

/// The requirement rows of one spec file that have a phase and are not dropped, as
/// `(id, phase)` in line order.
fn requirement_rows(doc: &str) -> Vec<(String, u32)> {
    doc.lines()
        .filter_map(|line| {
            let cells = cells(line, 4)?;
            let [id, priority, phase, text] = cells.as_slice() else {
                return None;
            };
            if !is_requirement_id(id) || !matches!(*priority, "P0" | "P1" | "P2") {
                return None;
            }
            let phase = phase_number(phase)?;
            if text.starts_with("**Dropped") {
                return None;
            }
            Some(((*id).to_owned(), phase))
        })
        .collect()
}

/// The delivered IDs by phase number, each ID once, in document order within a phase.
fn delivered_ids(
    phases_doc: &str,
    requirement_docs: &[String],
) -> Result<BTreeMap<u32, Vec<String>>, String> {
    let delivered = delivered_phases(phases_doc);
    let mut seen = HashSet::new();
    let mut by_phase: BTreeMap<u32, Vec<String>> = BTreeMap::new();
    for doc in requirement_docs {
        for (id, phase) in requirement_rows(doc) {
            if delivered.contains(&phase) && seen.insert(id.clone()) {
                by_phase.entry(phase).or_default().push(id);
            }
        }
    }
    if by_phase.is_empty() {
        return Err(format!(
            "no delivered requirement IDs: {REQUIREMENTS_DIR} has no requirement row of an \
             Approved or Awaiting approval phase"
        ));
    }
    Ok(by_phase)
}

/// The RunPod container disk to recommend: the uncompressed image rounded up to whole
/// decimal gigabytes plus the headroom.
fn container_disk_gb(uncompressed: u64) -> u64 {
    uncompressed.div_ceil(GB) + DISK_HEADROOM_GB
}

/// Decimal gigabytes with two decimals.
fn gigabytes(bytes: u64) -> String {
    format!("{:.2}", bytes as f64 / GB as f64)
}

/// The release notes markdown.
fn render(
    inputs: &ReleaseInputs,
    phases_doc: &str,
    requirement_docs: &[String],
) -> Result<String, String> {
    let by_phase = delivered_ids(phases_doc, requirement_docs)?;
    let ReleaseInputs {
        version,
        image,
        digest,
        compressed,
        uncompressed,
        comfyui_commit,
        manager_commit,
        cloudflared_version,
    } = inputs;
    let short = |commit: &str| commit[..12].to_owned();
    let mut lines = vec![
        "## Image".to_owned(),
        String::new(),
        format!("`{image}:{version}`"),
        String::new(),
        format!("`{image}@{digest}`"),
        String::new(),
        "## Size".to_owned(),
        String::new(),
        "| | Bytes | GB |".to_owned(),
        "|---|---|---|".to_owned(),
        format!(
            "| Compressed (download) | {compressed} | {} |",
            gigabytes(*compressed)
        ),
        format!(
            "| Uncompressed (on disk) | {uncompressed} | {} |",
            gigabytes(*uncompressed)
        ),
        String::new(),
        format!(
            "RunPod container disk: at least **{} GB** (uncompressed image + {DISK_HEADROOM_GB} \
             GB, `05-container.md` §8).",
            container_disk_gb(*uncompressed)
        ),
        String::new(),
        "## Upstream inputs".to_owned(),
        String::new(),
        format!(
            "- ComfyUI: [`{}`](https://github.com/comfyanonymous/ComfyUI/commit/{comfyui_commit})",
            short(comfyui_commit)
        ),
        format!(
            "- ComfyUI-Manager: [`{}`](https://github.com/Comfy-Org/ComfyUI-Manager/commit/{manager_commit})",
            short(manager_commit)
        ),
        format!(
            "- cloudflared: [{cloudflared_version}](https://github.com/cloudflare/cloudflared/releases/tag/{cloudflared_version})"
        ),
        String::new(),
        "## Requirement IDs delivered".to_owned(),
        String::new(),
    ];
    for (phase, ids) in &by_phase {
        lines.push(format!(
            "- **PH{phase}** ({}): {}",
            ids.len(),
            ids.join(", ")
        ));
    }
    lines.push(String::new());
    Ok(lines.join("\n"))
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|error| format!("cannot read {}: {error}", path.display()))
}

/// The contents of every `0*.md` file in `dir`, sorted by file name.
fn requirement_docs(dir: &Path) -> Result<Vec<String>, String> {
    let mut paths: Vec<PathBuf> = Vec::new();
    for entry in
        fs::read_dir(dir).map_err(|error| format!("cannot read {}: {error}", dir.display()))?
    {
        let path = entry
            .map_err(|error| format!("cannot read {}: {error}", dir.display()))?
            .path();
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        if name.starts_with('0') && name.ends_with(".md") {
            paths.push(path);
        }
    }
    paths.sort();
    paths.iter().map(|path| read(path)).collect()
}

/// Prints the release notes to stdout.
pub fn run(root: &Path) -> Result<(), String> {
    let inputs = ReleaseInputs::from_env()?;
    let dir = root.join(REQUIREMENTS_DIR);
    let phases_doc = read(&dir.join(PHASES_FILE))?;
    let docs = requirement_docs(&dir)?;
    print!("{}", render(&inputs, &phases_doc, &docs)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMFYUI: &str = "892d255e7ad412fb318edad0a06b4e7b667f9ccc";
    const MANAGER: &str = "055b9cd9b69a07d091521daf2f565e3936adbf8e";
    const DIGEST: &str = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    const VALID_ENV: [(&str, &str); 8] = [
        ("RELEASE_TAG", "v1.2.3"),
        (
            "RELEASE_IMAGE",
            "ghcr.io/vjumpkung/vjumpkung-comfyui-runpod-template",
        ),
        ("RELEASE_DIGEST", DIGEST),
        ("RELEASE_SIZE_COMPRESSED", "5270000000"),
        ("RELEASE_SIZE_UNCOMPRESSED", "19500000000"),
        ("RELEASE_COMFYUI_COMMIT", COMFYUI),
        ("RELEASE_MANAGER_COMMIT", MANAGER),
        ("RELEASE_CLOUDFLARED_VERSION", "2026.11.2"),
    ];

    /// The valid environment with `overrides` replacing (or adding) variables.
    fn parse(overrides: &[(&str, &str)]) -> Result<ReleaseInputs, String> {
        ReleaseInputs::from_lookup(|name| {
            overrides
                .iter()
                .chain(VALID_ENV.iter())
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        })
    }

    fn inputs() -> ReleaseInputs {
        parse(&[]).unwrap()
    }

    const PHASES: &str = "\
| Phase | Name | Status | Approved by user on |
|---|---|---|---|
| PH0 | Spike | **Dropped (D-34)** | — |
| PH1 | Foundations | Approved | 2026-11-29 |
| PH2 | Runtime | **Awaiting approval** | — |
| PH3 | Downloads | **Current — in progress** | — |
| PH4 | Nodes | Blocked | — |
";

    const DOC_A: &str = "\
# Part A

| ID | Pri | Phase | Requirement |
|---|---|---|---|
| FR-A-1 | P0 | PH1 | First. |
| FR-A-2 | P0 | PH2 | Has a pipe in `a\\|b`. |
| NFR-A-3 | P1 | PH3 | Phase not delivered. |
| FR-A-4 | P2 | — | Not planned. |
| FR-A-5 | P0 | PH1 | **Dropped (D-1).** Was: something. |
| FR-A-6 | P0 | PH0 | Phase dropped. |
| D-12 | Some decision | text | more text |
| PH1 | Foundations | Approved | 2026-11-29 |
";

    const DOC_B: &str = "\
| FR-B-1 | P0 | PH2 | Second file. |
| FR-A-1 | P0 | PH2 | Same ID again. |
| FR-B-2 | P1 | PH1 | Second file, earlier phase. |
";

    fn synthetic_docs() -> Vec<String> {
        vec![DOC_A.to_owned(), DOC_B.to_owned()]
    }

    #[test]
    fn phase_statuses_drop_bold_markers() {
        assert_eq!(
            phase_statuses(PHASES),
            [
                (0, "Dropped (D-34)".to_owned()),
                (1, "Approved".to_owned()),
                (2, "Awaiting approval".to_owned()),
                (3, "Current — in progress".to_owned()),
                (4, "Blocked".to_owned()),
            ]
        );
    }

    #[test]
    fn only_approved_and_awaiting_approval_phases_are_delivered() {
        assert_eq!(delivered_phases(PHASES), [1, 2]);
    }

    #[test]
    fn requirement_rows_skip_unplanned_dropped_and_foreign_rows() {
        let ids: Vec<(String, u32)> = requirement_rows(DOC_A);
        let expected: Vec<(String, u32)> =
            [("FR-A-1", 1), ("FR-A-2", 2), ("NFR-A-3", 3), ("FR-A-6", 0)]
                .into_iter()
                .map(|(id, phase)| (id.to_owned(), phase))
                .collect();
        assert_eq!(ids, expected);
    }

    #[test]
    fn requirement_ids_need_the_prefix_and_the_id_alphabet() {
        for id in ["FR-A-1", "NFR-SEC-9", "FR-BE-CFG-1"] {
            assert!(is_requirement_id(id), "{id}");
        }
        for id in [
            "FR-", "NFR-", "FR-a-1", "XFR-1", "D-12", "`FR-A-1`", "PH1", "",
        ] {
            assert!(!is_requirement_id(id), "{id}");
        }
    }

    #[test]
    fn ids_are_grouped_by_phase_in_document_order_without_duplicates() {
        let by_phase = delivered_ids(PHASES, &synthetic_docs()).unwrap();
        let groups: Vec<(u32, Vec<&str>)> = by_phase
            .iter()
            .map(|(phase, ids)| (*phase, ids.iter().map(String::as_str).collect()))
            .collect();
        assert_eq!(
            groups,
            [(1, vec!["FR-A-1", "FR-B-2"]), (2, vec!["FR-A-2", "FR-B-1"])]
        );
    }

    #[test]
    fn no_delivered_ids_is_an_error() {
        let phases = "| PH1 | Foundations | **Current — not started** | — |\n";
        let error = delivered_ids(phases, &synthetic_docs()).unwrap_err();
        assert!(error.starts_with("no delivered requirement IDs"), "{error}");
        let error = delivered_ids(PHASES, &[]).unwrap_err();
        assert!(error.starts_with("no delivered requirement IDs"), "{error}");
    }

    #[test]
    fn the_container_disk_rounds_up_to_whole_gigabytes_plus_headroom() {
        for (uncompressed, expected) in [
            (1, 21),
            (1_000_000_000, 21),
            (1_000_000_001, 22),
            (19_500_000_000, 40),
        ] {
            assert_eq!(container_disk_gb(uncompressed), expected, "{uncompressed}");
        }
    }

    #[test]
    fn sizes_are_decimal_gigabytes_with_two_decimals() {
        assert_eq!(gigabytes(5_270_000_000), "5.27");
        assert_eq!(gigabytes(19_500_000_000), "19.50");
        assert_eq!(gigabytes(1), "0.00");
    }

    #[test]
    fn the_notes_carry_every_release_fact() {
        let notes = render(&inputs(), PHASES, &synthetic_docs()).unwrap();
        let lines: Vec<&str> = notes.lines().collect();
        let image = "ghcr.io/vjumpkung/vjumpkung-comfyui-runpod-template";
        for expected in [
            "## Image".to_owned(),
            format!("`{image}:1.2.3`"),
            format!("`{image}@{DIGEST}`"),
            "## Size".to_owned(),
            "| | Bytes | GB |".to_owned(),
            "| Compressed (download) | 5270000000 | 5.27 |".to_owned(),
            "| Uncompressed (on disk) | 19500000000 | 19.50 |".to_owned(),
            "RunPod container disk: at least **40 GB** (uncompressed image + 20 GB, \
             `05-container.md` §8)."
                .to_owned(),
            "## Upstream inputs".to_owned(),
            format!(
                "- ComfyUI: [`892d255e7ad4`](https://github.com/comfyanonymous/ComfyUI/commit/{COMFYUI})"
            ),
            format!(
                "- ComfyUI-Manager: [`055b9cd9b69a`](https://github.com/Comfy-Org/ComfyUI-Manager/commit/{MANAGER})"
            ),
            "- cloudflared: [2026.11.2](https://github.com/cloudflare/cloudflared/releases/tag/2026.11.2)"
                .to_owned(),
            "## Requirement IDs delivered".to_owned(),
            "- **PH1** (2): FR-A-1, FR-B-2".to_owned(),
            "- **PH2** (2): FR-A-2, FR-B-1".to_owned(),
        ] {
            assert!(lines.contains(&expected.as_str()), "missing: {expected}");
        }
        // The tag line and the digest line are separate markdown paragraphs.
        let tag_line = format!("`{image}:1.2.3`");
        let at = lines.iter().position(|line| *line == tag_line).unwrap();
        assert_eq!(lines[at + 1], "");
        assert_eq!(lines[at + 2], format!("`{image}@{DIGEST}`"));
        assert!(!notes.contains("PH3"));
        assert!(notes.ends_with("FR-A-2, FR-B-1\n"));
    }

    #[test]
    fn a_valid_environment_gives_the_version_without_the_v() {
        let parsed = inputs();
        assert_eq!(parsed.version, "1.2.3");
        assert_eq!(parsed.compressed, 5_270_000_000);
        assert_eq!(parsed.uncompressed, 19_500_000_000);
        for tag in ["v0.0.0", "v0.0.1", "v10.20.30"] {
            assert!(parse(&[("RELEASE_TAG", tag)]).is_ok(), "{tag}");
        }
    }

    #[test]
    fn invalid_variables_are_rejected_by_name() {
        let short_commit = &COMFYUI[..39];
        let upper_commit = COMFYUI.to_uppercase();
        let upper_digest = DIGEST.to_uppercase().replace("SHA256", "sha256");
        let short_digest = &DIGEST[..DIGEST.len() - 1];
        let cases = [
            ("RELEASE_TAG", "v1.0"),
            ("RELEASE_TAG", "1.0.0"),
            ("RELEASE_TAG", "v01.0.0"),
            ("RELEASE_TAG", "v1.0.0-rc1"),
            ("RELEASE_TAG", "v1.0.0.0"),
            ("RELEASE_TAG", "v1.a.0"),
            ("RELEASE_TAG", ""),
            ("RELEASE_IMAGE", ""),
            ("RELEASE_DIGEST", "sha256:abc"),
            ("RELEASE_DIGEST", short_digest),
            ("RELEASE_DIGEST", upper_digest.as_str()),
            ("RELEASE_DIGEST", &DIGEST[7..]),
            ("RELEASE_SIZE_COMPRESSED", "0"),
            ("RELEASE_SIZE_COMPRESSED", "+5"),
            ("RELEASE_SIZE_COMPRESSED", "-5"),
            ("RELEASE_SIZE_COMPRESSED", "5.2"),
            ("RELEASE_SIZE_UNCOMPRESSED", "0"),
            ("RELEASE_SIZE_UNCOMPRESSED", "lots"),
            ("RELEASE_SIZE_UNCOMPRESSED", "99999999999999999999999"),
            ("RELEASE_COMFYUI_COMMIT", short_commit),
            ("RELEASE_COMFYUI_COMMIT", upper_commit.as_str()),
            ("RELEASE_MANAGER_COMMIT", short_commit),
            ("RELEASE_MANAGER_COMMIT", upper_commit.as_str()),
            ("RELEASE_CLOUDFLARED_VERSION", "26.11.2"),
            ("RELEASE_CLOUDFLARED_VERSION", "2026.11"),
            ("RELEASE_CLOUDFLARED_VERSION", "2026.11.2.1"),
            ("RELEASE_CLOUDFLARED_VERSION", "2026.x.2"),
            ("RELEASE_CLOUDFLARED_VERSION", "v2026.11.2"),
        ];
        for (name, value) in cases {
            let error = parse(&[(name, value)]).err().unwrap_or_default();
            assert!(error.starts_with(name), "{name}={value}: {error:?}");
        }
    }

    #[test]
    fn a_missing_variable_is_named() {
        for (name, _) in VALID_ENV {
            let error = ReleaseInputs::from_lookup(|key| {
                VALID_ENV
                    .iter()
                    .find(|(candidate, _)| *candidate == key && key != name)
                    .map(|(_, value)| (*value).to_owned())
            })
            .err()
            .unwrap();
            assert_eq!(error, format!("{name} is not set"));
        }
    }

    /// Reads the real specs. The status rule itself is covered by the synthetic tests; this one
    /// only checks that the real files parse and that planned-but-undelivered IDs stay out.
    #[test]
    fn the_real_specs_list_delivered_ids_only() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join(REQUIREMENTS_DIR);
        let phases_doc = read(&dir.join(PHASES_FILE)).unwrap();
        let docs = requirement_docs(&dir).unwrap();
        assert!(docs.len() >= 10, "{} spec files", docs.len());
        let by_phase = delivered_ids(&phases_doc, &docs).unwrap();
        let all: Vec<&String> = by_phase.values().flatten().collect();
        assert!(!all.is_empty());
        assert!(by_phase[&1].iter().any(|id| id == "FR-BE-CFG-1"));
        for id in ["FR-FE-PLAT-3", "FR-BE-RUN-9", "FR-BE-NODE-10"] {
            assert!(!all.iter().any(|listed| *listed == id), "{id} is delivered");
        }
        assert!(!by_phase.contains_key(&0));
    }
}
