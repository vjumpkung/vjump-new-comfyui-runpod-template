//! `cargo xtask arch`: enforces the dependency rule of `01-architecture.md` sections 4 and 8
//! on the output of `cargo metadata`.
//!
//! Every dependency kind counts (normal, dev, build, target-specific, optional). A dependency
//! is judged by its real package name, found through the resolved graph and again through the
//! declared dependencies, so a `rename` cannot hide it.

use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use serde_json::Value;

use crate::proc;

/// Allowed workspace edges. Every other workspace edge is forbidden.
const WORKSPACE_EDGES: [(&str, &[&str]); 6] = [
    ("domain", &[]),
    ("application", &["domain"]),
    ("infrastructure", &["application", "domain"]),
    ("contracts", &[]),
    (
        "server",
        &["application", "infrastructure", "domain", "contracts"],
    ),
    ("xtask", &[]),
];

/// Crates restricted to their allowed workspace edges and these external dependencies.
const EXTERNAL_ALLOW_LISTS: [(&str, &[&str]); 3] = [
    ("domain", &["thiserror"]),
    ("application", &["thiserror", "async-trait", "futures-core"]),
    ("contracts", &["serde", "serde_json", "ts-rs"]),
];

/// Packages a crate must never depend on.
const FORBIDDEN: [(&str, &[&str]); 1] = [("infrastructure", &["axum", "axum-core"])];

/// Runs `cargo metadata` and checks the result.
pub fn run(root: &Path) -> Result<(), String> {
    let output = proc::capture(
        &proc::cargo(),
        &[
            "metadata",
            "--format-version",
            "1",
            "--locked",
            "--all-features",
        ],
        root,
    )?;
    if !output.status.success() {
        return Err(format!(
            "cargo metadata failed ({})",
            proc::describe(output.status)
        ));
    }
    let metadata: Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("invalid cargo metadata: {error}"))?;
    if metadata.get("resolve").is_none_or(Value::is_null) {
        return Err("invalid cargo metadata: the resolved dependency graph is missing".to_owned());
    }
    let violations = check(&metadata);
    if violations.is_empty() {
        println!("Architecture dependencies: OK");
        Ok(())
    } else {
        for violation in &violations {
            eprintln!("{violation}");
        }
        Err(format!(
            "{} architecture violation(s) found",
            violations.len()
        ))
    }
}

