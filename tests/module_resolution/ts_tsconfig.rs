use crate::{analyze_project, assert_no_rule, cohesion_only_config, diags_for};
use std::error::Error;

#[test]
fn ts_tsconfig_paths_without_baseurl_and_with_baseurl_resolve_edges() -> Result<(), Box<dyn Error>>
{
    let cfg = cohesion_only_config();

    // 1. Modern TS 4.1+/5.x+ `paths` WITHOUT `baseUrl` (relative to tsconfig directory),
    //    JSONC comments, trailing commas, multiple fallback entries, and exact alias.
    let modern_tsconfig = r#"{
        // JSONC line comment with trailing commas
        "compilerOptions": {
            /* block comment */
            "paths": {
                "@/*": ["./generated/*", "./src/*"],
                "@config": ["./src/config.ts"],
            },
        },
    }"#;

    let alias_cycle = analyze_project(
        &[
            ("tsconfig.json", modern_tsconfig),
            (
                "src/app/a.ts",
                "import { b } from '@/app/b';\nexport function a(): number { return b() + 1; }\n",
            ),
            (
                "src/app/b.ts",
                "import { a } from './a';\nexport function b(): number { return a() + 1; }\n",
            ),
        ],
        &cfg,
    )?;
    let alias_cycles = diags_for(&alias_cycle, "cyclic-module-dependency");
    assert_eq!(
        alias_cycles.len(),
        1,
        "expected 1 cycle through paths without baseUrl (second fallback ./src/*), got: {alias_cycle:?}"
    );
    let msg = alias_cycles[0].message();
    assert!(
        msg.contains("src::app::a") && msg.contains("src::app::b"),
        "expected cycle between src::app::a and src::app::b, got: {msg}"
    );

    // Exact (non-wildcard) alias `@config` -> `./src/config.ts`.
    let exact_cycle = analyze_project(
        &[
            ("tsconfig.json", modern_tsconfig),
            (
                "src/app/entry.ts",
                "import { cfgVal } from '@config';\nexport function entry(): number { return cfgVal(); }\n",
            ),
            (
                "src/config.ts",
                "import { entry } from './app/entry';\nexport function cfgVal(): number { return entry(); }\n",
            ),
        ],
        &cfg,
    )?;
    assert_eq!(
        diags_for(&exact_cycle, "cyclic-module-dependency").len(),
        1,
        "expected 1 cycle through exact alias @config, got: {exact_cycle:?}"
    );

    // Negative control: bare `src/shared/y` MUST NOT resolve when `baseUrl` is absent.
    let no_baseurl_bare = analyze_project(
        &[
            ("tsconfig.json", modern_tsconfig),
            (
                "src/shared/x.ts",
                "import { y } from 'src/shared/y';\nexport function x(): number { return y(); }\n",
            ),
            (
                "src/shared/y.ts",
                "import { x } from './x';\nexport function y(): number { return x(); }\n",
            ),
        ],
        &cfg,
    )?;
    assert_no_rule(&no_baseurl_bare, "cyclic-module-dependency");

    // 2. With `baseUrl: "."`, bare `src/shared/y` resolves.
    let baseurl_tsconfig = r#"{
        "compilerOptions": {
            "baseUrl": ".",
            "paths": {
                "shared/*": ["src/shared/*"]
            }
        }
    }"#;
    let baseurl_cycle = analyze_project(
        &[
            ("tsconfig.json", baseurl_tsconfig),
            (
                "src/shared/x.ts",
                "import { y } from 'src/shared/y';\nexport function x(): number { return y(); }\n",
            ),
            (
                "src/shared/y.ts",
                "import { x } from './x';\nexport function y(): number { return x(); }\n",
            ),
        ],
        &cfg,
    )?;
    assert_eq!(
        diags_for(&baseurl_cycle, "cyclic-module-dependency").len(),
        1,
        "expected 1 cycle through baseUrl bare specifier, got: {baseurl_cycle:?}"
    );
    Ok(())
}

