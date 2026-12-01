mod support;

use rqcode::ast::codebase::Codebase;
use rqcode::ast::item::{CallReceiver, TypeRef};
use rqcode::ast::{FileAst, ModulePath, SyntaxTree};
use rqcode::config::Config;
use rqcode::lang::LanguageFrontend;
use rqcode::lang::rust::RustFrontend;
use rqcode::lang::swift::SwiftFrontend;
use rqcode::lang::typescript::TypeScriptFrontend;
use std::error::Error;
use std::path::Path;

fn parse_file(frontend: &dyn LanguageFrontend, rel: &str, src: &str) -> (SyntaxTree, FileAst) {
    let rel_path = Path::new(rel);
    let tree = SyntaxTree::parse(rel, rel, frontend.grammar_for_path(rel_path), src);
    let mod_path = frontend.module_path(Path::new("."), rel_path);
    let role = frontend.file_role(rel_path);
    let ast = frontend.extract_module(&tree, mod_path, role);
    (tree, ast)
}

fn overtesting_only_config() -> Result<Config, Box<dyn Error>> {
    let toml = r"
[cohesion]
enabled = false
[test_coupling]
enabled = false
[similarity]
enabled = false
[ast_grep]
enabled = false
[overtesting]
enabled = true
";
    Ok(Config::from_toml(toml)?)
}

#[test]
fn rust_inline_and_external_module_resolution_regressions() -> Result<(), Box<dyn Error>> {
    let rust = RustFrontend::new();

    // 1. Sealed-trait pattern in src/lib.rs: impl sealed::Sealed for X resolves to crate::sealed::Sealed.
    let (_, lib_ast) = parse_file(
        &rust,
        "src/lib.rs",
        r"
mod sealed {
    pub trait Sealed {}
}
pub struct Widget;
impl sealed::Sealed for Widget {}
",
    );
    let sealed_impl = lib_ast
        .interface_impls
        .first()
        .ok_or("expected InterfaceImpl for sealed::Sealed")?;
    assert_eq!(
        sealed_impl.interface_name,
        TypeRef::Named("crate::sealed::Sealed".to_string())
    );

    // 2. Facade pattern in non-root src/foo.rs: mod imp {} + use imp::Thing resolves to crate::foo::imp.
    let (_, foo_ast) = parse_file(
        &rust,
        "src/foo.rs",
        r"
mod imp {
    pub struct Thing;
}
use imp::Thing;
",
    );
    let imp_use = foo_ast
        .imports
        .iter()
        .find(|i| i.symbol == "Thing")
        .ok_or("expected import for Thing")?;
    assert_eq!(
        imp_use.resolved_module,
        Some(ModulePath::new(vec![
            "crate".to_string(),
            "foo".to_string(),
            "imp".to_string()
        ]))
    );

    // 3 & 4. Flat integration test: inline `mod helpers {}` resolves to `tests::<file>::helpers`,
    // while external `mod common;` resolves to `tests::common`.
    let (_, flat_ast) = parse_file(
        &rust,
        "tests/flat_mods.rs",
        r"
mod common;
mod helpers {
    pub fn h() {}
}
use common::setup;
use helpers::h;
",
    );
    let common_use = flat_ast
        .imports
        .iter()
        .find(|i| i.symbol == "setup")
        .ok_or("expected import for setup")?;
    assert_eq!(
        common_use.resolved_module,
        Some(ModulePath::new(vec![
            "tests".to_string(),
            "common".to_string()
        ]))
    );
    let helpers_use = flat_ast
        .imports
        .iter()
        .find(|i| i.symbol == "h")
        .ok_or("expected import for h")?;
    assert_eq!(
        helpers_use.resolved_module,
        Some(ModulePath::new(vec![
            "tests".to_string(),
            "flat_mods".to_string(),
            "helpers".to_string()
        ]))
    );
    Ok(())
}

