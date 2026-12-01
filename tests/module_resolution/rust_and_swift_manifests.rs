use crate::{
    analyze_project, assert_no_rule, cohesion_only_config, diags_for, overtesting_only_config,
    test_coupling_only_config,
};
use std::error::Error;
use std::fmt::Write as _;

fn cargo_manifest(name: &str, deps: &[(&str, &str)]) -> String {
    let mut out =
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n");
    if !deps.is_empty() {
        out.push_str("\n[dependencies]\n");
        for (dep_key, spec) in deps {
            let _ = writeln!(out, "{dep_key} = {spec}");
        }
    }
    out
}

fn swift_package_manifest(core_deps: &[&str]) -> String {
    let formatted_deps: Vec<String> = core_deps.iter().map(|d| format!("\"{d}\"")).collect();
    let dep_list = formatted_deps.join(", ");
    format!(
        "// swift-tools-version: 5.9\n\
         import PackageDescription\n\n\
         let package = Package(\n\
             name: \"ShopApp\",\n\
             dependencies: [\n\
                 .package(url: \"https://github.com/onevcat/Kingfisher.git\", from: \"7.0.0\")\n\
             ],\n\
             targets: [\n\
                 .target(name: \"AppCore\", dependencies: [{dep_list}], path: \"Libs/Core\"),\n\
                 .target(name: \"AppUI\", dependencies: [\"AppCore\"], path: \"Libs/UI\"),\n\
                 .testTarget(name: \"AppCoreSpec\", dependencies: [\"AppCore\"], path: \"Specs/Core\")\n\
             ]\n\
         )\n"
    )
}

#[test]
fn rust_cargo_toml_resolves_package_and_lib_names_in_integration_tests()
-> Result<(), Box<dyn Error>> {
    let ot_cfg = overtesting_only_config();
    let default_toml = cargo_manifest("acme-pricing", &[]);

    // 1. Default hyphenated package name `acme-pricing` maps to crate identifier `acme_pricing`.
    let diags = analyze_project(
        &[
            ("Cargo.toml", &default_toml),
            ("src/lib.rs", "pub mod fee;\n"),
            ("src/fee.rs", "pub fn flat_fee(x: i32) -> i32 { x }\n"),
            (
                "tests/fee_integration.rs",
                "use acme_pricing::fee::flat_fee;\n#[test]\nfn checks_target() {\n    assert_eq!(flat_fee(2), 2);\n}\n",
            ),
        ],
        &ot_cfg,
    )?;
    let trivial = diags_for(&diags, "trivial-test-target");
    assert!(
        trivial.iter().any(|d| d.message().contains("`flat_fee`")),
        "expected integration test import `acme_pricing::fee::flat_fee` to resolve for overtesting, got: {diags:?}"
    );

    // 2. Explicit `[lib] name = "custom_pricing_lib"` override resolves `custom_pricing_lib`
    //    and stops `acme_pricing` from resolving.
    let custom_toml = format!("{default_toml}\n[lib]\nname = \"custom_pricing_lib\"\n");
    let custom_lib_diags = analyze_project(
        &[
            ("Cargo.toml", &custom_toml),
            ("src/lib.rs", "pub mod fee;\n"),
            ("src/fee.rs", "pub fn flat_fee(x: i32) -> i32 { x }\n"),
            (
                "tests/fee_integration.rs",
                "use custom_pricing_lib::fee::flat_fee;\n#[test]\nfn checks_target() {\n    assert_eq!(flat_fee(2), 2);\n}\n",
            ),
        ],
        &ot_cfg,
    )?;
    assert!(
        diags_for(&custom_lib_diags, "trivial-test-target")
            .iter()
            .any(|d| d.message().contains("`flat_fee`")),
        "expected `[lib] name` crate import to resolve for overtesting, got: {custom_lib_diags:?}"
    );

    let stale_name_diags = analyze_project(
        &[
            ("Cargo.toml", &custom_toml),
            ("src/lib.rs", "pub mod fee;\n"),
            ("src/fee.rs", "pub fn flat_fee(x: i32) -> i32 { x }\n"),
            (
                "tests/fee_integration.rs",
                "use acme_pricing::fee::flat_fee;\n#[test]\nfn checks_target() {\n    assert_eq!(flat_fee(2), 2);\n}\n",
            ),
        ],
        &ot_cfg,
    )?;
    assert_no_rule(&stale_name_diags, "trivial-test-target");
    Ok(())
}

