use super::{RustConventions, rust_language_spec};
use crate::ast::item::{ExportOrigin, ImportOrigin};
use crate::ast::{FileAst, ModulePath, WorkspaceFileMut};
use crate::lang::workspace_util::{
    SafeWorkspaceFs, canonical_rel_path, collect_globbed_dirs, normalize_rel_path,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use toml::Value;

struct CrateMember {
    dir: PathBuf,
    package_name: String,
    lib_ident: String,
    raw_deps: Vec<RawDep>,
    dep_map: HashMap<String, String>,
}

struct RawDep {
    local_ident: String,
    target_package: String,
    target_path: Option<PathBuf>,
    workspace_inherited: bool,
    is_renamed: bool,
}

struct WorkspaceDepSpec {
    target_package: String,
    target_path: Option<PathBuf>,
    is_renamed: bool,
}

struct WorkspaceDeps {
    entries: HashMap<String, WorkspaceDepSpec>,
}

impl WorkspaceDeps {
    fn parse(ws_table: &toml::map::Map<String, Value>) -> Self {
        let mut entries = HashMap::new();
        let Some(deps) = ws_table.get("dependencies").and_then(Value::as_table) else {
            return Self { entries };
        };
        for (key, spec) in deps {
            let (target_package, target_path, is_renamed) = match spec {
                Value::Table(sub) => {
                    let explicit_pkg = sub.get("package").and_then(Value::as_str);
                    let pkg = explicit_pkg.unwrap_or(key).to_string();
                    let path = sub
                        .get("path")
                        .and_then(Value::as_str)
                        .and_then(|p| normalize_rel_path(Path::new(""), p));
                    (pkg, path, explicit_pkg.is_some())
                }
                _ => (key.clone(), None, false),
            };
            entries.insert(
                key.clone(),
                WorkspaceDepSpec {
                    target_package,
                    target_path,
                    is_renamed,
                },
            );
        }
        Self { entries }
    }
}

struct FileRewriteContext<'a> {
    old_file_mod: &'a ModulePath,
    new_file_mod: &'a ModulePath,
    crate_root: &'a [String],
    in_test_module: bool,
    is_flat_integration_test: bool,
}

enum RewriteOutcome {
    Resolved(ModulePath),
    ClearResolved,
    Unchanged,
}

impl CrateMember {
    fn from_toml(dir: &Path, val: &Value, conventions: &RustConventions) -> Option<Self> {
        let package_name = val
            .get("package")
            .and_then(|p| p.get("name"))
            .and_then(Value::as_str)?
            .to_string();
        let lib_ident = parse_lib_ident(val)?;
        let mut raw_deps = Vec::new();
        for section in conventions.dependency_sections {
            if let Some(tbl) = val.get(*section).and_then(Value::as_table) {
                parse_dep_table(dir, tbl, &mut raw_deps);
            }
        }
        if let Some(targets) = val.get("target").and_then(Value::as_table) {
            for cfg_val in targets.values() {
                for section in conventions.dependency_sections {
                    if let Some(tbl) = cfg_val.get(*section).and_then(Value::as_table) {
                        parse_dep_table(dir, tbl, &mut raw_deps);
                    }
                }
            }
        }
        Some(Self {
            dir: dir.to_path_buf(),
            package_name,
            lib_ident,
            raw_deps,
            dep_map: HashMap::new(),
        })
    }

    fn module_path_for(&self, rel_in_member: &Path, conventions: &RustConventions) -> ModulePath {
        let comps: Vec<&str> = rel_in_member
            .components()
            .filter_map(|c| c.as_os_str().to_str())
            .collect();
        let Some((&first, rest)) = comps.split_first() else {
            return ModulePath::new(vec![self.lib_ident.clone()]);
        };
        let (mut segments, tail) = if first == conventions.source_root {
            (vec![self.lib_ident.clone()], rest)
        } else if !rest.is_empty() {
            (vec![format!("{}#{first}", self.lib_ident)], rest)
        } else {
            (vec![format!("{}#root", self.lib_ident)], comps.as_slice())
        };
        let last_idx = tail.len().saturating_sub(1);
        for (idx, comp) in tail.iter().enumerate() {
            if idx == last_idx {
                let stem = conventions.strip_extension(comp);
                if !(stem.is_empty() || conventions.is_transparent_stem(stem)) {
                    segments.push(stem.to_string());
                }
            } else {
                segments.push((*comp).to_string());
            }
        }
        ModulePath::new(segments)
    }

