use super::jsonc::strip_jsonc;
use crate::lang::typescript::conventions::TypeScriptConventions;
use crate::lang::workspace_util::{
    SafeWorkspaceFs, glob_matches, match_star_pattern_map, normalize_rel_path, path_to_slash,
};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub(super) struct ResolvedTsConfig {
    pub(super) config_dir: PathBuf,
    pub(super) base_url: Option<PathBuf>,
    pub(super) paths: BTreeMap<String, Vec<String>>,
    pub(super) has_paths: bool,
    pub(super) paths_origin_dir: PathBuf,
    pub(super) files: Option<HashSet<PathBuf>>,
    pub(super) include: Option<Vec<String>>,
    pub(super) exclude: Option<Vec<String>>,
    pub(super) references: Vec<PathBuf>,
}

impl ResolvedTsConfig {
    fn empty(config_dir: PathBuf) -> Self {
        Self {
            paths_origin_dir: config_dir.clone(),
            config_dir,
            base_url: None,
            paths: BTreeMap::new(),
            has_paths: false,
            files: None,
            include: None,
            exclude: None,
            references: Vec::new(),
        }
    }

    pub(super) fn paths_base_dir(&self) -> &Path {
        self.base_url
            .as_deref()
            .unwrap_or(self.paths_origin_dir.as_path())
    }

    pub(super) fn match_paths(&self, specifier: &str) -> Vec<PathBuf> {
        let Some((targets, captured)) = match_star_pattern_map(&self.paths, specifier) else {
            return Vec::new();
        };
        let base_dir = self.paths_base_dir();
        let mut out = Vec::with_capacity(targets.len());
        for target in targets {
            let substituted = match captured {
                Some(cap) if target.contains('*') => target.replacen('*', cap, 1),
                _ => target.clone(),
            };
            if let Some(rel) = normalize_rel_path(base_dir, &substituted) {
                out.push(rel);
            }
        }
        out
    }

    fn is_solution_config(&self) -> bool {
        let empty_files = self.files.as_ref().is_some_and(HashSet::is_empty);
        let empty_include_without_files =
            self.files.is_none() && self.include.as_ref().is_some_and(Vec::is_empty);
        (empty_files || empty_include_without_files) && !self.references.is_empty()
    }

    fn matches_file(&self, file_rel_path: &Path) -> bool {
        if let Some(files) = &self.files
            && files.contains(file_rel_path)
        {
            return true;
        }

        let Ok(rel_to_cfg) = file_rel_path.strip_prefix(&self.config_dir) else {
            return false;
        };
        let rel_str = path_to_slash(rel_to_cfg);

        if let Some(exclude) = &self.exclude {
            for pat in exclude {
                if ts_pattern_matches(pat, &rel_str) {
                    return false;
                }
            }
        }

        match &self.include {
            Some(include) => {
                for pat in include {
                    if ts_pattern_matches(pat, &rel_str) {
                        return true;
                    }
                }
                false
            }
            None => self.files.is_none(),
        }
    }

    fn merge_parent(&mut self, parent: Self) {
        if parent.base_url.is_some() {
            self.base_url = parent.base_url;
        }
        if parent.has_paths {
            self.paths = parent.paths;
            self.has_paths = true;
            self.paths_origin_dir = parent.paths_origin_dir;
        }
        if parent.files.is_some() {
            self.files = parent.files;
        }
        if parent.include.is_some() {
            self.include = parent.include;
        }
        if parent.exclude.is_some() {
            self.exclude = parent.exclude;
        }
    }

