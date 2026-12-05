use crate::ast::item::{
    CallKind, CallReceiver, CallSite, ConditionalGuard, ExportBinding, FieldAccess, FieldInit,
    FunctionAbi, FunctionBehaviorFacts, FunctionCouplingFacts, FunctionDecl, FunctionRole,
    LocalBinding, MemberKind, NumericValue, ParamAccess, ParamDecl, TypeRef, Visibility,
};
use crate::ast::similarity::NormalizedTree;
use crate::ast::{LanguageSpec, SyntaxTree};
use crate::diagnostic::Span;
use ast_grep_core::Node;
use ast_grep_core::tree_sitter::StrDoc;

pub(crate) type CstNode<'a> = Node<'a, StrDoc<LanguageSpec>>;

pub(crate) fn is_comment_kind(kind: &str) -> bool {
    kind == "comment" || kind.ends_with("_comment")
}

pub(crate) fn unwrap_parenthesized<'a>(mut node: CstNode<'a>, paren_kind: &str) -> CstNode<'a> {
    while node.kind() == paren_kind {
        let Some(inner) = node
            .children()
            .find(|c| c.is_named() && !is_comment_kind(c.kind().as_ref()))
        else {
            break;
        };
        node = inner;
    }
    node
}

fn strip_raw_delimited<'a>(after_hashes: &'a str, hashes: usize, delim: &str) -> Option<&'a str> {
    let inner = after_hashes.strip_prefix(delim)?;
    let dlen = delim.len();
    let bytes = inner.as_bytes();
    if bytes.len() < dlen + hashes {
        return None;
    }
    let tail_start = bytes.len() - hashes;
    if bytes[tail_start..].iter().all(|&b| b == b'#')
        && &bytes[tail_start - dlen..tail_start] == delim.as_bytes()
    {
        return Some(&inner[..tail_start - dlen]);
    }
    None
}