#[test]
fn ts_tsconfig_extends_references_and_child_override_semantics() -> Result<(), Box<dyn Error>> {
    let cfg = cohesion_only_config();

    // 1. Cross-directory `extends`: inherited `paths` resolve relative to base config directory.
    let root_base = r#"{
        "compilerOptions": {
            "paths": {
                "@shared/*": ["./packages/shared/src/*"]
            }
        }
    }"#;
    let web_child = r#"{
        "extends": "../../tsconfig.base.json",
        "compilerOptions": {
            "strict": true
        }
    }"#;
    let cross_dir = analyze_project(
        &[
            ("tsconfig.base.json", root_base),
            ("apps/web/tsconfig.json", web_child),
            (
                "apps/web/src/page.ts",
                "import { helper } from '@shared/helper';\nexport function page(): number { return helper(); }\n",
            ),
            (
                "packages/shared/src/helper.ts",
                "import { page } from '../../../apps/web/src/page';\nexport function helper(): number { return page(); }\n",
            ),
        ],
        &cfg,
    )?;
    assert_eq!(
        diags_for(&cross_dir, "cyclic-module-dependency").len(),
        1,
        "expected inherited @shared/* to resolve relative to root tsconfig.base.json, got: {cross_dir:?}"
    );

    // 2. Child `paths` REPLACES parent `paths` (does not merge) per TypeScript semantics.
    let child_overrides = r#"{
        "extends": "../../tsconfig.base.json",
        "compilerOptions": {
            "paths": {
                "@web/*": ["./src/*"]
            }
        }
    }"#;
    let overridden = analyze_project(
        &[
            ("tsconfig.base.json", root_base),
            ("apps/web/tsconfig.json", child_overrides),
            (
                "apps/web/src/page.ts",
                "import { helper } from '@shared/helper';\nexport function page(): number { return helper(); }\n",
            ),
            (
                "packages/shared/src/helper.ts",
                "import { page } from '../../../apps/web/src/page';\nexport function helper(): number { return page(); }\n",
            ),
        ],
        &cfg,
    )?;
    assert_no_rule(&overridden, "cyclic-module-dependency");

    // 3. Vite-style solution `tsconfig.json` with `"files": []` and `"references"` -> `tsconfig.app.json`.
    let solution_tsconfig = r#"{
        "files": [],
        "references": [
            { "path": "./tsconfig.app.json" }
        ]
    }"#;
    let app_tsconfig = r#"{
        "compilerOptions": {
            "paths": {
                "@/*": ["./src/*"]
            }
        },
        "include": ["src"]
    }"#;
    let vite_cycle = analyze_project(
        &[
            ("tsconfig.json", solution_tsconfig),
            ("tsconfig.app.json", app_tsconfig),
            (
                "src/a.ts",
                "import { b } from '@/b';\nexport function a(): number { return b(); }\n",
            ),
            (
                "src/b.ts",
                "import { a } from './a';\nexport function b(): number { return a(); }\n",
            ),
        ],
        &cfg,
    )?;
    assert_eq!(
        diags_for(&vite_cycle, "cyclic-module-dependency").len(),
        1,
        "expected Vite-style referenced tsconfig.app.json paths to resolve, got: {vite_cycle:?}"
    );
    Ok(())
}

