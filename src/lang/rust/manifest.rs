use crate::lang::workspace_util::normalize_rel_path;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use toml::Value;

pub(super) struct DepSpec {
    local_ident: String,
    target_package: String,
    target_path: Option<PathBuf>,
    workspace_inherited: bool,
    is_renamed: bool,
}

impl DepSpec {
    pub(super) fn parse(base_dir: &Path, dep_key: &str, spec: &Value) -> Self {
        let sub = spec.as_table();
        let pkg = sub.and_then(|t| t.get("package")?.as_str());
        Self {
            local_ident: dep_key.replace('-', "_"),
            target_package: pkg.unwrap_or(dep_key).to_string(),
            target_path: sub.and_then(|t| normalize_rel_path(base_dir, t.get("path")?.as_str()?)),
            workspace_inherited: sub
                .and_then(|t| t.get("workspace")?.as_bool())
                .unwrap_or(false),
            is_renamed: pkg.is_some(),
        }
    }

    pub(super) fn target_path(&self) -> Option<&PathBuf> {
        self.target_path.as_ref()
    }

    /// Resolve this dependency against workspace-inherited dependencies and discovered crate tables.
    /// Returns `(target_member_idx, renamed_local_ident)` when the dependency maps to a workspace member.
    pub(super) fn resolve_target<'a>(
        &'a self,
        ws_deps: Option<&'a HashMap<String, Self>>,
        by_dir: &HashMap<PathBuf, usize>,
        by_pkg: &HashMap<String, usize>,
    ) -> Option<(usize, Option<&'a str>)> {
        let dep = self
            .workspace_inherited
            .then(|| ws_deps?.get(&self.target_package))
            .flatten();
        let pkg = dep.map_or(&self.target_package, |w| &w.target_package);
        let tid = *self
            .target_path
            .as_ref()
            .or_else(|| dep?.target_path.as_ref())
            .and_then(|p| by_dir.get(p))
            .or_else(|| by_pkg.get(pkg))?;
        let renamed = (self.is_renamed || dep.is_some_and(|w| w.is_renamed))
            .then_some(self.local_ident.as_str());
        Some((tid, renamed))
    }
}

/// Extract a normalized list of relative directory strings from a TOML array field.
pub(super) fn extract_string_list(val: Option<&Value>) -> Vec<String> {
    val.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|s| s.trim().trim_start_matches("./").trim_end_matches('/'))
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

/// Collect relative source paths for non-production Cargo targets (`[[bench]]`, `[[example]]`,
/// `[[test]]`) declared in a `Cargo.toml` manifest.
pub(super) fn collect_non_prod_targets(val: &Value) -> HashSet<PathBuf> {
    let mut out = HashSet::new();
    for (section, default_dir) in [
        ("bench", "benches"),
        ("example", "examples"),
        ("test", "tests"),
    ] {
        let Some(entries) = val.get(section).and_then(Value::as_array) else {
            continue;
        };
        for entry in entries.iter().filter_map(Value::as_table) {
            if let Some(raw_path) = entry.get("path").and_then(Value::as_str)
                && let Some(norm) = normalize_rel_path(Path::new(""), raw_path)
            {
                out.insert(norm);
                continue;
            }
            if let Some(name) = entry
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|n| !n.is_empty())
            {
                let base = Path::new(default_dir);
                out.insert(base.join(format!("{name}.rs")));
                out.insert(base.join(name).join("main.rs"));
            }
        }
    }
    out
}

/// Returns `true` when a Rust attribute string is a `#[cfg(...)]` guard that positively enables
/// test compilation (e.g., `#[cfg(test)]`, `#[cfg(all(test, not(loom)))]`, `#[cfg(any(test, ...))]`),
/// while rejecting `#[cfg(not(test))]`, `#[cfg(not(all(loom, test)))]`, and `#[cfg_attr(test, ...)]`.
pub(super) fn is_cfg_test_attr(attr_text: &str) -> bool {
    let trimmed = attr_text.trim();
    let Some(inner) = trimmed
        .strip_prefix("#![")
        .or_else(|| trimmed.strip_prefix("#["))
        .and_then(|s| s.strip_suffix(']'))
        .map(str::trim)
    else {
        return false;
    };
    let Some((head, rest)) = inner.split_once('(') else {
        return false;
    };
    let head = head.trim();
    if head != "cfg" && !head.ends_with("::cfg") {
        return false;
    }
    let Some(pred) = rest.trim_end().strip_suffix(')') else {
        return false;
    };
    cfg_pred_is_test(pred)
}

fn cfg_pred_is_test(expr: &str) -> bool {
    let expr = expr.trim();
    if expr == "test" {
        return true;
    }
    let Some((head, rest)) = expr.split_once('(') else {
        return false;
    };
    let Some(inner) = rest.trim_end().strip_suffix(')') else {
        return false;
    };
    match head.trim() {
        "all" | "any" => {
            let mut depth = 0usize;
            let mut in_str = false;
            let mut escaped = false;
            let mut start = 0usize;
            for (idx, ch) in inner.char_indices() {
                if in_str {
                    if escaped {
                        escaped = false;
                    } else if ch == '\\' {
                        escaped = true;
                    } else if ch == '"' {
                        in_str = false;
                    }
                    continue;
                }
                match ch {
                    '"' => in_str = true,
                    '(' => depth += 1,
                    ')' => depth = depth.saturating_sub(1),
                    ',' if depth == 0 => {
                        if cfg_pred_is_test(&inner[start..idx]) {
                            return true;
                        }
                        start = idx + 1;
                    }
                    _ => {}
                }
            }
            cfg_pred_is_test(&inner[start..])
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_compound_cfg_test_attributes_accurately() {
        for yes in [
            "#[cfg(test)]",
            "#[cfg( test )]",
            "#[core::cfg(test)]",
            "#[cfg(all(test, not(loom)))]",
            "#[cfg(all(not(loom), test, feature = \"rt\"))]",
            "#[cfg(all(loom, test))]",
            "#[cfg(any(test, fuzzing))]",
            "#[cfg(any(all(test, unix), feature = \"test-util\"))]",
        ] {
            assert!(is_cfg_test_attr(yes), "expected true for `{yes}`");
        }
        for no in [
            "#[cfg(not(test))]",
            "#[cfg(not(all(loom, test)))]",
            "#[cfg(all(not(test), unix))]",
            "#[cfg_attr(test, derive(Debug))]",
            "#[cfg(feature = \"test-util\")]",
            "#[doc = \"cfg(test)\"]",
        ] {
            assert!(!is_cfg_test_attr(no), "expected false for `{no}`");
        }
    }

    #[test]
    fn collects_explicit_and_default_non_prod_cargo_targets() {
        let toml_src = r#"
[package]
name = "demo"
version = "0.1.0"

[[bench]]
name = "spawn"
path = "./spawn.rs"

[[bench]]
name = "default_bench"

[[example]]
name = "chat"
path = "examples_dir/chat.rs"

[[test]]
name = "integration"
"#;
        let val: Value = toml::from_str(toml_src).expect("valid toml");
        let targets = collect_non_prod_targets(&val);
        assert!(targets.contains(&PathBuf::from("spawn.rs")));
        assert!(targets.contains(&PathBuf::from("benches/default_bench.rs")));
        assert!(targets.contains(&PathBuf::from("benches/default_bench/main.rs")));
        assert!(targets.contains(&PathBuf::from("examples_dir/chat.rs")));
        assert!(targets.contains(&PathBuf::from("tests/integration.rs")));
        assert!(targets.contains(&PathBuf::from("tests/integration/main.rs")));
    }
}
