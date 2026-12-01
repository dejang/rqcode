use crate::{analyze_project, cohesion_only_config, diags_for, test_coupling_only_config};
use std::error::Error;

#[test]
fn ts_external_package_imports_never_match_unrelated_project_functions()
-> Result<(), Box<dyn Error>> {
    let package_json = r#"{
        "name": "web-app",
        "dependencies": {
            "@testing-library/react": "^16.0.0",
            "axios": "^1.7.0"
        },
        "devDependencies": {
            "vitest": "^2.0.0"
        }
    }"#;

    let files: &[(&str, &str)] = &[
        ("package.json", package_json),
        (
            "src/app/(app)/_composition/settings/exceptions/give-scope.ts",
            "function within(x: string): string {\n  return x;\n}\nexport function get(url: string): string {\n  return url;\n}\nexport function deadHelper(n: number): number {\n  return n + 1;\n}\nexport function unimportedCallback(n: number): number {\n  return n + 2;\n}\nexport function giveScope(value: string): string {\n  return within(value);\n}\n",
        ),
        (
            "src/app/local-service.ts",
            "function internalSecret(x: number): number {\n  return x + 1;\n}\nexport function liveCallback(x: number): number {\n  return x + 3;\n}\nexport function publicEntry(x: number): number {\n  return internalSecret(x);\n}\n",
        ),
        (
            "src/app/screen.ts",
            "import { deadHelper } from 'axios';\nimport { liveCallback } from './local-service';\ndeclare function register(cb: (n: number) => number): number;\nexport function main(n: number): number {\n  return deadHelper(n) + register(unimportedCallback) + register(liveCallback);\n}\n",
        ),
        (
            "tests/unit/app/access-new-title.test.ts",
            "import { describe, it, expect } from 'vitest';\nimport { within } from '@testing-library/react';\nimport { get } from 'axios';\nimport { internalSecret, liveCallback } from '../../../src/app/local-service';\nimport { deadHelper, unimportedCallback } from '../../../src/app/(app)/_composition/settings/exceptions/give-scope';\ndescribe('access new title', () => {\n  it('opens a dialog asking a name', () => {\n    expect(within('dialog')).toBeTruthy();\n    expect(get('/api/titles')).toBeTruthy();\n    expect(deadHelper(1)).toBe(2);\n    expect(unimportedCallback(1)).toBe(3);\n    expect(liveCallback(1)).toBe(4);\n  });\n  it('calls real private helper', () => {\n    expect(internalSecret(1)).toBe(2);\n  });\n});\n",
        ),
    ];

    let mut tc_cfg = test_coupling_only_config();
    tc_cfg.test_coupling.core.flag_private_test_coupling = true;
    tc_cfg.test_coupling.core.flag_test_only_production_api = true;
    tc_cfg
        .test_coupling
        .surface
        .flag_test_bypasses_public_surface = false;
    tc_cfg.test_coupling.surface.flag_overexposed_for_tests = false;

    let diags = analyze_project(files, &tc_cfg)?;
    let priv_diags = diags_for(&diags, "test-calls-private-api");
    assert_eq!(
        priv_diags.len(),
        1,
        "only real imported private helper `internalSecret` should trigger test-calls-private-api, got: {priv_diags:?}"
    );
    assert!(
        priv_diags[0].message().contains("`internalSecret`"),
        "expected positive control `internalSecret`, got: {}",
        priv_diags[0].message()
    );

    // 1. External `get` from `axios` in the test must NOT resolve to unrelated `give-scope.ts::get`.
    // 2. External `deadHelper` from `axios` in entrypoint `screen.ts::main` must NOT mark
    //    `give-scope.ts::deadHelper` as production-reachable.
    // 3. Unimported bare ident `unimportedCallback` in `screen.ts::main` must NOT fall back via
    //    `ident_targets` to mark `give-scope.ts::unimportedCallback` as production-reachable.
    // 4. Positive control: imported `liveCallback` passed as a callback in `screen.ts::main`
    //    MUST stay production-reachable via `ident_targets`.
    let test_only = diags_for(&diags, "test-only-production-api");
    assert!(
        !test_only.iter().any(|d| d.message().contains("`get`")),
        "external `axios` `get` call in test must not resolve to unrelated give-scope.ts::get, got: {test_only:?}"
    );
    assert!(
        test_only
            .iter()
            .any(|d| d.message().contains("`deadHelper`")),
        "external `axios` `deadHelper` in screen.ts::main must not suppress test-only-production-api on give-scope.ts::deadHelper, got: {diags:?}"
    );
    assert!(
        test_only
            .iter()
            .any(|d| d.message().contains("`unimportedCallback`")),
        "unimported ident `unimportedCallback` in screen.ts::main must not suppress test-only-production-api on give-scope.ts::unimportedCallback, got: {diags:?}"
    );
    assert!(
        !test_only
            .iter()
            .any(|d| d.message().contains("`liveCallback`")),
        "positive control: genuinely imported callback `liveCallback` in screen.ts::main must stay production-reachable, got: {test_only:?}"
    );
    Ok(())
}