#[test]
fn rust_cargo_workspace_isolates_crates_and_resolves_cycles() -> Result<(), Box<dyn Error>> {
    let coh_cfg = cohesion_only_config();
    let workspace_toml = "[workspace]\nmembers = [\"crates/*\"]\n";
    let core_toml = cargo_manifest("acme-core", &[]);
    let api_toml = cargo_manifest(
        "acme-api",
        &[(
            "core_alias",
            "{ package = \"acme-core\", path = \"../core\" }",
        )],
    );

    // 1. Crate path isolation: opposite-direction intra-crate edges in two crates that both define
    //    `model.rs` and `util.rs`. Collapsing to `crate::model`/`crate::util` would create a false cycle.
    let isolated = analyze_project(
        &[
            ("Cargo.toml", workspace_toml),
            ("crates/core/Cargo.toml", &core_toml),
            ("crates/core/src/lib.rs", "pub mod model;\npub mod util;\n"),
            (
                "crates/core/src/model.rs",
                "use crate::util::core_util;\npub fn core_id(x: i32) -> i32 { core_util(x) }\n",
            ),
            (
                "crates/core/src/util.rs",
                "pub fn core_util(x: i32) -> i32 { x }\n",
            ),
            ("crates/api/Cargo.toml", &api_toml),
            ("crates/api/src/lib.rs", "pub mod model;\npub mod util;\n"),
            (
                "crates/api/src/model.rs",
                "pub fn api_model(x: i32) -> i32 { x }\n",
            ),
            (
                "crates/api/src/util.rs",
                "use crate::model::api_model;\nuse core_alias::model::core_id;\npub fn api_util(x: i32) -> i32 { api_model(core_id(x)) }\n",
            ),
        ],
        &coh_cfg,
    )?;
    assert_no_rule(&isolated, "cyclic-module-dependency");

    // 2. Intra-crate `crate::` cycle inside a workspace member is detected.
    let intra_cycle = analyze_project(
        &[
            ("Cargo.toml", workspace_toml),
            ("crates/core/Cargo.toml", &core_toml),
            ("crates/core/src/lib.rs", "pub mod a;\npub mod b;\n"),
            (
                "crates/core/src/a.rs",
                "use crate::b::b_fn;\npub fn a_fn(x: i32) -> i32 { b_fn(x) }\n",
            ),
            (
                "crates/core/src/b.rs",
                "use crate::a::a_fn;\npub fn b_fn(x: i32) -> i32 { a_fn(x) }\n",
            ),
        ],
        &coh_cfg,
    )?;
    assert_eq!(
        diags_for(&intra_cycle, "cyclic-module-dependency").len(),
        1,
        "expected intra-crate cycle via `use crate::` inside workspace member, got: {intra_cycle:?}"
    );

    // 3. Synthetic cross-crate cycle where BOTH manifests declare each other (Cargo forbids this at
    //    build time, but rqcode analyzes source graphs directly).
    let cyclic_core_toml = cargo_manifest("acme-core", &[("acme-api", "{ path = \"../api\" }")]);
    let cyclic_api_toml = cargo_manifest("acme-api", &[("acme-core", "{ path = \"../core\" }")]);
    let cyclic = analyze_project(
        &[
            ("Cargo.toml", workspace_toml),
            ("crates/core/Cargo.toml", &cyclic_core_toml),
            ("crates/core/src/lib.rs", "pub mod model;\n"),
            (
                "crates/core/src/model.rs",
                "use acme_api::model::api_id;\npub fn core_id(x: i32) -> i32 { api_id(x) }\n",
            ),
            ("crates/api/Cargo.toml", &cyclic_api_toml),
            ("crates/api/src/lib.rs", "pub mod model;\n"),
            (
                "crates/api/src/model.rs",
                "use acme_core::model::core_id;\npub fn api_id(x: i32) -> i32 { core_id(x) }\n",
            ),
        ],
        &coh_cfg,
    )?;
    assert_eq!(
        diags_for(&cyclic, "cyclic-module-dependency").len(),
        1,
        "expected 1 cross-crate cycle between acme_core and acme_api, got: {cyclic:?}"
    );
    Ok(())
}

