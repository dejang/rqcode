use rqcode::ast::codebase::Codebase;
use rqcode::ast::{FileAst, SyntaxTree};
use rqcode::config::Config;
use rqcode::diagnostic::Diagnostic;
use rqcode::lang::LanguageFrontend;
use rqcode::lang::rust::{RustFrontend, rust_language_spec};
use rqcode::lang::swift::{SwiftFrontend, swift_language_spec};
use rqcode::lang::typescript::{TypeScriptFrontend, typescript_language_spec};
use rqcode::rules::Rule;
use rqcode::rules::cohesion::{CohesionRule, CohesionRuleId};
use std::path::Path;

fn build_rust(files: &[(&str, &str)]) -> Codebase {
    let fe = RustFrontend::new();
    let mut trees = Vec::new();
    let mut asts = Vec::new();
    for &(rel, src) in files {
        let tree = SyntaxTree::parse(rel, rel, rust_language_spec(), src);
        let ast = fe.extract(&tree, Path::new("."));
        trees.push(tree);
        asts.push(ast);
    }
    fe.resolve_workspace(None, &mut asts);
    Codebase::build(trees, asts)
}

fn build_ts(files: &[(&str, &str)]) -> Codebase {
    let fe = TypeScriptFrontend::new();
    let mut trees = Vec::new();
    let mut asts: Vec<FileAst> = Vec::new();
    for &(rel, src) in files {
        let tree = SyntaxTree::parse(rel, rel, typescript_language_spec(), src);
        let ast = fe.extract(&tree, Path::new("."));
        trees.push(tree);
        asts.push(ast);
    }
    Codebase::build(trees, asts)
}

fn build_swift(files: &[(&str, &str)]) -> Codebase {
    let fe = SwiftFrontend::new();
    let mut trees = Vec::new();
    let mut asts: Vec<FileAst> = Vec::new();
    for &(rel, src) in files {
        let tree = SyntaxTree::parse(rel, rel, swift_language_spec(), src);
        let ast = fe.extract(&tree, Path::new("."));
        trees.push(tree);
        asts.push(ast);
    }
    Codebase::build(trees, asts)
}

fn single_use_diags(cb: &Codebase, config: &Config) -> Vec<Diagnostic> {
    CohesionRule
        .check(cb, config)
        .into_iter()
        .filter(|d| d.rule_id() == CohesionRuleId::SingleUsePrivateHelper.as_str())
        .collect()
}

#[test]
fn rust_single_use_private_helper_core_detection_and_exemptions() {
    let cb = build_rust(&[(
        "src/lib.rs",
        r#"
// Flagged: single call site in one production function.
fn format_once(x: i32) -> i32 {
    x + 1
}

// Spared: called twice in the same function.
fn used_twice_same_fn(x: i32) -> i32 {
    x * 2
}

// Spared: called from two distinct functions.
fn used_in_two_fns(x: i32) -> i32 {
    x + 10
}

// Spared: recursive helper.
fn factorial(n: u32) -> u32 {
    if n <= 1 { 1 } else { n * factorial(n - 1) }
}

// Spared: called once AND also passed as a callback in the same caller.
fn double_val(x: i32) -> i32 {
    x * 2
}

// Spared: called once in `entry` AND passed as a callback in `other`.
fn triple_val(x: i32) -> i32 {
    x * 3
}

// Spared: extern ABI function.
extern "C" fn c_callback(x: i32) -> i32 {
    x
}

// Spared: cfg-duplicated platform helpers with the same name.
#[cfg(unix)]
fn platform_step(x: i32) -> i32 {
    x + 1
}

#[cfg(windows)]
fn platform_step(x: i32) -> i32 {
    x + 2
}

// Spared: referenced by a top-level item.
fn table_entry(x: i32) -> i32 {
    x - 1
}
const ENTRY_FN: fn(i32) -> i32 = table_entry;

// Spared: inline suppression.
// rqcode:allow(single-use-private-helper)
fn suppressed_helper(x: i32) -> i32 {
    x + 99
}

// Spared: only called by a test.
fn test_only_helper(x: i32) -> i32 {
    x + 5
}

pub fn entry(items: &[i32]) -> i32 {
    let a = format_once(1);
    let b = used_twice_same_fn(2) + used_twice_same_fn(3);
    let c = used_in_two_fns(4);
    let d = factorial(5) as i32;
    let e = double_val(1) + items.iter().copied().map(double_val).sum::<i32>();
    let f = triple_val(1);
    let g = c_callback(1);
    let h = platform_step(1);
    let i = table_entry(1) + ENTRY_FN(2);
    let j = suppressed_helper(1);
    a + b + c + d + e + f + g + h + i + j
}

pub fn other(items: &[i32]) -> i32 {
    used_in_two_fns(9) + items.iter().copied().map(triple_val).sum::<i32>()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn helper_inside_test_mod(x: i32) -> i32 {
        x + 1
    }

    #[test]
    fn exercises_test_helpers() {
        assert_eq!(test_only_helper(1), 6);
        assert_eq!(helper_inside_test_mod(1), 2);
    }
}
"#,
    )]);

    let diags = single_use_diags(&cb, &Config::default());
    assert_eq!(
        diags.len(),
        1,
        "expected only `format_once` to be flagged, got: {diags:#?}"
    );
    assert!(
        diags[0].message().contains("format_once"),
        "expected diagnostic for `format_once`, got: {}",
        diags[0].message()
    );
    let has_entry_related = diags[0]
        .related()
        .iter()
        .any(|rel| rel.label().contains("entry") && rel.span().file() == Path::new("src/lib.rs"));
    assert!(
        has_entry_related,
        "expected related span pointing to caller `entry`, got: {:?}",
        diags[0].related()
    );
}

