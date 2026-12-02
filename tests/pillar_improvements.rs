use rqcode::ast::codebase::{Codebase, EffectiveVisibility};
use rqcode::ast::{FileAst, FileRole, SyntaxTree};
use rqcode::config::Config;
use rqcode::lang::LanguageFrontend;
use rqcode::lang::rust::{RustFrontend, rust_language_spec};
use rqcode::lang::swift::{SwiftFrontend, swift_language_spec};
use rqcode::lang::typescript::{TypeScriptFrontend, typescript_language_spec};
use rqcode::rules::Rule;
use rqcode::rules::overtesting::OvertestingRule;
use rqcode::rules::test_coupling::TestCouplingRule;
use std::fs;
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

fn build_rust_in_dir(root: &Path, files: &[(&str, &str)]) -> Codebase {
    let fe = RustFrontend::new();
    let mut trees = Vec::new();
    let mut asts = Vec::new();
    for &(rel, src) in files {
        let abs = root.join(rel);
        if let Some(parent) = abs.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(&abs, src).expect("write fixture file");
        if Path::new(rel)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("rs"))
        {
            let tree = SyntaxTree::parse(&abs, rel, rust_language_spec(), src);
            let ast = fe.extract(&tree, root);
            trees.push(tree);
            asts.push(ast);
        }
    }
    fe.resolve_workspace(Some(root), &mut asts);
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

fn assertion_free_messages(cb: &Codebase) -> Vec<String> {
    OvertestingRule
        .check(cb, &Config::default())
        .into_iter()
        .filter(|d| d.rule_id() == "assertion-free-test")
        .map(|d| d.message().to_string())
        .collect()
}

#[test]
fn opaque_surface_fails_open_for_rust_public_items_and_enforces_internal_items() {
    let rust_cb = build_rust(&[
        (
            "src/lib.rs",
            "cfg_rt! {\n    pub mod runtime;\n}\npub mod consumer;\n",
        ),
        (
            "src/runtime/mod.rs",
            r"
pub struct Runtime { workers: usize }
impl Runtime {
    pub fn new() -> Self { Self { workers: 1 } }
    pub fn workers(&self) -> usize { self.workers }
}
pub(crate) struct InternalScheduler { ticks: usize }
impl InternalScheduler {
    pub(crate) fn new() -> Self { Self { ticks: 1 } }
    pub(crate) fn ticks(&self) -> usize { self.ticks }
}
",
        ),
        (
            "src/consumer.rs",
            r"
#[cfg(test)]
mod tests {
    use crate::runtime::{Runtime, InternalScheduler};
    #[test]
    fn uses_runtime() {
        let rt = Runtime::new();
        let sched = InternalScheduler::new();
        assert_eq!(rt.workers(), sched.ticks());
    }
}
",
        ),
    ]);
    assert!(rust_cb.files()[0].has_opaque_surface);
    let rt_ty = rust_cb
        .types()
        .iter()
        .find(|t| t.decl.name == "Runtime")
        .expect("Runtime");
    let sched_ty = rust_cb
        .types()
        .iter()
        .find(|t| t.decl.name == "InternalScheduler")
        .expect("InternalScheduler");
    assert_eq!(
        rust_cb.public_surface().effective_type_visibility(rt_ty),
        EffectiveVisibility::Public
    );
    assert_eq!(
        rust_cb.public_surface().effective_type_visibility(sched_ty),
        EffectiveVisibility::Internal
    );
    let rust_diags = TestCouplingRule.check(&rust_cb, &Config::default());
    assert!(
        !rust_diags.iter().any(|d| d.message().contains("Runtime")),
        "public type under opaque macro surface must fail open: {rust_diags:?}"
    );
    assert!(
        rust_diags.iter().any(|d| {
            d.rule_id() == "test-only-production-api" && d.message().contains("InternalScheduler")
        }),
        "pub(crate) type must still remain internal and trigger test-only-production-api: {rust_diags:?}"
    );
}

