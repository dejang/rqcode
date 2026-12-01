use super::{RustConventions, TsNode};
use crate::ast::item::{
    CallReceiver, ImportOrigin, InterfaceImplRole, ModuleDecl, ParamAccess, ParamDecl, TypeRef,
    Visibility,
};
use crate::ast::{ModulePath, SyntaxTree};
use crate::lang::workspace_util::normalize_rel_path;
use std::collections::HashSet;
use std::path::Path;

pub(super) fn collect_leaf_idents(node: &TsNode<'_>, out: &mut Vec<String>) {
    crate::lang::common::collect_leaf_idents(node, "identifier", out);
}

pub(super) fn extract_pattern_ident(node: &TsNode<'_>) -> Option<String> {
    match node.kind().as_ref() {
        "identifier" | "self" => Some(node.text().into_owned()),
        "mut_pattern" => node.children().find_map(|c| extract_pattern_ident(&c)),
        _ => None,
    }
}

pub(super) fn rust_type_ref(raw: impl Into<String>) -> TypeRef {
    let name = raw.into();
    if name == "Self" {
        TypeRef::SelfType
    } else {
        TypeRef::Named(name)
    }
}

pub(super) fn rust_scoped_receiver(ty_path: String) -> Option<CallReceiver> {
    match ty_path.as_str() {
        "" => None,
        "Self" => Some(CallReceiver::SelfType),
        _ => Some(CallReceiver::Named(ty_path)),
    }
}

pub(super) fn parse_visibility_modifier(node: &TsNode<'_>) -> Visibility {
    let text = node.text();
    let Some(inner) = text
        .trim()
        .strip_prefix("pub(")
        .and_then(|s| s.strip_suffix(')'))
    else {
        return if text.contains('(') {
            Visibility::Internal
        } else {
            Visibility::Public
        };
    };
    let mut parts = inner.split_whitespace();
    match (parts.next(), parts.next(), parts.next()) {
        (Some("self"), None, _) | (Some("in"), Some("self"), None) => Visibility::Private,
        _ => Visibility::Internal,
    }
}

pub(super) fn has_explicit_visibility(node: &TsNode<'_>) -> bool {
    node.children().any(|c| c.kind() == "visibility_modifier")
}

pub(super) fn extract_visibility(node: &TsNode<'_>) -> Visibility {
    node.children()
        .find(|c| c.kind() == "visibility_modifier")
        .map_or(Visibility::Private, |c| parse_visibility_modifier(&c))
}

pub(super) fn extract_derives(attrs: &[String]) -> Vec<String> {
    let mut derives = Vec::new();
    for attr in attrs {
        if let Some((_, rest)) = attr.split_once("derive(")
            && let Some((inner, _)) = rest.split_once(')')
        {
            for item in inner.split(',') {
                let name = item.trim().rsplit("::").next().unwrap_or("").trim();
                if !name.is_empty() {
                    derives.push(name.to_string());
                }
            }
        }
    }
    derives
}

pub(super) fn has_implicit_field_readers(annotations: &[String]) -> bool {
    annotations.iter().any(|a| {
        matches!(
            a.as_str(),
            "Serialize" | "Deserialize" | "PartialEq" | "Eq" | "PartialOrd" | "Ord" | "Hash"
        )
    })
}

pub(super) fn has_test_attr(attrs: &[String]) -> bool {
    let mut compact = String::new();
    for attr in attrs {
        compact.clear();
        compact.extend(attr.chars().filter(|c| !c.is_whitespace()));
        if compact == "#[test]"
            || compact.ends_with("::test]")
            || compact.contains("::test(")
            || compact.starts_with("#[rstest")
        {
            return true;
        }
    }
    false
}

