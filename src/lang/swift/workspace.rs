use super::{SwiftConventions, SwiftNode, swift_language_spec};
use crate::ast::item::{ExportOrigin, ImportOrigin, ImportTargetScope};
use crate::ast::{FileAst, FileRole, ModulePath, SyntaxTree, WorkspaceFileMut};
use crate::lang::common;
use crate::lang::workspace_util::{SafeWorkspaceFs, canonical_rel_path, normalize_rel_path};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq)]
enum SwiftTargetKind {
    Library,
    Executable,
    Plugin,
    Test,
}

struct SwiftTarget {
    name: String,
    path: PathBuf,
    kind: SwiftTargetKind,
    is_integration_test: bool,
}

impl SwiftTarget {
    const fn is_library(&self) -> bool {
        matches!(self.kind, SwiftTargetKind::Library)
    }

    const fn is_test(&self) -> bool {
        matches!(self.kind, SwiftTargetKind::Test)
    }

    const fn is_executable(&self) -> bool {
        matches!(self.kind, SwiftTargetKind::Executable)
    }

    fn apply_membership(
        &self,
        file: &mut FileAst,
        rel_path: &Path,
        entrypoints: &HashSet<&str>,
        conventions: &SwiftConventions,
    ) {
        let Ok(rel_in_target) = rel_path.strip_prefix(&self.path) else {
            return;
        };

        let role = if self.is_test() {
            if self.is_integration_test {
                FileRole::IntegrationTest
            } else {
                FileRole::UnitTest
            }
        } else if file.role == FileRole::BinaryEntrypoint
            || (self.is_executable()
                && rel_in_target
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| entrypoints.contains(n)))
        {
            FileRole::BinaryEntrypoint
        } else {
            FileRole::Module
        };

        let root_segment = if self.is_test() && !self.is_integration_test {
            conventions
                .strip_test_target_suffix(&self.name)
                .unwrap_or(&self.name)
        } else {
            &self.name
        };
        let extensions = swift_language_spec().extensions();
        let mut segments = vec![root_segment.to_string()];
        let comps: Vec<&str> = rel_in_target
            .components()
            .filter_map(|c| c.as_os_str().to_str())
            .collect();
        if let Some((&last, dirs)) = comps.split_last() {
            segments.extend(dirs.iter().map(|d| (*d).to_string()));
            let without_ext = last
                .rsplit_once('.')
                .filter(|(_, ext)| extensions.iter().any(|e| e.eq_ignore_ascii_case(ext)))
                .map_or(last, |(stem, _)| stem);
            let stem = if self.is_test() {
                conventions.strip_test_stem(without_ext)
            } else {
                without_ext
            };
            let duplicates_parent = segments.last().is_some_and(|parent| parent == stem);
            if !stem.is_empty() && !duplicates_parent {
                segments.push(stem.to_string());
            }
        }
        let mut handle = WorkspaceFileMut::new(file);
        handle.set_identity(role, ModulePath::new(segments));
        handle.set_implicit_scope_root(
            (!self.is_test()).then(|| ModulePath::new(vec![self.name.clone()])),
        );
    }
}

struct SwiftManifestParser<'a> {
    conventions: &'a SwiftConventions,
    target_kinds: HashMap<&'a str, SwiftTargetKind>,
    targets: Vec<SwiftTarget>,
    library_product_targets: HashSet<String>,
    has_error: bool,
}

impl<'a> SwiftManifestParser<'a> {
    fn new(conventions: &'a SwiftConventions) -> Self {
        let mut target_kinds = HashMap::new();
        for kind in &conventions.library_target_kinds {
            target_kinds.insert(kind.as_str(), SwiftTargetKind::Library);
        }
        for kind in &conventions.executable_target_kinds {
            target_kinds.insert(kind.as_str(), SwiftTargetKind::Executable);
        }
        for kind in &conventions.plugin_target_kinds {
            target_kinds.insert(kind.as_str(), SwiftTargetKind::Plugin);
        }
        for kind in &conventions.test_target_kinds {
            target_kinds.insert(kind.as_str(), SwiftTargetKind::Test);
        }
        Self {
            conventions,
            target_kinds,
            targets: Vec::new(),
            library_product_targets: HashSet::new(),
            has_error: false,
        }
    }

