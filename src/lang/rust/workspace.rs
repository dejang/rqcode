use super::syntax::apply_rust_module_segment;
use super::{RustConventions, rust_language_spec};
use crate::ast::item::{ExportOrigin, ImportOrigin};
use crate::ast::{FileAst, LanguageId, ModulePath, WorkspaceFileMut};
use crate::lang::workspace_util::{
    SafeWorkspaceFs, canonical_rel_path, collect_globbed_dirs, normalize_rel_path,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use toml::Value;

struct CrateMember {
    dir: PathBuf,
    old_dir_prefix: Vec<String>,
    package_name: String,
    lib_ident: String,
    module_root: String,
    raw_deps: Vec<DepSpec>,
    dep_map: HashMap<String, String>,
}

struct DepSpec {
    local_ident: String,
    target_package: String,
    target_path: Option<PathBuf>,
    workspace_inherited: bool,
    is_renamed: bool,
}

impl DepSpec {
    fn parse(base_dir: &Path, dep_key: &str, spec: &Value) -> Self {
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
}

#[derive(Clone, Copy)]
struct RewriteCtx<'a> {
    old_mod: &'a ModulePath,
    new_mod: &'a ModulePath,
    crate_root: &'a [String],
    conv: &'a RustConventions,
    overrides: &'a HashMap<String, ModulePath>,
    remaps: &'a [(ModulePath, ModulePath)],
    in_test: bool,
    is_flat: bool,
}

impl<'a> RewriteCtx<'a> {
    fn base(&self, allow_flat: bool) -> &'a [String] {
        if allow_flat && self.is_flat {
            self.crate_root
        } else {
            self.new_mod.segments()
        }
    }
}

enum Outcome {
    Resolved(ModulePath),
    ClearResolved,
    Unchanged,
}

impl Outcome {
    fn into_resolved(self) -> Option<ModulePath> {
        if let Self::Resolved(path) = self {
            Some(path)
        } else {
            None
        }
    }
}

fn split_path(raw: &str) -> impl Iterator<Item = &str> {
    raw.split("::").filter(|s| !s.is_empty())
}

fn path_comps(path: &Path) -> Vec<&str> {
    path.components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect()
}

fn apply_tail(base: &[String], tail: &[&str]) -> Outcome {
    let mut out = base.to_vec();
    for seg in tail {
        if apply_rust_module_segment(&mut out, seg).is_none() {
            return Outcome::ClearResolved;
        }
    }
    Outcome::Resolved(ModulePath::new(out))
}

impl CrateMember {
    fn from_toml(dir: &Path, val: &Value, conv: &RustConventions) -> Option<Self> {
        let package_name = val.get("package")?.get("name")?.as_str()?.to_string();
        let lib_name = val.get("lib").and_then(|l| l.get("name")?.as_str());
        let raw_lib = lib_name.unwrap_or(&package_name).trim();
        let lib_ident = (!raw_lib.is_empty()).then(|| raw_lib.replace('-', "_"))?;
        let mut raw_deps = Vec::new();
        let targets = val.get("target").and_then(Value::as_table);
        for owner in std::iter::once(val).chain(targets.into_iter().flat_map(|t| t.values())) {
            for sec in conv.dependency_sections {
                if let Some(tbl) = owner.get(*sec).and_then(Value::as_table) {
                    raw_deps.extend(tbl.iter().map(|(k, v)| DepSpec::parse(dir, k, v)));
                }
            }
        }
        let mut old_dir_prefix: Vec<String> =
            path_comps(dir).into_iter().map(String::from).collect();
        if old_dir_prefix.first().map(String::as_str) == Some(conv.source_root) {
            old_dir_prefix[0] = String::from("crate");
        }
        Some(Self {
            dir: dir.to_path_buf(),
            old_dir_prefix,
            package_name,
            module_root: lib_ident.clone(),
            lib_ident,
            raw_deps,
            dep_map: HashMap::new(),
        })
    }