    fn crate_root_for(
        &self,
        rel_in_member: &Path,
        new_module_path: &ModulePath,
        fs: &SafeWorkspaceFs,
        conventions: &RustConventions,
    ) -> (Vec<String>, bool) {
        let comps: Vec<&str> = rel_in_member
            .components()
            .filter_map(|c| c.as_os_str().to_str())
            .collect();
        let Some((&first, rest)) = comps.split_first() else {
            return (vec![self.lib_ident.clone()], false);
        };
        if first == conventions.source_root {
            return (vec![self.lib_ident.clone()], false);
        }
        let Some((&second, deeper)) = rest.split_first() else {
            return (new_module_path.segments().to_vec(), false);
        };
        let root_seg = format!("{}#{first}", self.lib_ident);
        if !deeper.is_empty()
            && conventions
                .binary_entrypoint_files
                .iter()
                .any(|entry| fs.is_file(&self.dir.join(first).join(second).join(entry)))
        {
            return (vec![root_seg, second.to_string()], false);
        }
        let is_flat_integration_test = deeper.is_empty()
            && !conventions.is_transparent_stem(conventions.strip_extension(second));
        (vec![root_seg], is_flat_integration_test)
    }

    fn resolve_file(
        &self,
        rel_path: &Path,
        file: &mut FileAst,
        fs: &SafeWorkspaceFs,
        conventions: &RustConventions,
    ) {
        let Ok(rel_in_member) = rel_path.strip_prefix(&self.dir) else {
            return;
        };
        let old_module_path = file.module_path.clone();
        let new_module_path = self.module_path_for(rel_in_member, conventions);
        let role = conventions.classify_file_role(rel_in_member);
        let (crate_root, is_flat_integration_test) =
            self.crate_root_for(rel_in_member, &new_module_path, fs, conventions);
        let mut handle = WorkspaceFileMut::new(file);
        handle.set_identity(role, new_module_path.clone());
        handle.visit_imports_mut(|imp| {
            let ctx = FileRewriteContext {
                old_file_mod: &old_module_path,
                new_file_mod: &new_module_path,
                crate_root: &crate_root,
                in_test_module: imp.in_test_module,
                is_flat_integration_test,
            };
            match self.rewrite_path(
                imp.raw_specifier.as_deref(),
                imp.resolved_module.as_ref(),
                &ctx,
            ) {
                RewriteOutcome::Resolved(resolved) => {
                    imp.module_segments = resolved.segments().to_vec();
                    imp.resolved_module = Some(resolved);
                    imp.origin = ImportOrigin::Project;
                }
                RewriteOutcome::ClearResolved => {
                    imp.resolved_module = None;
                    imp.module_segments.clear();
                }
                RewriteOutcome::Unchanged => {}
            }
        });
        handle.visit_exports_mut(|exp| {
            let ctx = FileRewriteContext {
                old_file_mod: &old_module_path,
                new_file_mod: &new_module_path,
                crate_root: &crate_root,
                in_test_module: false,
                is_flat_integration_test,
            };
            match self.rewrite_path(
                exp.raw_source_specifier.as_deref(),
                exp.source_module.as_ref(),
                &ctx,
            ) {
                RewriteOutcome::Resolved(resolved) => {
                    exp.source_module = Some(resolved);
                    exp.origin = ExportOrigin::DirectInternal;
                }
                RewriteOutcome::ClearResolved => {
                    exp.source_module = None;
                }
                RewriteOutcome::Unchanged => {}
            }
        });
    }

    fn rewrite_path(
        &self,
        raw_specifier: Option<&str>,
        existing_resolved: Option<&ModulePath>,
        ctx: &FileRewriteContext<'_>,
    ) -> RewriteOutcome {
        if let Some(raw) = raw_specifier {
            let mut segs = raw.split("::").filter(|s| !s.is_empty());
            if let Some(first) = segs.next() {
                match first {
                    "crate" => {
                        let mut out = ctx.crate_root.to_vec();
                        for seg in segs {
                            if super::syntax::apply_rust_module_segment(&mut out, seg).is_none() {
                                return RewriteOutcome::ClearResolved;
                            }
                        }
                        return RewriteOutcome::Resolved(ModulePath::new(out));
                    }
                    "self" | "super" => {
                        let mut out = if ctx.is_flat_integration_test && first == "self" {
                            ctx.crate_root.to_vec()
                        } else {
                            ctx.new_file_mod.segments().to_vec()
                        };
                        if ctx.in_test_module {
                            out.push(String::from("tests"));
                        }
                        for seg in std::iter::once(first).chain(segs) {
                            if super::syntax::apply_rust_module_segment(&mut out, seg).is_none() {
                                return RewriteOutcome::ClearResolved;
                            }
                        }
                        return RewriteOutcome::Resolved(ModulePath::new(out));
                    }
                    other => {
                        if let Some(target_crate) = self.dep_map.get(other) {
                            let mut out = vec![target_crate.clone()];
                            for seg in segs {
                                if super::syntax::apply_rust_module_segment(&mut out, seg).is_none()
                                {
                                    return RewriteOutcome::ClearResolved;
                                }
                            }
                            return RewriteOutcome::Resolved(ModulePath::new(out));
                        }
                    }
                }
            }
        }

        if let Some(old_res) = existing_resolved {
            if old_res.is_same_or_child_of(ctx.old_file_mod) {
                let mut out = if ctx.is_flat_integration_test {
                    ctx.crate_root.to_vec()
                } else {
                    ctx.new_file_mod.segments().to_vec()
                };
                out.extend(
                    old_res.segments()[ctx.old_file_mod.segments().len()..]
                        .iter()
                        .cloned(),
                );
                return RewriteOutcome::Resolved(ModulePath::new(out));
            }
            // In a root package with a `[workspace]` table, flat integration tests (`tests/it.rs`)
            // initially resolve `mod common; use common::f;` under `tests` (parent of `tests::it`).
            let old_segs = ctx.old_file_mod.segments();
            if ctx.is_flat_integration_test && old_segs.len() >= 2 {
                let old_parent = ModulePath::new(old_segs[..old_segs.len() - 1].to_vec());
                if old_res.is_same_or_child_of(&old_parent) {
                    let mut out = ctx.crate_root.to_vec();
                    out.extend(
                        old_res.segments()[old_parent.segments().len()..]
                            .iter()
                            .cloned(),
                    );
                    return RewriteOutcome::Resolved(ModulePath::new(out));
                }
            }
        }
        RewriteOutcome::Unchanged
    }
}