/// Checks parsed `cargo metadata` output and returns every violation, sorted and unique.
pub fn check(metadata: &Value) -> Vec<String> {
    let empty = Vec::new();
    let array = |value: &'_ Value, key: &str| -> Vec<Value> {
        value
            .get(key)
            .and_then(Value::as_array)
            .unwrap_or(&empty)
            .clone()
    };
    let packages: HashMap<String, Value> = array(metadata, "packages")
        .into_iter()
        .filter_map(|package| Some((text(&package, "id")?.to_owned(), package)))
        .collect();
    let members: Vec<String> = array(metadata, "workspace_members")
        .iter()
        .filter_map(|id| id.as_str().map(str::to_owned))
        .collect();
    let member_set: HashSet<&str> = members.iter().map(String::as_str).collect();
    let member_manifests: HashSet<&Path> = members
        .iter()
        .filter_map(|id| packages.get(id))
        .filter_map(|package| text(package, "manifest_path").map(Path::new))
        .collect();
    let nodes: HashMap<String, Value> = metadata
        .get("resolve")
        .map(|resolve| array(resolve, "nodes"))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|node| Some((text(&node, "id")?.to_owned(), node)))
        .collect();

    let mut violations = HashSet::new();
    for id in &members {
        let Some(package) = packages.get(id) else {
            violations.insert(format!("Missing workspace package identity: {id}"));
            continue;
        };
        let name = text(package, "name").unwrap_or_default();
        let mut inspect = |dependency: &str, is_workspace: bool| {
            violations.extend(judge(name, dependency, is_workspace));
        };
        let mut unresolved = Vec::new();
        // Resolved identity catches renamed dependencies of every kind and target.
        if let Some(node) = nodes.get(id) {
            for dependency in array(node, "deps") {
                let Some(target_id) = text(&dependency, "pkg") else {
                    continue;
                };
                match packages.get(target_id) {
                    Some(target) => inspect(
                        text(target, "name").unwrap_or_default(),
                        member_set.contains(target_id),
                    ),
                    None => unresolved.push(target_id.to_owned()),
                }
            }
        }
        // Declarations also catch optional or target dependencies that are absent from the
        // graph. A declared path identifies the member by its manifest.
        for dependency in array(package, "dependencies") {
            let dependency_name = text(&dependency, "name").unwrap_or_default();
            let is_workspace = text(&dependency, "path").is_some_and(|path| {
                member_manifests.contains(Path::new(path).join("Cargo.toml").as_path())
            });
            inspect(dependency_name, is_workspace);
        }
        for target_id in unresolved {
            violations.insert(format!(
                "{name}: unresolved dependency identity \"{target_id}\""
            ));
        }
    }
    let mut violations: Vec<String> = violations.into_iter().collect();
    violations.sort();
    violations
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// Every violation of `package` depending on `dependency`. The rules are independent, so a
/// workspace crate outside an allow-list can break both the allow-list and the edge rule.
fn judge(package: &str, dependency: &str, is_workspace: bool) -> Vec<String> {
    let mut violations = Vec::new();
    let direct = || format!("{package}: forbidden direct dependency \"{dependency}\"");
    let allowed_workspace_edge = is_workspace
        && WORKSPACE_EDGES
            .iter()
            .find(|(name, _)| *name == package)
            .is_some_and(|(_, edges)| edges.contains(&dependency));
    if let Some((_, allowed)) = EXTERNAL_ALLOW_LISTS
        .iter()
        .find(|(name, _)| *name == package)
        && !allowed_workspace_edge
        && !allowed.contains(&dependency)
    {
        violations.push(direct());
    }
    if let Some((_, forbidden)) = FORBIDDEN.iter().find(|(name, _)| *name == package)
        && forbidden.contains(&dependency)
    {
        violations.push(direct());
    }
    if is_workspace && !allowed_workspace_edge {
        violations.push(format!(
            "{package}: forbidden workspace edge to \"{dependency}\""
        ));
    }
    violations
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// One declared dependency of a fixture package.
    #[derive(Clone, Copy)]
    struct Dep {
        name: &'static str,
        kind: Option<&'static str>,
        rename: Option<&'static str>,
        target: Option<&'static str>,
        optional: bool,
        /// Present in the resolved graph (optional/target-specific deps may be absent).
        resolved: bool,
    }

    fn dep(name: &'static str) -> Dep {
        Dep {
            name,
            kind: None,
            rename: None,
            target: None,
            optional: false,
            resolved: true,
        }
    }

    const WORKSPACE: [&str; 6] = [
        "domain",
        "application",
        "infrastructure",
        "contracts",
        "server",
        "xtask",
    ];

    /// Builds `cargo metadata`-shaped JSON for the given workspace packages. External
    /// packages referenced by a dependency are added automatically.
    fn metadata(packages: &[(&str, &[Dep])]) -> Value {
        let mut externals: Vec<&str> = Vec::new();
        for (_, deps) in packages {
            for dependency in *deps {
                if !WORKSPACE.contains(&dependency.name) && !externals.contains(&dependency.name) {
                    externals.push(dependency.name);
                }
            }
        }
        let id = |name: &str| format!("fixture:{name}");
        let mut all_packages: Vec<Value> = packages
            .iter()
            .map(|(name, deps)| {
                let declared: Vec<Value> = deps
                    .iter()
                    .map(|dependency| {
                        json!({
                            "name": dependency.name,
                            "kind": dependency.kind,
                            "rename": dependency.rename,
                            "optional": dependency.optional,
                            "target": dependency.target,
                            "path": WORKSPACE.contains(&dependency.name)
                                .then(|| format!("/workspace/{}", dependency.name)),
                        })
                    })
                    .collect();
                json!({
                    "name": name,
                    "id": id(name),
                    "manifest_path": format!("/workspace/{name}/Cargo.toml"),
                    "dependencies": declared,
                })
            })
            .collect();
        all_packages.extend(
            externals
                .iter()
                .map(|name| json!({ "name": name, "id": id(name), "dependencies": [] })),
        );
        let nodes: Vec<Value> = packages
            .iter()
            .map(|(name, deps)| {
                let resolved: Vec<Value> = deps
                    .iter()
                    .filter(|dependency| dependency.resolved)
                    .map(
                        |dependency| json!({ "name": dependency.name, "pkg": id(dependency.name) }),
                    )
                    .collect();
                json!({ "id": id(name), "deps": resolved })
            })
            .collect();
        json!({
            "packages": all_packages,
            "workspace_members": packages.iter().map(|(name, _)| id(name)).collect::<Vec<_>>(),
            "resolve": { "nodes": nodes },
        })
    }

    /// The architecture as intended: every allowed edge and external dependency.
    fn clean() -> Vec<(&'static str, Vec<Dep>)> {
        vec![
            ("domain", vec![dep("thiserror")]),
            ("application", vec![dep("domain")]),
            (
                "infrastructure",
                vec![dep("domain"), dep("application"), dep("tokio")],
            ),
            (
                "contracts",
                vec![dep("serde"), dep("serde_json"), dep("ts-rs")],
            ),
            (
                "server",
                vec![
                    dep("application"),
                    dep("infrastructure"),
                    dep("domain"),
                    dep("contracts"),
                    dep("axum"),
                ],
            ),
            ("xtask", vec![dep("serde_json")]),
        ]
    }

    fn check_with(mutate: impl FnOnce(&mut Vec<(&'static str, Vec<Dep>)>)) -> Vec<String> {
        let mut packages = clean();
        mutate(&mut packages);
        let borrowed: Vec<(&str, &[Dep])> = packages
            .iter()
            .map(|(name, deps)| (*name, deps.as_slice()))
            .collect();
        check(&metadata(&borrowed))
    }

    fn add(packages: &mut [(&'static str, Vec<Dep>)], to: &str, dependency: Dep) {
        packages
            .iter_mut()
            .find(|(name, _)| *name == to)
            .unwrap()
            .1
            .push(dependency);
    }

    #[test]
    fn the_intended_architecture_is_clean() {
        assert_eq!(check_with(|_| {}), Vec::<String>::new());
    }

    #[test]
    fn forbidden_workspace_edges_are_reported() {
        let violations = check_with(|packages| {
            add(packages, "application", dep("infrastructure"));
            add(packages, "domain", dep("application"));
            add(packages, "infrastructure", dep("contracts"));
            add(packages, "contracts", dep("domain"));
            add(packages, "xtask", dep("server"));
        });
        for expected in [
            "application: forbidden direct dependency \"infrastructure\"",
            "application: forbidden workspace edge to \"infrastructure\"",
            "domain: forbidden workspace edge to \"application\"",
            "infrastructure: forbidden workspace edge to \"contracts\"",
            "contracts: forbidden workspace edge to \"domain\"",
            "xtask: forbidden workspace edge to \"server\"",
        ] {
            assert!(
                violations.contains(&expected.to_owned()),
                "{expected}\n{violations:#?}"
            );
        }
    }

    #[test]
    fn external_allow_lists_are_enforced() {
        let violations = check_with(|packages| {
            add(packages, "domain", dep("serde"));
            add(packages, "application", dep("tokio"));
            add(packages, "contracts", dep("axum"));
        });
        assert_eq!(
            violations,
            [
                "application: forbidden direct dependency \"tokio\"",
                "contracts: forbidden direct dependency \"axum\"",
                "domain: forbidden direct dependency \"serde\"",
            ]
        );
    }

    #[test]
    fn the_allowed_external_dependencies_of_application_pass() {
        let violations = check_with(|packages| {
            add(packages, "application", dep("thiserror"));
            add(packages, "application", dep("async-trait"));
            add(packages, "application", dep("futures-core"));
        });
        assert!(violations.is_empty(), "{violations:#?}");
    }

    #[test]
    fn external_declarations_named_like_members_are_not_workspace_edges() {
        for path in [json!(null), json!("/outside/domain")] {
            let mut value = metadata(&[("domain", &[]), ("application", &[]), ("xtask", &[])]);
            let declaration = json!({
                "name": "domain",
                "rename": "other_domain",
                "path": path,
                "optional": true,
            });
            value["packages"][1]["dependencies"] = json!([declaration]);
            value["packages"][2]["dependencies"] = json!([declaration]);
            assert_eq!(
                check(&value),
                ["application: forbidden direct dependency \"domain\""]
            );
        }
    }

    #[test]
    fn application_rejects_a_resolved_external_domain() {
        let mut value = metadata(&[("domain", &[]), ("application", &[])]);
        value["packages"].as_array_mut().unwrap().push(json!({
            "name": "domain",
            "id": "external:domain",
            "manifest_path": "/outside/domain/Cargo.toml",
        }));
        value["resolve"]["nodes"][1]["deps"] =
            json!([{ "name": "other_domain", "pkg": "external:domain" }]);
        assert_eq!(
            check(&value),
            ["application: forbidden direct dependency \"domain\""]
        );
    }

    #[test]
    fn axum_in_infrastructure_is_reported_even_for_axum_core() {
        let violations = check_with(|packages| {
            add(packages, "infrastructure", dep("axum"));
            add(packages, "infrastructure", dep("axum-core"));
        });
        assert_eq!(
            violations,
            [
                "infrastructure: forbidden direct dependency \"axum\"",
                "infrastructure: forbidden direct dependency \"axum-core\"",
            ]
        );
    }

    #[test]
    fn a_renamed_dependency_is_judged_by_its_real_name() {
        // `serde` imported under the allowed alias `thiserror`.
        let violations = check_with(|packages| {
            add(
                packages,
                "domain",
                Dep {
                    rename: Some("thiserror"),
                    ..dep("serde")
                },
            );
        });
        assert_eq!(
            violations,
            ["domain: forbidden direct dependency \"serde\""]
        );
    }

    #[test]
    fn the_resolved_graph_is_authoritative_when_declarations_look_allowed() {
        // `serde` is resolved for `domain` but the declaration list is empty.
        let mut value = metadata(&[("domain", &[dep("serde")]), ("application", &[])]);
        value["packages"][0]["dependencies"] = json!([]);
        let violations = check(&value);
        assert_eq!(
            violations,
            ["domain: forbidden direct dependency \"serde\""]
        );
    }

    #[test]
    fn dev_build_and_target_specific_dependencies_count() {
        for (kind, target) in [
            (Some("dev"), None),
            (Some("build"), None),
            (None, Some("cfg(windows)")),
            (Some("dev"), Some("cfg(unix)")),
        ] {
            let violations = check_with(|packages| {
                add(
                    packages,
                    "domain",
                    Dep {
                        kind,
                        target,
                        ..dep("tokio")
                    },
                );
            });
            assert_eq!(
                violations,
                ["domain: forbidden direct dependency \"tokio\""],
                "{kind:?} {target:?}"
            );
        }
    }

    #[test]
    fn optional_and_unresolved_declarations_count() {
        let violations = check_with(|packages| {
            add(
                packages,
                "application",
                Dep {
                    optional: true,
                    resolved: false,
                    ..dep("serde")
                },
            );
            add(
                packages,
                "domain",
                Dep {
                    optional: true,
                    resolved: false,
                    ..dep("application")
                },
            );
        });
        assert_eq!(
            violations,
            [
                "application: forbidden direct dependency \"serde\"",
                "domain: forbidden direct dependency \"application\"",
                "domain: forbidden workspace edge to \"application\"",
            ]
        );
    }

    #[test]
    fn malformed_metadata_is_reported_not_ignored() {
        let value = json!({
            "packages": [],
            "workspace_members": ["fixture:ghost"],
            "resolve": { "nodes": [] },
        });
        assert_eq!(
            check(&value),
            ["Missing workspace package identity: fixture:ghost"]
        );

        let mut value = metadata(&[("domain", &[dep("thiserror")])]);
        value["packages"].as_array_mut().unwrap().pop();
        assert_eq!(
            check(&value),
            ["domain: unresolved dependency identity \"fixture:thiserror\""]
        );
    }

    #[test]
    fn the_checker_does_not_mutate_its_input() {
        let value = metadata(&[("domain", &[dep("serde")])]);
        let before = value.clone();
        check(&value);
        assert_eq!(value, before);
    }

    #[test]
    fn the_real_workspace_passes() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        run(root).unwrap();
    }
}