    fn visit(&mut self, node: &SwiftNode<'_>) {
        if node.is_error() || node.is_missing() || node.kind().as_ref() == "ERROR" {
            self.has_error = true;
            return;
        }
        if node.kind().as_ref() == "call_expression"
            && node
                .children()
                .find(SwiftNode::is_named)
                .and_then(|c| trailing_identifier(&c))
                .as_deref()
                == Some("Package")
        {
            self.collect_package_args(node);
        }
        for child in node.children() {
            self.visit(&child);
            if self.has_error {
                return;
            }
        }
    }

    fn collect_package_args(&mut self, call: &SwiftNode<'_>) {
        for (label, value) in extract_call_arguments(call) {
            match label.as_deref() {
                Some("targets") => {
                    for child in value.children() {
                        if child.kind().as_ref() == "call_expression"
                            && let Some(target) = self.parse_target_call(&child)
                        {
                            self.targets.push(target);
                        }
                    }
                }
                Some("products") => self.collect_library_products(&value),
                _ => {}
            }
        }
    }

    fn collect_library_products(&mut self, products_array: &SwiftNode<'_>) {
        for child in products_array.children() {
            if child.kind().as_ref() != "call_expression" {
                continue;
            }
            let is_library = child
                .children()
                .find(SwiftNode::is_named)
                .and_then(|c| trailing_identifier(&c))
                .as_deref()
                == Some("library");
            if !is_library {
                continue;
            }
            for (label, value) in extract_call_arguments(&child) {
                if label.as_deref() == Some("targets") {
                    for elem in value.children() {
                        if let Some(target_name) = extract_string_literal(&elem) {
                            self.library_product_targets.insert(target_name);
                        }
                    }
                }
            }
        }
    }

    fn parse_target_call(&self, call: &SwiftNode<'_>) -> Option<SwiftTarget> {
        let callee = call.children().find(SwiftNode::is_named)?;
        let kind_name = trailing_identifier(&callee)?;
        let kind = *self.target_kinds.get(kind_name.as_str())?;
        let is_test = matches!(kind, SwiftTargetKind::Test);
        let is_plugin = matches!(kind, SwiftTargetKind::Plugin);

        let mut name: Option<String> = None;
        let mut custom_path: Option<String> = None;
        for (label, value) in extract_call_arguments(call) {
            match label.as_deref() {
                Some("name") => name = extract_string_literal(&value),
                Some("path") => custom_path = extract_string_literal(&value),
                _ => {}
            }
        }
        let name = name?;
        let default_roots = if is_test {
            &self.conventions.test_roots
        } else if is_plugin {
            &self.conventions.plugin_roots
        } else {
            &self.conventions.source_roots
        };
        let path = match custom_path
            .as_deref()
            .and_then(|p| normalize_rel_path(Path::new(""), p))
        {
            Some(p) => p,
            None => PathBuf::from(default_roots.first()?.as_str()).join(&name),
        };
        let is_integration_test = is_test && self.conventions.is_integration_test_dir(&name);

        Some(SwiftTarget {
            name,
            path,
            kind,
            is_integration_test,
        })
    }

    fn into_manifest(self) -> Option<(Vec<SwiftTarget>, HashSet<String>)> {
        (!self.has_error && !self.targets.is_empty())
            .then_some((self.targets, self.library_product_targets))
    }
}

struct SwiftPackageWorkspace<'a> {
    targets_by_path: HashMap<PathBuf, SwiftTarget>,
    target_names: HashSet<String>,
    library_product_targets: HashSet<String>,
    entrypoints: HashSet<&'a str>,
    conventions: &'a SwiftConventions,
}