struct CargoWorkspace {
    members: Vec<CrateMember>,
    by_dir: HashMap<PathBuf, usize>,
    fs: SafeWorkspaceFs,
}

impl CargoWorkspace {
    fn load(
        root: &Path,
        root_toml: &Value,
        fs: SafeWorkspaceFs,
        conventions: &RustConventions,
    ) -> Option<Self> {
        let ws_table = root_toml.get("workspace").and_then(Value::as_table)?;
        let member_globs = extract_string_list(ws_table.get("members"));
        let exclude_globs = extract_string_list(ws_table.get("exclude"));
        let ws_deps = WorkspaceDeps::parse(ws_table);

        let mut member_dirs = collect_globbed_dirs(
            root,
            &member_globs,
            &exclude_globs,
            conventions.workspace_skip_dirs,
            conventions.manifest_file,
        );
        if root_toml.get("package").and_then(Value::as_table).is_some() {
            member_dirs.push(PathBuf::new());
            member_dirs.sort();
            member_dirs.dedup();
        }

        let mut members = Vec::new();
        for dir in member_dirs {
            let Some(toml_val) = load_toml(&fs, &dir.join(conventions.manifest_file)) else {
                continue;
            };
            if let Some(member) = CrateMember::from_toml(&dir, &toml_val, conventions) {
                members.push(member);
            }
        }
        if members.is_empty() {
            return None;
        }

        let mut by_dir = HashMap::with_capacity(members.len());
        let mut by_pkg = HashMap::with_capacity(members.len());
        for (idx, m) in members.iter().enumerate() {
            by_dir.insert(m.dir.clone(), idx);
            by_pkg.insert(m.package_name.clone(), idx);
        }

        let lib_idents: Vec<String> = members.iter().map(|m| m.lib_ident.clone()).collect();
        for (idx, member) in members.iter_mut().enumerate() {
            member
                .dep_map
                .insert(lib_idents[idx].clone(), lib_idents[idx].clone());
            for raw in &member.raw_deps {
                let mut target_pkg = raw.target_package.clone();
                let mut target_path = raw.target_path.clone();
                let mut ws_dep_is_renamed = false;
                if raw.workspace_inherited
                    && let Some(ws_dep) = ws_deps.entries.get(&raw.target_package)
                {
                    target_pkg.clone_from(&ws_dep.target_package);
                    ws_dep_is_renamed = ws_dep.is_renamed;
                    if target_path.is_none() {
                        target_path.clone_from(&ws_dep.target_path);
                    }
                }
                let target_idx = target_path
                    .as_ref()
                    .and_then(|p| by_dir.get(p).copied())
                    .or_else(|| by_pkg.get(&target_pkg).copied());
                if let Some(tid) = target_idx {
                    let import_ident = if raw.is_renamed || ws_dep_is_renamed {
                        raw.local_ident.clone()
                    } else {
                        lib_idents[tid].clone()
                    };
                    member.dep_map.insert(import_ident, lib_idents[tid].clone());
                }
            }
        }

        Some(Self {
            members,
            by_dir,
            fs,
        })
    }