pub(super) fn extract_function_params(node: &TsNode<'_>) -> (Option<ParamAccess>, Vec<ParamDecl>) {
    let (mut self_receiver, mut params) = (None, Vec::new());
    let Some(param_list) = node.field("parameters") else {
        return (self_receiver, params);
    };
    for child in param_list.children() {
        if child.kind() == "self_parameter" {
            let is_ref = child.children().any(|p| p.kind() == "&");
            let is_mut = child.children().any(|p| p.kind() == "mutable_specifier");
            self_receiver = Some(match (is_ref, is_mut) {
                (true, true) => ParamAccess::MutableRef,
                (true, false) => ParamAccess::SharedRef,
                (false, _) => ParamAccess::Owned,
            });
        } else if child.kind() == "parameter" {
            let name = child
                .field("pattern")
                .and_then(|p| extract_pattern_ident(&p))
                .unwrap_or_else(|| "_".to_string());
            let (type_name, access) = child
                .field("type")
                .map_or((None, ParamAccess::Unknown), |t| extract_base_type(&t));
            if name == "self" {
                self_receiver = Some(access);
            } else {
                params.push(ParamDecl {
                    name,
                    type_name,
                    access,
                });
            }
        }
    }
    (self_receiver, params)
}

pub(super) fn is_transparent_chain_method(name: &str) -> bool {
    matches!(
        name,
        "unwrap"
            | "expect"
            | "clone"
            | "unwrap_or_default"
            | "unwrap_or_else"
            | "as_ref"
            | "as_mut"
            | "borrow"
            | "borrow_mut"
            | "ok"
            | "deref"
            | "deref_mut"
    )
}

/// Split a Rust `scoped_identifier` / `scoped_type_identifier` into `(prefix_segments, name)`
/// using the CST `path`/`name` fields so turbofish type arguments (`Vec::<std::string::String>::new`)
/// and qualified trait paths (`<T as std::ops::Add>::add`) are never corrupted by `"::"` splitting.
pub(super) fn split_scoped_path(node: &TsNode<'_>) -> Option<(Vec<String>, String)> {
    if !matches!(
        node.kind().as_ref(),
        "scoped_identifier" | "scoped_type_identifier"
    ) {
        return None;
    }
    let name = node.field("name")?.text().trim().to_string();
    if name.is_empty() {
        return None;
    }
    let mut prefix = Vec::new();
    if let Some(path) = node.field("path") {
        collect_path_segments(&path, &mut prefix);
    }
    Some((prefix, name))
}

fn collect_path_segments(node: &TsNode<'_>, out: &mut Vec<String>) {
    match node.kind().as_ref() {
        "scoped_identifier" | "scoped_type_identifier" => {
            if let Some(path) = node.field("path") {
                collect_path_segments(&path, out);
            }
            if let Some(name) = node.field("name") {
                collect_path_segments(&name, out);
            }
        }
        "generic_type" => {
            if let Some(ty) = node.field("type") {
                collect_path_segments(&ty, out);
            }
        }
        "bracketed_type" => {}
        _ => {
            let trimmed = node.text().trim().to_string();
            if !trimmed.is_empty() {
                out.push(trimmed);
            }
        }
    }
}

pub(super) fn extract_base_type(node: &TsNode<'_>) -> (Option<TypeRef>, ParamAccess) {
    match node.kind().as_ref() {
        "reference_type" => {
            let is_mut = node.children().any(|c| c.kind() == "mutable_specifier");
            let access = if is_mut {
                ParamAccess::MutableRef
            } else {
                ParamAccess::SharedRef
            };
            let inner = node.field("type").and_then(|t| extract_base_type(&t).0);
            (inner, access)
        }
        "type_identifier" | "scoped_type_identifier" => (
            Some(rust_type_ref(node.text().into_owned())),
            ParamAccess::Owned,
        ),
        "generic_type" => {
            let outer = node.field("type").map(|t| t.text().into_owned());
            let simple = outer
                .as_deref()
                .and_then(|s| s.rsplit("::").next())
                .unwrap_or("");
            // Unwrap standard container wrappers so `Option<&mut Order>` resolves to `Order`.
            if matches!(
                simple,
                "Option" | "Vec" | "Box" | "Arc" | "Rc" | "Mutex" | "RwLock" | "RefCell" | "Result"
            ) && let Some(args) = node.field("type_arguments")
                && let Some(arg) = args
                    .children()
                    .find(|a| a.is_named() && a.kind() != "lifetime")
            {
                return extract_base_type(&arg);
            }
            (outer.map(rust_type_ref), ParamAccess::Owned)
        }
        "mutable_specifier" => (None, ParamAccess::MutableRef),
        _ => (None, ParamAccess::Unknown),
    }
}