impl<'a> SwiftPackageWorkspace<'a> {
    fn load(root: &Path, conventions: &'a SwiftConventions) -> Option<Self> {
        let fs = SafeWorkspaceFs::new(root, conventions.max_manifest_bytes);
        let manifest_rel = Path::new(&conventions.manifest_filename);
        let content = fs.read_to_string(manifest_rel)?;
        let tree = SyntaxTree::parse(
            root.join(manifest_rel),
            manifest_rel,
            swift_language_spec(),
            content,
        );
        let mut parser = SwiftManifestParser::new(conventions);
        parser.visit(&tree.root());
        let (targets, library_product_targets) = parser.into_manifest()?;

        let mut targets_by_path = HashMap::with_capacity(targets.len());
        let mut target_names = HashSet::with_capacity(targets.len());
        for target in targets {
            target_names.insert(target.name.clone());
            targets_by_path.insert(target.path.clone(), target);
        }
        let entrypoints = conventions
            .entrypoint_files
            .iter()
            .map(String::as_str)
            .collect();
        Some(Self {
            targets_by_path,
            target_names,
            library_product_targets,
            entrypoints,
            conventions,
        })
    }

    fn find_owning_target(&self, rel_path: &Path) -> Option<&SwiftTarget> {
        let mut cur = rel_path.parent()?;
        loop {
            if let Some(target) = self.targets_by_path.get(cur) {
                return Some(target);
            }
            cur = cur.parent()?;
        }
    }

    fn resolve_file(&self, file: &mut FileAst) -> Option<&SwiftTarget> {
        let rel_path = canonical_rel_path(&file.relative_path);
        // Only rewrite files owned by a target in root `Package.swift`; leave nested
        // packages or unowned Swift files on their convention-derived resolution.
        let target = self.find_owning_target(&rel_path)?;
        target.apply_membership(file, &rel_path, &self.entrypoints, self.conventions);
        let mut handle = WorkspaceFileMut::new(file);
        handle.visit_imports_mut(|imp| {
            let Some(raw) = imp.raw_specifier.as_deref() else {
                return;
            };
            let first = raw.split('.').next().unwrap_or("");
            if self.target_names.contains(first) {
                let segs = split_dotted_segments(raw);
                imp.resolved_module = Some(ModulePath::new(segs.clone()));
                imp.module_segments = segs;
                imp.target_scope = ImportTargetScope::ModuleTree;
                imp.origin = ImportOrigin::Project;
            } else {
                imp.resolved_module = None;
                if imp.origin == ImportOrigin::Project {
                    imp.origin = ImportOrigin::ExternalBoundary;
                }
            }
        });
        handle.visit_exports_mut(|exp| {
            let Some(raw) = exp.raw_source_specifier.as_deref() else {
                return;
            };
            let first = raw.split('.').next().unwrap_or("");
            if self.target_names.contains(first) {
                exp.source_module = Some(ModulePath::new(split_dotted_segments(raw)));
                exp.target_scope = ImportTargetScope::ModuleTree;
                exp.origin = ExportOrigin::DirectInternal;
            } else {
                exp.source_module = None;
                exp.origin = ExportOrigin::DirectExternal;
            }
        });
        Some(target)
    }

