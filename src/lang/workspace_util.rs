use std::collections::{BTreeMap, HashSet};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

/// Containment-checked workspace filesystem reader preventing symlink escapes
/// outside the workspace root and unbounded reads of special or oversized files.
pub(crate) struct SafeWorkspaceFs {
    canonical_root: Option<PathBuf>,
    max_file_bytes: u64,
}

impl SafeWorkspaceFs {
    pub(crate) fn new(root: &Path, max_file_bytes: u64) -> Self {
        Self {
            canonical_root: std::fs::canonicalize(root).ok(),
            max_file_bytes,
        }
    }

    /// Resolve `rel_path` relative to the workspace root, returning its canonical path
    /// only if it stays inside the workspace root and points to a regular file within the size cap.
    pub(crate) fn resolve_file(&self, rel_path: &Path) -> Option<PathBuf> {
        let root = self.canonical_root.as_ref()?;
        let canonical = std::fs::canonicalize(root.join(rel_path)).ok()?;
        if !canonical.starts_with(root) {
            return None;
        }
        let meta = std::fs::metadata(&canonical).ok()?;
        (meta.is_file() && meta.len() <= self.max_file_bytes).then_some(canonical)
    }

    pub(crate) fn is_file(&self, rel_path: &Path) -> bool {
        self.resolve_file(rel_path).is_some()
    }

    pub(crate) fn read_to_string(&self, rel_path: &Path) -> Option<String> {
        let canonical = self.resolve_file(rel_path)?;
        let file = std::fs::File::open(&canonical).ok()?;
        if !file.metadata().ok()?.is_file() {
            return None;
        }
        let mut bytes = Vec::new();
        let limit = self.max_file_bytes.saturating_add(1);
        file.take(limit).read_to_end(&mut bytes).ok()?;
        if (bytes.len() as u64) > self.max_file_bytes {
            return None;
        }
        let raw = String::from_utf8(bytes).ok()?;
        if let Some(stripped) = raw.strip_prefix('\u{FEFF}') {
            Some(stripped.to_string())
        } else {
            Some(raw)
        }
    }
}

/// Strip leading `.` / `..` / root prefixes and return a canonical relative path of normal segments.
pub(crate) fn canonical_rel_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        if let Component::Normal(seg) = comp {
            out.push(seg);
        }
    }
    out
}

/// Resolve a relative specifier `raw` against `base_dir`, normalizing `.` and `..` without escaping root.
pub(crate) fn normalize_rel_path(base_dir: &Path, raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim().split('?').next().unwrap_or("");
    if trimmed.is_empty() || trimmed.starts_with('/') {
        return None;
    }
    let mut parts: Vec<String> = base_dir
        .components()
        .filter_map(|c| match c {
            Component::Normal(seg) => seg.to_str().map(str::to_string),
            _ => None,
        })
        .collect();

    for seg in trimmed.split(['/', '\\']) {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            normal => parts.push(normal.to_string()),
        }
    }

    let mut out = PathBuf::new();
    for part in parts {
        out.push(part);
    }
    Some(out)
}

/// Convert a relative path into a forward-slash-delimited string.
pub(crate) fn path_to_slash(path: &Path) -> String {
    let mut out = String::new();
    for comp in path.components() {
        if let Component::Normal(seg) = comp {
            if !out.is_empty() {
                out.push('/');
            }
            out.push_str(&seg.to_string_lossy());
        }
    }
    out
}

/// Match a slash-delimited glob pattern (supporting `*`, `?`, and `**`) against a relative path.
pub(crate) fn glob_matches(pattern: &str, path: &str) -> bool {
    let compiled = GlobPattern::parse(pattern);
    let input_segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    compiled.matches(&input_segments)
}

/// Match a specifier against a map of exact or single-`*` wildcard patterns.
///
/// Exact matches win over wildcard matches; among wildcard matches, the longest prefix
/// (and then longest suffix) wins.
pub(crate) fn match_star_pattern_map<'a, 'b, V>(
    entries: &'a BTreeMap<String, V>,
    specifier: &'b str,
) -> Option<(&'a V, Option<&'b str>)> {
    if let Some(exact) = entries.get(specifier) {
        return Some((exact, None));
    }
    let mut best: Option<(usize, usize, &'a V, &'b str)> = None;
    for (pattern, value) in entries {
        let Some((prefix, suffix)) = pattern.split_once('*') else {
            continue;
        };
        if let Some(rest) = specifier.strip_prefix(prefix)
            && let Some(captured) = rest.strip_suffix(suffix)
        {
            let score = (prefix.len(), suffix.len());
            if best.is_none_or(|(bp, bs, _, _)| score > (bp, bs)) {
                best = Some((prefix.len(), suffix.len(), value, captured));
            }
        }
    }
    best.map(|(_, _, value, captured)| (value, Some(captured)))
}

/// Discover directories under `root` matching `include_patterns` (and not `exclude_patterns`)
/// that contain `marker_file` (e.g., `Cargo.toml` or `package.json`).
pub(crate) fn collect_globbed_dirs(
    root: &Path,
    include_patterns: &[String],
    exclude_patterns: &[String],
    skip_dirs: &[&str],
    marker_file: &str,
) -> Vec<PathBuf> {
    DirGlobCollector::new(include_patterns, exclude_patterns, skip_dirs, marker_file).collect(root)
}

struct GlobPattern {
    segments: Vec<String>,
}