    fn apply_local_overrides(
        &mut self,
        cache: &TsConfigCache<'_>,
        config_dir: &Path,
        json: &Value,
    ) {
        if let Some(opts) = json.get("compilerOptions").and_then(Value::as_object) {
            if let Some(base_str) = opts.get("baseUrl").and_then(Value::as_str)
                && let Some(base_dir) = normalize_rel_path(config_dir, base_str)
            {
                self.base_url = Some(base_dir);
            }
            if let Some(paths_obj) = opts.get("paths").and_then(Value::as_object) {
                // Per TypeScript semantics, child `paths` replaces parent `paths` completely.
                self.paths = paths_obj
                    .iter()
                    .filter_map(|(pat, vals)| {
                        extract_string_array(Some(vals)).map(|targets| (pat.clone(), targets))
                    })
                    .collect();
                self.has_paths = true;
                self.paths_origin_dir = config_dir.to_path_buf();
            }
        }

        if let Some(files) = extract_string_array(json.get("files")) {
            let mut normalized = HashSet::with_capacity(files.len());
            for entry in files {
                if let Some(rel) = normalize_rel_path(config_dir, &entry) {
                    normalized.insert(rel);
                }
            }
            self.files = Some(normalized);
        }
        if let Some(include) = extract_string_array(json.get("include")) {
            self.include = Some(include);
        }
        if let Some(exclude) = extract_string_array(json.get("exclude")) {
            self.exclude = Some(exclude);
        }
        if let Some(refs) = json.get("references").and_then(Value::as_array) {
            for item in refs {
                if let Some(raw_ref) = item.get("path").and_then(Value::as_str)
                    && let Some(ref_path) = cache.resolve_reference_path(config_dir, raw_ref)
                {
                    self.references.push(ref_path);
                }
            }
        }
    }
}

pub(super) struct TsConfigCache<'a> {
    fs: SafeWorkspaceFs,
    conventions: &'a TypeScriptConventions,
    loaded: HashMap<PathBuf, Option<ResolvedTsConfig>>,
}

impl<'a> TsConfigCache<'a> {
    pub(super) fn new(root: &Path, conventions: &'a TypeScriptConventions) -> Self {
        Self {
            fs: SafeWorkspaceFs::new(root, conventions.max_manifest_bytes),
            conventions,
            loaded: HashMap::new(),
        }
    }

    pub(super) fn config_for_file(&mut self, file_rel_path: &Path) -> Option<ResolvedTsConfig> {
        let mut dir = file_rel_path.parent().unwrap_or(Path::new(""));
        let mut visited = HashSet::new();
        loop {
            let candidate = dir.join(&self.conventions.tsconfig_filename);
            if let Some(cfg) = self.load(&candidate) {
                visited.clear();
                if let Some(canonical) = self.fs.resolve_file(&candidate) {
                    visited.insert(canonical);
                }
                return Some(self.resolve_solution_target(cfg, file_rel_path, &mut visited, 0));
            }
            dir = dir.parent()?;
        }
    }

    fn resolve_solution_target(
        &mut self,
        cfg: ResolvedTsConfig,
        file_rel_path: &Path,
        visited: &mut HashSet<PathBuf>,
        depth: usize,
    ) -> ResolvedTsConfig {
        if !cfg.is_solution_config() || depth >= self.conventions.max_tsconfig_depth {
            return cfg;
        }
        for ref_path in &cfg.references {
            let Some(canonical) = self.fs.resolve_file(ref_path) else {
                continue;
            };
            if !visited.insert(canonical) {
                continue;
            }
            let Some(ref_cfg) = self.load(ref_path) else {
                continue;
            };
            if ref_cfg.is_solution_config() {
                let nested =
                    self.resolve_solution_target(ref_cfg, file_rel_path, visited, depth + 1);
                if !nested.is_solution_config() {
                    return nested;
                }
            } else if ref_cfg.matches_file(file_rel_path) {
                return ref_cfg;
            }
        }
        cfg
    }

    fn load(&mut self, rel_path: &Path) -> Option<ResolvedTsConfig> {
        let mut visiting = HashSet::new();
        self.load_inner(rel_path, &mut visiting, 0)
    }