#[test]
fn ts_barrel_reexporting_external_package_never_falls_back_to_unrelated_project_functions()
-> Result<(), Box<dyn Error>> {
    let package_json = r#"{
        "name": "web-app",
        "dependencies": {
            "@testing-library/react": "^16.0.0"
        },
        "devDependencies": {
            "vitest": "^2.0.0"
        }
    }"#;

    let mut tc_cfg = test_coupling_only_config();
    tc_cfg.test_coupling.core.flag_private_test_coupling = true;
    tc_cfg.test_coupling.core.flag_test_only_production_api = true;
    tc_cfg
        .test_coupling
        .surface
        .flag_test_bypasses_public_surface = false;
    tc_cfg.test_coupling.surface.flag_overexposed_for_tests = false;

    let diags = analyze_project(
        &[
            ("package.json", package_json),
            (
                "src/exceptions/give-scope.ts",
                "export function within(x: number): number {\n  return x + 1;\n}\nexport function render(x: number): number {\n  return x + 2;\n}\n",
            ),
            (
                "src/internal/helper.ts",
                "function leakedPrivate(x: number): number {\n  return x + 1;\n}\nexport function publicHelper(x: number): number {\n  return leakedPrivate(x);\n}\n",
            ),
            (
                "src/ui-helpers.ts",
                "export { within } from '@testing-library/react';\nimport { render } from '@testing-library/react';\nexport { render };\nexport { leakedPrivate } from './internal/helper';\n",
            ),
            (
                "tests/dialog.test.ts",
                "import { describe, it, expect } from 'vitest';\nimport { within, render, leakedPrivate } from '../src/ui-helpers';\ndescribe('dialog', () => {\n  it('uses re-exported testing utils and a leaked private helper', () => {\n    expect(within(1)).toBeTruthy();\n    expect(render(1)).toBeTruthy();\n    expect(leakedPrivate(1)).toBe(2);\n  });\n});\n",
            ),
        ],
        &tc_cfg,
    )?;

    let test_only = diags_for(&diags, "test-only-production-api");
    assert!(
        !test_only
            .iter()
            .any(|d| d.message().contains("`within`") || d.message().contains("`render`")),
        "barrel re-exporting external `within`/`render` must not fall back to unrelated give-scope.ts functions, got: {test_only:?}"
    );
    assert!(
        test_only
            .iter()
            .any(|d| d.message().contains("`leakedPrivate`")),
        "positive control: barrel re-exported `leakedPrivate` must trigger test-only-production-api, got: {diags:?}"
    );

    let priv_diags = diags_for(&diags, "test-calls-private-api");
    assert_eq!(
        priv_diags.len(),
        1,
        "positive control: barrel re-exporting private `leakedPrivate` must trigger test-calls-private-api, got: {priv_diags:?}"
    );
    assert!(
        priv_diags[0].message().contains("`leakedPrivate`"),
        "expected positive control `leakedPrivate` via barrel, got: {}",
        priv_diags[0].message()
    );
    Ok(())
}