    fn mark_library_roots(&self, files: &mut [FileAst], target_files: &HashMap<&str, Vec<usize>>) {
        for (target_name, indices) in target_files {
            let Some(target) = self
                .targets_by_path
                .values()
                .find(|t| t.name == *target_name)
            else {
                continue;
            };
            let is_exported_lib = self.library_product_targets.contains(*target_name);
            let has_bin_entry = indices
                .iter()
                .any(|&idx| files[idx].role == FileRole::BinaryEntrypoint);
            if !target.is_library() || (!is_exported_lib && has_bin_entry) {
                continue;
            }
            let root_idx = indices
                .iter()
                .copied()
                .filter(|&idx| files[idx].role == FileRole::Module)
                .min_by(|&a, &b| {
                    let a_matches = files[a].module_path.segments() == [*target_name];
                    let b_matches = files[b].module_path.segments() == [*target_name];
                    b_matches
                        .cmp(&a_matches)
                        .then_with(|| files[a].relative_path.cmp(&files[b].relative_path))
                });
            if let Some(idx) = root_idx {
                let mp = files[idx].module_path.clone();
                WorkspaceFileMut::new(&mut files[idx]).set_identity(FileRole::LibraryRoot, mp);
            }
        }
    }
}

pub(super) fn resolve_workspace(
    manifest_root: Option<&Path>,
    files: &mut [FileAst],
    conventions: &SwiftConventions,
) {
    let Some(root) = manifest_root else {
        return;
    };
    let swift_id = swift_language_spec().id();
    if !files.iter().any(|f| f.language == swift_id) {
        return;
    }
    let Some(workspace) = SwiftPackageWorkspace::load(root, conventions) else {
        return;
    };

    let mut target_files: HashMap<&str, Vec<usize>> = HashMap::new();
    for (idx, file) in files.iter_mut().enumerate() {
        if file.language == swift_id
            && let Some(target) = workspace.resolve_file(file)
        {
            target_files
                .entry(target.name.as_str())
                .or_default()
                .push(idx);
        }
    }
    workspace.mark_library_roots(files, &target_files);
}

fn split_dotted_segments(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for seg in raw.split('.') {
        if !seg.is_empty() {
            out.push(seg.to_string());
        }
    }
    out
}

fn extract_call_arguments<'a>(call: &SwiftNode<'a>) -> Vec<(Option<String>, SwiftNode<'a>)> {
    let mut args = Vec::new();
    let Some(suffix) = call.children().find(|c| c.kind().as_ref() == "call_suffix") else {
        return args;
    };
    let Some(arg_list) = suffix
        .children()
        .find(|c| c.kind().as_ref() == "value_arguments")
    else {
        return args;
    };
    for arg in arg_list.children() {
        if arg.kind().as_ref() != "value_argument" {
            continue;
        }
        let mut label = None;
        let mut value = None;
        let mut saw_colon = false;
        for child in arg.children() {
            let kind = child.kind();
            if kind.as_ref() == "value_argument_label" {
                label = Some(child.text().trim().to_string());
                continue;
            }
            if !child.is_named() && child.text().trim() == ":" {
                saw_colon = true;
                continue;
            }
            if !child.is_named() || common::is_comment_kind(kind.as_ref()) {
                continue;
            }
            if label.is_none() && !saw_colon && kind.as_ref() == "simple_identifier" {
                value = Some(child);
            } else {
                if saw_colon && label.is_none() {
                    label = value.take().map(|v| v.text().trim().to_string());
                }
                value = Some(child);
            }
        }
        if let Some(val) = value {
            args.push((label, val));
        }
    }
    args
}

fn trailing_identifier(node: &SwiftNode<'_>) -> Option<String> {
    if node.kind().as_ref() == "simple_identifier" {
        return Some(node.text().trim().to_string());
    }
    let mut last = None;
    for child in node.children() {
        if let Some(id) = trailing_identifier(&child) {
            last = Some(id);
        }
    }
    last
}

fn extract_string_literal(node: &SwiftNode<'_>) -> Option<String> {
    let text = node.text();
    let trimmed = text.trim();
    if trimmed.starts_with('"') {
        Some(common::unquote_string_literal(trimmed))
    } else if let Some(inner) = trimmed.strip_prefix('#').and_then(|s| s.strip_suffix('#')) {
        let unhashed = inner.trim_matches('#');
        if unhashed.starts_with('"') {
            Some(common::unquote_string_literal(unhashed))
        } else {
            None
        }
    } else {
        None
    }
}
