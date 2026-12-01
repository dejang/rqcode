use crate::lang::typescript::conventions::TypeScriptConventions;
use crate::lang::workspace_util::{
    SafeWorkspaceFs, collect_globbed_dirs, match_star_pattern_map, normalize_rel_path,
};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub(super) struct PackageManifest {
    pub(super) dir: PathBuf,
    pub(super) name: Option<String>,
    pub(super) imports: BTreeMap<String, Vec<String>>,
    pub(super) exports: Option<Value>,
    pub(super) main: Option<String>,
    pub(super) types: Option<String>,
    pub(super) declared_deps: HashSet<String>,
    pub(super) workspaces: Vec<String>,
}

impl PackageManifest {
    fn parse(
        rel_dir: &Path,
        json: &Value,
        conventions: &TypeScriptConventions,
        condition_set: &HashSet<&str>,
    ) -> Self {
        let name = json.get("name").and_then(Value::as_str).map(str::to_string);
        let main = json.get("main").and_then(Value::as_str).map(str::to_string);
        let types = json
            .get("types")
            .or_else(|| json.get("typings"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let exports = json.get("exports").cloned();

        let mut imports = BTreeMap::new();
        if let Some(imp_obj) = json.get("imports").and_then(Value::as_object) {
            for (pat, val) in imp_obj {
                let mut targets = Vec::new();
                let saw_null = collect_export_targets(
                    val,
                    &conventions.export_conditions,
                    condition_set,
                    &mut targets,
                );
                if !targets.is_empty() || saw_null {
                    imports.insert(pat.clone(), targets);
                }
            }
        }

        let mut declared_deps = HashSet::new();
        for section in &conventions.dependency_sections {
            if let Some(obj) = json.get(section.as_str()).and_then(Value::as_object) {
                for dep in obj.keys() {
                    declared_deps.insert(dep.clone());
                }
            }
        }

        let workspaces = match json.get("workspaces") {
            Some(Value::Array(arr)) => arr
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect(),
            Some(Value::Object(obj)) => obj
                .get("packages")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        };

        Self {
            dir: rel_dir.to_path_buf(),
            name,
            imports,
            exports,
            main,
            types,
            declared_deps,
            workspaces,
        }
    }

    fn resolve_exports(
        &self,
        export_key: &str,
        conditions: &[String],
        condition_set: &HashSet<&str>,
    ) -> Vec<String> {
        let Some(exports) = &self.exports else {
            return Vec::new();
        };
        match exports {
            Value::String(s) => {
                if export_key == "." {
                    vec![s.clone()]
                } else {
                    Vec::new()
                }
            }
            Value::Object(map) => {
                let is_subpath_map = map.keys().any(|k| k.starts_with('.'));
                if !is_subpath_map {
                    let mut targets = Vec::new();
                    if export_key == "." {
                        collect_export_targets(exports, conditions, condition_set, &mut targets);
                    }
                    return targets;
                }
                if let Some(exact) = map.get(export_key) {
                    let mut targets = Vec::new();
                    collect_export_targets(exact, conditions, condition_set, &mut targets);
                    return targets;
                }
                let mut patterns = BTreeMap::new();
                for (k, v) in map {
                    if !k.contains('*') {
                        continue;
                    }
                    let mut targets = Vec::new();
                    let saw_null =
                        collect_export_targets(v, conditions, condition_set, &mut targets);
                    // Preserve `null` exclusions (empty targets) so more specific rules block wildcards.
                    if !targets.is_empty() || saw_null {
                        patterns.insert(k.clone(), targets);
                    }
                }
                substitute_pattern_targets(&patterns, export_key).unwrap_or_default()
            }
            _ => Vec::new(),
        }
    }
}

pub(super) struct PackageIndex<'a> {
    root: &'a Path,
    fs: SafeWorkspaceFs,
    conventions: &'a TypeScriptConventions,
    export_condition_set: HashSet<&'a str>,
    by_dir: HashMap<PathBuf, Option<PackageManifest>>,
    workspace_packages: HashMap<String, PackageManifest>,
}

impl<'a> PackageIndex<'a> {
    pub(super) fn build(root: &'a Path, conventions: &'a TypeScriptConventions) -> Self {
        let export_condition_set = conventions
            .export_conditions
            .iter()
            .map(String::as_str)
            .collect();
        let mut index = Self {
            root,
            fs: SafeWorkspaceFs::new(root, conventions.max_manifest_bytes),
            conventions,
            export_condition_set,
            by_dir: HashMap::new(),
            workspace_packages: HashMap::new(),
        };
        index.discover_workspaces();
        index
    }

    pub(super) fn nearest_package_dir(&mut self, file_dir: &Path) -> PathBuf {
        let mut dir = file_dir;
        loop {
            if let Some(pkg) = self.load_manifest(dir) {
                return pkg.dir;
            }
            match dir.parent() {
                Some(parent) => dir = parent,
                None => return PathBuf::new(),
            }
        }
    }

    pub(super) fn resolve_subpath_import(
        &mut self,
        file_dir: &Path,
        specifier: &str,
    ) -> Vec<PathBuf> {
        let mut resolved = Vec::new();
        let mut dir = file_dir;
        loop {
            if let Some(pkg) = self.load_manifest(dir) {
                if let Some(targets) = substitute_pattern_targets(&pkg.imports, specifier) {
                    for target in targets {
                        if target.starts_with("./")
                            && let Some(rel) = normalize_rel_path(&pkg.dir, &target)
                        {
                            resolved.push(rel);
                        }
                    }
                }
                return resolved;
            }
            match dir.parent() {
                Some(parent) => dir = parent,
                None => return resolved,
            }
        }
    }