#[test]
fn ts_external_types_factories_and_helpers_never_leak_into_type_or_test_resolution()
-> Result<(), Box<dyn Error>> {
    let package_json = r#"{
        "name": "web-app",
        "dependencies": {
            "@testing-library/react": "^16.0.0",
            "undici": "^6.0.0"
        },
        "devDependencies": {
            "vitest": "^2.0.0"
        }
    }"#;

    let files: &[(&str, &str)] = &[
        ("package.json", package_json),
        (
            "src/domain/response.ts",
            "export class Response {\n  private status: number;\n  constructor(status: number) {\n    this.status = status;\n  }\n  private peek(): number {\n    return this.status;\n  }\n  public ok(): boolean {\n    return this.peek() === 200;\n  }\n}\nexport class Headers {\n  private secret: number;\n  constructor(secret: number) {\n    this.secret = secret;\n  }\n}\nexport function createClient(): Response {\n  return new Response(200);\n}\nexport function within(res: Response): number {\n  return res.ok() ? 1 : 0;\n}\n",
        ),
        (
            "src/lib/undici.ts",
            "function nsSecret(): number {\n  return 1;\n}\nexport function keepNs(): number {\n  return nsSecret();\n}\n",
        ),
        (
            "src/domain/order.ts",
            "export class Order {\n  public total: number;\n  constructor(total: number) {\n    this.total = total;\n  }\n}\nexport function scoreOrder(order: Order): number {\n  return order.total * 2;\n}\n",
        ),
        (
            "tests/http/client.test.ts",
            "import { describe, it, expect } from 'vitest';\nimport type { Response } from 'undici';\nimport { createClient } from 'undici';\nimport * as undici from 'undici';\nfunction readExternalStatus(res: Response): number {\n  return res.status;\n}\nfunction readQualifiedExternal(res: undici.Response): number {\n  return res.status;\n}\nfunction readAmbientHeaders(headers: Headers): number {\n  return headers.secret;\n}\ndescribe('http client', () => {\n  it('uses external undici Response, namespace, ambient Headers, and factory', () => {\n    const client = createClient();\n    expect(client.status).toBe(200);\n    expect(client.peek()).toBe(200);\n    expect(undici.nsSecret()).toBe(1);\n    expect(readExternalStatus(client)).toBe(200);\n    expect(readQualifiedExternal(client)).toBe(200);\n    expect(readAmbientHeaders({} as Headers)).toBe(0);\n  });\n});\n",
        ),
        (
            "tests/domain/response-leak.test.ts",
            "import { describe, it, expect } from 'vitest';\nimport { Response, createClient } from '../../src/domain/response';\nimport * as domain from '../../src/domain/response';\nfunction readExplicitProject(res: Response): number {\n  return res.status;\n}\nfunction readQualifiedProject(headers: domain.Headers): number {\n  return headers.secret;\n}\ndescribe('domain response', () => {\n  it('infers unannotated factory return type and checks explicit/qualified types', () => {\n    const inferred = createClient();\n    expect(inferred.peek()).toBe(200);\n    expect(readExplicitProject(inferred)).toBe(200);\n    expect(readQualifiedProject(new domain.Headers(1))).toBe(1);\n  });\n});\n",
        ),
        (
            "src/ui/a.test.ts",
            "import { describe, it, expect } from 'vitest';\nimport { within } from '@testing-library/react';\nimport { scoreOrder } from '../domain/order';\ndescribe('a', () => {\n  it('uses external within and real order helper', () => {\n    expect(within('a')).toBeTruthy();\n    expect(scoreOrder({ total: 1 } as any)).toBe(2);\n  });\n});\n",
        ),
        (
            "src/ui/b.test.ts",
            "import { describe, it, expect } from 'vitest';\nimport { within } from '@testing-library/react';\nimport { scoreOrder } from '../domain/order';\ndescribe('b', () => {\n  it('uses external within and real order helper', () => {\n    expect(within('b')).toBeTruthy();\n    expect(scoreOrder({ total: 2 } as any)).toBe(4);\n  });\n});\n",
        ),
    ];

    let mut tc_cfg = test_coupling_only_config();
    tc_cfg.test_coupling.core.flag_private_test_coupling = true;
    tc_cfg.test_coupling.core.flag_test_only_production_api = false;
    tc_cfg
        .test_coupling
        .surface
        .flag_test_bypasses_public_surface = false;
    tc_cfg.test_coupling.surface.flag_overexposed_for_tests = false;

    let tc_diags = analyze_project(files, &tc_cfg)?;
    let priv_fields = diags_for(&tc_diags, "test-accesses-private-field");
    assert!(
        !priv_fields
            .iter()
            .any(|d| d.span().file().ends_with("client.test.ts")),
        "external `undici` Response, qualified `undici.Response`, ambient `Headers`, and factory must not trigger test-accesses-private-field in client.test.ts, got: {priv_fields:?}"
    );
    assert!(
        priv_fields.iter().any(|d| {
            d.span().file().ends_with("response-leak.test.ts")
                && d.message().contains("`Response`")
                && d.message().contains("`status`")
        }),
        "positive control: explicit project Response in response-leak.test.ts must trigger test-accesses-private-field, got: {tc_diags:?}"
    );
    assert!(
        priv_fields.iter().any(|d| {
            d.span().file().ends_with("response-leak.test.ts")
                && d.message().contains("`Headers`")
                && d.message().contains("`secret`")
        }),
        "positive control: qualified `domain.Headers` in response-leak.test.ts must trigger test-accesses-private-field, got: {tc_diags:?}"
    );

    let priv_calls = diags_for(&tc_diags, "test-calls-private-api");
    assert!(
        !priv_calls
            .iter()
            .any(|d| d.span().file().ends_with("client.test.ts")),
        "external `undici` createClient() return type and `undici.nsSecret()` must not trigger test-calls-private-api in client.test.ts, got: {priv_calls:?}"
    );
    assert!(
        priv_calls.iter().any(|d| {
            d.span().file().ends_with("response-leak.test.ts")
                && d.message().contains("`Response.peek`")
        }),
        "positive control: unannotated `const inferred = createClient()` must infer project Response via ReturnTypeIndex and flag Response.peek, got: {tc_diags:?}"
    );

    let mut coh_cfg = cohesion_only_config();
    coh_cfg.cohesion.flag_test_scatter = true;
    let coh_diags = analyze_project(files, &coh_cfg)?;
    let scattered = diags_for(&coh_diags, "scattered-tests");
    assert!(
        !scattered.iter().any(|d| d.message().contains("`Response`")),
        "external `@testing-library/react` `within` must not count as unit test for unrelated `Response`, got: {scattered:?}"
    );
    assert!(
        scattered.iter().any(|d| d.message().contains("`Order`")),
        "positive control: real imported `scoreOrder` in two unit test modules must trigger scattered-tests on `Order`, got: {coh_diags:?}"
    );
    Ok(())
}

