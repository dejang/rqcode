use super::{CallArg, TypeRef};
use crate::ast::ModulePath;
use crate::diagnostic::Span;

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
        args: Option<Vec<CallArg>>,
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
    pub fn call_result(
        receiver: Option<Self>,
        callee: String,
        kind: CallKind,
        args: Option<Vec<CallArg>>,
    ) -> Self {
        Self::CallResult {
            receiver: receiver.map(Box::new),
            callee,
            kind,
            args,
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
    pub args: Option<Vec<CallArg>>,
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
    pub init_args: Option<Vec<CallArg>>,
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
            init_args: None,
        }
    }
}
