mod behavior;
mod coupling;
mod imports;

pub use self::behavior::{
    AssertionOutcome, BoundaryClass, FiniteFloat, FunctionBehaviorFacts, NumericValue,
};
pub use self::coupling::{
    AssertionSummary, EncapsulationEscape, FunctionCouplingFacts, ModuleMock, ReprAssertion,
    SpySite, TestHookSite,
};
pub use self::imports::{
    ExportDecl, ExportOrigin, ImportDecl, ImportKind, ImportOrigin, ImportTargetScope, ModuleDecl,
};

use crate::ast::ModulePath;
use crate::ast::similarity::NormalizedTree;
use crate::diagnostic::Span;

/// Language-agnostic reference to a type in declarations and expressions.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TypeRef {
    /// The enclosing owner type (e.g., Rust `Self`, TypeScript polymorphic `this`).
    SelfType,
    /// A named or module-qualified type (e.g., `Order`, `models::Order`).
    Named(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Visibility {
    Public,
    /// Package-, crate-, or hierarchy-internal visibility (e.g., Rust `pub(crate)`/`pub(super)`, TS `protected`).
    Internal,
    Private,
}

impl Visibility {
    #[must_use]
    pub fn is_externally_visible(self) -> bool {
        matches!(self, Self::Public | Self::Internal)
    }
}

/// Whether a declaration is exported as the module's default export or a standard binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ExportBinding {
    #[default]
    Standard,
    Default,
}

impl ExportBinding {
    #[must_use]
    pub const fn is_default(self) -> bool {
        matches!(self, Self::Default)
    }