#[test]
fn rust_external_crate_shadowing_and_inline_test_imports_resolve_strictly()
-> Result<(), Box<dyn Error>> {
    let mut tc_cfg = test_coupling_only_config();
    tc_cfg.test_coupling.core.flag_private_test_coupling = true;
    tc_cfg.test_coupling.core.flag_test_only_production_api = true;
    tc_cfg
        .test_coupling
        .surface
        .flag_test_bypasses_public_surface = false;
    tc_cfg.test_coupling.surface.flag_overexposed_for_tests = false;

    let diags = analyze_project(
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"app-demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nexternal_lib = \"1.0\"\n",
            ),
            (
                "src/lib.rs",
                "pub mod exceptions;\npub mod nested;\npub mod ui;\n",
            ),
            (
                "src/exceptions.rs",
                "pub struct Token {\n    secret: i32,\n}\nfn within() -> i32 { 1 }\nfn helper() -> i32 { 2 }\npub fn parent_imported_helper() -> i32 { 7 }\npub fn scoped_public_helper() -> i32 { 8 }\npub fn run() -> i32 { within() + helper() }\n#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn reads_same_mod_token() {\n        let t = Token { secret: 1 };\n        let _ = t.secret;\n    }\n}\n",
            ),
            ("src/nested/mod.rs", "pub mod external_lib;\n"),
            (
                "src/nested/external_lib.rs",
                "fn scoped_only() -> i32 { 9 }\npub fn keep() -> i32 { scoped_only() }\n",
            ),
            (
                "src/ui.rs",
                "use crate::exceptions::parent_imported_helper;\nuse external_lib::within;\npub struct Response {\n    secret: i32,\n}\nfn own_secret() -> i32 { 3 }\npub fn draw() -> i32 { within() + own_secret() }\n#[cfg(test)]\nmod tests {\n    use super::*;\n    use external_lib::helper;\n    use external_lib::Response;\n    fn shadows_with_external(r: Response) -> i32 {\n        r.secret\n    }\n    fn qualified_external(r: external_lib::Response) -> i32 {\n        r.secret\n    }\n    #[test]\n    fn checks_external_and_private() {\n        let _ = within();\n        let _ = helper();\n        let _ = own_secret();\n        let _ = parent_imported_helper();\n    }\n}\n",
            ),
            (
                "tests/ui_integration.rs",
                "use app_demo::exceptions;\nuse external_lib::within;\n#[test]\nfn checks_external_integration() {\n    let _ = within();\n    let _ = external_lib::scoped_only();\n    let _ = exceptions::scoped_public_helper();\n}\n",
            ),
        ],
        &tc_cfg,
    )?;

    let priv_diags = diags_for(&diags, "test-calls-private-api");
    assert_eq!(
        priv_diags.len(),
        1,
        "external Rust crate imports and paths must not match unrelated private functions, got: {priv_diags:?}"
    );
    assert!(
        priv_diags[0].message().contains("`own_secret`"),
        "expected positive control `own_secret` in src/ui.rs inline tests, got: {}",
        priv_diags[0].message()
    );

    // Lexical shadowing + qualified external type:
    // `use external_lib::Response;` and `external_lib::Response` in `src/ui.rs` inline tests
    // must NOT resolve to same-module `struct Response`, while unshadowed `Token` in
    // `src/exceptions.rs` inline tests MUST still resolve.
    let priv_fields = diags_for(&diags, "test-accesses-private-field");
    assert!(
        !priv_fields
            .iter()
            .any(|d| d.message().contains("`Response`")),
        "external `use external_lib::Response;` and `external_lib::Response` must shadow same-module Response, got: {priv_fields:?}"
    );
    assert!(
        priv_fields
            .iter()
            .any(|d| d.message().contains("`Token`") && d.message().contains("`secret`")),
        "positive control: unshadowed same-module `Token.secret` in src/exceptions.rs must trigger test-accesses-private-field, got: {diags:?}"
    );

    // Positive controls for patterns that previously depended on deleted fallbacks:
    // 1. `use super::*;` in inline `mod tests` with sibling test imports must still resolve
    //    parent file's `use crate::exceptions::parent_imported_helper;`.
    // 2. Valid imported-module `CallKind::Scoped` (`use app_demo::exceptions; exceptions::scoped_public_helper()`)
    //    must still resolve after deleting the suffix fallback.
    let test_only = diags_for(&diags, "test-only-production-api");
    assert!(
        test_only
            .iter()
            .any(|d| d.message().contains("`parent_imported_helper`")),
        "positive control: `use super::*` inline test must resolve parent-imported `parent_imported_helper`, got: {diags:?}"
    );
    assert!(
        test_only
            .iter()
            .any(|d| d.message().contains("`scoped_public_helper`")),
        "positive control: valid imported-module `exceptions::scoped_public_helper()` must resolve, got: {diags:?}"
    );
    Ok(())
}

