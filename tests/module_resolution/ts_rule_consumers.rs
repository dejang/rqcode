use crate::{
    analyze_project, cohesion_only_config, diags_for, overtesting_only_config,
    test_coupling_only_config,
};
use std::error::Error;

#[test]
fn ts_aliased_reexports_participate_in_public_surface_and_cycles() -> Result<(), Box<dyn Error>> {
    let tsconfig = r#"{
        "compilerOptions": {
            "paths": {
                "@/*": ["./src/*"]
            }
        }
    }"#;

    // 1. Public surface check: `src/index.ts` re-exports `computeTax` via `@/domain/tax`.
    //    Importing BOTH `computeTax` and `internalHelper` from `@/domain/tax` ensures `computeTax`
    //    avoids `test-bypasses-public-surface` ONLY when the aliased re-export in `src/index.ts`
    //    places it on the public surface.
    let mut tc_cfg = test_coupling_only_config();
    tc_cfg
        .test_coupling
        .surface
        .flag_test_bypasses_public_surface = true;
    tc_cfg.test_coupling.core.flag_test_only_production_api = false;
    tc_cfg.test_coupling.surface.flag_overexposed_for_tests = false;

    let surface_diags = analyze_project(
        &[
            ("tsconfig.json", tsconfig),
            (
                "src/index.ts",
                "export { computeTax } from '@/domain/tax';\n",
            ),
            (
                "src/domain/tax.ts",
                "export function computeTax(amount: number): number { return amount * 1.2; }\nexport function internalHelper(amount: number): number { return amount + 1; }\n",
            ),
            (
                "tests/tax.test.ts",
                "import { describe, it, expect } from 'vitest';\nimport { computeTax, internalHelper } from '@/domain/tax';\ndescribe('tax', () => {\n  it('checks public and internal', () => {\n    expect(computeTax(10)).toBe(12);\n    expect(internalHelper(10)).toBe(11);\n  });\n});\n",
            ),
        ],
        &tc_cfg,
    )?;
    let bypasses = diags_for(&surface_diags, "test-bypasses-public-surface");
    assert!(
        !bypasses
            .iter()
            .any(|d| d.message().contains("`computeTax`")),
        "re-exported `computeTax` via `@/domain/tax` must be on the public surface, got: {bypasses:?}"
    );
    assert!(
        bypasses
            .iter()
            .any(|d| d.message().contains("`internalHelper`")),
        "`internalHelper` (not re-exported from src/index.ts) imported via `@/domain/tax` must trigger test-bypasses-public-surface, got: {surface_diags:?}"
    );

    // 2. Re-export cycle through `@/` alias paired with relative re-export.
    let coh_cfg = cohesion_only_config();
    let reexport_cycle = analyze_project(
        &[
            ("tsconfig.json", tsconfig),
            ("src/a.ts", "export class A {}\nexport { B } from '@/b';\n"),
            ("src/b.ts", "export class B {}\nexport { A } from './a';\n"),
        ],
        &coh_cfg,
    )?;
    assert_eq!(
        diags_for(&reexport_cycle, "cyclic-module-dependency").len(),
        1,
        "expected 1 cycle for aliased re-exports, got: {reexport_cycle:?}"
    );
    Ok(())
}