    fn module_path_for(&self, rel: &Path, conv: &RustConventions) -> ModulePath {
        let comps = path_comps(rel);
        let Some((&first, rest)) = comps.split_first() else {
            return ModulePath::new(vec![self.module_root.clone()]);
        };
        let (mut segs, tail) = if first == conv.source_root {
            (vec![self.module_root.clone()], rest)
        } else if !rest.is_empty() {
            (vec![format!("{}#{first}", self.module_root)], rest)
        } else {
            (vec![format!("{}#root", self.module_root)], comps.as_slice())
        };
        if let Some((&last, init)) = tail.split_last() {
            segs.extend(init.iter().map(|&c| c.to_string()));
            let stem = conv.strip_extension(last);
            if !stem.is_empty() && !conv.is_transparent_stem(stem) {
                segs.push(stem.to_string());
            }
        }
        ModulePath::new(segs)
    }

    fn crate_root_for(
        &self,
        rel: &Path,
        new_mod: &ModulePath,
        fs: &SafeWorkspaceFs,
        conv: &RustConventions,
    ) -> (Vec<String>, bool) {
        let comps = path_comps(rel);
        if comps.first().is_none_or(|&f| f == conv.source_root) {
            return (vec![self.module_root.clone()], false);
        }
        let [first, second, deeper @ ..] = comps.as_slice() else {
            return (new_mod.segments().to_vec(), false);
        };
        let root_seg = format!("{}#{first}", self.module_root);
        let sub = self.dir.join(first).join(second);
        let has_bin = conv
            .binary_entrypoint_files
            .iter()
            .any(|e| fs.is_file(&sub.join(e)));
        if !deeper.is_empty() && has_bin {
            return (vec![root_seg, (*second).to_string()], false);
        }
        let is_flat = deeper.is_empty() && !conv.is_transparent_stem(conv.strip_extension(second));
        (vec![root_seg], is_flat)
    }

    fn resolve_file(
        &self,
        rel_path: &Path,
        file: &mut FileAst,
        fs: &SafeWorkspaceFs,
        conv: &RustConventions,
    ) {
        let Ok(rel) = rel_path.strip_prefix(&self.dir) else {
            return;
        };
        let (old_mod, new_mod) = (file.module_path.clone(), self.module_path_for(rel, conv));
        let (crate_root, is_flat) = self.crate_root_for(rel, &new_mod, fs, conv);
        let (empty, mut overrides, mut remaps) = (HashMap::new(), HashMap::new(), Vec::new());
        let mut base = RewriteCtx {
            old_mod: &old_mod,
            new_mod: &new_mod,
            crate_root: &crate_root,
            conv,
            overrides: &empty,
            remaps: &[],
            in_test: false,
            is_flat,
        };
        let mut handle = WorkspaceFileMut::new(file);
        handle.set_identity(conv.classify_file_role(rel), new_mod.clone());
        handle.visit_module_decls_mut(|decl| {
            let old = decl.resolved_module.clone();
            let by_file = decl.resolved_file_path.as_deref().and_then(|t| {
                let p = canonical_rel_path(t);
                Some(self.module_path_for(p.strip_prefix(&self.dir).ok()?, conv))
            });
            let res =
                by_file.or_else(|| self.rewrite_path(None, old.as_ref(), &base).into_resolved());
            decl.resolved_module = res.or(decl.resolved_module.take());
            if let Some(ref next) = decl.resolved_module {
                overrides.insert(decl.name.clone(), next.clone());
                if let Some(prev) = old
                    && prev != *next
                {
                    remaps.push((prev, next.clone()));
                }
            }
        });
        base.overrides = &overrides;
        base.remaps = &remaps;
        handle.visit_imports_mut(|imp| {
            let in_test = imp.in_test_module;
            let ctx = RewriteCtx { in_test, ..base };
            let (raw, res) = (imp.raw_specifier.as_deref(), imp.resolved_module.as_ref());
            match self.rewrite_path(raw, res, &ctx) {
                Outcome::Resolved(r) => {
                    imp.module_segments = r.segments().to_vec();
                    imp.resolved_module = Some(r);
                    imp.origin = ImportOrigin::Project;
                }
                Outcome::ClearResolved => {
                    imp.resolved_module = None;
                    imp.module_segments.clear();
                }
                Outcome::Unchanged => {}
            }
        });
        handle.visit_exports_mut(|exp| {
            let raw = exp.raw_source_specifier.as_deref();
            match self.rewrite_path(raw, exp.source_module.as_ref(), &base) {
                Outcome::Resolved(r) => {
                    exp.source_module = Some(r);
                    exp.origin = ExportOrigin::DirectInternal;
                }
                Outcome::ClearResolved => exp.source_module = None,
                Outcome::Unchanged => {}
            }
        });
        handle.rewrite_qualified_paths(&|raw, in_test| {
            let ctx = RewriteCtx { in_test, ..base };
            let ex = raw
                .contains("::")
                .then(|| ModulePath::new(split_path(raw).map(String::from).collect()));
            let rebased = ex
                .as_ref()
                .and_then(|e| self.rebase_path(e.segments(), &ctx));
            self.rewrite_path(rebased.is_none().then_some(raw), ex.as_ref(), &ctx)
                .into_resolved()
                .map(|r| r.segments().join("::"))
        });
    }