    pub(super) fn resolve_workspace_package(&self, specifier: &str) -> Vec<PathBuf> {
        let (pkg_name, subpath) = split_package_specifier(specifier);
        let Some(pkg) = self.workspace_packages.get(pkg_name) else {
            return Vec::new();
        };

        let mut candidates = Vec::new();
        if pkg.exports.is_some() {
            let export_key = if subpath.is_empty() {
                String::from(".")
            } else {
                format!("./{subpath}")
            };
            for target in pkg.resolve_exports(
                &export_key,
                &self.conventions.export_conditions,
                &self.export_condition_set,
            ) {
                if target.starts_with("./")
                    && let Some(rel) = normalize_rel_path(&pkg.dir, &target)
                {
                    candidates.push(rel);
                }
            }
            return candidates;
        }

        if subpath.is_empty() {
            for field in [pkg.types.as_deref(), pkg.main.as_deref()]
                .into_iter()
                .flatten()
                .chain(
                    self.conventions
                        .default_package_entries
                        .iter()
                        .map(String::as_str),
                )
            {
                if let Some(rel) = normalize_rel_path(&pkg.dir, field) {
                    candidates.push(rel);
                }
            }
        } else if let Some(rel) = normalize_rel_path(&pkg.dir, subpath) {
            candidates.push(rel);
        }
        candidates
    }

    pub(super) fn is_declared_external_dep(&mut self, file_dir: &Path, specifier: &str) -> bool {
        let (pkg_name, _) = split_package_specifier(specifier);
        if self.workspace_packages.contains_key(pkg_name) {
            return false;
        }
        let mut dir = file_dir;
        loop {
            if let Some(pkg) = self.load_manifest(dir)
                && pkg.declared_deps.contains(pkg_name)
            {
                return true;
            }
            match dir.parent() {
                Some(parent) => dir = parent,
                None => return false,
            }
        }
    }

    fn discover_workspaces(&mut self) {
        let Some(root_pkg) = self.load_manifest(Path::new("")) else {
            return;
        };
        if root_pkg.workspaces.is_empty() {
            return;
        }

        let mut includes = Vec::new();
        let mut excludes = Vec::new();
        for pat in &root_pkg.workspaces {
            let trimmed = pat.trim();
            if let Some(neg) = trimmed.strip_prefix('!') {
                excludes.push(
                    neg.trim_start_matches("./")
                        .trim_end_matches('/')
                        .to_string(),
                );
            } else if !trimmed.is_empty() {
                includes.push(
                    trimmed
                        .trim_start_matches("./")
                        .trim_end_matches('/')
                        .to_string(),
                );
            }
        }

        let skip_dirs: Vec<&str> = self
            .conventions
            .workspace_skip_dirs
            .iter()
            .map(String::as_str)
            .collect();
        let matched_dirs = collect_globbed_dirs(
            self.root,
            &includes,
            &excludes,
            &skip_dirs,
            &self.conventions.package_manifest_filename,
        );

        for rel_dir in matched_dirs {
            if let Some(pkg) = self.load_manifest(&rel_dir)
                && let Some(name) = pkg.name.clone()
            {
                self.workspace_packages.entry(name).or_insert(pkg);
            }
        }
    }

    fn load_manifest(&mut self, rel_dir: &Path) -> Option<PackageManifest> {
        if let Some(cached) = self.by_dir.get(rel_dir) {
            return cached.clone();
        }
        let parsed = self
            .fs
            .read_to_string(&rel_dir.join(&self.conventions.package_manifest_filename))
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .map(|json| {
                PackageManifest::parse(rel_dir, &json, self.conventions, &self.export_condition_set)
            });
        self.by_dir.insert(rel_dir.to_path_buf(), parsed.clone());
        parsed
    }
}

fn split_package_specifier(specifier: &str) -> (&str, &str) {
    let spec = specifier.split('?').next().unwrap_or(specifier);
    if spec.starts_with('@') {
        let mut parts = spec.splitn(3, '/');
        if let (Some(scope), Some(name)) = (parts.next(), parts.next()) {
            let pkg_len = scope.len() + 1 + name.len();
            let rest = parts.next().unwrap_or("");
            return (&spec[..pkg_len], rest);
        }
    }
    match spec.split_once('/') {
        Some((pkg, rest)) => (pkg, rest),
        None => (spec, ""),
    }
}

fn substitute_pattern_targets(
    entries: &BTreeMap<String, Vec<String>>,
    key: &str,
) -> Option<Vec<String>> {
    let (targets, captured) = match_star_pattern_map(entries, key)?;
    let mut out = Vec::with_capacity(targets.len());
    for target in targets {
        match captured {
            Some(cap) if target.contains('*') => out.push(target.replace('*', cap)),
            _ => out.push(target.clone()),
        }
    }
    Some(out)
}

fn collect_export_targets(
    val: &Value,
    conditions: &[String],
    condition_set: &HashSet<&str>,
    out: &mut Vec<String>,
) -> bool {
    match val {
        Value::Null => true,
        Value::String(s) => {
            out.push(s.clone());
            false
        }
        Value::Array(items) => {
            let mut saw_null = false;
            for item in items {
                saw_null |= collect_export_targets(item, conditions, condition_set, out);
            }
            saw_null
        }
        Value::Object(map) => {
            let mut saw_null = false;
            for key in conditions {
                if let Some(child) = map.get(key.as_str()) {
                    saw_null |= collect_export_targets(child, conditions, condition_set, out);
                }
            }
            for (key, child) in map {
                if !condition_set.contains(key.as_str()) {
                    saw_null |= collect_export_targets(child, conditions, condition_set, out);
                }
            }
            saw_null
        }
        _ => false,
    }
}