#[test]
fn rust_cargo_workspace_resolves_renamed_deps_and_integration_test_role()
-> Result<(), Box<dyn Error>> {
    let workspace_toml = "[workspace]\nmembers = [\"crates/*\"]\n";
    let core_toml = cargo_manifest("acme-core", &[]);
    let api_toml = cargo_manifest(
        "acme-api",
        &[(
            "core_alias",
            "{ package = \"acme-core\", path = \"../core\" }",
        )],
    );

    // 1. Workspace member integration test (`crates/api/tests/it.rs`) is classified as a test file:
    //    `helper_caller` has NO `#[test]` attribute, so `test_only_helper` triggers
    //    `test-only-production-api` ONLY if `crates/api/tests/it.rs` is classified as `IntegrationTest`.
    let mut tc_cfg = test_coupling_only_config();
    tc_cfg.test_coupling.core.flag_test_only_production_api = true;
    tc_cfg
        .test_coupling
        .surface
        .flag_test_bypasses_public_surface = false;
    tc_cfg.test_coupling.surface.flag_overexposed_for_tests = false;
    let test_role_diags = analyze_project(
        &[
            ("Cargo.toml", workspace_toml),
            ("crates/core/Cargo.toml", &core_toml),
            ("crates/core/src/lib.rs", "pub mod model;\n"),
            (
                "crates/core/src/model.rs",
                "pub fn test_only_helper(x: i32) -> i32 { x + 1 }\n",
            ),
            ("crates/api/Cargo.toml", &api_toml),
            ("crates/api/src/lib.rs", "pub fn live() -> i32 { 1 }\n"),
            (
                "crates/api/tests/it.rs",
                "use core_alias::model::test_only_helper;\nfn helper_caller() -> i32 { test_only_helper(1) }\n",
            ),
        ],
        &tc_cfg,
    )?;
    let test_only = diags_for(&test_role_diags, "test-only-production-api");
    assert_eq!(
        test_only.len(),
        1,
        "expected exactly 1 test-only-production-api diagnostic, got: {test_role_diags:?}"
    );
    assert!(
        test_only[0].message().contains("`test_only_helper`"),
        "expected `crates/api/tests/it.rs` to be classified as IntegrationTest so `test_only_helper` is flagged, got: {test_only:?}"
    );

    // 2. Cross-crate renamed dependency (`core_alias = { package = "acme-core" }`) resolves in overtesting.
    let ot_cfg = overtesting_only_config();
    let ot_diags = analyze_project(
        &[
            ("Cargo.toml", workspace_toml),
            ("crates/core/Cargo.toml", &core_toml),
            ("crates/core/src/lib.rs", "pub mod model;\n"),
            (
                "crates/core/src/model.rs",
                "pub fn core_id(x: i32) -> i32 { x }\n",
            ),
            ("crates/api/Cargo.toml", &api_toml),
            ("crates/api/src/lib.rs", "pub mod model;\n"),
            (
                "crates/api/src/model.rs",
                "pub fn api_only() -> i32 { 99 }\n",
            ),
            (
                "crates/api/tests/api_test.rs",
                "use core_alias::model::core_id;\n#[test]\nfn checks_target() {\n    assert_eq!(core_id(5), 5);\n}\n",
            ),
        ],
        &ot_cfg,
    )?;
    assert!(
        diags_for(&ot_diags, "trivial-test-target")
            .iter()
            .any(|d| d.message().contains("`core_id`")),
        "expected renamed workspace dep `core_alias::model::core_id` to resolve in overtesting, got: {ot_diags:?}"
    );
    Ok(())
}