    fn rebase_path(&self, segs: &[String], ctx: &RewriteCtx<'_>) -> Option<ModulePath> {
        let pfx = &self.old_dir_prefix;
        let src_root = ctx.conv.source_root;
        if let Some((af, rest)) = (!pfx.is_empty() && segs.starts_with(pfx))
            .then(|| segs[pfx.len()..].split_first())
            .flatten()
            && (af == src_root || ctx.old_mod.segments().get(pfx.len()) == Some(af))
        {
            let root = if af == src_root {
                self.module_root.clone()
            } else {
                format!("{}#{af}", self.module_root)
            };
            return Some(ModulePath::new([vec![root], rest.to_vec()].concat()));
        }
        if pfx.len() >= 2
            && ctx.conv.integration_test_dirs.contains(&pfx[0].as_str())
            && segs.starts_with(&pfx[..2])
        {
            return Some(ModulePath::new([ctx.crate_root, &segs[2..]].concat()));
        }
        None
    }

    fn rewrite_path(
        &self,
        raw_specifier: Option<&str>,
        existing: Option<&ModulePath>,
        ctx: &RewriteCtx<'_>,
    ) -> Outcome {
        let mut raw_rel = false;
        if let Some(raw) = raw_specifier {
            let parts: Vec<&str> = split_path(raw).collect();
            if let Some(&first) = parts.first() {
                raw_rel = matches!(first, "self" | "super");
                if !(raw_rel && existing.is_some()) {
                    let at_root = ctx.new_mod.segments() == ctx.crate_root || ctx.is_flat;
                    let skip = (first == "self" && !ctx.in_test)
                        || (first == "super" && ctx.in_test)
                        || (first == "crate" && at_root);
                    let idx = usize::from(skip);
                    if let Some(b) = parts.get(idx).and_then(|&n| ctx.overrides.get(n)) {
                        return apply_tail(b.segments(), &parts[idx + 1..]);
                    }
                    match first {
                        "crate" => return apply_tail(ctx.crate_root, &parts[1..]),
                        "self" | "super" => {
                            let mut out = ctx.base(first == "self").to_vec();
                            if ctx.in_test {
                                out.push(String::from("tests"));
                            }
                            return apply_tail(&out, &parts);
                        }
                        other => {
                            if let Some(c) = self.dep_map.get(other) {
                                return apply_tail(std::slice::from_ref(c), &parts[1..]);
                            }
                        }
                    }
                }
            }
        }
        let Some(old) = existing else {
            return Outcome::Unchanged;
        };
        if let Some((head, tail)) = old
            .segments()
            .strip_prefix(ctx.old_mod.segments())
            .and_then(|r| r.split_first())
            && let Some(b) = ctx.overrides.get(head)
        {
            return Outcome::Resolved(ModulePath::new([b.segments(), tail].concat()));
        }
        if let Some((skip, base)) = ctx
            .remaps
            .iter()
            .filter(|(p, _)| old.is_same_or_child_of(p))
            .max_by_key(|(p, _)| p.segments().len())
            .map(|(p, n)| (p.segments().len(), n.segments()))
            .or_else(|| {
                old.is_same_or_child_of(ctx.old_mod)
                    .then_some((ctx.old_mod.segments().len(), ctx.base(true)))
            })
        {
            return Outcome::Resolved(ModulePath::new([base, &old.segments()[skip..]].concat()));
        }
        let segs = old.segments();
        if let Some(rebased) = self.rebase_path(segs, ctx) {
            return Outcome::Resolved(rebased);
        }
        let Some((first, tail)) = segs.split_first() else {
            return Outcome::Unchanged;
        };
        let root = if first == "crate" {
            Some(self.module_root.clone())
        } else if self.old_dir_prefix.is_empty() && ctx.old_mod.segments().first() == Some(first) {
            ctx.new_mod.segments().first().cloned()
        } else {
            None
        };
        match root {
            Some(r) => Outcome::Resolved(ModulePath::new([vec![r], tail.to_vec()].concat())),
            None if raw_rel => Outcome::ClearResolved,
            None => Outcome::Unchanged,
        }
    }
}