    fn load_inner(
        &mut self,
        rel_path: &Path,
        visiting: &mut HashSet<PathBuf>,
        depth: usize,
    ) -> Option<ResolvedTsConfig> {
        if depth >= self.conventions.max_tsconfig_depth {
            return None;
        }
        if let Some(cached) = self.loaded.get(rel_path) {
            return cached.clone();
        }
        let Some(canonical) = self.fs.resolve_file(rel_path) else {
            self.loaded.insert(rel_path.to_path_buf(), None);
            return None;
        };
        if !visiting.insert(canonical.clone()) {
            return None;
        }

        let Some(raw) = self.fs.read_to_string(rel_path) else {
            visiting.remove(&canonical);
            self.loaded.insert(rel_path.to_path_buf(), None);
            return None;
        };
        let cleaned = strip_jsonc(&raw);
        let Ok(json) = serde_json::from_str::<Value>(&cleaned) else {
            visiting.remove(&canonical);
            self.loaded.insert(rel_path.to_path_buf(), None);
            return None;
        };

        let config_dir = rel_path.parent().unwrap_or(Path::new("")).to_path_buf();
        let mut resolved = ResolvedTsConfig::empty(config_dir.clone());

        let extends_specs: Vec<&str> = match json.get("extends") {
            Some(Value::String(s)) => vec![s.as_str()],
            Some(Value::Array(items)) => items.iter().filter_map(Value::as_str).collect(),
            _ => Vec::new(),
        };
        for parent_spec in extends_specs {
            if let Some(parent_rel) = self.resolve_extends_path(&config_dir, parent_spec)
                && let Some(parent_cfg) = self.load_inner(&parent_rel, visiting, depth + 1)
            {
                resolved.merge_parent(parent_cfg);
            }
        }

        resolved.apply_local_overrides(self, &config_dir, &json);

        visiting.remove(&canonical);
        self.loaded
            .insert(rel_path.to_path_buf(), Some(resolved.clone()));
        Some(resolved)
    }

    fn resolve_extends_path(&self, config_dir: &Path, spec: &str) -> Option<PathBuf> {
        if !spec.starts_with("./") && !spec.starts_with("../") && spec != "." && spec != ".." {
            return None;
        }
        let candidate = normalize_rel_path(config_dir, spec)?;
        if self.fs.is_file(&candidate) {
            return Some(candidate);
        }
        if !candidate
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("json"))
            && let Some(name) = candidate.file_name()
        {
            let mut with_json = candidate.clone();
            with_json.set_file_name(format!("{}.json", name.to_string_lossy()));
            if self.fs.is_file(&with_json) {
                return Some(with_json);
            }
        }
        let dir_tsconfig = candidate.join(&self.conventions.tsconfig_filename);
        self.fs.is_file(&dir_tsconfig).then_some(dir_tsconfig)
    }

    fn resolve_reference_path(&self, config_dir: &Path, spec: &str) -> Option<PathBuf> {
        let candidate = normalize_rel_path(config_dir, spec)?;
        if self.fs.is_file(&candidate) {
            return Some(candidate);
        }
        let nested = candidate.join(&self.conventions.tsconfig_filename);
        self.fs.is_file(&nested).then_some(nested)
    }
}

fn extract_string_array(val: Option<&Value>) -> Option<Vec<String>> {
    val?.as_array().map(|arr| {
        arr.iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect()
    })
}

fn ts_pattern_matches(raw_pattern: &str, rel_slash_path: &str) -> bool {
    let trimmed = raw_pattern.trim();
    if trimmed == "." || trimmed == "./" {
        return !rel_slash_path.is_empty();
    }
    let pat = trimmed.trim_start_matches("./").trim_end_matches('/');
    if pat.is_empty() {
        return false;
    }
    if !pat.contains('*') && !pat.contains('?') {
        return rel_slash_path == pat
            || rel_slash_path
                .strip_prefix(pat)
                .is_some_and(|rest| rest.starts_with('/'));
    }
    glob_matches(pat, rel_slash_path)
}