#[test]
fn swift_package_manifest_resolves_custom_target_cycles_and_external_deps()
-> Result<(), Box<dyn Error>> {
    let coh_cfg = cohesion_only_config();
    // Synthetic cycle fixture declares mutual target dependencies (SwiftPM rejects at build time,
    // but rqcode analyzes source graphs directly).
    let cyclic_package_swift = swift_package_manifest(&["Kingfisher", "AppUI"]);
    let acyclic_package_swift = swift_package_manifest(&["Kingfisher"]);

    // 1. Cycle between custom-path multi-file target `AppCore` (`Libs/Core`) <-> `AppUI` (`Libs/UI`):
    //    `Libs/Core/Helper.swift` imports `AppUI`, `Libs/UI/UI.swift` imports `AppCore`, while
    //    `Libs/Core/Core.swift` imports external `Kingfisher`.
    let cyclic = analyze_project(
        &[
            ("Package.swift", &cyclic_package_swift),
            (
                "Libs/Core/Core.swift",
                "import Kingfisher\npublic func coreFn() -> Int { return 1 }\n",
            ),
            (
                "Libs/Core/Helper.swift",
                "import AppUI\npublic func helperFn() -> Int { return uiFn() }\n",
            ),
            (
                "Libs/UI/UI.swift",
                "import AppCore\npublic func uiFn() -> Int { return coreFn() }\n",
            ),
        ],
        &coh_cfg,
    )?;
    assert_eq!(
        diags_for(&cyclic, "cyclic-module-dependency").len(),
        1,
        "expected 1 cycle between custom-path Swift targets AppCore and AppUI, got: {cyclic:?}"
    );

    // 2. Acyclic multi-file custom target + external `Kingfisher` import produces 0 cycles.
    let acyclic = analyze_project(
        &[
            ("Package.swift", &acyclic_package_swift),
            (
                "Libs/Core/Core.swift",
                "import Kingfisher\npublic func coreFn() -> Int { return helperFn() }\n",
            ),
            (
                "Libs/Core/Helper.swift",
                "public func helperFn() -> Int { return 42 }\n",
            ),
            (
                "Libs/UI/UI.swift",
                "import AppCore\npublic func uiFn() -> Int { return coreFn() }\n",
            ),
        ],
        &coh_cfg,
    )?;
    assert_no_rule(&acyclic, "cyclic-module-dependency");
    Ok(())
}

#[test]
fn swift_package_manifest_resolves_custom_test_targets_and_overtesting()
-> Result<(), Box<dyn Error>> {
    let acyclic_package_swift = swift_package_manifest(&["Kingfisher"]);

    // 1. Overtesting resolves `import AppCore` from `.testTarget` at `Specs/Core` (no `Tests` suffix)
    //    to trivial identity `flatFee` in custom-path multi-file target `Libs/Core/Helper.swift`.
    let ot_cfg = overtesting_only_config();
    let ot_diags = analyze_project(
        &[
            ("Package.swift", &acyclic_package_swift),
            (
                "Libs/Core/Core.swift",
                "public func coreLogic(_ x: Int) -> Int { return x + 1 }\n",
            ),
            (
                "Libs/Core/Helper.swift",
                "public func flatFee(_ x: Int) -> Int { return x }\n",
            ),
            (
                "Specs/Core/CoreSpec.swift",
                "import XCTest\nimport AppCore\nfinal class CoreSpec: XCTestCase {\n    func testTarget() {\n        XCTAssertEqual(flatFee(2), 2)\n    }\n}\n",
            ),
        ],
        &ot_cfg,
    )?;
    assert!(
        diags_for(&ot_diags, "trivial-test-target")
            .iter()
            .any(|d| d.message().contains("`flatFee`")),
        "expected custom-path Swift target `AppCore` to resolve from `.testTarget` path `Specs/Core`, got: {ot_diags:?}"
    );

    // 2. `.testTarget` at non-`Tests` path `Specs/Core` is classified as a test file: a non-XCTest
    //    helper function in `Specs/Core/CoreSpec.swift` calling `onlyForSpecs` triggers
    //    `test-only-production-api`, proving `Specs/Core` is classified as test code.
    let mut tc_cfg = test_coupling_only_config();
    tc_cfg.test_coupling.core.flag_test_only_production_api = true;
    tc_cfg
        .test_coupling
        .surface
        .flag_test_bypasses_public_surface = false;
    tc_cfg.test_coupling.surface.flag_overexposed_for_tests = false;
    let spec_role_diags = analyze_project(
        &[
            ("Package.swift", &acyclic_package_swift),
            (
                "Libs/Core/Core.swift",
                "public func onlyForSpecs(_ x: Int) -> Int { return x + 1 }\n",
            ),
            (
                "Specs/Core/CoreSpec.swift",
                "import AppCore\nfunc specHelper() -> Int { return onlyForSpecs(1) }\n",
            ),
        ],
        &tc_cfg,
    )?;
    let spec_test_only = diags_for(&spec_role_diags, "test-only-production-api");
    assert_eq!(
        spec_test_only.len(),
        1,
        "expected exactly 1 test-only-production-api diagnostic, got: {spec_role_diags:?}"
    );
    assert!(
        spec_test_only[0].message().contains("`onlyForSpecs`"),
        "expected `.testTarget` at `Specs/Core` to be classified as test file, got: {spec_test_only:?}"
    );
    Ok(())
}