#[test]
fn rust_abort_macros_only_count_as_assertions_at_top_level() -> Result<(), Box<dyn Error>> {
    let cfg = overtesting_only_config()?;
    let diags = support::analyze_project(
        &[(
            "src/lib.rs",
            r#"
pub fn parse_positive(x: i32) -> Result<i32, &'static str> {
    if x > 0 { Ok(x) } else { Err("neg") }
}

pub trait Repo {
    fn delete(&self);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closure_panic_is_not_an_assertion() {
        let _ = parse_positive(1).unwrap_or_else(|e| panic!("{e}"));
    }

    #[test]
    fn stub_unreachable_is_not_an_assertion() {
        struct Stub;
        impl Repo for Stub {
            fn delete(&self) {
                unreachable!();
            }
        }
        fn nested_helper() {
            panic!("nested helper");
        }
        let _ = (Stub, nested_helper as fn());
        let _ = parse_positive(2);
    }

    #[test]
    fn top_level_match_panic_counts_as_assertion() {
        match parse_positive(3) {
            Ok(_) => {}
            Err(e) => panic!("unexpected err: {e}"),
        }
    }
}
"#,
        )],
        &cfg,
    )?;

    let af_diags = support::diags_for(&diags, "assertion-free-test");
    assert!(
        af_diags
            .iter()
            .any(|d| d.message().contains("closure_panic_is_not_an_assertion")),
        "closure panic! must not silence assertion-free-test: {af_diags:?}"
    );
    assert!(
        af_diags
            .iter()
            .any(|d| d.message().contains("stub_unreachable_is_not_an_assertion")),
        "nested stub unreachable! must not silence assertion-free-test: {af_diags:?}"
    );
    assert!(
        !af_diags.iter().any(|d| d
            .message()
            .contains("top_level_match_panic_counts_as_assertion")),
        "top-level match arm panic! must count as an assertion: {af_diags:?}"
    );
    support::assert_no_rule(&diags, "trivial-test-target");
    Ok(())
}

#[test]
fn ts_call_receiver_and_arg_receiver_agree_on_this_member_and_enum() -> Result<(), Box<dyn Error>> {
    let ts = TypeScriptFrontend::new();
    let (_, file_ast) = parse_file(
        &ts,
        "src/receivers.ts",
        r"
import * as models from './models';
import * as Models from './models';

enum Color { Red = 'red' }
class Store { save(): void {} }
function sink(a: unknown, b: unknown, c: unknown, d: unknown, e: unknown): void {
    void a; void b; void c; void d; void e;
}

class Service {
    private store = new Store();
    run(): void {
        this.helper();
        this.store.save();
        Color.Red.toString();
        models.User.createLower();
        Models.User.createPascal();
        sink(this, this.store, Color.Red, models.User, Models.User);
    }
    helper(): void {}
}
",
    );
    let run_fn = file_ast
        .functions
        .iter()
        .find(|f| f.name == "run")
        .ok_or("missing run method")?;
    let this_call = run_fn
        .calls
        .iter()
        .find(|c| c.callee == "helper")
        .ok_or("missing this.helper() call")?;
    let store_call = run_fn
        .calls
        .iter()
        .find(|c| c.callee == "save")
        .ok_or("missing this.store.save() call")?;
    let color_call = run_fn
        .calls
        .iter()
        .find(|c| c.callee == "toString")
        .ok_or("missing Color.Red.toString() call")?;
    let lower_ns_call = run_fn
        .calls
        .iter()
        .find(|c| c.callee == "createLower")
        .ok_or("missing models.User.createLower() call")?;
    let pascal_ns_call = run_fn
        .calls
        .iter()
        .find(|c| c.callee == "createPascal")
        .ok_or("missing Models.User.createPascal() call")?;
    let sink_call = run_fn
        .calls
        .iter()
        .find(|c| c.callee == "sink")
        .ok_or("missing sink() call")?;

    assert_eq!(this_call.receiver, Some(CallReceiver::SelfInstance));
    assert_eq!(
        store_call.receiver,
        Some(CallReceiver::field_path(
            CallReceiver::SelfInstance,
            vec!["store".to_string()]
        ))
    );
    assert_eq!(
        color_call.receiver,
        Some(CallReceiver::Named("Color".to_string()))
    );
    assert_eq!(
        lower_ns_call.receiver,
        Some(CallReceiver::Named("models::User".to_string()))
    );
    assert_eq!(
        pascal_ns_call.receiver,
        Some(CallReceiver::Named("Models::User".to_string()))
    );
    assert_eq!(
        sink_call.arg_receivers,
        vec![
            this_call.receiver.clone(),
            store_call.receiver.clone(),
            color_call.receiver.clone(),
            lower_ns_call.receiver.clone(),
            pascal_ns_call.receiver.clone(),
        ]
    );
    Ok(())
}