fn strip_multiline_indent(inner: &str) -> String {
    let Some(after_lead) = inner
        .strip_prefix("\r\n")
        .or_else(|| inner.strip_prefix('\n'))
    else {
        return inner.to_string();
    };
    let Some(last_nl) = after_lead.rfind('\n') else {
        return after_lead.to_string();
    };
    let closing_indent = &after_lead[last_nl + 1..];
    if !closing_indent.bytes().all(|b| matches!(b, b' ' | b'\t')) {
        return after_lead.to_string();
    }
    let body_end = if last_nl > 0 && after_lead.as_bytes()[last_nl - 1] == b'\r' {
        last_nl - 1
    } else {
        last_nl
    };
    let body = &after_lead[..body_end];
    body.split('\n')
        .map(|line| {
            let line = line.strip_suffix('\r').unwrap_or(line);
            if closing_indent.is_empty() {
                line
            } else {
                line.strip_prefix(closing_indent).unwrap_or(line)
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn decode_escapes(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut chars = body.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\'
            && let Some(next) = chars.next()
        {
            match next {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                '0' => out.push('\0'),
                '\\' => out.push('\\'),
                '"' => out.push('"'),
                '\'' => out.push('\''),
                '`' => out.push('`'),
                '$' => out.push('$'),
                other => {
                    out.push('\\');
                    out.push(other);
                }
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Strip surrounding quotes (including Rust/Swift raw strings and triple-quoted strings) and
/// decode basic backslash escapes so string literals can be compared consistently.
pub(crate) fn unquote_string_literal(raw: &str) -> String {
    let trimmed = raw.trim();
    let trimmed = trimmed
        .strip_prefix("br")
        .or_else(|| trimmed.strip_prefix("cr"))
        .filter(|rest| rest.starts_with('#') || rest.starts_with('"'))
        .map(|_| &trimmed[1..])
        .or_else(|| {
            trimmed
                .strip_prefix('b')
                .or_else(|| trimmed.strip_prefix('c'))
                .filter(|rest| rest.starts_with('"'))
        })
        .unwrap_or(trimmed);
    if let Some(rest) = trimmed.strip_prefix('r')
        && rest.starts_with('#')
    {
        let hashes = rest.bytes().take_while(|&b| b == b'#').count();
        if let Some(inner) = strip_raw_delimited(&rest[hashes..], hashes, "\"") {
            return inner.replace("\r\n", "\n");
        }
    }
    if let Some(inner) = trimmed
        .strip_prefix("r\"")
        .and_then(|s| s.strip_suffix('"'))
    {
        return inner.replace("\r\n", "\n");
    }
    if trimmed.starts_with('#') {
        let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
        let after = &trimmed[hashes..];
        if let Some(inner) = strip_raw_delimited(after, hashes, "\"\"\"")
            && (inner.starts_with('\n') || inner.starts_with("\r\n"))
        {
            return strip_multiline_indent(inner);
        }
        if let Some(inner) = strip_raw_delimited(after, hashes, "\"") {
            return inner.replace("\r\n", "\n");
        }
    }
    if let Some(inner) = trimmed
        .strip_prefix("\"\"\"")
        .and_then(|s| s.strip_suffix("\"\"\""))
    {
        let unindented = strip_multiline_indent(inner);
        return decode_escapes(&unindented);
    }
    let body = trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| {
            trimmed
                .strip_prefix('\'')
                .and_then(|s| s.strip_suffix('\''))
        })
        .or_else(|| trimmed.strip_prefix('`').and_then(|s| s.strip_suffix('`')))
        .unwrap_or(trimmed);

    if body.contains("\r\n") {
        decode_escapes(&body.replace("\r\n", "\n"))
    } else {
        decode_escapes(body)
    }
}

/// Parse a numeric literal using frontend-supplied type suffix lists into an exact [`NumericValue`].
pub(crate) fn parse_numeric_literal(
    raw: &str,
    negated: bool,
    int_suffixes: &[&str],
    float_suffixes: &[&str],
) -> Option<NumericValue> {
    let cleaned: String = raw.trim().chars().filter(|&c| c != '_').collect();
    let (sign_neg, unsigned) = if let Some(rest) = cleaned.strip_prefix('-') {
        (!negated, rest)
    } else if let Some(rest) = cleaned.strip_prefix('+') {
        (negated, rest)
    } else {
        (negated, cleaned.as_str())
    };
    let (radix, digits) = if let Some(rest) = unsigned
        .strip_prefix("0x")
        .or_else(|| unsigned.strip_prefix("0X"))
    {
        (16, rest)
    } else if let Some(rest) = unsigned
        .strip_prefix("0b")
        .or_else(|| unsigned.strip_prefix("0B"))
    {
        (2, rest)
    } else if let Some(rest) = unsigned
        .strip_prefix("0o")
        .or_else(|| unsigned.strip_prefix("0O"))
    {
        (8, rest)
    } else {
        (10, unsigned)
    };

    let int_digits = int_suffixes
        .iter()
        .find_map(|sfx| digits.strip_suffix(sfx))
        .unwrap_or(digits);

    if let Ok(mag) = u128::from_str_radix(int_digits, radix) {
        if sign_neg {
            if let Ok(val) = i128::try_from(mag)
                && let Some(neg) = val.checked_neg()
            {
                return Some(NumericValue::from_int(neg));
            }
            if mag == (i128::MAX as u128) + 1 {
                return Some(NumericValue::from_int(i128::MIN));
            }
            #[allow(clippy::cast_precision_loss)]
            return NumericValue::from_float(-(mag as f64));
        }
        if let Ok(val) = i128::try_from(mag) {
            return Some(NumericValue::from_int(val));
        }
        #[allow(clippy::cast_precision_loss)]
        return NumericValue::from_float(mag as f64);
    }

    if radix == 10 {
        let float_digits = float_suffixes
            .iter()
            .find_map(|sfx| int_digits.strip_suffix(sfx))
            .unwrap_or(int_digits);
        if let Ok(val) = float_digits.parse::<f64>() {
            let signed = if sign_neg { -val } else { val };
            return NumericValue::from_float(signed);
        }
    }
    None
}

#[derive(Clone, Copy)]
pub(crate) struct MemberFieldSpec {
    pub(crate) target_field: &'static str,
    pub(crate) member_field: &'static str,
    pub(crate) ident_kind: &'static str,
    pub(crate) self_kind: Option<&'static str>,
    pub(crate) is_transparent: fn(&str) -> bool,
}

pub(crate) struct FunctionHeader {
    pub(crate) name: String,
    pub(crate) owner_type: Option<String>,
    pub(crate) is_interface_impl: bool,
    pub(crate) interface_name: Option<TypeRef>,
    pub(crate) self_receiver: Option<ParamAccess>,
    pub(crate) visibility: Visibility,
    pub(crate) explicit_visibility: bool,
    pub(crate) export_binding: ExportBinding,
    pub(crate) is_lifecycle: bool,
    pub(crate) role: FunctionRole,
    pub(crate) params: Vec<ParamDecl>,
    pub(crate) return_type: Option<TypeRef>,
}

#[derive(Default)]
pub(crate) struct MacroBodyFragment {
    pub(crate) field_accesses: Vec<FieldAccess>,
    pub(crate) calls: Vec<CallSite>,
    pub(crate) constructed_types: Vec<TypeRef>,
    pub(crate) field_inits: Vec<FieldInit>,
    pub(crate) scoped_ident_refs: Vec<String>,
    pub(crate) referenced_idents: Vec<String>,
    pub(crate) behavior: FunctionBehaviorFacts,
}

#[derive(Default)]
pub(crate) struct ExtractedBody {
    body_tree: NormalizedTree,
    field_accesses: Vec<FieldAccess>,
    calls: Vec<CallSite>,
    constructed_types: Vec<TypeRef>,
    local_bindings: Vec<LocalBinding>,
    field_inits: Vec<FieldInit>,
    referenced_idents: Vec<String>,
    repeated_referenced_idents: Vec<String>,
    scoped_ident_refs: Vec<String>,
    coupling: FunctionCouplingFacts,
    behavior: FunctionBehaviorFacts,
}

impl ExtractedBody {
    pub(crate) fn into_function_decl(self, header: FunctionHeader, span: Span) -> FunctionDecl {
        FunctionDecl {
            name: header.name,
            owner_type: header.owner_type,
            is_interface_impl: header.is_interface_impl,
            interface_name: header.interface_name,
            self_receiver: header.self_receiver,
            visibility: header.visibility,
            explicit_visibility: header.explicit_visibility,
            export_binding: header.export_binding,
            is_lifecycle: header.is_lifecycle,
            member_kind: MemberKind::Regular,
            extension_constrained_types: Vec::new(),
            test_container: None,
            abi: FunctionAbi::Native,
            role: header.role,
            conditional_guard: ConditionalGuard::None,
            params: header.params,
            return_type: header.return_type,
            body_tree: self.body_tree,
            field_accesses: self.field_accesses,
            calls: self.calls,
            constructed_types: self.constructed_types,
            local_bindings: self.local_bindings,
            field_inits: self.field_inits,
            referenced_idents: self.referenced_idents,
            repeated_referenced_idents: self.repeated_referenced_idents,
            scoped_ident_refs: self.scoped_ident_refs,
            coupling: self.coupling,
            behavior: self.behavior,
            span,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AccessMode {
    Read,
    Write,
    ReadWrite,
}

impl AccessMode {
    pub(crate) const fn is_read(self) -> bool {
        matches!(self, Self::Read | Self::ReadWrite)
    }

    pub(crate) const fn is_write(self) -> bool {
        matches!(self, Self::Write | Self::ReadWrite)
    }
}

#[derive(Default)]
pub(crate) struct BodyAccumulator {
    out: ExtractedBody,
}

impl BodyAccumulator {
    pub(crate) fn set_body_tree(&mut self, tree: NormalizedTree) {
        self.out.body_tree = tree;
    }

    pub(crate) const fn coupling_mut(&mut self) -> &mut FunctionCouplingFacts {
        &mut self.out.coupling
    }

    pub(crate) const fn behavior_mut(&mut self) -> &mut FunctionBehaviorFacts {
        &mut self.out.behavior
    }

    pub(crate) fn push_field_access(&mut self, access: FieldAccess) {
        self.out.field_accesses.push(access);
    }

    /// Record a direct field access when `node.field(spec.target_field)` unwraps through
    /// transparent wrappers to a plain identifier (`spec.ident_kind`) or `self`/`this`
    /// (`spec.self_kind`), and record an unresolved access for chained targets (e.g., `a.b.c`)
    /// so production field reads remain observable. Returns `Some((raw_target, direct))` where
    /// `direct` is `true` when the unwrapped receiver is a direct identifier or `self`/`this`.
    pub(crate) fn record_ident_field_access<'a>(
        &mut self,
        tree: &SyntaxTree,
        node: &CstNode<'a>,
        spec: MemberFieldSpec,
        mode: AccessMode,
        fallback_type: Option<TypeRef>,
    ) -> Option<(CstNode<'a>, bool)> {
        let raw_target = node.field(spec.target_field)?;
        let mut target = raw_target.clone();
        while (spec.is_transparent)(target.kind().as_ref()) {
            let Some(inner) = target.field("value").or_else(|| {
                target
                    .children()
                    .find(|c| c.is_named() && !is_comment_kind(c.kind().as_ref()))
            }) else {
                break;
            };
            target = inner;
        }
        let target_kind = target.kind();
        let is_self = spec.self_kind.is_some_and(|k| target_kind == k);
        let direct = is_self || target_kind == spec.ident_kind;
        if let Some(field) = node.field(spec.member_field) {
            let receiver_param = if direct && !is_self {
                target.text().into_owned()
            } else {
                String::new()
            };
            self.push_field_access(FieldAccess {
                receiver_param,
                receiver_is_self: is_self,
                receiver_type: if direct { None } else { fallback_type },
                field_name: field.text().into_owned(),
                is_read: mode.is_read(),
                is_write: mode.is_write(),
                span: tree.node_span(node),
            });
        }
        Some((raw_target, direct))
    }

    pub(crate) fn push_call(&mut self, call: CallSite) {
        self.out.calls.push(call);
    }

    pub(crate) fn push_constructed_type(&mut self, ty_ref: TypeRef) {
        self.out.constructed_types.push(ty_ref);
    }

    pub(crate) fn push_local_binding(&mut self, binding: LocalBinding) {
        self.out.local_bindings.push(binding);
    }

    pub(crate) fn push_field_init(&mut self, init: FieldInit) {
        self.out.field_inits.push(init);
    }

    pub(crate) fn push_referenced_ident(&mut self, ident: String) {
        self.out.referenced_idents.push(ident);
    }

    pub(crate) fn push_scoped_ident_ref(&mut self, ident: String) {
        self.out.scoped_ident_refs.push(ident);
    }

    pub(crate) fn record_scoped_type_call(
        &mut self,
        receiver: CallReceiver,
        constructed: Option<TypeRef>,
        callee: String,
        arg_receivers: Vec<Option<CallReceiver>>,
        span: Span,
    ) {
        if let Some(ty_ref) = constructed {
            self.push_constructed_type(ty_ref);
        }
        self.push_scoped_ident_ref(callee.clone());
        self.push_call(CallSite {
            kind: CallKind::Scoped,
            callee,
            receiver: Some(receiver),
            arg_receivers,
            args: None,
            is_assertion: false,
            span,
        });
    }

    pub(crate) fn set_last_call_args(&mut self, args: Option<Vec<crate::ast::item::CallArg>>) {
        if let Some(last) = self.out.calls.last_mut() {
            last.args = args;
        }
    }

    pub(crate) fn extend_macro_data(&mut self, fragment: MacroBodyFragment) {
        self.out.field_accesses.extend(fragment.field_accesses);
        self.out.calls.extend(fragment.calls);
        self.out
            .constructed_types
            .extend(fragment.constructed_types);
        self.out.field_inits.extend(fragment.field_inits);
        self.out
            .scoped_ident_refs
            .extend(fragment.scoped_ident_refs);
        self.out
            .referenced_idents
            .extend(fragment.referenced_idents);
        self.out.behavior.extend(fragment.behavior);
    }

    pub(crate) fn finish(mut self) -> ExtractedBody {
        self.out.constructed_types.sort_unstable();
        self.out.constructed_types.dedup();
        self.out.referenced_idents.sort_unstable();
        for pair in self.out.referenced_idents.windows(2) {
            if pair[0] == pair[1] && self.out.repeated_referenced_idents.last() != Some(&pair[0]) {
                self.out.repeated_referenced_idents.push(pair[0].clone());
            }
        }
        self.out.referenced_idents.dedup();
        self.out.scoped_ident_refs.sort_unstable();
        self.out.scoped_ident_refs.dedup();
        self.out.behavior.finish();
        self.out
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_numeric_literal, unquote_string_literal};
    use crate::ast::item::NumericValue;

    #[test]
    fn unquote_handles_multibyte_malformed_raw_and_swift_multiline() {
        assert_eq!(unquote_string_literal("r##\"é\""), "r##\"é\"");
        assert_eq!(unquote_string_literal("##\"é\""), "##\"é\"");
        assert_eq!(
            unquote_string_literal("#\"\"\"hello\"\"\"#"),
            "\"\"hello\"\""
        );
        assert_eq!(unquote_string_literal("#\"\"\"\"\"\"#"), "\"\"\"\"");
        assert_eq!(unquote_string_literal("b\"a\\\"b\""), "a\"b");
        assert_eq!(unquote_string_literal("br#\"raw\"#"), "raw");
        assert_eq!(unquote_string_literal("cr#\"cstr\"#"), "cstr");
        assert_eq!(
            unquote_string_literal("\"\"\"\r\n    a\r\n    b\r\n    \"\"\""),
            "a\nb"
        );
        assert_eq!(
            unquote_string_literal("#\"\"\"\n    hello\\nworld\n    \"\"\"#"),
            "hello\\nworld"
        );
        assert_eq!(
            unquote_string_literal("\"\"\"\n    foo\\nbar\n    baz\n    \"\"\""),
            "foo\nbar\nbaz"
        );
        assert_eq!(
            unquote_string_literal("\"\"\"\nfoo\\nbar\n\"\"\""),
            "foo\nbar"
        );
        assert_eq!(unquote_string_literal("`a\\`b\\$c`"), "a`b$c");
        assert_eq!(unquote_string_literal("\"a\r\nb\""), "a\nb");
        assert_eq!(unquote_string_literal("`a\r\nb`"), "a\nb");
        assert_eq!(unquote_string_literal("r#\"a\r\nb\"#"), "a\nb");
    }

    #[test]
    fn numeric_parser_preserves_u64_max_and_fractional_floats() {
        assert_eq!(
            parse_numeric_literal("0xFFFF_FFFF_FFFF_FFFFu64", false, &["u64"], &[]),
            Some(NumericValue::from_int(i128::from(u64::MAX)))
        );
        let expected_float = NumericValue::from_float(99.5_f64);
        assert_eq!(
            parse_numeric_literal("99.5f64", false, &[], &["f64"]),
            expected_float
        );
        assert_eq!(
            parse_numeric_literal("1_000n", true, &["n"], &[]),
            Some(NumericValue::from_int(-1000))
        );
    }
}
