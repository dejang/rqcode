use super::Visibility;
use crate::ast::ModulePath;
use crate::diagnostic::Span;

/// Semantic origin of an import declaration for external-boundary classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ImportOrigin {
    #[default]
    Project,
    /// Standard library value/collection types or test-framework utilities.
    StandardValue,
    /// Third-party package or I/O/system/network/filesystem boundary.
    ExternalBoundary,
}

/// Scope of modules targeted by an import declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ImportTargetScope {
    /// Targets only the exact resolved module (or a named submodule child).
    #[default]
    ExactModule,
    /// Targets an entire package/target namespace tree (all modules under the target root).
    ModuleTree,
}

/// Semantic kind of an import declaration across module systems.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ImportKind {
    #[default]
    Named,
    Default,
    Namespace,
    Wildcard,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportDecl {
    /// Canonical module path resolved by the language frontend for project-internal imports.
    pub resolved_module: Option<ModulePath>,
    /// Raw module specifier string from source syntax (e.g., `"@/domain/tax"`, `"#internal/beta.js"`).
    pub raw_specifier: Option<String>,
    /// Raw module path segments used as a suffix-matching fallback (e.g., integration-test imports).
    pub module_segments: Vec<String>,
    pub kind: ImportKind,
    pub target_scope: ImportTargetScope,
    pub symbol: String,
    pub alias: Option<String>,
    pub in_test_module: bool,
    /// Whether this import explicitly bypasses normal module/package visibility (e.g., `@testable import`).
    pub bypasses_visibility: bool,
    pub origin: ImportOrigin,
    pub span: Span,
}

impl ImportDecl {
    #[must_use]
    pub fn local_name(&self) -> &str {
        self.alias.as_deref().unwrap_or(&self.symbol)
    }
}

/// Submodule declaration linking a parent module to a child module (e.g., `pub mod foo;` or `mod bar;`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleDecl {
    pub name: String,
    pub visibility: Visibility,
    pub span: Span,
}

/// Semantic origin of an [`ExportDecl`] distinguishing local exports from re-exports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ExportOrigin {
    /// Local declaration or `export { localIdent }` defined in this file.
    #[default]
    Local,
    /// `export { X }` / `export default X` re-exporting an identifier matching a non-test import in this file.
    ImportedBinding,
    /// Direct re-export (`export ... from "..."`, `pub use ...`, `@_exported import ...`) targeting a frontend-resolved module path.
    DirectInternal,
    /// Direct re-export (`export ... from "..."`) targeting an unresolved external package or path alias.
    DirectExternal,
}

/// Export or re-export declaration used for cross-module and barrel resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportDecl {
    /// Target module re-exported from (if this is a re-export like `export { Foo } from './foo'` or `pub use foo::Foo`).
    pub source_module: Option<ModulePath>,
    /// Raw re-export source specifier string preserved for workspace resolution.
    pub raw_source_specifier: Option<String>,
    /// Whether this re-export targets an exact module or a full module subtree (e.g., Swift `@_exported import`).
    pub target_scope: ImportTargetScope,
    /// Original symbol name in `source_module` (empty for wildcard/namespace re-exports or default exports).
    pub symbol: String,
    /// Exported public name (defaults to `symbol`, or `alias` for `as`, `"default"` for default exports, or the namespace name for `export * as ns`).
    pub exported_name: String,
    pub is_default: bool,
    /// When `true` and `exported_name` is empty, re-exports all symbols flatly; when `exported_name` is non-empty, re-exports `source_module` as a namespace.
    pub is_wildcard: bool,
    pub visibility: Visibility,
    pub origin: ExportOrigin,
    pub span: Span,
}

impl ExportDecl {
    #[must_use]
    pub const fn is_reexport(&self) -> bool {
        !matches!(self.origin, ExportOrigin::Local)
    }
}