/// Extract the outer target type of a Rust `impl` block without unwrapping containers
/// (`Vec<Foo>` stays `Vec`, `&str` / `()` / `[u8]` retain distinct textual names).
pub(super) fn extract_impl_target_type(node: &TsNode<'_>) -> Option<TypeRef> {
    let target = if node.kind() == "generic_type" {
        node.field("type")?
    } else {
        node.clone()
    };
    let text = target.text();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if matches!(
        node.kind().as_ref(),
        "type_identifier" | "scoped_type_identifier" | "primitive_type" | "generic_type"
    ) {
        Some(rust_type_ref(trimmed))
    } else {
        Some(TypeRef::Named(trimmed.to_string()))
    }
}

fn is_flat_integration_test(path: &Path, conv: &RustConventions) -> bool {
    let dir = path.parent().and_then(|p| p.file_name()?.to_str());
    let stem = path
        .file_name()
        .and_then(|n| Some(conv.strip_extension(n.to_str()?)));
    dir.is_some_and(|n| conv.integration_test_dirs.contains(&n))
        && !path.components().any(|c| c.as_os_str() == conv.source_root)
        && stem.is_some_and(|s| !conv.is_transparent_stem(s))
}

/// Per-file module context for resolving Rust `use` paths and relative type refs.
#[derive(Clone, Copy)]
pub(super) struct RustModuleScope<'a> {
    file_path: &'a Path,
    conventions: &'a RustConventions,
    current_module: &'a ModulePath,
    module_decls: &'a [ModuleDecl],
    external_modules: &'a HashSet<String>,
    inline_mods: &'a [String],
}

impl<'a> RustModuleScope<'a> {
    pub(super) const fn new(
        file_path: &'a Path,
        conventions: &'a RustConventions,
        current_module: &'a ModulePath,
        module_decls: &'a [ModuleDecl],
        external_modules: &'a HashSet<String>,
    ) -> Self {
        Self {
            file_path,
            conventions,
            current_module,
            module_decls,
            external_modules,
            inline_mods: &[],
        }
    }

    pub(super) const fn with_inline_mods(mut self, inline_mods: &'a [String]) -> Self {
        self.inline_mods = inline_mods;
        self
    }

    pub(super) const fn inline_depth(self) -> usize {
        self.inline_mods.len()
    }

    pub(super) fn is_declared_module(self, name: &str) -> bool {
        self.module_decls.iter().any(|m| m.name == name)
    }

    /// Normalize relative Rust type paths (`super::T`, `self::T`, `crate::...`) to canonical form.
    pub(super) fn normalize_type_ref(self, ty_ref: TypeRef) -> TypeRef {
        let TypeRef::Named(raw) = ty_ref else {
            return ty_ref;
        };
        let mut segs: Vec<String> = raw
            .split("::")
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
        let Some(name) = (segs.len() >= 2).then(|| segs.pop()).flatten() else {
            return TypeRef::Named(raw);
        };
        match self.resolve_import_module(&segs) {
            Some(m) => TypeRef::Named(format!("{m}::{name}")),
            None => TypeRef::Named(raw),
        }
    }