#[test]
fn rust_single_use_respects_opaque_surface_and_child_modules() {
    // Opaque surface (macro-expanded module tree) conservatively spares helpers.
    let opaque_cb = build_rust(&[(
        "src/lib.rs",
        r"
cfg_rt! {
    mod hidden;
}
fn maybe_used_in_hidden(x: i32) -> i32 { x + 1 }
pub fn entry() -> i32 { maybe_used_in_hidden(1) }
",
    )]);
    assert!(
        single_use_diags(&opaque_cb, &Config::default()).is_empty(),
        "opaque-surface file should spare private helpers"
    );

    // Unloaded external `mod missing;` conservatively spares helpers in parent file.
    let missing_mod_cb = build_rust(&[(
        "src/lib.rs",
        r"
mod missing;
fn maybe_used_in_missing(x: i32) -> i32 { x + 1 }
pub fn entry() -> i32 { maybe_used_in_missing(1) }
",
    )]);
    assert!(
        single_use_diags(&missing_mod_cb, &Config::default()).is_empty(),
        "file with unloaded child module should spare private helpers"
    );

    // Loaded child module: helper called once from child is flagged; helper called
    // from both parent and child is spared.
    let loaded_child_cb = build_rust(&[
        (
            "src/lib.rs",
            r"
mod child;
fn only_child_uses(x: i32) -> i32 { x + 1 }
fn parent_and_child_use(x: i32) -> i32 { x + 2 }
pub fn parent_entry() -> i32 {
    parent_and_child_use(1) + child::run()
}
",
        ),
        (
            "src/child.rs",
            r"
pub(crate) fn run() -> i32 {
    super::only_child_uses(1) + super::parent_and_child_use(2)
}
",
        ),
    ]);
    let diags = single_use_diags(&loaded_child_cb, &Config::default());
    assert_eq!(
        diags.len(),
        1,
        "expected only `only_child_uses` to be flagged, got: {diags:#?}"
    );
    assert!(diags[0].message().contains("only_child_uses"));
}

