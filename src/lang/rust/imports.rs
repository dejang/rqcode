use super::TsNode;
use super::expr;
use super::syntax;
use crate::ast::SyntaxTree;
use crate::ast::item::{
    ExportDecl, ExportOrigin, ImportDecl, ImportKind, ImportTargetScope, Visibility,
};
use crate::diagnostic::Span;

struct UseContext<'a> {
    in_test_module: bool,
    reexport_visibility: Option<Visibility>,
    span: &'a Span,
}

pub(super) struct RustImportExtractor<'a, 'b> {
    tree: &'a SyntaxTree,
    scope: syntax::RustModuleScope<'b>,
    imports: Vec<ImportDecl>,
    exports: Vec<ExportDecl>,
}

impl<'a, 'b> RustImportExtractor<'a, 'b> {
    pub(super) const fn new(tree: &'a SyntaxTree, scope: syntax::RustModuleScope<'b>) -> Self {
        Self {
            tree,
            scope,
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
        let resolved_module = self.scope.resolve_import_module(&raw_segments);
        let origin =
            syntax::classify_import_origin(&raw_segments, resolved_module.as_ref(), &symbol);
        let raw_specifier = (!raw_segments.is_empty()).then(|| raw_segments.join("::"));
        let module_segments = match &resolved_module {
            Some(resolved) => resolved.segments().to_vec(),
            None => raw_segments,
        };
        let normalized_symbol = if symbol == "self" {
            String::new()
        } else {
            symbol
        };

        if let Some(reexport_vis) = ctx.reexport_visibility {
            let exp_origin = if resolved_module.is_some() {
                ExportOrigin::DirectInternal
            } else {
                ExportOrigin::DirectExternal
            };
            if kind == ImportKind::Wildcard {
                self.exports.push(ExportDecl {
                    source_module: resolved_module.clone(),
                    raw_source_specifier: raw_specifier.clone(),
                    target_scope: ImportTargetScope::ExactModule,
                    symbol: String::new(),
                    exported_name: String::new(),
                    is_default: false,
                    is_wildcard: true,
                    visibility: reexport_vis,
                    origin: exp_origin,
                    span: ctx.span.clone(),
                });
            } else if !normalized_symbol.is_empty() {
                let exported_name = alias.clone().unwrap_or_else(|| normalized_symbol.clone());
                self.exports.push(ExportDecl {
                    source_module: resolved_module.clone(),
                    raw_source_specifier: raw_specifier.clone(),
                    target_scope: ImportTargetScope::ExactModule,
                    symbol: normalized_symbol.clone(),
                    exported_name,
                    is_default: false,
                    is_wildcard: false,
                    visibility: reexport_vis,
                    origin: exp_origin,
                    span: ctx.span.clone(),
                });
            }
        }

        self.imports.push(ImportDecl {
            resolved_module,
            raw_specifier,
            module_segments,
            kind,
            target_scope: ImportTargetScope::ExactModule,
            symbol: normalized_symbol,
            alias,
            in_test_module: ctx.in_test_module,
            bypasses_visibility: false,
            origin,
            span: ctx.span.clone(),
        });
    }

    fn record_named_or_namespace(
        &mut self,
        mut segs: Vec<String>,
        symbol: String,
        alias: Option<String>,
        ctx: &UseContext<'_>,
    ) {
        if segs.is_empty()
            && self.scope.inline_depth() == 0
            && self.scope.is_declared_module(&symbol)
        {
            segs.push(String::from("self"));
        }
        if segs.is_empty() {
            self.record_import(
                vec![symbol.clone()],
                ImportKind::Namespace,
                String::new(),
                alias.or(Some(symbol)),
                ctx,
            );
        } else {
            self.record_import(segs, ImportKind::Named, symbol, alias, ctx);
        }
    }

    fn collect_use_tree(
        &mut self,
        node: &TsNode<'a>,
        prefix: &mut Vec<String>,
        ctx: &UseContext<'_>,
    ) {
        match node.kind().as_ref() {
            "identifier" | "self" => {
                let symbol = node.text().into_owned();
                if symbol == "self" {
                    let mut segs = prefix.clone();
                    if let Some(mod_sym) = segs.pop() {
                        self.record_named_or_namespace(segs, mod_sym, None, ctx);
                    }
                } else {
                    self.record_named_or_namespace(prefix.clone(), symbol, None, ctx);
                }
            }
            "scoped_identifier" => {
                let text = node.text();
                let mut segs = prefix.clone();
                segs.extend(text.split("::").filter(|s| !s.is_empty()).map(String::from));
                if let Some(symbol) = segs.pop() {
                    self.record_named_or_namespace(segs, symbol, None, ctx);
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
                        self.record_named_or_namespace(segs, symbol, alias, ctx);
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
                if !expr::is_same_module_prefix(&segs, self.scope.inline_depth()) {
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
