mod jsonc;
mod package_json;
mod tsconfig;

use self::package_json::PackageIndex;
use self::tsconfig::TsConfigCache;
use super::conventions::TypeScriptConventions;
use super::typescript_language_spec;
use crate::ast::item::{ExportOrigin, ImportOrigin};
use crate::ast::{FileAst, ModulePath, WorkspaceFileMut};
use crate::lang::workspace_util::{canonical_rel_path, normalize_rel_path};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

enum SpecifierOutcome {
    Resolved(ModulePath),
    ExternalDep,
    Unresolved,
}

pub(super) fn resolve_workspace(
    manifest_root: Option<&Path>,
    files: &mut [FileAst],
    conventions: &TypeScriptConventions,
) {
    let Some(root) = manifest_root else {
        return;
    };

    let ts_id = typescript_language_spec().id();
    let mut file_index: HashMap<PathBuf, ModulePath> = HashMap::new();
    for file in files.iter() {
        if file.language == ts_id {
            file_index.insert(
                canonical_rel_path(&file.relative_path),
                file.module_path.clone(),
            );
        }
    }
    if file_index.is_empty() {
        return;
    }

    let js_source_exts: HashSet<String> = conventions
        .js_source_extensions
        .iter()
        .map(|ext| ext.to_ascii_lowercase())
        .collect();
    let mut resolver = TsWorkspaceResolver {
        file_index,
        js_source_exts,
        tsconfigs: TsConfigCache::new(root, conventions),
        packages: PackageIndex::build(root, conventions),
        conventions,
    };

    for file in files.iter_mut() {
        if file.language != ts_id {
            continue;
        }
        let rel_path = canonical_rel_path(&file.relative_path);
        resolver.resolve_file(&rel_path, file);
    }
}

struct TsWorkspaceResolver<'a> {
    file_index: HashMap<PathBuf, ModulePath>,
    js_source_exts: HashSet<String>,
    tsconfigs: TsConfigCache<'a>,
    packages: PackageIndex<'a>,
    conventions: &'a TypeScriptConventions,
}