#[test]
fn ts_nested_monorepo_tsconfig_isolates_apps_in_both_directions() -> Result<(), Box<dyn Error>> {
    let cfg = cohesion_only_config();
    let app_tsconfig = r#"{
        "compilerOptions": {
            "paths": {
                "@/*": ["./src/*"]
            }
        }
    }"#;

    // 1. Opposite-direction acyclic edges across apps: swapped configs create a false cycle.
    let acyclic_opposite = analyze_project(
        &[
            ("apps/web/tsconfig.json", app_tsconfig),
            (
                "apps/web/src/a.ts",
                "import { b } from '@/b';\nexport function a(): number { return b(); }\n",
            ),
            (
                "apps/web/src/b.ts",
                "export function b(): number { return 1; }\n",
            ),
            ("apps/admin/tsconfig.json", app_tsconfig),
            (
                "apps/admin/src/a.ts",
                "export function a(): number { return 2; }\n",
            ),
            (
                "apps/admin/src/b.ts",
                "import { a } from '@/a';\nexport function b(): number { return a(); }\n",
            ),
        ],
        &cfg,
    )?;
    assert_no_rule(&acyclic_opposite, "cyclic-module-dependency");

    // 2. Independent `@/` cycles in BOTH `apps/web` AND `apps/admin`: catches admin-only,
    //    web-only, and merged-config bugs regardless of directory traversal order.
    let dual_cycles = analyze_project(
        &[
            ("apps/web/tsconfig.json", app_tsconfig),
            (
                "apps/web/src/a.ts",
                "import { b } from '@/b';\nexport function a(): number { return b(); }\n",
            ),
            (
                "apps/web/src/b.ts",
                "import { a } from '@/a';\nexport function b(): number { return a(); }\n",
            ),
            ("apps/admin/tsconfig.json", app_tsconfig),
            (
                "apps/admin/src/a.ts",
                "import { b } from '@/b';\nexport function a(): number { return b(); }\n",
            ),
            (
                "apps/admin/src/b.ts",
                "import { a } from '@/a';\nexport function b(): number { return a(); }\n",
            ),
        ],
        &cfg,
    )?;
    let cycles = diags_for(&dual_cycles, "cyclic-module-dependency");
    assert_eq!(
        cycles.len(),
        2,
        "expected 2 isolated per-app cycles (one in web, one in admin), got: {dual_cycles:?}"
    );
    let has_web_only = cycles.iter().any(|d| {
        let m = d.message();
        m.contains("apps::web::src::a") && m.contains("apps::web::src::b") && !m.contains("admin")
    });
    let has_admin_only = cycles.iter().any(|d| {
        let m = d.message();
        m.contains("apps::admin::src::a") && m.contains("apps::admin::src::b") && !m.contains("web")
    });
    assert!(
        has_web_only && has_admin_only,
        "expected one isolated web cycle and one isolated admin cycle, got: {cycles:?}"
    );
    Ok(())
}

#[test]
fn ts_malformed_cyclic_and_external_extends_manifests_degrade_gracefully()
-> Result<(), Box<dyn Error>> {
    let cfg = cohesion_only_config();

    // 1. Uninstalled npm preset in `extends` still resolves local `paths` without returning Err.
    let npm_extends = r#"{
        "extends": "@tsconfig/node20/tsconfig.json",
        "compilerOptions": {
            "paths": {
                "@/*": ["./src/*"]
            }
        }
    }"#;
    let diags = analyze_project(
        &[
            ("tsconfig.json", npm_extends),
            (
                "src/a.ts",
                "import { b } from '@/b';\nexport function a(): number { return b(); }\n",
            ),
            (
                "src/b.ts",
                "import { a } from './a';\nexport function b(): number { return a(); }\n",
            ),
        ],
        &cfg,
    )?;
    assert_eq!(
        diags_for(&diags, "cyclic-module-dependency").len(),
        1,
        "uninstalled npm extends must degrade gracefully while honoring local paths, got: {diags:?}"
    );

    // 2. Cyclic `extends` (`tsconfig.json` -> `tsconfig.b.json` -> `tsconfig.json`) terminates cleanly.
    let cyclic_a = r#"{
        "extends": "./tsconfig.b.json",
        "compilerOptions": {
            "paths": {
                "@/*": ["./src/*"]
            }
        }
    }"#;
    let cyclic_b = r#"{ "extends": "./tsconfig.json" }"#;
    let cyclic_ext = analyze_project(
        &[
            ("tsconfig.json", cyclic_a),
            ("tsconfig.b.json", cyclic_b),
            (
                "src/a.ts",
                "import { b } from '@/b';\nexport function a(): number { return b(); }\n",
            ),
            (
                "src/b.ts",
                "import { a } from './a';\nexport function b(): number { return a(); }\n",
            ),
        ],
        &cfg,
    )?;
    assert_eq!(
        diags_for(&cyclic_ext, "cyclic-module-dependency").len(),
        1,
        "cyclic tsconfig extends must terminate cleanly and resolve local paths, got: {cyclic_ext:?}"
    );

    // 3. Malformed JSON in tsconfig.json and package.json must not fail analysis; relative imports still work.
    let malformed = analyze_project(
        &[
            ("tsconfig.json", "{ broken json"),
            ("package.json", "{ also broken"),
            (
                "src/a.ts",
                "import { b } from './b';\nexport function a(): number { return b(); }\n",
            ),
            (
                "src/b.ts",
                "import { a } from './a';\nexport function b(): number { return a(); }\n",
            ),
        ],
        &cfg,
    )?;
    assert_eq!(
        diags_for(&malformed, "cyclic-module-dependency").len(),
        1,
        "malformed TS manifests must not crash analysis; relative cycle still detected, got: {malformed:?}"
    );
    Ok(())
}