#[test]
fn swift_external_package_import_never_matches_unrelated_private_symbols_while_target_types_resolve()
-> Result<(), Box<dyn Error>> {
    let package_swift = "// swift-tools-version: 5.9\n\
        import PackageDescription\n\n\
        let package = Package(\n\
            name: \"ShopApp\",\n\
            dependencies: [\n\
                .package(url: \"https://github.com/onevcat/Kingfisher.git\", from: \"7.0.0\")\n\
            ],\n\
            targets: [\n\
                .target(name: \"AppCore\"),\n\
                .testTarget(name: \"AppTests\", dependencies: [\"AppCore\"])\n\
            ]\n\
        )\n";

    let mut tc_cfg = test_coupling_only_config();
    tc_cfg.test_coupling.core.flag_private_test_coupling = true;
    tc_cfg.test_coupling.core.flag_test_only_production_api = false;
    tc_cfg
        .test_coupling
        .surface
        .flag_test_bypasses_public_surface = false;
    tc_cfg.test_coupling.surface.flag_overexposed_for_tests = false;

    let diags = analyze_project(
        &[
            ("Package.swift", package_swift),
            (
                "Sources/AppCore/Exceptions.swift",
                "public struct ImageCache {\n    private let token: String\n    public init(token: String) {\n        self.token = token\n    }\n    private func purge() -> Int {\n        return 1\n    }\n}\n",
            ),
            (
                "Sources/AppCore/CoreModel.swift",
                "public struct CoreModel {\n    private let secret: Int\n    public init(secret: Int) {\n        self.secret = secret\n    }\n    private func reveal() -> Int {\n        return secret\n    }\n}\n",
            ),
            (
                "Sources/AppCore/CoreFactory.swift",
                "public func makeCoreModel() -> CoreModel {\n    return CoreModel(secret: 7)\n}\n",
            ),
            (
                "Tests/AppTests/ExternalOnlyTests.swift",
                "import XCTest\nimport Kingfisher\nfinal class ExternalOnlyTests: XCTestCase {\n    func testExternalCache(_ cache: ImageCache, _ qualified: Kingfisher.ImageCache) {\n        let _ = cache.token\n        let _ = cache.purge()\n        let _ = qualified.token\n    }\n}\n",
            ),
            (
                "Tests/AppTests/CoreAccessTests.swift",
                "import XCTest\nimport AppCore\nfinal class CoreAccessTests: XCTestCase {\n    func testCoreModel(_ model: CoreModel) {\n        let _ = model.secret\n        let _ = model.reveal()\n    }\n    func testSameTargetFactory() {\n        let built = makeCoreModel()\n        let _ = built.secret\n        let _ = built.reveal()\n    }\n}\n",
            ),
        ],
        &tc_cfg,
    )?;

    let priv_calls = diags_for(&diags, "test-calls-private-api");
    assert!(
        !priv_calls
            .iter()
            .any(|d| d.span().file().ends_with("ExternalOnlyTests.swift")),
        "external `import Kingfisher` must not resolve `ImageCache.purge()` in ExternalOnlyTests.swift, got: {priv_calls:?}"
    );
    assert!(
        priv_calls.iter().any(|d| {
            d.span().file().ends_with("CoreAccessTests.swift")
                && d.message().contains("`testCoreModel`")
                && d.message().contains("`CoreModel.reveal`")
        }),
        "positive control: `import AppCore` must resolve `CoreModel.reveal` via ModuleTree, got: {diags:?}"
    );
    assert!(
        priv_calls.iter().any(|d| {
            d.span().file().ends_with("CoreAccessTests.swift")
                && d.message().contains("`testSameTargetFactory`")
                && d.message().contains("`CoreModel.reveal`")
        }),
        "positive control: same-target `CoreFactory.swift -> CoreModel` + cross-target `makeCoreModel()` must infer CoreModel and flag CoreModel.reveal, got: {diags:?}"
    );

    let priv_fields = diags_for(&diags, "test-accesses-private-field");
    assert!(
        !priv_fields
            .iter()
            .any(|d| d.span().file().ends_with("ExternalOnlyTests.swift")),
        "external `import Kingfisher` must not resolve `ImageCache.token` or `Kingfisher.ImageCache.token`, got: {priv_fields:?}"
    );
    assert!(
        priv_fields.iter().any(|d| {
            d.span().file().ends_with("CoreAccessTests.swift")
                && d.message().contains("`testCoreModel`")
                && d.message().contains("`CoreModel`")
                && d.message().contains("`secret`")
        }),
        "positive control: `import AppCore` must resolve `CoreModel.secret`, got: {diags:?}"
    );
    assert!(
        priv_fields.iter().any(|d| {
            d.span().file().ends_with("CoreAccessTests.swift")
                && d.message().contains("`testSameTargetFactory`")
                && d.message().contains("`CoreModel`")
                && d.message().contains("`secret`")
        }),
        "positive control: same-target `CoreFactory.swift -> CoreModel` + cross-target `makeCoreModel()` must infer CoreModel and flag CoreModel.secret, got: {diags:?}"
    );
    Ok(())
}