impl TsWorkspaceResolver<'_> {
    fn resolve_file(&mut self, file_rel_path: &Path, file: &mut FileAst) {
        let file_dir = file_rel_path.parent().unwrap_or(Path::new(""));
        let tsconfig = self.tsconfigs.config_for_file(file_rel_path);
        let mut handle = WorkspaceFileMut::new(file);

        handle.visit_imports_mut(|imp| {
            if imp.resolved_module.is_some() {
                return;
            }
            let Some(spec) = imp.raw_specifier.as_deref() else {
                return;
            };
            match self.resolve_specifier(file_dir, tsconfig.as_ref(), spec) {
                SpecifierOutcome::Resolved(mod_path) => {
                    imp.module_segments = mod_path.segments().to_vec();
                    imp.resolved_module = Some(mod_path);
                    imp.origin = ImportOrigin::Project;
                }
                SpecifierOutcome::ExternalDep => {
                    if imp.origin == ImportOrigin::Project {
                        imp.origin = ImportOrigin::ExternalBoundary;
                    }
                }
                SpecifierOutcome::Unresolved => {}
            }
        });

        handle.visit_exports_mut(|exp| {
            if exp.source_module.is_some() {
                return;
            }
            let Some(spec) = exp.raw_source_specifier.as_deref() else {
                return;
            };
            match self.resolve_specifier(file_dir, tsconfig.as_ref(), spec) {
                SpecifierOutcome::Resolved(mod_path) => {
                    exp.source_module = Some(mod_path);
                    exp.origin = ExportOrigin::DirectInternal;
                }
                SpecifierOutcome::ExternalDep => {
                    if exp.origin == ExportOrigin::DirectUnresolvedProject {
                        exp.origin = ExportOrigin::DirectExternal;
                    }
                }
                SpecifierOutcome::Unresolved => {}
            }
        });

        handle.visit_module_mocks_mut(|mock| {
            if mock.resolved_module.is_some() {
                return;
            }
            match self.resolve_specifier(file_dir, tsconfig.as_ref(), &mock.raw_specifier) {
                SpecifierOutcome::Resolved(mod_path) => {
                    mock.resolve_to(Some(mod_path), ImportOrigin::Project);
                }
                SpecifierOutcome::ExternalDep => {
                    if mock.origin == ImportOrigin::Project {
                        mock.resolve_to(None, ImportOrigin::ExternalBoundary);
                    }
                }
                SpecifierOutcome::Unresolved => {}
            }
        });
    }

    fn resolve_specifier(
        &mut self,
        file_dir: &Path,
        tsconfig: Option<&tsconfig::ResolvedTsConfig>,
        raw_specifier: &str,
    ) -> SpecifierOutcome {
        let spec = raw_specifier.trim().split('?').next().unwrap_or("");
        if spec.is_empty()
            || spec == "."
            || spec == ".."
            || spec.starts_with("./")
            || spec.starts_with("../")
            || self.conventions.is_asset_specifier(spec)
        {
            return SpecifierOutcome::Unresolved;
        }

        // 1. Package subpath `#imports`.
        if spec.starts_with('#') {
            for candidate in self.packages.resolve_subpath_import(file_dir, spec) {
                if let Some(mod_path) = self.lookup_candidate(&candidate) {
                    return SpecifierOutcome::Resolved(mod_path);
                }
            }
        }

        // 2. `tsconfig.json` `paths` (works with or without `baseUrl`, including `#` aliases).
        if let Some(cfg) = tsconfig {
            for candidate in cfg.match_paths(spec) {
                if let Some(mod_path) = self.lookup_candidate(&candidate) {
                    return SpecifierOutcome::Resolved(mod_path);
                }
            }
        }

        if spec.starts_with('#') {
            return SpecifierOutcome::Unresolved;
        }

        // 3. Monorepo workspace packages declared in root `package.json` `workspaces`.
        for candidate in self.packages.resolve_workspace_package(spec) {
            if let Some(mod_path) = self.lookup_candidate(&candidate) {
                return SpecifierOutcome::Resolved(mod_path);
            }
        }

        // 4. Declared external `package.json` dependency takes precedence over `baseUrl` fallback.
        if self.packages.is_declared_external_dep(file_dir, spec) {
            return SpecifierOutcome::ExternalDep;
        }

        // 5. `tsconfig.json` `baseUrl` bare specifier fallback.
        if let Some(base_url) = tsconfig.and_then(|cfg| cfg.base_url.as_deref())
            && let Some(candidate) = normalize_rel_path(base_url, spec)
            && let Some(mod_path) = self.lookup_candidate(&candidate)
        {
            return SpecifierOutcome::Resolved(mod_path);
        }

        // 6. Conventional project aliases when the active `tsconfig.json` defines no `paths`.
        if !tsconfig.is_some_and(|cfg| cfg.has_paths) {
            for (prefix, bases) in &self.conventions.fallback_path_aliases {
                if let Some(rest) = spec.strip_prefix(prefix.as_str()) {
                    let pkg_dir = self.packages.nearest_package_dir(file_dir);
                    for base in bases {
                        let root_dir = if base.is_empty() {
                            pkg_dir.clone()
                        } else {
                            pkg_dir.join(base)
                        };
                        if let Some(candidate) = normalize_rel_path(&root_dir, rest)
                            && let Some(mod_path) = self.lookup_candidate(&candidate)
                        {
                            return SpecifierOutcome::Resolved(mod_path);
                        }
                    }
                }
            }
        }

        SpecifierOutcome::Unresolved
    }

    fn lookup_candidate(&self, candidate: &Path) -> Option<ModulePath> {
        if let Some(mod_path) = self.file_index.get(candidate) {
            return Some(mod_path.clone());
        }

        if let Some(ext) = candidate.extension().and_then(|e| e.to_str())
            && self.js_source_exts.contains(&ext.to_ascii_lowercase())
        {
            for ts_ext in &self.conventions.extensions {
                let remapped = candidate.with_extension(ts_ext);
                if let Some(mod_path) = self.file_index.get(&remapped) {
                    return Some(mod_path.clone());
                }
            }
        }

        if let Some(name) = candidate.file_name().and_then(|n| n.to_str()) {
            for ts_ext in &self.conventions.extensions {
                let mut with_ext = candidate.to_path_buf();
                with_ext.set_file_name(format!("{name}.{ts_ext}"));
                if let Some(mod_path) = self.file_index.get(&with_ext) {
                    return Some(mod_path.clone());
                }
            }
        }

        for root_stem in &self.conventions.library_root_stems {
            for ts_ext in &self.conventions.extensions {
                let idx = candidate.join(format!("{root_stem}.{ts_ext}"));
                if let Some(mod_path) = self.file_index.get(&idx) {
                    return Some(mod_path.clone());
                }
            }
        }

        None
    }
}