    #[must_use]
    pub const fn from_is_default(is_default: bool) -> Self {
        if is_default {
            Self::Default
        } else {
            Self::Standard
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TypeKind {
    Struct,
    Enum,
    Class,
    Interface,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParamAccess {
    SharedRef,
    MutableRef,
    Owned,
    Unknown,
}

impl ParamAccess {
    #[must_use]
    pub fn is_mutable(self) -> bool {
        matches!(self, Self::MutableRef)
    }
}

/// Conditional compilation guard applied to a declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ConditionalGuard {
    #[default]
    None,
    /// Declaration is gated behind a debug/non-release conditional compilation block.
    DebugOnly,
}

/// Whether a nominal class type is explicitly designed for external subclassing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SubclassPolicy {
    #[default]
    Closed,
    /// Explicitly extensible base class (e.g., abstract or open class).
    Open,
}

/// Semantic role of an interface implementation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum InterfaceImplRole {
    #[default]
    Normal,
    /// Explicit custom debug/internal representation formatting implementation.
    CustomDebugRepr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldDecl {
    pub name: String,
    pub type_name: Option<TypeRef>,
    pub visibility: Visibility,
    pub explicit_visibility: bool,
    pub is_mut_ref: bool,
    pub conditional_guard: ConditionalGuard,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeDecl {
    pub name: String,
    pub kind: TypeKind,
    pub visibility: Visibility,
    pub in_test_module: bool,
    pub export_binding: ExportBinding,
    /// Whether generated/compiler-synthesized code (e.g., serialization or structural equality)
    /// implicitly reads all fields of this type.
    pub has_implicit_field_readers: bool,
    /// Whether this nominal record type has >= 1 declared instance field and every declared
    /// instance field is immutable/read-only (orthogonal to `has_implicit_field_readers`).
    pub is_immutable_record: bool,
    pub subclass_policy: SubclassPolicy,
    pub base_types: Vec<TypeRef>,
    pub fields: Vec<FieldDecl>,
    /// Type-level annotations, attributes, or decorators (e.g., derives, class decorators).
    pub annotations: Vec<String>,
    pub span: Span,
}

impl TypeDecl {
    #[must_use]
    pub fn is_stateful_type(&self) -> bool {
        matches!(self.kind, TypeKind::Struct | TypeKind::Class) && !self.fields.is_empty()
    }

    #[must_use]
    pub fn exposed_field_count(&self) -> usize {
        self.fields
            .iter()
            .filter(|f| f.visibility.is_externally_visible())
            .count()
    }

    #[must_use]
    pub fn has_annotation(&self, name: &str) -> bool {
        self.annotations.iter().any(|a| a == name)
    }
}

/// Records that `target_type` implements `interface_name` (e.g., trait impl, `implements`, protocol conformance).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceImpl {
    pub interface_name: TypeRef,
    pub target_type: TypeRef,
    pub module_path: Option<ModulePath>,
    pub in_test_module: bool,
    pub role: InterfaceImplRole,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamDecl {
    pub name: String,
    pub type_name: Option<TypeRef>,
    pub access: ParamAccess,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldAccess {
    pub receiver_param: String,
    pub receiver_is_self: bool,
    pub receiver_type: Option<TypeRef>,
    pub field_name: String,
    pub is_read: bool,
    pub is_write: bool,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CallKind {
    Free,
    Method,
    Scoped,
    /// Call explicitly targeting a free function in the caller's logical module (e.g., Rust `super::f()` in `mod tests`).
    SameModule,
}

/// Receiver of a call expression in the language-agnostic IR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallReceiver {
    /// Current instance receiver (e.g., Rust `self.m()`, JS/TS/Java `this.m()`).
    SelfInstance,
    /// Enclosing owner type (e.g., Rust `Self::f()`, Python `cls.f()`).
    SelfType,
    /// Named local variable, parameter, module, or type (`order.total()`, `Order::new()`).
    Named(String),
    /// Frontend-resolved canonical module path (e.g., TS namespace import or dynamic `import()`).
    Module(ModulePath),
    /// Flattened, non-empty field-access chain rooted at `base` (construct via [`Self::field_path`]).
    FieldPath {
        base: Box<Self>,
        fields: Vec<String>,
    },
    /// Return value of an intermediate call expression in a fluent chain
    /// (e.g., `Builder::new().with_x().run()`, `new Builder().withX().verify()`).
    CallResult {
        receiver: Option<Box<Self>>,
        callee: String,
        kind: CallKind,
    },
}

impl CallReceiver {
    /// Construct a flattened field-access path receiver; returns `base` unchanged when `fields` is empty.
    #[must_use]
    pub fn field_path(base: Self, fields: Vec<String>) -> Self {
        if fields.is_empty() {
            return base;
        }
        match base {
            Self::FieldPath {
                base: inner_base,
                fields: mut inner_fields,
            } => {
                inner_fields.extend(fields);
                Self::FieldPath {
                    base: inner_base,
                    fields: inner_fields,
                }
            }
            other => Self::FieldPath {
                base: Box::new(other),
                fields,
            },
        }
    }

    /// Construct a call-result receiver representing an intermediate call in a chain.
    #[must_use]
    pub fn call_result(receiver: Option<Self>, callee: String, kind: CallKind) -> Self {
        Self::CallResult {
            receiver: receiver.map(Box::new),
            callee,
            kind,
        }
    }

    /// Returns the root named identifier or path if this receiver is rooted at [`Self::Named`].
    #[must_use]
    pub fn root_named(&self) -> Option<&str> {
        match self {
            Self::Named(name) => Some(name.as_str()),
            Self::FieldPath { base, .. } => base.root_named(),
            Self::CallResult { receiver, .. } => receiver.as_deref().and_then(Self::root_named),
            Self::SelfInstance | Self::SelfType | Self::Module(_) => None,
        }
    }

    /// Whether this receiver is rooted at `self` or `Self` (directly or via owned fields).
    #[must_use]
    pub fn is_self_rooted(&self) -> bool {
        match self {
            Self::SelfInstance | Self::SelfType => true,
            Self::FieldPath { base, .. } => base.is_self_rooted(),
            Self::CallResult { .. } | Self::Named(_) | Self::Module(_) => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallSite {
    pub kind: CallKind,
    pub callee: String,
    pub receiver: Option<CallReceiver>,
    pub arg_receivers: Vec<Option<CallReceiver>>,
    pub is_assertion: bool,
    pub span: Span,
}

impl CallSite {
    /// Whether this call targets the enclosing owner type or current instance.
    #[must_use]
    pub const fn targets_self_owner(&self) -> bool {
        matches!(
            self.receiver,
            Some(CallReceiver::SelfInstance | CallReceiver::SelfType)
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalBinding {
    pub name: String,
    pub type_name: Option<TypeRef>,
    pub init_receiver: Option<CallReceiver>,
    pub init_callee: Option<String>,
    pub init_call_kind: Option<CallKind>,
}

impl LocalBinding {
    #[must_use]
    pub const fn typed(name: String, type_name: Option<TypeRef>) -> Self {
        Self {
            name,
            type_name,
            init_receiver: None,
            init_callee: None,
            init_call_kind: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldInit {
    pub type_name: TypeRef,
    pub field_name: String,
    pub span: Span,
}

/// Calling convention / ABI boundary for a function declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FunctionAbi {
    #[default]
    Native,
    /// Explicit foreign-ABI boundary declaration (e.g., `extern "C"`, `@_cdecl`).
    Extern,
}

/// Semantic role of a function/method within a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FunctionRole {
    /// Regular production function or method.
    #[default]
    Production,
    /// Runtime entrypoint (e.g., `fn main`) exempt from unused/test-only API checks.
    Entrypoint,
    /// Executable test case (`#[test]`, `it(...)`, `test(...)`).
    Test,
    /// Non-test helper defined inside a test module or unit-test file.
    TestHelper,
}

impl FunctionRole {
    #[must_use]
    pub const fn is_test(self) -> bool {
        matches!(self, Self::Test)
    }

    #[must_use]
    pub const fn is_test_code(self) -> bool {
        matches!(self, Self::Test | Self::TestHelper)
    }

    #[must_use]
    pub const fn is_entrypoint(self) -> bool {
        matches!(self, Self::Entrypoint)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionDecl {
    pub name: String,
    pub owner_type: Option<String>,
    pub is_interface_impl: bool,
    pub interface_name: Option<TypeRef>,
    pub self_receiver: Option<ParamAccess>,
    pub visibility: Visibility,
    pub explicit_visibility: bool,
    pub export_binding: ExportBinding,
    /// Language-defined lifecycle hook (e.g., TypeScript `constructor`, Swift `init`/`deinit`).
    pub is_lifecycle: bool,
    pub abi: FunctionAbi,
    pub role: FunctionRole,
    pub conditional_guard: ConditionalGuard,
    pub params: Vec<ParamDecl>,
    pub return_type: Option<TypeRef>,
    pub body_tree: NormalizedTree,
    pub field_accesses: Vec<FieldAccess>,
    pub calls: Vec<CallSite>,
    pub constructed_types: Vec<TypeRef>,
    pub local_bindings: Vec<LocalBinding>,
    pub field_inits: Vec<FieldInit>,
    pub referenced_idents: Vec<String>,
    /// Sorted, deduplicated subset of `referenced_idents` that appeared two or more times in the body.
    pub repeated_referenced_idents: Vec<String>,
    pub scoped_ident_refs: Vec<String>,
    pub coupling: FunctionCouplingFacts,
    pub behavior: FunctionBehaviorFacts,
    pub span: Span,
}

impl FunctionDecl {
    #[must_use]
    pub fn is_free_function(&self) -> bool {
        self.owner_type.is_none()
    }

    #[must_use]
    pub fn is_inherent_method(&self) -> bool {
        self.owner_type.is_some() && !self.is_interface_impl
    }

    #[must_use]
    pub fn has_self_receiver(&self) -> bool {
        self.self_receiver.is_some()
    }

    #[must_use]
    pub const fn is_extern_abi(&self) -> bool {
        matches!(self.abi, FunctionAbi::Extern)
    }

    #[must_use]
    pub const fn with_conditional_guard(mut self, guard: ConditionalGuard) -> Self {
        self.conditional_guard = guard;
        self
    }

    #[must_use]
    pub const fn with_extern_abi(mut self, is_extern_abi: bool) -> Self {
        self.abi = if is_extern_abi {
            FunctionAbi::Extern
        } else {
            FunctionAbi::Native
        };
        self
    }

    #[must_use]
    pub fn returns_self_type(&self) -> bool {
        matches!(self.return_type.as_ref(), Some(TypeRef::SelfType))
            || matches!(
                (&self.owner_type, &self.return_type),
                (Some(owner), Some(TypeRef::Named(ret))) if owner == ret
            )
    }

    #[must_use]
    pub fn display_name_with_sep(&self, sep: &str) -> String {
        match &self.owner_type {
            Some(owner) => format!("{owner}{sep}{}", self.name),
            None => self.name.clone(),
        }
    }

    #[must_use]
    pub fn distinct_callees(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self.calls.iter().map(|c| c.callee.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        names
    }
}

/// Inline suppression directive parsed from source comments, e.g. `// rqcode:allow(rule-id)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suppression {
    rule_id: String,
    line: usize,
    file_level: bool,
}

impl Suppression {
    pub fn line_level(rule_id: impl Into<String>, line: usize) -> Self {
        Self {
            rule_id: rule_id.into(),
            line,
            file_level: false,
        }
    }

    pub fn file_level(rule_id: impl Into<String>) -> Self {
        Self {
            rule_id: rule_id.into(),
            line: 1,
            file_level: true,
        }
    }

    #[must_use]
    pub fn matches(&self, rule_id: &str, target_line: usize) -> bool {
        let rule_matches = self.rule_id == "*" || self.rule_id == rule_id;
        if !rule_matches {
            return false;
        }
        if self.file_level {
            return true;
        }
        // Applies to the same line or the immediately following line.
        self.line == target_line || self.line + 1 == target_line
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suppression_matches_same_line_next_line_and_wildcard() {
        let next_line = Suppression::line_level("duplicate-function", 10);
        assert!(next_line.matches("duplicate-function", 10));
        assert!(next_line.matches("duplicate-function", 11));
        assert!(!next_line.matches("duplicate-function", 12));
        assert!(!next_line.matches("scattered-concept", 11));

        let file_wild = Suppression::file_level("*");
        assert!(file_wild.matches("any-rule", 200));
    }

    #[test]
    fn type_decl_identifies_stateful_exposed_fields() {
        let mk_field = |name: &str,
                        visibility: Visibility,
                        explicit_visibility: bool,
                        line: usize| FieldDecl {
            name: name.to_string(),
            type_name: Some(TypeRef::Named("u64".to_string())),
            visibility,
            explicit_visibility,
            is_mut_ref: false,
            conditional_guard: ConditionalGuard::None,
            span: Span::new("src/order.rs", line, 5, line, 19),
        };
        let ty = TypeDecl {
            name: "Order".to_string(),
            kind: TypeKind::Struct,
            visibility: Visibility::Public,
            in_test_module: false,
            export_binding: ExportBinding::Standard,
            has_implicit_field_readers: false,
            is_immutable_record: false,
            subclass_policy: SubclassPolicy::Closed,
            base_types: Vec::new(),
            fields: vec![
                mk_field("total", Visibility::Public, true, 2),
                mk_field("id", Visibility::Private, false, 3),
            ],
            annotations: vec!["Debug".to_string()],
            span: Span::new("src/order.rs", 1, 1, 4, 2),
        };

        assert!(ty.is_stateful_type());
        assert_eq!(ty.exposed_field_count(), 1);
        assert!(ty.has_annotation("Debug"));
    }
}
