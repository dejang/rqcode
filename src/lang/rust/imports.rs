use super::TsNode;
use super::syntax;
use crate::ast::item::{ExportDecl, ExportOrigin, ImportDecl, ImportKind, Visibility};
use crate::ast::{ModulePath, SyntaxTree};
use crate::diagnostic::Span;
use std::collections::HashSet;

struct UseContext<'a> {
    in_test_module: bool,
    reexport_visibility: Option<Visibility>,
    span: &'a Span,
}

pub(super) struct RustImportExtractor<'a, 'b> {
    tree: &'a SyntaxTree,
    module_path: &'b ModulePath,
    declared_modules: &'b HashSet<String>,
    imports: Vec<ImportDecl>,
    exports: Vec<ExportDecl>,
}

impl<'a, 'b> RustImportExtractor<'a, 'b> {
    pub(super) const fn new(
        tree: &'a SyntaxTree,
        module_path: &'b ModulePath,
        declared_modules: &'b HashSet<String>,
    ) -> Self {
        Self {
            tree,
            module_path,
            declared_modules,
            imports: Vec::new(),
            exports: Vec::new(),
        }
    }

    pub(super) fn extract_use(
        mut self,
        node: &TsNode<'a>,
        in_test_module: bool,
    ) -> (Vec<ImportDecl>, Vec<ExportDecl>) {
        if let Some(arg) = node.field("argument") {
            let span = self.tree.node_span(node);
            let vis = syntax::extract_visibility(node);
            let ctx = UseContext {
                in_test_module,
                reexport_visibility: (!in_test_module && vis.is_externally_visible())
                    .then_some(vis),
                span: &span,
            };
            let mut prefix = Vec::new();
            self.collect_use_tree(&arg, &mut prefix, &ctx);
        }
        (self.imports, self.exports)
    }

    fn record_import(
        &mut self,
        raw_segments: Vec<String>,
        kind: ImportKind,
        symbol: String,
        alias: Option<String>,
        ctx: &UseContext<'_>,
    ) {
        let resolved_module = syntax::resolve_rust_import_module(
            self.module_path,
            self.declared_modules,
            &raw_segments,
            ctx.in_test_module,
        );
        let origin =
            syntax::classify_import_origin(&raw_segments, resolved_module.as_ref(), &symbol);
        let module_segments = match &resolved_module {
            Some(resolved) => resolved.segments().to_vec(),
            None => raw_segments,
        };
        let normalized_symbol = if symbol == "self" {
            String::new()
        } else {
            symbol
        };

        if let Some(reexport_vis) = ctx.reexport_visibility
            && let Some(src_mod) = resolved_module.clone()
        {
            if kind == ImportKind::Wildcard {
                self.exports.push(ExportDecl {
                    source_module: Some(src_mod),
                    symbol: String::new(),
                    exported_name: String::new(),
                    is_default: false,
                    is_wildcard: true,
                    visibility: reexport_vis,
                    origin: ExportOrigin::DirectInternal,
                    span: ctx.span.clone(),
                });
            } else if !normalized_symbol.is_empty() {
                let exported_name = alias.clone().unwrap_or_else(|| normalized_symbol.clone());
                self.exports.push(ExportDecl {
                    source_module: Some(src_mod),
                    symbol: normalized_symbol.clone(),
                    exported_name,
                    is_default: false,
                    is_wildcard: false,
                    visibility: reexport_vis,
                    origin: ExportOrigin::DirectInternal,
                    span: ctx.span.clone(),
                });
            }
        }

        self.imports.push(ImportDecl {
            resolved_module,
            module_segments,
            kind,
            symbol: normalized_symbol,
            alias,
            in_test_module: ctx.in_test_module,
            bypasses_visibility: false,
            origin,
            span: ctx.span.clone(),
        });
    }

    fn collect_use_tree(
        &mut self,
        node: &TsNode<'a>,
        prefix: &mut Vec<String>,
        ctx: &UseContext<'_>,
    ) {
        match node.kind().as_ref() {
            "identifier" => {
                let symbol = node.text().into_owned();
                if symbol == "self" {
                    let mut segs = prefix.clone();
                    if let Some(mod_sym) = segs.pop() {
                        if segs.is_empty() && self.declared_modules.contains(&mod_sym) {
                            segs.push(String::from("self"));
                        }
                        self.record_import(segs, ImportKind::Named, mod_sym, None, ctx);
                    }
                } else {
                    self.record_import(prefix.clone(), ImportKind::Named, symbol, None, ctx);
                }
            }
            "scoped_identifier" => {
                let text = node.text();
                let mut segs = prefix.clone();
                segs.extend(text.split("::").filter(|s| !s.is_empty()).map(String::from));
                if let Some(symbol) = segs.pop() {
                    self.record_import(segs, ImportKind::Named, symbol, None, ctx);
                }
            }
            "use_as_clause" => {
                let alias = node.field("alias").map(|n| n.text().into_owned());
                if let Some(path) = node.field("path") {
                    let text = path.text();
                    let mut segs = prefix.clone();
                    segs.extend(text.split("::").filter(|s| !s.is_empty()).map(String::from));
                    if let Some(mut symbol) = segs.pop() {
                        if symbol == "self" {
                            let Some(parent_sym) = segs.pop() else { return };
                            symbol = parent_sym;
                        }
                        if segs.is_empty() && self.declared_modules.contains(&symbol) {
                            segs.push(String::from("self"));
                        }
                        self.record_import(segs, ImportKind::Named, symbol, alias, ctx);
                    }
                }
            }
            "use_wildcard" => {
                let text = node.text();
                let path_part = text.trim().trim_end_matches('*').trim_end_matches("::");
                let mut segs = prefix.clone();
                segs.extend(
                    path_part
                        .split("::")
                        .filter(|s| !s.is_empty())
                        .map(String::from),
                );
                if !(ctx.in_test_module && segs.len() == 1 && segs[0] == "super") {
                    self.record_import(segs, ImportKind::Wildcard, "*".to_string(), None, ctx);
                }
            }
            "scoped_use_list" => {
                let saved_len = prefix.len();
                if let Some(path) = node.field("path") {
                    let text = path.text();
                    prefix.extend(text.split("::").filter(|s| !s.is_empty()).map(String::from));
                }
                if let Some(list) = node.field("list") {
                    for child in list.children() {
                        if child.is_named() {
                            self.collect_use_tree(&child, prefix, ctx);
                        }
                    }
                }
                prefix.truncate(saved_len);
            }
            "use_list" => {
                for child in node.children() {
                    if child.is_named() {
                        self.collect_use_tree(&child, prefix, ctx);
                    }
                }
            }
            _ => {}
        }
    }
}