#[derive(Default)]
struct ManifestScanner {
    queued: HashSet<PathBuf>,
    pending: VecDeque<PathBuf>,
    workspaces: HashMap<PathBuf, HashMap<String, DepSpec>>,
    members: Vec<CrateMember>,
}

impl ManifestScanner {
    fn discover(
        root: &Path,
        fs: &SafeWorkspaceFs,
        files: &[FileAst],
        rust_id: LanguageId,
        conv: &RustConventions,
    ) -> Self {
        let mut scanner = Self::default();
        let mut visited = HashSet::new();
        for file in files.iter().filter(|f| f.language == rust_id) {
            let rel = canonical_rel_path(&file.relative_path);
            for dir in rel.parent().into_iter().flat_map(Path::ancestors) {
                let owned = dir.to_path_buf();
                if !visited.insert(owned.clone()) {
                    break;
                }
                if fs.is_file(&owned.join(conv.manifest_file)) {
                    scanner.enqueue(owned);
                }
            }
        }
        while let Some(dir) = scanner.pending.pop_front() {
            let Some(val) = fs
                .read_to_string(&dir.join(conv.manifest_file))
                .and_then(|raw| toml::from_str::<Value>(&raw).ok())
            else {
                continue;
            };
            if let Some(ws) = val.get("workspace").and_then(Value::as_table) {
                scanner.ingest_workspace(root, &dir, ws, conv);
            }
            if let Some(member) = CrateMember::from_toml(&dir, &val, conv) {
                for p in member.raw_deps.iter().filter_map(|d| d.target_path.clone()) {
                    scanner.enqueue(p);
                }
                scanner.members.push(member);
            }
        }
        scanner
    }

    fn enqueue(&mut self, dir: PathBuf) {
        if self.queued.insert(dir.clone()) {
            self.pending.push_back(dir);
        }
    }

    fn ingest_workspace(
        &mut self,
        root: &Path,
        dir: &Path,
        ws: &toml::map::Map<String, Value>,
        conv: &RustConventions,
    ) {
        let mut ws_deps = HashMap::new();
        for (key, spec) in ws
            .get("dependencies")
            .and_then(Value::as_table)
            .into_iter()
            .flatten()
        {
            let parsed = DepSpec::parse(dir, key, spec);
            if let Some(ref p) = parsed.target_path {
                self.enqueue(p.clone());
            }
            ws_deps.insert(key.clone(), parsed);
        }
        let subs = collect_globbed_dirs(
            &root.join(dir),
            &extract_string_list(ws.get("members")),
            &extract_string_list(ws.get("exclude")),
            conv.workspace_skip_dirs,
            conv.manifest_file,
        );
        for sub in subs {
            self.enqueue(dir.join(sub));
        }
        self.workspaces.insert(dir.to_path_buf(), ws_deps);
    }
}

struct CargoWorkspace {
    members: Vec<CrateMember>,
    by_dir: HashMap<PathBuf, usize>,
    fs: SafeWorkspaceFs,
}

