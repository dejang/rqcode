mod support;

use rqcode::ast::codebase::Codebase;
use rqcode::ast::item::CallReceiver;
use rqcode::ast::{FileAst, SyntaxTree};
use rqcode::config::Config;
use rqcode::lang::LanguageFrontend;
use rqcode::lang::rust::RustFrontend;
use rqcode::lang::swift::SwiftFrontend;
use rqcode::lang::typescript::TypeScriptFrontend;
use std::error::Error;
use std::path::Path;

fn overtesting_only_config() -> Result<Config, Box<dyn Error>> {
    Ok(Config::from_toml(
        "[similarity]\nenabled = false\n[cohesion]\nenabled = false\n\
         [test_coupling]\nenabled = false\n[ast_grep]\nenabled = false\n\
         [overtesting]\nenabled = true\n",
    )?)
}

fn parse_file(frontend: &dyn LanguageFrontend, rel: &str, src: &str) -> (SyntaxTree, FileAst) {
    let rel_path = Path::new(rel);
    let tree = SyntaxTree::parse(rel, rel, frontend.grammar_for_path(rel_path), src);
    let mod_path = frontend.module_path(Path::new("."), rel_path);
    let role = frontend.file_role(rel_path);
    let ast = frontend.extract_module(&tree, mod_path, role);
    (tree, ast)
}

#[test]
fn rust_and_ts_bare_identifiers_do_not_misbind_to_owner_fields() -> Result<(), Box<dyn Error>> {
    let rust = RustFrontend::new();
    let (r_tree, r_file) = parse_file(
        &rust,
        "src/service.rs",
        r"
pub struct PgRepo;
impl PgRepo {
    pub fn save(&self) {}
}
pub struct Service {
    repo: PgRepo,
}
impl Service {
    pub fn run(&self, repo: impl Sized) {
        let _ = &self.repo;
        repo.save();
    }
}
",
    );
    let r_cb = Codebase::build(vec![r_tree], vec![r_file]);
    let run_fn = r_cb
        .functions()
        .iter()
        .find(|f| f.decl.name == "run")
        .ok_or("missing run")?;
    let save_idx = run_fn
        .decl
        .calls
        .iter()
        .position(|c| c.callee == "save")
        .ok_or("missing save call")?;
    assert_eq!(run_fn.resolved_call_receivers[save_idx], None);

    let ts = TypeScriptFrontend::new();
    let (t_logger, f_logger) = parse_file(
        &ts,
        "src/logger.ts",
        "export class Logger { public info(msg: string): void { void msg; } }\n",
    );
    let (t_other, f_other) = parse_file(
        &ts,
        "src/other.ts",
        "export class FieldLogger { public info(msg: string): void { void msg; } }\n",
    );
    let (t_svc, f_svc) = parse_file(
        &ts,
        "src/svc.ts",
        r#"
import { Logger } from './logger';
import { FieldLogger } from './other';
export class Svc {
    private Logger: FieldLogger;
    constructor(l: FieldLogger) { this.Logger = l; }
    public run(): void {
        Logger.info("hi");
        this.Logger.info("field");
    }
}
"#,
    );
    let ts_cb = Codebase::build(
        vec![t_logger, t_other, t_svc],
        vec![f_logger, f_other, f_svc],
    );
    let logger_id = ts_cb
        .types()
        .iter()
        .find(|t| t.decl.name == "Logger")
        .ok_or("missing Logger")?
        .id;
    let field_logger_id = ts_cb
        .types()
        .iter()
        .find(|t| t.decl.name == "FieldLogger")
        .ok_or("missing FieldLogger")?
        .id;
    let svc_run = ts_cb
        .functions()
        .iter()
        .find(|f| f.decl.name == "run")
        .ok_or("missing run")?;
    assert_eq!(svc_run.resolved_call_receivers[0], Some(logger_id));
    assert_eq!(svc_run.resolved_call_receivers[1], Some(field_logger_id));
    Ok(())
}