#[test]
fn opaque_surface_fails_open_for_ts_and_swift_public_items() {
    // TypeScript: CommonJS dynamic export marks barrel opaque for exported types, not private ones.
    let ts_cb = build_ts(&[
        (
            "src/index.ts",
            "Object.assign(exports, require('./runtime'));\n",
        ),
        (
            "src/runtime.ts",
            r"
export class Runtime { run(): number { return 1; } }
class SecretHelper { hidden(): number { return 2; } }
",
        ),
    ]);
    assert!(ts_cb.files()[0].has_opaque_surface);
    let ts_rt = ts_cb
        .types()
        .iter()
        .find(|t| t.decl.name == "Runtime")
        .expect("TS Runtime");
    let ts_secret = ts_cb
        .types()
        .iter()
        .find(|t| t.decl.name == "SecretHelper")
        .expect("TS SecretHelper");
    assert_eq!(
        ts_cb.public_surface().effective_type_visibility(ts_rt),
        EffectiveVisibility::Public
    );
    assert_eq!(
        ts_cb.public_surface().effective_type_visibility(ts_secret),
        EffectiveVisibility::Private
    );

    // Swift: top-level freestanding macro marks file opaque for public types, not private ones.
    let swift_cb = build_swift(&[(
        "Sources/App/Generated.swift",
        r"
#exportRuntimeAPI
public struct GeneratedService {
    public func run() -> Int { return 1 }
}
private struct PrivateState {
    var count: Int = 0
}
",
    )]);
    assert!(swift_cb.files()[0].has_opaque_surface);
    let sw_pub = swift_cb
        .types()
        .iter()
        .find(|t| t.decl.name == "GeneratedService")
        .expect("Swift GeneratedService");
    let sw_priv = swift_cb
        .types()
        .iter()
        .find(|t| t.decl.name == "PrivateState")
        .expect("Swift PrivateState");
    assert_eq!(
        swift_cb.public_surface().effective_type_visibility(sw_pub),
        EffectiveVisibility::Public
    );
    assert_eq!(
        swift_cb.public_surface().effective_type_visibility(sw_priv),
        EffectiveVisibility::Private
    );
}

#[test]
fn chained_call_result_receivers_resolve_in_rust_and_ts() {
    let rust_cb = build_rust(&[(
        "src/lib.rs",
        r"
pub struct Runtime;
impl Runtime {
    pub fn block_on(&self) {}
}
pub struct Builder;
impl Builder {
    pub fn new_multi_thread() -> Builder { Builder }
    pub fn enable_all(&mut self) -> &mut Builder { self }
    pub fn build(&mut self) -> Result<Runtime, ()> { Ok(Runtime) }
}
pub fn run() {
    Builder::new_multi_thread().enable_all().build().unwrap().block_on();
}
",
    )]);
    let rt_id = rust_cb
        .types()
        .iter()
        .find(|t| t.decl.name == "Runtime")
        .expect("Runtime")
        .id;
    let run_fn = rust_cb
        .functions()
        .iter()
        .find(|f| f.decl.name == "run")
        .expect("run");
    let block_idx = run_fn
        .decl
        .calls
        .iter()
        .position(|c| c.callee == "block_on")
        .expect("block_on call");
    assert_eq!(run_fn.resolved_call_receivers[block_idx], Some(rt_id));

    let ts_cb = build_ts(&[(
        "src/server.ts",
        r"
export class Server {
    start(): void {}
}
export class Builder {
    withPort(_port: number): Builder { return this; }
    build(): Server { return new Server(); }
}
export function launch(): void {
    new Builder().withPort(8080).build().start();
}
",
    )]);
    let ts_srv = ts_cb
        .types()
        .iter()
        .find(|t| t.decl.name == "Server")
        .expect("TS Server")
        .id;
    let launch_fn = ts_cb
        .functions()
        .iter()
        .find(|f| f.decl.name == "launch")
        .expect("launch");
    let start_idx = launch_fn
        .decl
        .calls
        .iter()
        .position(|c| c.callee == "start")
        .expect("start call");
    assert_eq!(launch_fn.resolved_call_receivers[start_idx], Some(ts_srv));
}

#[test]
fn chained_call_result_receivers_resolve_in_swift() {
    let swift_cb = build_swift(&[(
        "Sources/App/Server.swift",
        r"
public struct Server {
    public func start() {}
}
public struct Builder {
    public func withPort(_ port: Int) -> Builder { return self }
    public func build() -> Server { return Server() }
}
public func makeBuilder() -> Builder { return Builder() }
public func launch() {
    makeBuilder().withPort(8080).build().start()
}
",
    )]);
    let sw_srv = swift_cb
        .types()
        .iter()
        .find(|t| t.decl.name == "Server")
        .expect("Swift Server")
        .id;
    let sw_launch = swift_cb
        .functions()
        .iter()
        .find(|f| f.decl.name == "launch")
        .expect("Swift launch");
    let sw_start_idx = sw_launch
        .decl
        .calls
        .iter()
        .position(|c| c.callee == "start")
        .expect("Swift start call");
    assert_eq!(
        sw_launch.resolved_call_receivers[sw_start_idx],
        Some(sw_srv)
    );
}