impl CargoWorkspace {
    fn from_scanned(scanned: ManifestScanner, fs: SafeWorkspaceFs) -> Self {
        let (mut members, workspaces) = (scanned.members, &scanned.workspaces);
        members.sort_by(|a, b| a.dir.cmp(&b.dir));
        let mut counts: HashMap<String, usize> = HashMap::new();
        for m in &members {
            *counts.entry(m.lib_ident.clone()).or_default() += 1;
        }
        let (mut by_dir, mut by_pkg, mut meta) = (HashMap::new(), HashMap::new(), Vec::new());
        for (idx, m) in members.iter_mut().enumerate() {
            if counts[&m.lib_ident] > 1 {
                m.module_root = format!("{}#{idx}", m.lib_ident);
            }
            by_dir.insert(m.dir.clone(), idx);
            by_pkg.insert(m.package_name.clone(), idx);
            meta.push((m.lib_ident.clone(), m.module_root.clone()));
        }
        for (idx, m) in members.iter_mut().enumerate() {
            m.dep_map.insert(meta[idx].0.clone(), meta[idx].1.clone());
            let ws_deps = m.dir.ancestors().find_map(|d| workspaces.get(d));
            for raw in &m.raw_deps {
                let dep = raw
                    .workspace_inherited
                    .then(|| ws_deps?.get(&raw.target_package))
                    .flatten();
                let pkg = dep.map_or(&raw.target_package, |w| &w.target_package);
                if let Some(&tid) = raw
                    .target_path
                    .as_ref()
                    .or_else(|| dep?.target_path.as_ref())
                    .and_then(|p| by_dir.get(p))
                    .or_else(|| by_pkg.get(pkg))
                {
                    let key = if raw.is_renamed || dep.is_some_and(|w| w.is_renamed) {
                        &raw.local_ident
                    } else {
                        &meta[tid].0
                    };
                    m.dep_map.insert(key.clone(), meta[tid].1.clone());
                }
            }
        }
        Self {
            members,
            by_dir,
            fs,
        }
    }

    fn resolve_all(&self, files: &mut [FileAst], rust_id: LanguageId, conv: &RustConventions) {
        for file in files.iter_mut().filter(|f| f.language == rust_id) {
            let rel = canonical_rel_path(&file.relative_path);
            let owner = rel
                .parent()
                .and_then(|p| p.ancestors().find_map(|d| self.by_dir.get(d)))
                .or_else(|| self.by_dir.get(Path::new("")));
            if let Some(&idx) = owner {
                self.members[idx].resolve_file(&rel, file, &self.fs, conv);
            }
        }
    }
}

pub(super) fn resolve_workspace(
    manifest_root: Option<&Path>,
    files: &mut [FileAst],
    conv: &RustConventions,
) {
    let rust_id = rust_language_spec().id();
    let Some(root) = manifest_root.filter(|_| files.iter().any(|f| f.language == rust_id)) else {
        return;
    };
    let fs = SafeWorkspaceFs::new(root, conv.max_manifest_bytes);
    let scanned = ManifestScanner::discover(root, &fs, files, rust_id, conv);
    if scanned.members.is_empty() {
        return;
    }
    if scanned.workspaces.is_empty()
        && let [only] = scanned.members.as_slice()
        && only.dir.as_os_str().is_empty()
    {
        let lib = only.lib_ident.as_str();
        let remap = |raw: &str| {
            let parts: Vec<&str> = split_path(raw).collect();
            (parts.first() == Some(&lib))
                .then(|| apply_tail(&[String::from("crate")], &parts[1..]).into_resolved())?
        };
        for file in files.iter_mut().filter(|f| f.language == rust_id) {
            let mut h = WorkspaceFileMut::new(file);
            h.visit_imports_mut(|imp| {
                if imp.resolved_module.is_none()
                    && let Some(r) = imp.raw_specifier.as_deref().and_then(remap)
                {
                    imp.module_segments = r.segments().to_vec();
                    imp.resolved_module = Some(r);
                    imp.origin = ImportOrigin::Project;
                }
            });
            h.visit_exports_mut(|exp| {
                if exp.source_module.is_none()
                    && let Some(r) = exp.raw_source_specifier.as_deref().and_then(remap)
                {
                    exp.source_module = Some(r);
                    exp.origin = ExportOrigin::DirectInternal;
                }
            });
            h.rewrite_qualified_paths(&|raw, _| remap(raw).map(|m| m.segments().join("::")));
        }
        return;
    }
    CargoWorkspace::from_scanned(scanned, fs).resolve_all(files, rust_id, conv);
}

fn extract_string_list(val: Option<&Value>) -> Vec<String> {
    val.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|s| s.trim().trim_start_matches("./").trim_end_matches('/'))
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}