    pub(super) fn resolve_import_module(self, raw_segments: &[String]) -> Option<ModulePath> {
        let first = raw_segments.first()?.as_str();
        let depth = self.inline_mods.len();
        let (ovr_name, tail_idx) = match first {
            "self" if depth == 0 => (raw_segments.get(1).map(String::as_str), 2),
            "crate" if self.current_module.segments() == ["crate"] => {
                (raw_segments.get(1).map(String::as_str), 2)
            }
            "super"
                if depth > 0
                    && raw_segments[..depth.min(raw_segments.len())]
                        .iter()
                        .all(|s| s == "super") =>
            {
                (raw_segments.get(depth).map(String::as_str), depth + 1)
            }
            _ if depth == 0 => (Some(first), 1),
            _ => (None, 0),
        };
        if let Some(name) = ovr_name
            && let Some(base) = self
                .module_decls
                .iter()
                .find(|m| m.name == name)
                .and_then(|m| m.resolved_module.as_ref())
        {
            let mut resolved = base.segments().to_vec();
            for seg in &raw_segments[tail_idx..] {
                apply_rust_module_segment(&mut resolved, seg)?;
            }
            return Some(ModulePath::new(resolved));
        }
        let cur_segs = self.current_module.segments();
        let is_tests_target = cur_segs.len() >= 2
            && self
                .conventions
                .integration_test_dirs
                .contains(&cur_segs[0].as_str());
        let is_flat = is_flat_integration_test(self.file_path, self.conventions);
        let mut resolved = Vec::new();
        match first {
            "crate" => {
                if is_tests_target {
                    let is_ext = is_flat
                        && raw_segments
                            .get(1)
                            .is_some_and(|s| self.external_modules.contains(s));
                    resolved.extend(cur_segs[..if is_ext { 1 } else { 2 }].iter().cloned());
                } else {
                    resolved.push(String::from("crate"));
                }
                for seg in &raw_segments[1..] {
                    apply_rust_module_segment(&mut resolved, seg)?;
                }
            }
            _ if matches!(first, "self" | "super")
                || (depth == 0 && self.is_declared_module(first)) =>
            {
                let routes_to_tests_root = is_flat
                    && depth == 0
                    && match first {
                        "self" => raw_segments
                            .get(1)
                            .is_some_and(|s| self.external_modules.contains(s)),
                        name => name != "super" && self.external_modules.contains(name),
                    };
                if routes_to_tests_root && let Some(root) = cur_segs.first() {
                    resolved.push(root.clone());
                } else {
                    resolved.extend(cur_segs.iter().cloned());
                    if matches!(first, "self" | "super") {
                        resolved.extend(self.inline_mods.iter().cloned());
                    }
                }
                for seg in raw_segments {
                    apply_rust_module_segment(&mut resolved, seg)?;
                }
            }
            _ => return None,
        }
        Some(ModulePath::new(resolved))
    }
}

pub(super) fn apply_rust_module_segment(buf: &mut Vec<String>, seg: &str) -> Option<()> {
    match seg {
        "self" => Some(()),
        "super" => (buf.len() > 1).then(|| {
            buf.pop();
        }),
        other => {
            buf.push(other.to_string());
            Some(())
        }
    }
}

pub(super) fn collect_top_level_mods(
    tree: &SyntaxTree,
    root: &TsNode<'_>,
    conventions: &RustConventions,
) -> (Vec<ModuleDecl>, HashSet<String>) {
    let (mut mods, mut external_mods) = (Vec::new(), HashSet::new());
    let (mut pending_cfg_test, mut pending_path) = (false, None);
    let is_flat = is_flat_integration_test(tree.relative_path(), conventions);
    let mut compact = String::new();
    for child in root.children() {
        match child.kind().as_ref() {
            "attribute_item" => {
                let raw = child.text();
                compact.clear();
                compact.extend(raw.chars().filter(|c| !c.is_whitespace()));
                pending_cfg_test |= compact.contains("cfg(test)");
                if let Some(inner) = raw
                    .trim()
                    .strip_prefix("#[")
                    .and_then(|s| s.strip_suffix(']'))
                    && let Some((lhs, rhs)) = inner.split_once('=')
                    && lhs.trim() == "path"
                    && let Some(rel) = rhs
                        .trim()
                        .strip_prefix('"')
                        .and_then(|s| s.strip_suffix('"'))
                    && !rel.is_empty()
                {
                    pending_path = Some(rel.to_string());
                }
            }
            "line_comment" | "block_comment" => {}
            "mod_item" => {
                let name = child
                    .field("name")
                    .map(|n| n.text().into_owned())
                    .unwrap_or_default();
                let path_attr = pending_path.take();
                if !pending_cfg_test && name != "tests" && !name.is_empty() {
                    let is_ext = child.field("body").is_none();
                    if is_ext {
                        external_mods.insert(name.clone());
                    }
                    let base = tree.relative_path().parent().unwrap_or(Path::new(""));
                    let resolved_file_path = is_ext
                        .then(|| {
                            path_attr
                                .as_deref()
                                .and_then(|rel| normalize_rel_path(base, rel))
                                .or_else(|| is_flat.then(|| base.join(format!("{name}.rs"))))
                        })
                        .flatten();
                    let resolved_module = resolved_file_path
                        .as_deref()
                        .map(|p| conventions.module_path(p));
                    mods.push(ModuleDecl {
                        name,
                        visibility: extract_visibility(&child),
                        resolved_module,
                        resolved_file_path,
                        span: tree.node_span(&child),
                    });
                }
                pending_cfg_test = false;
            }
            _ => {
                pending_cfg_test = false;
                pending_path = None;
            }
        }
    }
    (mods, external_mods)
}