impl GlobPattern {
    fn parse(raw: &str) -> Self {
        let trimmed = raw.trim().trim_start_matches("./").trim_end_matches('/');
        let mut segments: Vec<String> = Vec::new();
        for seg in trimmed.split('/').filter(|s| !s.is_empty()) {
            if seg == "**" && segments.last().is_some_and(|prev| prev == "**") {
                continue;
            }
            segments.push(seg.to_string());
        }
        Self { segments }
    }

    fn matches<T: AsRef<str>>(&self, text: &[T]) -> bool {
        let pat = &self.segments;
        let mut pat_idx = 0usize;
        let mut txt_idx = 0usize;
        let mut star_pat: Option<usize> = None;
        let mut star_txt = 0usize;

        while txt_idx < text.len() {
            if pat_idx < pat.len() && pat[pat_idx] == "**" {
                star_pat = Some(pat_idx);
                pat_idx += 1;
                star_txt = txt_idx;
            } else if pat_idx < pat.len() && match_segment(&pat[pat_idx], text[txt_idx].as_ref()) {
                pat_idx += 1;
                txt_idx += 1;
            } else if let Some(saved_pat) = star_pat {
                star_txt += 1;
                pat_idx = saved_pat + 1;
                txt_idx = star_txt;
            } else {
                return false;
            }
        }
        while pat_idx < pat.len() && pat[pat_idx] == "**" {
            pat_idx += 1;
        }
        pat_idx == pat.len()
    }

    fn can_match_under<T: AsRef<str>>(&self, dir_segs: &[T]) -> bool {
        for (idx, seg) in dir_segs.iter().enumerate() {
            let Some(p) = self.segments.get(idx) else {
                return false;
            };
            if p == "**" {
                return true;
            }
            if !match_segment(p, seg.as_ref()) {
                return false;
            }
        }
        self.segments.len() > dir_segs.len()
    }
}

fn match_segment(pattern: &str, text: &str) -> bool {
    let mut pat_pos = 0usize;
    let mut txt_pos = 0usize;
    let mut star_pat: Option<usize> = None;
    let mut star_txt = 0usize;

    while txt_pos < text.len() {
        let txt_ch = text[txt_pos..].chars().next().unwrap_or('\0');
        let pat_ch = pattern[pat_pos..].chars().next();
        if pat_ch == Some('*') {
            star_pat = Some(pat_pos);
            pat_pos += 1;
            star_txt = txt_pos;
        } else if let Some(pch) = pat_ch
            && (pch == '?' || pch == txt_ch)
        {
            pat_pos += pch.len_utf8();
            txt_pos += txt_ch.len_utf8();
        } else if let Some(saved_pat) = star_pat {
            let next_star_ch = text[star_txt..].chars().next().unwrap_or('\0');
            star_txt += next_star_ch.len_utf8();
            pat_pos = saved_pat + 1;
            txt_pos = star_txt;
        } else {
            return false;
        }
    }
    while pattern[pat_pos..].starts_with('*') {
        pat_pos += 1;
    }
    pat_pos == pattern.len()
}

struct DirGlobCollector<'a> {
    includes: Vec<GlobPattern>,
    excludes: Vec<GlobPattern>,
    skip_dirs: HashSet<&'a str>,
    marker_file: &'a str,
    rel_segs: Vec<String>,
    out: Vec<PathBuf>,
}

impl<'a> DirGlobCollector<'a> {
    fn new(
        include_patterns: &[String],
        exclude_patterns: &[String],
        skip_dirs: &[&'a str],
        marker_file: &'a str,
    ) -> Self {
        Self {
            includes: include_patterns
                .iter()
                .map(|raw| GlobPattern::parse(raw))
                .filter(|p| !p.segments.is_empty())
                .collect(),
            excludes: exclude_patterns
                .iter()
                .map(|raw| GlobPattern::parse(raw))
                .filter(|p| !p.segments.is_empty())
                .collect(),
            skip_dirs: skip_dirs.iter().copied().collect(),
            marker_file,
            rel_segs: Vec::new(),
            out: Vec::new(),
        }
    }

    fn collect(mut self, root: &Path) -> Vec<PathBuf> {
        self.walk(root);
        self.out.sort();
        self.out.dedup();
        self.out
    }

    fn is_excluded(&self) -> bool {
        for pat in &self.excludes {
            if pat.matches(&self.rel_segs) {
                return true;
            }
        }
        false
    }

    fn is_included(&self) -> bool {
        for pat in &self.includes {
            if pat.matches(&self.rel_segs) {
                return true;
            }
        }
        false
    }

    fn can_descend(&self) -> bool {
        for pat in &self.includes {
            if pat.can_match_under(&self.rel_segs) {
                return true;
            }
        }
        false
    }

    fn walk(&mut self, dir: &Path) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|ft| ft.is_dir()) {
                continue;
            }
            let path = entry.path();
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if self.skip_dirs.contains(name.as_str()) {
                continue;
            }
            self.rel_segs.push(name);
            if !self.is_excluded() {
                if self.is_included()
                    && std::fs::symlink_metadata(path.join(self.marker_file))
                        .is_ok_and(|m| m.is_file())
                {
                    let mut rel_path = PathBuf::new();
                    for seg in &self.rel_segs {
                        rel_path.push(seg);
                    }
                    self.out.push(rel_path);
                }
                if self.can_descend() {
                    self.walk(&path);
                }
            }
            self.rel_segs.pop();
        }
    }
}