#[test]
fn opaque_assertions_and_unresolved_assertion_calls_in_rust() {
    let rust_cb = build_rust(&[(
        "tests/assertions.rs",
        r#"
fn assert_nothing() { let _ = 1 + 1; }

#[test]
fn ok_macro_assert() { assert_ok!(Ok::<_, ()>(1)); }

#[test]
fn ok_nested_select_assert() {
    tokio::select! {
        _ = async { 1 } => assert_eq!(1, 1),
    }
}

#[test]
fn ok_opaque_custom_macro() { t!(run()); }

#[test]
fn ok_unresolved_external_assert_fn() { assert_ready(1); }

#[test]
fn bad_only_println_and_vec() {
    let v = vec![1, 2, 3];
    println!("{v:?}");
}

#[test]
fn bad_resolved_assert_nothing() {
    assert_nothing();
}
"#,
    )]);
    let rust_af = assertion_free_messages(&rust_cb);
    for spared in [
        "ok_macro_assert",
        "ok_nested_select_assert",
        "ok_opaque_custom_macro",
        "ok_unresolved_external_assert_fn",
    ] {
        assert!(
            !rust_af.iter().any(|m| m.contains(spared)),
            "expected `{spared}` to be spared, got: {rust_af:?}"
        );
    }
    for caught in ["bad_only_println_and_vec", "bad_resolved_assert_nothing"] {
        assert!(
            rust_af.iter().any(|m| m.contains(caught)),
            "expected `{caught}` to be flagged, got: {rust_af:?}"
        );
    }
}