#[test]
fn swift_implicit_self_and_static_func_emit_consistent_field_paths() -> Result<(), Box<dyn Error>> {
    let swift = SwiftFrontend::new();
    let (tree, file) = parse_file(
        &swift,
        "Sources/App/Service.swift",
        r"
final class Store {
    func save() {}
}
final class Service {
    let store: Store
    init(store: Store) { self.store = store }
    func saveImplicit() {
        store.save()
    }
    func saveExplicit() {
        self.store.save()
    }
    static func saveStatic(store: Store) {
        store.save()
    }
}
",
    );
    let cb = Codebase::build(vec![tree], vec![file]);
    let implicit = cb
        .functions()
        .iter()
        .find(|f| f.decl.name == "saveImplicit")
        .ok_or("missing saveImplicit")?;
    let explicit = cb
        .functions()
        .iter()
        .find(|f| f.decl.name == "saveExplicit")
        .ok_or("missing saveExplicit")?;
    let static_fn = cb
        .functions()
        .iter()
        .find(|f| f.decl.name == "saveStatic")
        .ok_or("missing saveStatic")?;

    let expected_self_path =
        CallReceiver::field_path(CallReceiver::SelfInstance, vec!["store".to_string()]);
    assert_eq!(
        implicit.decl.calls[0].receiver,
        Some(expected_self_path.clone())
    );
    assert_eq!(explicit.decl.calls[0].receiver, Some(expected_self_path));
    assert_eq!(
        static_fn.decl.calls[0].receiver,
        Some(CallReceiver::Named("store".to_string()))
    );

    let envy_src = r"
public final class Store {
    public func save() {}
    public func flush() {}
    public func sync() {}
}
public final class Service {
    let store: Store
    public init(store: Store) { self.store = store }
    public func runImplicit() {
        store.save()
        store.flush()
        store.sync()
    }
    public func runExplicit() {
        self.store.save()
        self.store.flush()
        self.store.sync()
    }
}
";
    let envy_diags = support::analyze_project(
        &[("Sources/App/Service.swift", envy_src)],
        &support::cohesion_only_config(),
    )?;
    support::assert_no_rule(&envy_diags, "feature-envy");
    Ok(())
}

#[test]
fn swift_deinit_and_react_lifecycle_are_not_constructors() -> Result<(), Box<dyn Error>> {
    let cfg = overtesting_only_config()?;
    let diags = support::analyze_project(
        &[
            (
                "Sources/App/Resource.swift",
                r"
public final class Resource {
    public let id: Int
    public init(id: Int) { self.id = id }
    deinit {
        if id > 0 {
            print(id)
        }
    }
    public func getId() -> Int { return id }
}
",
            ),
            (
                "Tests/AppTests/ResourceTests.swift",
                r"
import XCTest
@testable import App
final class ResourceTests: XCTestCase {
    func testGetId() {
        let r = Resource(id: 1)
        XCTAssertEqual(r.getId(), 1)
    }
}
",
            ),
        ],
        &cfg,
    )?;
    assert!(
        diags
            .iter()
            .any(|d| d.rule_id() == "trivial-test-target" && d.message().contains("testGetId")),
        "non-trivial deinit must not mask trivial-test-target: {diags:?}"
    );
    assert!(
        !diags.iter().any(|d| d.message().contains("deinit")),
        "deinit must not be cited as a constructor target: {diags:?}"
    );

    let react_diags = support::analyze_project(
        &[
            (
                "src/widget.tsx",
                r"
import { Component } from 'react';
export class Widget extends Component {
    private label = 'hi';
    public getLabel(): string { return this.label; }
    public componentDidMount(): void {
        if (this.label.length > 0) {
            console.log(this.label);
        }
    }
    public render(): string {
        return this.label.length > 0 ? this.label : 'empty';
    }
}
",
            ),
            (
                "src/widget.test.tsx",
                r"
import { Widget } from './widget';
test('reads widget label', () => {
    const w = new Widget();
    expect(w.getLabel()).toBe('hi');
});
",
            ),
        ],
        &cfg,
    )?;
    assert!(
        react_diags.iter().any(|d| {
            d.rule_id() == "trivial-test-target" && d.message().contains("reads widget label")
        }),
        "non-trivial render lifecycle hook must not mask trivial-test-target: {react_diags:?}"
    );
    Ok(())
}