#[test]
fn swift_target_import_resolves_non_matching_filenames_without_manifest()
-> Result<(), Box<dyn Error>> {
    let coh_cfg = cohesion_only_config();
    // Without Package.swift, `Sources/Alpha/A.swift` and `Sources/Beta/B.swift` belong to targets
    // `Alpha` and `Beta` even though filenames `A.swift`/`B.swift` do not match the folder names.
    let no_manifest = analyze_project(
        &[
            (
                "Sources/Alpha/A.swift",
                "import Beta\npublic func a() -> Int { return b() }\n",
            ),
            (
                "Sources/Beta/B.swift",
                "import Alpha\npublic func b() -> Int { return a() }\n",
            ),
        ],
        &coh_cfg,
    )?;
    assert_eq!(
        diags_for(&no_manifest, "cyclic-module-dependency").len(),
        1,
        "expected Swift target import to resolve Sources/<Target>/<File>.swift cycle, got: {no_manifest:?}"
    );
    Ok(())
}

#[test]
fn rust_and_swift_malformed_manifests_degrade_gracefully() -> Result<(), Box<dyn Error>> {
    let coh_cfg = cohesion_only_config();

    let bad_cargo = analyze_project(
        &[
            ("Cargo.toml", "[package\nbroken = "),
            ("src/lib.rs", "pub mod a;\npub mod b;\n"),
            (
                "src/a.rs",
                "use crate::b::b_fn;\npub fn a_fn() { b_fn(); }\n",
            ),
            (
                "src/b.rs",
                "use crate::a::a_fn;\npub fn b_fn() { a_fn(); }\n",
            ),
        ],
        &coh_cfg,
    )?;
    assert_eq!(
        diags_for(&bad_cargo, "cyclic-module-dependency").len(),
        1,
        "malformed Cargo.toml must degrade gracefully and still detect intra-crate cycle, got: {bad_cargo:?}"
    );

    let bad_swift = analyze_project(
        &[
            ("Package.swift", "let package = Package( broken"),
            (
                "Sources/Alpha/Alpha.swift",
                "import Beta\npublic func a() -> Int { return b() }\n",
            ),
            (
                "Sources/Beta/Beta.swift",
                "import Alpha\npublic func b() -> Int { return a() }\n",
            ),
        ],
        &coh_cfg,
    )?;
    assert_eq!(
        diags_for(&bad_swift, "cyclic-module-dependency").len(),
        1,
        "malformed Package.swift must degrade gracefully and still detect default Sources/ cycle, got: {bad_swift:?}"
    );
    Ok(())
}
