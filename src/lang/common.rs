pub(crate) use super::body_acc::{
    AccessMode, BodyAccumulator, CstNode, ExtractedBody, FunctionHeader, MacroBodyFragment,
    MemberFieldSpec, is_comment_kind, parse_numeric_literal, unquote_string_literal,
    unwrap_parenthesized,
};
use crate::ast::FileRole;
use crate::ast::item::{CallKind, CallReceiver, LocalBinding, TypeRef};
use crate::ast::similarity::{AstKind, LitKind, NameSpace, NormalizedTree, TreeBuilder};
use std::ops::Range;
use std::path::Path;

/// Language-specific semantic body walker paired with a [`CstNormalizeDialect`].
pub(crate) trait BodyMetadataWalker<'a> {
    fn walk_body(&mut self, body: &CstNode<'a>);
    fn into_accumulator(self) -> BodyAccumulator;
}

/// Extract both semantic body facts and Stage 1 [`NormalizedTree`] with a dialect.
pub(crate) fn extract_body_with_dialect<'a, D: CstNormalizeDialect, W: BodyMetadataWalker<'a>>(
    mut walker: W,
    mut dialect: D,
    body: Option<CstNode<'a>>,
) -> ExtractedBody {
    let body_tree = if let Some(body) = body {
        walker.walk_body(&body);
        CstNormalizer::default().normalize(&mut dialect, &body)
    } else {
        NormalizedTree::default()
    };
    let mut acc = walker.into_accumulator();
    acc.set_body_tree(body_tree);
    acc.finish()
}