#[test]
fn opaque_assertions_and_unresolved_assertion_calls_in_ts_and_swift() {
    let ts_cb = build_ts(&[(
        "src/app.test.ts",
        r#"
function expectNothing(x: number): void { void x; }

test("ok_expect_assertions", () => { expect.assertions(1); });
test("ok_has_assertions", () => { expect.hasAssertions(); });
test("ok_unresolved_assert", () => { expectValid(42); });
test("bad_bare_expect", () => { expect(42); });
test("bad_resolved_nothing", () => { expectNothing(42); });
"#,
    )]);
    let ts_af = assertion_free_messages(&ts_cb);
    for spared in [
        "ok_expect_assertions",
        "ok_has_assertions",
        "ok_unresolved_assert",
    ] {
        assert!(
            !ts_af.iter().any(|m| m.contains(spared)),
            "expected `{spared}` to be spared, got: {ts_af:?}"
        );
    }
    for caught in ["bad_bare_expect", "bad_resolved_nothing"] {
        assert!(
            ts_af.iter().any(|m| m.contains(caught)),
            "expected `{caught}` to be flagged, got: {ts_af:?}"
        );
    }

    let swift_cb = build_swift(&[(
        "Tests/AppTests.swift",
        r"
func assertNothing() { _ = 1 + 1 }

@Test func okCustomMacro() { #customCheck(1 == 1) }
@Test func okUnresolvedAssert() { assertValid(1) }
@Test func badCompilerLiteralOnly() { _ = #line }
@Test func badResolvedNothing() { assertNothing() }
",
    )]);
    let sw_af = assertion_free_messages(&swift_cb);
    for spared in ["okCustomMacro", "okUnresolvedAssert"] {
        assert!(
            !sw_af.iter().any(|m| m.contains(spared)),
            "expected `{spared}` to be spared, got: {sw_af:?}"
        );
    }
    for caught in ["badCompilerLiteralOnly", "badResolvedNothing"] {
        assert!(
            sw_af.iter().any(|m| m.contains(caught)),
            "expected `{caught}` to be flagged, got: {sw_af:?}"
        );
    }
}

#[test]
fn cargo_manifest_non_prod_targets_classify_as_integration_tests_in_workspace_and_single_crate() {
    let ws = tempfile::tempdir().expect("ws tempdir");
    let ws_cb = build_rust_in_dir(
        ws.path(),
        &[
            (
                "Cargo.toml",
                "[workspace]\nmembers = [\"core\", \"benches\", \"examples\"]\n",
            ),
            (
                "core/Cargo.toml",
                "[package]\nname = \"core_lib\"\nversion = \"0.1.0\"\n",
            ),
            ("core/src/lib.rs", "pub fn work() -> usize { 1 }\n"),
            (
                "benches/Cargo.toml",
                "[package]\nname = \"benches\"\nversion = \"0.1.0\"\n[[bench]]\nname = \"spawn\"\npath = \"spawn.rs\"\n",
            ),
            ("benches/spawn.rs", "fn main() { let _ = 1; }\n"),
            (
                "examples/Cargo.toml",
                "[package]\nname = \"examples\"\nversion = \"0.1.0\"\n[[example]]\nname = \"chat\"\npath = \"chat.rs\"\n",
            ),
            ("examples/chat.rs", "fn main() { let _ = 2; }\n"),
        ],
    );
    let role_of = |cb: &Codebase, rel: &str| {
        cb.files()
            .iter()
            .find(|f| f.relative_path == Path::new(rel))
            .expect(rel)
            .role
    };
    assert_eq!(role_of(&ws_cb, "core/src/lib.rs"), FileRole::LibraryRoot);
    assert_eq!(
        role_of(&ws_cb, "benches/spawn.rs"),
        FileRole::IntegrationTest
    );
    assert_eq!(
        role_of(&ws_cb, "examples/chat.rs"),
        FileRole::IntegrationTest
    );

    let single = tempfile::tempdir().expect("single tempdir");
    let single_cb = build_rust_in_dir(
        single.path(),
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n[[bench]]\nname = \"fast\"\npath = \"bench_fast.rs\"\n[[test]]\nname = \"smoke\"\n",
            ),
            ("src/lib.rs", "pub fn work() -> usize { 1 }\n"),
            ("bench_fast.rs", "fn main() {}\n"),
            ("tests/smoke.rs", "#[test]\nfn ok() { assert_eq!(1, 1); }\n"),
        ],
    );
    assert_eq!(role_of(&single_cb, "src/lib.rs"), FileRole::LibraryRoot);
    assert_eq!(
        role_of(&single_cb, "bench_fast.rs"),
        FileRole::IntegrationTest
    );
    assert_eq!(
        role_of(&single_cb, "tests/smoke.rs"),
        FileRole::IntegrationTest
    );
}

#[test]
fn compound_cfg_test_and_descendant_unit_test_propagation() {
    let cb = build_rust(&[
        ("src/lib.rs", "pub mod runtime;\n"),
        (
            "src/runtime/mod.rs",
            r"
#[cfg(all(test, not(loom)))]
mod tests;

#[cfg(any(test, fuzzing))]
mod fuzz_helpers {
    pub fn fuzz_seed() -> usize { 7 }
}

#[cfg(not(test))]
pub fn prod_only() -> usize { 1 }

#[cfg_attr(test, derive(Debug))]
pub struct ProdStruct {
    pub x: usize,
}
",
        ),
        ("src/runtime/tests/mod.rs", "cfg_rt! {\n    mod task;\n}\n"),
        (
            "src/runtime/tests/task.rs",
            "fn helper() -> usize { 1 }\n#[test]\nfn test_task() { assert_eq!(helper(), 1); }\n",
        ),
    ]);

    let file_role = |rel: &str| {
        cb.files()
            .iter()
            .find(|f| f.relative_path == Path::new(rel))
            .expect(rel)
            .role
    };
    assert_eq!(file_role("src/runtime/tests/mod.rs"), FileRole::UnitTest);
    assert_eq!(file_role("src/runtime/tests/task.rs"), FileRole::UnitTest);

    let prod_fn = cb
        .functions()
        .iter()
        .find(|f| f.decl.name == "prod_only")
        .expect("prod_only");
    assert!(!prod_fn.decl.role.is_test_code());

    let fuzz_fn = cb
        .functions()
        .iter()
        .find(|f| f.decl.name == "fuzz_seed")
        .expect("fuzz_seed");
    assert!(fuzz_fn.decl.role.is_test_code());

    let prod_struct = cb
        .types()
        .iter()
        .find(|t| t.decl.name == "ProdStruct")
        .expect("ProdStruct");
    assert!(!prod_struct.decl.in_test_module);
}