#[test]
fn feature_envy_flags_param_field_path_chain() -> Result<(), Box<dyn Error>> {
    // Positive control: foreign parameter FieldPath chain (`order.customer.*`) resolves and triggers feature-envy.
    let param_chain_diags = support::analyze_project(
        &[(
            "src/lib.rs",
            r"
pub struct Customer {
    balance_cents: i32,
    loyalty_points: i32,
}
impl Customer {
    pub fn customer_balance(&self) -> i32 {
        if self.balance_cents > 0 { self.balance_cents } else { 0 }
    }
    pub fn customer_loyalty(&self) -> i32 {
        if self.loyalty_points > 10 { self.loyalty_points * 2 } else { self.loyalty_points }
    }
    pub fn customer_credit(&self) -> i32 {
        self.balance_cents + self.loyalty_points
    }
    pub fn apply_customer_credit(&mut self, credit: i32) {
        self.balance_cents += credit;
    }
}
pub struct Order {
    pub customer: Customer,
}
pub struct Warehouse {
    dock_code: i32,
}
impl Warehouse {
    pub fn dock_slot(&self) -> i32 { self.dock_code }
    pub fn summarize_customer_credit(&self, order: &Order) -> i32 {
        order.customer.customer_balance()
            + order.customer.customer_loyalty()
            + order.customer.customer_credit()
    }
}
",
        )],
        &support::cohesion_only_config(),
    )?;
    assert!(
        param_chain_diags
            .iter()
            .any(|d| d.rule_id() == "feature-envy"
                && d.message().contains("summarize_customer_credit")),
        "foreign param FieldPath chain should trigger feature-envy: {param_chain_diags:?}"
    );
    Ok(())
}

#[test]
fn swift_shadowed_locals_and_params_do_not_bypass_feature_envy() -> Result<(), Box<dyn Error>> {
    // Swift instance-method parameter, `let` local, and closure param shadowing a stored property
    // must emit `Named("store")` (NOT `FieldPath(SelfInstance, ["store"])`) and resolve to `Ledger`.
    let swift = SwiftFrontend::new();
    let swift_src = r"
public final class OwnStore {
    public func save() {}
}
public final class Ledger {
    private var ledgerBalance: Int
    private let ledgerTax: Int
    public init(balance: Int, tax: Int) {
        self.ledgerBalance = balance
        self.ledgerTax = tax
    }
    public func ledgerSubtotal() -> Int {
        return ledgerBalance > 0 ? ledgerBalance : 0
    }
    public func ledgerTaxAmount() -> Int {
        return ledgerTax > 0 ? ledgerTax : 0
    }
    public func ledgerGrandTotal() -> Int {
        return ledgerBalance + ledgerTax
    }
    public func applyLedgerCredit(_ credit: Int) {
        self.ledgerBalance += credit
    }
    public func ledgerPing() {}
}
public final class WarehouseService {
    let store: OwnStore
    let dockCode: Int
    public init(store: OwnStore, dockCode: Int) {
        self.store = store
        self.dockCode = dockCode
    }
    public func dockSlot() -> Int { return self.dockCode }

    public func computeLedgerSummary(store: Ledger) -> Int {
        return store.ledgerSubtotal() + store.ledgerTaxAmount() + store.ledgerGrandTotal()
    }

    public func runLocal(other: Ledger) {
        let store: Ledger = other
        store.ledgerPing()
    }

    public func runClosure(items: [Ledger]) {
        items.forEach { store in
            store.ledgerPing()
        }
    }
}
";
    let (tree, ast) = parse_file(&swift, "Sources/App/Shadow.swift", swift_src);
    let cb = Codebase::build(vec![tree], vec![ast]);
    let ledger_id = cb
        .types()
        .iter()
        .find(|t| t.decl.name == "Ledger")
        .ok_or("missing Ledger")?
        .id;

    let check_shadowed =
        |fn_name: &str, callee: &str, check_resolved: bool| -> Result<(), Box<dyn Error>> {
            let f = cb
                .functions()
                .iter()
                .find(|f| f.decl.name == fn_name)
                .ok_or_else(|| format!("missing {fn_name}"))?;
            let idx = f
                .decl
                .calls
                .iter()
                .position(|c| c.callee == callee)
                .ok_or_else(|| format!("missing call {callee} in {fn_name}"))?;
            assert_eq!(
                f.decl.calls[idx].receiver,
                Some(CallReceiver::Named("store".to_string())),
                "{fn_name} must not rewrite shadowed `store` into SelfInstance FieldPath"
            );
            if check_resolved {
                assert_eq!(
                    f.resolved_call_receivers[idx],
                    Some(ledger_id),
                    "{fn_name} shadowed `store` must resolve to Ledger"
                );
            }
            Ok(())
        };
    check_shadowed("computeLedgerSummary", "ledgerSubtotal", true)?;
    check_shadowed("runLocal", "ledgerPing", true)?;
    check_shadowed("runClosure", "ledgerPing", false)?;

    let swift_envy_diags = support::analyze_project(
        &[("Sources/App/Shadow.swift", swift_src)],
        &support::cohesion_only_config(),
    )?;
    assert!(
        swift_envy_diags
            .iter()
            .any(|d| d.rule_id() == "feature-envy" && d.message().contains("computeLedgerSummary")),
        "shadowed Swift param `store: Ledger` must still trigger feature-envy: {swift_envy_diags:?}"
    );
    Ok(())
}