pub(super) fn classify_import_origin(
    raw_segments: &[String],
    resolved: Option<&ModulePath>,
    symbol: &str,
) -> ImportOrigin {
    if resolved.is_some() {
        return ImportOrigin::Project;
    }
    let Some(first) = raw_segments.first().map(String::as_str) else {
        return ImportOrigin::StandardValue;
    };
    if matches!(first, "crate" | "self" | "super") {
        return ImportOrigin::Project;
    }
    if matches!(first, "std" | "core" | "alloc") {
        let is_boundary = match raw_segments.get(1).map(String::as_str) {
            Some("fs" | "process" | "env" | "os") => true,
            Some("io") => !matches!(symbol, "Result" | "Error" | "ErrorKind" | "Cursor"),
            Some("net") => !matches!(
                symbol,
                "IpAddr" | "Ipv4Addr" | "Ipv6Addr" | "SocketAddr" | "SocketAddrV4" | "SocketAddrV6"
            ),
            Some("time") => symbol != "Duration",
            _ => false,
        };
        return if is_boundary {
            ImportOrigin::ExternalBoundary
        } else {
            ImportOrigin::StandardValue
        };
    }
    ImportOrigin::ExternalBoundary
}

pub(super) fn extract_trait_supertraits(node: &TsNode<'_>) -> Vec<TypeRef> {
    let mut out = Vec::new();
    for child in node.children().filter(|c| c.kind() == "trait_bounds") {
        let iter = child
            .children()
            .filter(|b| b.is_named() && b.kind() != "lifetime");
        out.extend(iter.filter_map(|b| extract_base_type(&b).0));
    }
    out
}

pub(super) fn classify_interface_impl_role(interface_name: &TypeRef) -> InterfaceImplRole {
    if matches!(interface_name, TypeRef::Named(n) if n.rsplit("::").next() == Some("Debug")) {
        InterfaceImplRole::CustomDebugRepr
    } else {
        InterfaceImplRole::Normal
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::rust::rust_language_spec;

    #[test]
    fn splits_scoped_paths_with_turbofish_and_qualified_traits() {
        fn visit(node: &TsNode<'_>, out: &mut Vec<(Vec<String>, String)>) {
            if let Some(split) = split_scoped_path(node) {
                out.push(split);
                return;
            }
            for child in node.children() {
                visit(&child, out);
            }
        }
        let src = "fn demo<T: std::ops::Add<Output = T>>(a: T, b: T) -> Vec<String> {\n\
            let _ = <T as std::ops::Add>::add(a, b);\n\
            let _: Option<&dyn ::std::fmt::Debug> = None;\n\
            Vec::<std::string::String>::new()\n}";
        let tree = SyntaxTree::parse("src/paths.rs", "src/paths.rs", rust_language_spec(), src);
        let mut results = Vec::new();
        visit(&tree.root(), &mut results);
        assert!(results.contains(&(vec!["Vec".to_string()], "new".to_string())));
        assert!(results.contains(&(Vec::new(), "add".to_string())));
        assert!(results.contains(&(vec!["std".into(), "fmt".into()], "Debug".into())));
    }
}