/// Per-language CST normalization rules plugged into [`CstNormalizer`].
pub(crate) trait CstNormalizeDialect: Sized {
    fn visit_compound(&mut self, norm: &mut CstNormalizer, node: &CstNode<'_>) -> bool;
    fn visit_special(&mut self, norm: &mut CstNormalizer, node: &CstNode<'_>) -> bool;
    fn visit_callee(&mut self, norm: &mut CstNormalizer, node: &CstNode<'_>);
    fn visit_leaf(&mut self, norm: &mut CstNormalizer, node: &CstNode<'_>);

    fn walk_call_args(&mut self, norm: &mut CstNormalizer, args: &CstNode<'_>) {
        norm.walk_named_children(self, args);
    }
}

/// Shared tree-sitter CST-to-[`NormalizedTree`] driver used across language frontends.
pub(crate) struct CstNormalizer {
    tb: TreeBuilder,
    depth: usize,
    max_depth: usize,
}

impl Default for CstNormalizer {
    fn default() -> Self {
        Self::with_max_depth(512)
    }
}

impl CstNormalizer {
    pub(crate) fn with_max_depth(max_depth: usize) -> Self {
        Self {
            tb: TreeBuilder::new(),
            depth: 0,
            max_depth,
        }
    }

    pub(crate) fn normalize<D: CstNormalizeDialect>(
        mut self,
        dialect: &mut D,
        body: &CstNode<'_>,
    ) -> NormalizedTree {
        self.walk(dialect, body);
        self.tb.finish()
    }

    pub(crate) fn tb(&mut self) -> &mut TreeBuilder {
        &mut self.tb
    }

    pub(crate) fn with_depth<F: FnOnce(&mut Self)>(&mut self, f: F) {
        if self.depth >= self.max_depth {
            return;
        }
        self.depth += 1;
        f(self);
        self.depth -= 1;
    }

    pub(crate) fn walk<D: CstNormalizeDialect>(&mut self, dialect: &mut D, node: &CstNode<'_>) {
        self.with_depth(|this| {
            if !dialect.visit_compound(this, node) && !dialect.visit_special(this, node) {
                if node.is_leaf() {
                    dialect.visit_leaf(this, node);
                } else {
                    for child in node.children() {
                        this.walk(dialect, &child);
                    }
                }
            }
        });
    }

    pub(crate) fn wrap_children<D: CstNormalizeDialect>(
        &mut self,
        dialect: &mut D,
        kind: AstKind,
        node: &CstNode<'_>,
    ) -> bool {
        let mark = self.tb.enter(kind);
        for child in node.children() {
            self.walk(dialect, &child);
        }
        self.tb.exit(mark);
        true
    }

    pub(crate) fn walk_named_children<D: CstNormalizeDialect>(
        &mut self,
        dialect: &mut D,
        node: &CstNode<'_>,
    ) {
        for child in node.children() {
            if child.is_named() {
                self.walk(dialect, &child);
            }
        }
    }

    pub(crate) fn walk_named_except<D: CstNormalizeDialect>(
        &mut self,
        dialect: &mut D,
        node: &CstNode<'_>,
        skip_range: Option<&Range<usize>>,
    ) {
        for child in node.children() {
            if child.is_named() && skip_range != Some(&child.range()) {
                self.walk(dialect, &child);
            }
        }
    }

    pub(crate) fn walk_interpolated_string<D: CstNormalizeDialect>(
        &mut self,
        dialect: &mut D,
        node: &CstNode<'_>,
        interp_kind: &str,
    ) {
        let has_interp = node.children().any(|c| c.kind() == interp_kind);
        if !has_interp {
            self.tb.literal(LitKind::String);
            return;
        }
        let mark = self.tb.enter(AstKind::Other);
        self.tb.literal(LitKind::String);
        for child in node.children() {
            if child.kind() == interp_kind {
                self.walk_named_children(dialect, &child);
            }
        }
        self.tb.exit(mark);
    }

    pub(crate) fn walk_tagged_named_children<D: CstNormalizeDialect>(
        &mut self,
        dialect: &mut D,
        kind: AstKind,
        tag: &str,
        node: &CstNode<'_>,
    ) {
        let mark = self.tb.enter(kind);
        self.tb.exact(tag);
        self.walk_named_children(dialect, node);
        self.tb.exit(mark);
    }

    pub(crate) fn walk_unary_fields<D: CstNormalizeDialect>(
        &mut self,
        dialect: &mut D,
        node: &CstNode<'_>,
        op_field: &str,
        operand_field: &str,
        ref_ops: &[&str],
    ) {
        let op_node = node
            .field(op_field)
            .or_else(|| node.children().find(|c| !c.is_named()));
        let kind = if op_node
            .as_ref()
            .is_some_and(|op| ref_ops.contains(&op.text().trim()))
        {
            AstKind::Ref
        } else {
            AstKind::Unary
        };
        let mark = self.tb.enter(kind);
        let op_range = op_node.map(|op| {
            self.tb.exact(op.text().trim());
            op.range()
        });
        if let Some(operand) = node.field(operand_field) {
            self.walk(dialect, &operand);
        } else {
            self.walk_named_except(dialect, node, op_range.as_ref());
        }
        self.tb.exit(mark);
    }

    pub(crate) fn walk_assignment<D: CstNormalizeDialect>(
        &mut self,
        dialect: &mut D,
        node: &CstNode<'_>,
        lhs_field: &str,
        rhs_field: &str,
        plain_op: &str,
    ) {
        let op_node = node.field("operator");
        let kind = if op_node
            .as_ref()
            .is_none_or(|op| op.text().trim() == plain_op)
        {
            AstKind::Assign
        } else {
            AstKind::CompoundAssign
        };
        let mark = self.tb.enter(kind);
        if let Some(op) = op_node {
            self.tb.exact(op.text().trim());
        } else {
            self.tb.exact(plain_op);
        }
        if let Some(lhs) = node.field(lhs_field) {
            self.walk(dialect, &lhs);
        }
        if let Some(rhs) = node.field(rhs_field) {
            self.walk(dialect, &rhs);
        }
        self.tb.exit(mark);
    }

    pub(crate) fn walk_binary<D: CstNormalizeDialect>(
        &mut self,
        dialect: &mut D,
        node: &CstNode<'_>,
        lhs_field: &str,
        rhs_field: &str,
        short_circuit_ops: &[&str],
    ) {
        let op_node = node
            .field("operator")
            .or_else(|| node.field("op"))
            .or_else(|| node.children().find(|c| !c.is_named()));
        let kind = if op_node
            .as_ref()
            .is_some_and(|op| short_circuit_ops.contains(&op.text().trim()))
        {
            AstKind::ShortCircuit
        } else {
            AstKind::Binary
        };
        let mark = self.tb.enter(kind);
        if let Some(op) = op_node {
            self.tb.exact(op.text().trim());
        }
        let lhs = node.field(lhs_field);
        let rhs = node.field(rhs_field);
        if lhs.is_none() && rhs.is_none() {
            self.walk_named_children(dialect, node);
        } else {
            if let Some(l) = lhs {
                self.walk(dialect, &l);
            }
            if let Some(r) = rhs {
                self.walk(dialect, &r);
            }
        }
        self.tb.exit(mark);
    }

    pub(crate) fn walk_member_access<D: CstNormalizeDialect>(
        &mut self,
        dialect: &mut D,
        node: &CstNode<'_>,
        obj_field: &str,
        prop_field: &str,
    ) {
        let mark = self.tb.enter(AstKind::Field);
        if let Some(obj) = node.field(obj_field) {
            self.walk(dialect, &obj);
        }
        if let Some(prop) = node.field(prop_field) {
            self.tb.symbol(NameSpace::Member, prop.text().trim());
        }
        self.tb.exit(mark);
    }

    pub(crate) fn walk_binding<D: CstNormalizeDialect>(
        &mut self,
        dialect: &mut D,
        node: &CstNode<'_>,
        name_field: &str,
        val_field: &str,
    ) {
        let mark = self.tb.enter(AstKind::Bind);
        if let Some(name) = node.field(name_field) {
            self.walk(dialect, &name);
        }
        if let Some(val) = node.field(val_field) {
            self.walk(dialect, &val);
        }
        self.tb.exit(mark);
    }

    pub(crate) fn walk_call<D: CstNormalizeDialect>(
        &mut self,
        dialect: &mut D,
        node: &CstNode<'_>,
        callee_field: &str,
        args_field: &str,
    ) {
        let mark = self.tb.enter(AstKind::Call);
        if let Some(func) = node.field(callee_field) {
            dialect.visit_callee(self, &func);
        }
        if let Some(args) = node.field(args_field) {
            dialect.walk_call_args(self, &args);
        }
        self.tb.exit(mark);
    }

    pub(crate) fn walk_labeled_arg<D: CstNormalizeDialect>(
        &mut self,
        dialect: &mut D,
        label: Option<&str>,
        value: Option<&CstNode<'_>>,
    ) {
        let arg = self.tb.enter(AstKind::Arg);
        if let Some(lbl) = label {
            self.tb.symbol(NameSpace::Label, lbl);
        }
        if let Some(val) = value {
            self.walk(dialect, val);
        }
        self.tb.exit(arg);
    }

    pub(crate) fn emit_shorthand_arg(&mut self, name: &str) {
        let arg = self.tb.enter(AstKind::Arg);
        self.tb.symbol(NameSpace::Label, name);
        self.tb.symbol(NameSpace::Plain, name);
        self.tb.exit(arg);
    }

    pub(crate) fn emit_leaf_fallback(&mut self, node: &CstNode<'_>) {
        let text = node.text();
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            self.tb.exact(trimmed);
        }
    }
}

pub(crate) fn collect_leaf_idents(node: &CstNode<'_>, ident_kind: &str, out: &mut Vec<String>) {
    if node.is_leaf() {
        if node.kind().as_ref() == ident_kind {
            out.push(node.text().into_owned());
        }
        return;
    }
    for child in node.children() {
        collect_leaf_idents(&child, ident_kind, out);
    }
}

pub(crate) fn classify_file_role(
    relative_path: &Path,
    integration_dirs: &[&str],
    unit_test_suffixes: &[&str],
    lib_roots: &[&str],
    bin_entries: &[&str],
) -> FileRole {
    let first = relative_path
        .components()
        .next()
        .and_then(|c| c.as_os_str().to_str());
    if first.is_some_and(|f| integration_dirs.contains(&f)) {
        return FileRole::IntegrationTest;
    }
    let Some(name) = relative_path.file_name().and_then(|n| n.to_str()) else {
        return FileRole::Module;
    };
    if unit_test_suffixes.iter().any(|s| name.ends_with(s)) {
        FileRole::UnitTest
    } else if lib_roots.contains(&name) {
        FileRole::LibraryRoot
    } else if bin_entries.contains(&name) {
        FileRole::BinaryEntrypoint
    } else {
        FileRole::Module
    }
}

/// Type or call origin inferred from an initializer expression across frontends.
#[derive(Default)]
pub(crate) struct ExprOrigin {
    ty: Option<TypeRef>,
    receiver: Option<CallReceiver>,
    callee: Option<String>,
    call_kind: Option<CallKind>,
    call_args: Option<Vec<crate::ast::item::CallArg>>,
}

impl ExprOrigin {
    pub(crate) fn of_type(ty: Option<TypeRef>) -> Self {
        Self {
            ty,
            ..Self::default()
        }
    }

    pub(crate) fn of_call(
        receiver: Option<CallReceiver>,
        callee: String,
        call_kind: CallKind,
    ) -> Self {
        Self {
            receiver,
            callee: Some(callee),
            call_kind: Some(call_kind),
            ..Self::default()
        }
    }

    pub(crate) fn with_call_args(mut self, args: Option<Vec<crate::ast::item::CallArg>>) -> Self {
        self.call_args = args;
        self
    }

    pub(crate) fn into_type(self) -> Option<TypeRef> {
        self.ty
    }

    pub(crate) fn into_call_receiver(self) -> Option<CallReceiver> {
        match self.ty {
            Some(TypeRef::SelfType) => Some(CallReceiver::SelfType),
            Some(TypeRef::Named(name)) => Some(CallReceiver::Named(name)),
            None => self.callee.map(|callee| {
                CallReceiver::call_result(
                    self.receiver,
                    callee,
                    self.call_kind.unwrap_or(CallKind::Free),
                    self.call_args,
                )
            }),
        }
    }

    pub(crate) fn into_local_binding(self, name: String) -> Option<LocalBinding> {
        (self.ty.is_some() || self.callee.is_some()).then_some(LocalBinding {
            name,
            type_name: self.ty,
            init_receiver: self.receiver,
            init_callee: self.callee,
            init_call_kind: self.call_kind,
            init_args: self.call_args,
        })
    }
}