#[test]
fn ts_aliased_imports_resolve_for_overtesting_and_internal_module_mocks()
-> Result<(), Box<dyn Error>> {
    // Under TypeScript semantics, when `baseUrl` is set (`"./src"`), `paths` targets resolve
    // relative to `baseUrl`, so `"@/*": ["./*"]` maps to `./src/*`.
    let tsconfig = r#"{
        "compilerOptions": {
            "baseUrl": "./src",
            "paths": {
                "@/*": ["./*"]
            }
        }
    }"#;
    let package_json = r#"{
        "name": "shop",
        "dependencies": {
            "custom-http": "^2.0.0"
        }
    }"#;

    // 1. Overtesting resolves `@/pricing` to trivial identity `getFee` (and does NOT flag non-trivial `addFee`).
    let ot_cfg = overtesting_only_config();
    let ot_diags = analyze_project(
        &[
            ("tsconfig.json", tsconfig),
            (
                "src/pricing.ts",
                "export function getFee(x: number): number {\n  return x;\n}\nexport function addFee(x: number): number {\n  return x + 1;\n}\n",
            ),
            (
                "tests/pricing.test.ts",
                "import { describe, it, expect } from 'vitest';\nimport { getFee, addFee } from '@/pricing';\ndescribe('pricing', () => {\n  it('returns fee', () => {\n    expect(getFee(2)).toBe(2);\n  });\n  it('adds fee', () => {\n    expect(addFee(2)).toBe(3);\n  });\n});\n",
            ),
        ],
        &ot_cfg,
    )?;
    let trivial = diags_for(&ot_diags, "trivial-test-target");
    assert!(
        trivial.iter().any(|d| d.message().contains("`getFee`")),
        "expected trivial-test-target for `@/pricing` identity `getFee`, got: {ot_diags:?}"
    );
    assert!(
        !trivial.iter().any(|d| d.message().contains("`addFee`")),
        "non-trivial binary `addFee` must not be flagged, got: {trivial:?}"
    );

    // 2. `vi.mock('@/services/discount')` resolves to pure internal module -> flags internal collaborator mock,
    //    while `vi.mock('custom-http')` (declared in package.json dependencies) intentionally takes
    //    precedence over `baseUrl` bare fallback so it does NOT resolve to `src/custom-http.ts`.
    let mut tc_cfg = test_coupling_only_config();
    tc_cfg.test_coupling.core.flag_test_only_production_api = false;
    tc_cfg.test_coupling.core.flag_private_test_coupling = false;
    tc_cfg
        .test_coupling
        .surface
        .flag_test_bypasses_public_surface = false;
    tc_cfg.test_coupling.surface.flag_overexposed_for_tests = false;
    tc_cfg
        .test_coupling
        .mocking
        .flag_test_mocks_internal_collaborator = true;

    let mock_diags = analyze_project(
        &[
            ("tsconfig.json", tsconfig),
            ("package.json", package_json),
            (
                "src/services/discount.ts",
                "export function applyCoupon(total: number): number {\n  return total * 0.9;\n}\n",
            ),
            (
                "src/custom-http.ts",
                "export function get(url: string): string {\n  return url;\n}\n",
            ),
            (
                "src/checkout.ts",
                "import { applyCoupon } from '@/services/discount';\nexport function checkout(total: number): number {\n  return applyCoupon(total);\n}\n",
            ),
            (
                "tests/checkout.test.ts",
                "import { describe, it, expect, vi } from 'vitest';\nimport { checkout } from '@/checkout';\nvi.mock('@/services/discount', () => ({ applyCoupon: vi.fn(() => 90) }));\nvi.mock('custom-http', () => ({ get: vi.fn() }));\ndescribe('checkout', () => {\n  it('applies discount', () => {\n    expect(checkout(100)).toBe(90);\n  });\n});\n",
            ),
        ],
        &tc_cfg,
    )?;
    let internal_mocks = diags_for(&mock_diags, "test-mocks-internal-collaborator");
    assert_eq!(
        internal_mocks.len(),
        1,
        "expected exactly 1 internal collaborator mock for `@/services/discount`, got: {mock_diags:?}"
    );
    assert!(
        internal_mocks[0]
            .message()
            .contains("`@/services/discount`"),
        "expected mock diagnostic to reference `@/services/discount`, got: {}",
        internal_mocks[0].message()
    );
    Ok(())
}

#[test]
fn ts_aliased_edges_count_in_cohesion_architectural_crossing() -> Result<(), Box<dyn Error>> {
    let mut cfg = cohesion_only_config();
    cfg.cohesion.crossing.enabled = true;
    cfg.cohesion.crossing.min_fan_in = 2;
    cfg.cohesion.crossing.min_fan_out = 2;
    cfg.cohesion.crossing.min_graph_modules = 1;
    cfg.cohesion.crossing.quantile = 0.5;

    let tsconfig = r#"{
        "compilerOptions": {
            "paths": {
                "@/*": ["./src/*"]
            }
        }
    }"#;

    let diags = analyze_project(
        &[
            ("tsconfig.json", tsconfig),
            (
                "src/c1.ts",
                "import { hub } from '@/hub';\nexport function c1(): number { return hub(); }\n",
            ),
            (
                "src/c2.ts",
                "import { hub } from '@/hub';\nexport function c2(): number { return hub(); }\n",
            ),
            (
                "src/hub.ts",
                "import { d1 } from '@/d1';\nimport { d2 } from '@/d2';\nexport function hub(): number { return d1() + d2(); }\n",
            ),
            ("src/d1.ts", "export function d1(): number { return 1; }\n"),
            ("src/d2.ts", "export function d2(): number { return 2; }\n"),
        ],
        &cfg,
    )?;
    let crossings = diags_for(&diags, "architectural-crossing");
    assert!(
        crossings.iter().any(|d| d.message().contains("`src::hub`")),
        "expected architectural-crossing on `src::hub` from aliased `@/` edges, got: {diags:?}"
    );
    Ok(())
}