#[test]
fn single_use_config_and_legacy_ast_grep_disable_toggles() {
    let cb = build_rust(&[(
        "src/lib.rs",
        r"
fn once_only(x: i32) -> i32 { x + 1 }
pub fn entry() -> i32 { once_only(1) }
",
    )]);

    assert_eq!(single_use_diags(&cb, &Config::default()).len(), 1);

    let via_cohesion_toml: Config =
        toml::from_str("[cohesion]\nflag_single_use_private_helper = false\n")
            .expect("parse flattened cohesion toggle");
    assert!(
        single_use_diags(&cb, &via_cohesion_toml).is_empty(),
        "cohesion.flag_single_use_private_helper = false must disable rule"
    );

    let mut via_legacy_cfg = Config::default();
    via_legacy_cfg
        .ast_grep
        .disabled_rules
        .push(String::from("single-use-private-helper"));
    assert!(
        single_use_diags(&cb, &via_legacy_cfg).is_empty(),
        "legacy ast_grep.disabled_rules entry must continue disabling rule"
    );
}

#[test]
fn typescript_single_use_private_helper_detection_and_exemptions() {
    let cb = build_ts(&[(
        "src/utils.ts",
        r"
// Flagged: non-exported helper called once.
function formatOnce(x: number): number {
  return x + 1;
}

// Spared: directly exported.
export function exportedHelper(x: number): number {
  return x + 2;
}

// Spared: re-exported via named export list.
function reExportedHelper(x: number): number {
  return x + 3;
}
export { reExportedHelper };

// Spared: called twice.
function calledTwice(x: number): number {
  return x * 2;
}

// Spared: called once AND passed as callback in same function.
function mapAndCall(x: number): number {
  return x + 10;
}

export function run(items: number[]): number {
  const a = formatOnce(1);
  const b = exportedHelper(1);
  const c = reExportedHelper(1);
  const d = calledTwice(1) + calledTwice(2);
  const e = mapAndCall(1) + items.map(mapAndCall).length;
  return a + b + c + d + e;
}
",
    )]);

    let diags = single_use_diags(&cb, &Config::default());
    assert_eq!(
        diags.len(),
        1,
        "expected only `formatOnce` to be flagged in TS, got: {diags:#?}"
    );
    assert!(
        diags[0].message().contains("formatOnce"),
        "expected diagnostic for `formatOnce`, got: {}",
        diags[0].message()
    );
}

#[test]
fn swift_single_use_private_helper_detection_file_isolation_and_exemptions() {
    let cb = build_swift(&[
        (
            "Sources/App/First.swift",
            r#"
private func formatOnce(_ x: Int) -> Int {
    return x + 1
}

fileprivate func filePrivateOnce(_ x: Int) -> Int {
    return x + 2
}

// Default internal visibility is module-visible and must be spared.
func internalHelper(_ x: Int) -> Int {
    return x + 3
}

// @_cdecl exposes C ABI and must be spared.
@_cdecl("c_helper")
private func cExportedHelper(_ x: Int) -> Int {
    return x + 4
}

// Called once AND passed as a closure value must be spared.
private func mapAndCall(_ x: Int) -> Int {
    return x * 2
}

public func runFirst(_ items: [Int]) -> Int {
    let a = formatOnce(1)
    let b = filePrivateOnce(1)
    let c = internalHelper(1)
    let d = cExportedHelper(1)
    let e = mapAndCall(1) + items.map(mapAndCall).count
    return a + b + c + d + e
}
"#,
        ),
        (
            "Sources/App/Second.swift",
            r"
// Same name `formatOnce` in a sibling Swift file of the same module must be
// analyzed independently without suppressing either file.
private func formatOnce(_ x: Int) -> Int {
    return x + 10
}

public func runSecond() -> Int {
    return formatOnce(2)
}
",
        ),
    ]);

    let diags = single_use_diags(&cb, &Config::default());
    assert_eq!(
        diags.len(),
        3,
        "expected 3 Swift single-use diagnostics (First::formatOnce, First::filePrivateOnce, Second::formatOnce), got: {diags:#?}"
    );
    assert!(diags.iter().any(|d| {
        d.span().file() == Path::new("Sources/App/First.swift")
            && d.message().contains("formatOnce")
    }));
    assert!(diags.iter().any(|d| {
        d.span().file() == Path::new("Sources/App/First.swift")
            && d.message().contains("filePrivateOnce")
    }));
    assert!(diags.iter().any(|d| {
        d.span().file() == Path::new("Sources/App/Second.swift")
            && d.message().contains("formatOnce")
    }));
}