    fn find_owning_member(&self, rel_path: &Path) -> Option<&CrateMember> {
        let mut cur = rel_path.parent()?;
        loop {
            if let Some(&idx) = self.by_dir.get(cur) {
                return Some(&self.members[idx]);
            }
            let Some(parent) = cur.parent() else {
                return self
                    .by_dir
                    .get(Path::new(""))
                    .map(|&idx| &self.members[idx]);
            };
            cur = parent;
        }
    }

    fn resolve_file(&self, file: &mut FileAst, conventions: &RustConventions) {
        let rel_path = canonical_rel_path(&file.relative_path);
        if let Some(member) = self.find_owning_member(&rel_path) {
            member.resolve_file(&rel_path, file, &self.fs, conventions);
        }
    }
}

pub(super) fn resolve_workspace(
    manifest_root: Option<&Path>,
    files: &mut [FileAst],
    conventions: &RustConventions,
) {
    let Some(root) = manifest_root else {
        return;
    };
    let rust_id = rust_language_spec().id();
    if !files.iter().any(|f| f.language == rust_id) {
        return;
    }

    let fs = SafeWorkspaceFs::new(root, conventions.max_manifest_bytes);
    let Some(root_toml) = load_toml(&fs, Path::new(conventions.manifest_file)) else {
        return;
    };

    if let Some(ws) = CargoWorkspace::load(root, &root_toml, fs, conventions) {
        for file in files.iter_mut() {
            if file.language == rust_id {
                ws.resolve_file(file, conventions);
            }
        }
    } else if let Some(lib_ident) = parse_lib_ident(&root_toml) {
        for file in files.iter_mut() {
            if file.language != rust_id {
                continue;
            }
            let mut handle = WorkspaceFileMut::new(file);
            handle.visit_imports_mut(|imp| {
                if imp.resolved_module.is_some() {
                    return;
                }
                let Some(raw) = imp.raw_specifier.as_deref() else {
                    return;
                };
                if let Some(resolved) = remap_crate_prefix(raw, &lib_ident, "crate") {
                    imp.module_segments = resolved.segments().to_vec();
                    imp.resolved_module = Some(resolved);
                    imp.origin = ImportOrigin::Project;
                }
            });
            handle.visit_exports_mut(|exp| {
                if exp.source_module.is_some() {
                    return;
                }
                let Some(raw) = exp.raw_source_specifier.as_deref() else {
                    return;
                };
                if let Some(resolved) = remap_crate_prefix(raw, &lib_ident, "crate") {
                    exp.source_module = Some(resolved);
                    exp.origin = ExportOrigin::DirectInternal;
                }
            });
        }
    }
}

fn parse_dep_table(dir: &Path, tbl: &toml::map::Map<String, Value>, out: &mut Vec<RawDep>) {
    for (dep_key, spec) in tbl {
        let local_ident = normalize_crate_ident(dep_key);
        let (target_package, target_path, workspace_inherited, is_renamed) = match spec {
            Value::Table(sub) => {
                let explicit_pkg = sub.get("package").and_then(Value::as_str);
                let pkg = explicit_pkg.unwrap_or(dep_key).to_string();
                let path = sub
                    .get("path")
                    .and_then(Value::as_str)
                    .and_then(|p| normalize_rel_path(dir, p));
                let ws = sub
                    .get("workspace")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                (pkg, path, ws, explicit_pkg.is_some())
            }
            _ => (dep_key.clone(), None, false, false),
        };
        out.push(RawDep {
            local_ident,
            target_package,
            target_path,
            workspace_inherited,
            is_renamed,
        });
    }
}

fn parse_lib_ident(val: &Value) -> Option<String> {
    let raw = val
        .get("lib")
        .and_then(|l| l.get("name"))
        .and_then(Value::as_str)
        .or_else(|| {
            val.get("package")
                .and_then(|p| p.get("name"))
                .and_then(Value::as_str)
        })?;
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| normalize_crate_ident(trimmed))
}

fn normalize_crate_ident(name: &str) -> String {
    name.replace('-', "_")
}

fn remap_crate_prefix(raw: &str, expected_first: &str, replacement: &str) -> Option<ModulePath> {
    let mut parts = raw.split("::").filter(|s| !s.is_empty());
    if parts.next() != Some(expected_first) {
        return None;
    }
    let mut segs = vec![replacement.to_string()];
    for seg in parts {
        super::syntax::apply_rust_module_segment(&mut segs, seg)?;
    }
    Some(ModulePath::new(segs))
}

fn load_toml(fs: &SafeWorkspaceFs, rel_path: &Path) -> Option<Value> {
    let raw = fs.read_to_string(rel_path)?;
    toml::from_str::<Value>(&raw).ok()
}

fn extract_string_list(val: Option<&Value>) -> Vec<String> {
    val.and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(|s| {
                    s.trim()
                        .trim_start_matches("./")
                        .trim_end_matches('/')
                        .to_string()
                })
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}