#[test]
fn ts_unresolved_external_new_is_not_trivial_and_nested_stub_throw_is_not_assertion()
-> Result<(), Box<dyn Error>> {
    let cfg = overtesting_only_config()?;
    let diags = support::analyze_project(
        &[
            (
                "src/url.ts",
                r"
export function parseEndpoint(raw: string): URL {
    return new URL(raw);
}
",
            ),
            (
                "src/url.test.ts",
                r"
import { parseEndpoint } from './url';

test('parses endpoint via URL', () => {
    const parsed = parseEndpoint('https://example.com');
    expect(parsed.hostname).toBe('example.com');
});

test('nested stub throw does not count as assertion', () => {
    const stub = {
        fail() {
            throw new Error('stub');
        }
    };
    void stub;
    parseEndpoint('https://example.com');
});
",
            ),
        ],
        &cfg,
    )?;
    support::assert_no_rule(&diags, "trivial-test-target");
    assert!(
        diags.iter().any(|d| {
            d.rule_id() == "assertion-free-test"
                && d.message()
                    .contains("nested stub throw does not count as assertion")
        }),
        "throw inside nested stub must not silence assertion-free-test: {diags:?}"
    );
    Ok(())
}

#[test]
fn rust_flat_integration_test_inline_mod_helper_resolves_to_same_file() -> Result<(), Box<dyn Error>>
{
    let cfg = overtesting_only_config()?;
    let diags = support::analyze_project(
        &[
            (
                "src/lib.rs",
                "pub fn compute(x: i32) -> i32 { if x > 0 { x * 2 } else { -x } }\n",
            ),
            (
                "tests/flat_inline.rs",
                r"
mod helpers {
    pub fn check_positive(v: i32) {
        assert!(v > 0);
    }
}

use helpers::check_positive;

#[test]
fn uses_inline_mod_helper() {
    check_positive(rqcode_demo::compute(3));
}

#[test]
fn missing_assertion_control() {
    let _ = rqcode_demo::compute(3);
}
",
            ),
        ],
        &cfg,
    )?;
    assert!(
        !diags.iter().any(|d| d.rule_id() == "assertion-free-test"
            && d.message().contains("uses_inline_mod_helper")),
        "inline mod helper with assert! must satisfy assertion-free-test: {diags:?}"
    );
    assert!(
        diags.iter().any(|d| d.rule_id() == "assertion-free-test"
            && d.message().contains("missing_assertion_control")),
        "sibling assertion-free test must still be flagged as positive control: {diags:?}"
    );
    Ok(())
}

#[test]
fn lifecycle_constructor_predicate_pinned_across_ts_swift_and_react() -> Result<(), Box<dyn Error>>
{
    let ts = TypeScriptFrontend::new();
    let (t_ts, f_ts) = parse_file(
        &ts,
        "src/widget.tsx",
        r"
import { Component } from 'react';
export class Widget extends Component {
    private label: string;
    constructor(label: string) { super(); this.label = label; }
    public componentDidMount(): void {}
    public render(): string { return this.label; }
}
",
    );
    let ts_cb = Codebase::build(vec![t_ts], vec![f_ts]);
    let find_ts = |name: &str| {
        ts_cb
            .functions()
            .iter()
            .find(|f| f.decl.name == name)
            .ok_or_else(|| format!("missing ts method {name}"))
    };
    assert!(find_ts("constructor")?.is_lifecycle_constructor());
    assert!(!find_ts("componentDidMount")?.is_lifecycle_constructor());
    assert!(!find_ts("render")?.is_lifecycle_constructor());

    let swift = SwiftFrontend::new();
    let (t_sw, f_sw) = parse_file(
        &swift,
        "Sources/App/Item.swift",
        r"
public final class Item {
    public let id: Int
    public init(id: Int) { self.id = id }
    public init?(raw: String) {
        guard let v = Int(raw) else { return nil }
        self.id = v
    }
    public convenience init() { self.init(id: 0) }
    deinit {}
}
",
    );
    let sw_cb = Codebase::build(vec![t_sw], vec![f_sw]);
    let inits: Vec<_> = sw_cb
        .functions()
        .iter()
        .filter(|f| f.decl.name == "init")
        .collect();
    assert_eq!(inits.len(), 3, "expected init, init?, and convenience init");
    assert!(inits.iter().all(|f| f.is_lifecycle_constructor()));
    let deinit = sw_cb
        .functions()
        .iter()
        .find(|f| f.decl.name == "deinit")
        .ok_or("missing deinit")?;
    assert!(!deinit.is_lifecycle_constructor());
    Ok(())
}
