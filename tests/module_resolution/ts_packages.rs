use crate::{analyze_project, cohesion_only_config, diags_for};
use std::error::Error;

#[test]
fn ts_package_subpath_imports_esm_js_extension_and_directory_index_resolve()
-> Result<(), Box<dyn Error>> {
    let cfg = cohesion_only_config();
    let tsconfig = r#"{
        "compilerOptions": {
            "moduleResolution": "bundler",
            "paths": {
                "@core/*": ["./src/core/*"]
            }
        }
    }"#;
    let package_json = r##"{
        "name": "web-app",
        "imports": {
            "#internal/*": "./src/internal/*"
        }
    }"##;

    // 1. `#internal/*` subpath import + ESM `.js` -> `.ts` paired with plain relative return edge.
    let subpath_cycle = analyze_project(
        &[
            ("tsconfig.json", tsconfig),
            ("package.json", package_json),
            (
                "src/app.ts",
                "import { beta } from '#internal/beta.js';\nexport function alpha(): number { return beta(); }\n",
            ),
            (
                "src/internal/beta.ts",
                "import { alpha } from '../app';\nexport function beta(): number { return alpha(); }\n",
            ),
        ],
        &cfg,
    )?;
    let subpath_cycles = diags_for(&subpath_cycle, "cyclic-module-dependency");
    assert_eq!(
        subpath_cycles.len(),
        1,
        "expected 1 cycle through package.json #internal/*.js import, got: {subpath_cycle:?}"
    );

    // 2. Directory `index.ts` via `@core/pkg` paired with plain relative return edge.
    let index_cycle = analyze_project(
        &[
            ("tsconfig.json", tsconfig),
            (
                "src/core/pkg/index.ts",
                "import { caller } from '../../caller';\nexport function pkgFn(): number { return caller(); }\n",
            ),
            (
                "src/caller.ts",
                "import { pkgFn } from '@core/pkg';\nexport function caller(): number { return pkgFn(); }\n",
            ),
        ],
        &cfg,
    )?;
    let index_cycles = diags_for(&index_cycle, "cyclic-module-dependency");
    assert_eq!(
        index_cycles.len(),
        1,
        "expected 1 cycle through directory index @core/pkg -> src/core/pkg/index.ts, got: {index_cycle:?}"
    );
    let msg = index_cycles[0].message();
    assert!(
        msg.contains("src::core::pkg") && msg.contains("src::caller"),
        "expected cycle between src::core::pkg and src::caller, got: {msg}"
    );
    Ok(())
}

#[test]
fn ts_workspace_packages_conditional_and_subpath_exports_resolve() -> Result<(), Box<dyn Error>> {
    let cfg = cohesion_only_config();
    let root_pkg = r#"{
        "name": "monorepo",
        "private": true,
        "workspaces": ["packages/*"]
    }"#;
    let core_pkg = r#"{
        "name": "@acme/core",
        "exports": {
            ".": {
                "types": "./src/index.ts",
                "import": "./dist/index.js"
            },
            "./utils": "./src/utils.ts"
        }
    }"#;
    let ui_pkg = r#"{
        "name": "@acme/ui",
        "main": "./src/index.ts"
    }"#;

    // 1. Conditional `"."` exports object: `@acme/core` resolves through `{ "types": "./src/index.ts" }`
    //    (not missing `./dist/index.js`) to form a cycle with `@acme/ui`.
    let conditional_dot = analyze_project(
        &[
            ("package.json", root_pkg),
            ("packages/core/package.json", core_pkg),
            ("packages/ui/package.json", ui_pkg),
            (
                "packages/core/src/index.ts",
                "import { renderWidget } from '@acme/ui';\nexport function coreEntry(): string { return renderWidget(); }\n",
            ),
            (
                "packages/ui/src/index.ts",
                "import { coreEntry } from '@acme/core';\nexport function renderWidget(): string { return coreEntry(); }\n",
            ),
        ],
        &cfg,
    )?;
    assert_eq!(
        diags_for(&conditional_dot, "cyclic-module-dependency").len(),
        1,
        "expected 1 cycle through conditional '.' exports object on @acme/core, got: {conditional_dot:?}"
    );

    // 2. Subpath export: `@acme/core/utils` -> `./src/utils.ts`.
    let subpath_export = analyze_project(
        &[
            ("package.json", root_pkg),
            ("packages/core/package.json", core_pkg),
            ("packages/ui/package.json", ui_pkg),
            (
                "packages/core/src/utils.ts",
                "import { renderWidget } from '@acme/ui';\nexport function fmt(): string { return renderWidget(); }\n",
            ),
            (
                "packages/ui/src/index.ts",
                "import { fmt } from '@acme/core/utils';\nexport function renderWidget(): string { return fmt(); }\n",
            ),
        ],
        &cfg,
    )?;
    assert_eq!(
        diags_for(&subpath_export, "cyclic-module-dependency").len(),
        1,
        "expected 1 cycle through subpath export @acme/core/utils, got: {subpath_export:?}"
    );
    Ok(())
}

#[test]
fn ts_workspace_unlisted_packages_and_declared_deps_stay_isolated() -> Result<(), Box<dyn Error>> {
    let cfg = cohesion_only_config();
    let root_pkg = r#"{
        "name": "monorepo",
        "private": true,
        "workspaces": ["packages/*"],
        "dependencies": {
            "custom-http": "^2.0.0"
        }
    }"#;
    let core_pkg = r#"{
        "name": "@acme/core",
        "exports": {
            ".": {
                "types": "./src/index.ts",
                "import": "./dist/index.js"
            }
        }
    }"#;
    let outside_pkg = r#"{
        "name": "@acme/unlisted",
        "main": "./src/index.ts"
    }"#;

    // 1. Negative control: package OUTSIDE `workspaces` globs (`extras/unlisted`) must NOT resolve.
    let outside = analyze_project(
        &[
            ("package.json", root_pkg),
            ("packages/core/package.json", core_pkg),
            ("extras/unlisted/package.json", outside_pkg),
            (
                "packages/core/src/index.ts",
                "import { extFn } from '@acme/unlisted';\nexport function coreFn(): number { return extFn(); }\n",
            ),
            (
                "extras/unlisted/src/index.ts",
                "import { coreFn } from '@acme/core';\nexport function extFn(): number { return coreFn(); }\n",
            ),
        ],
        &cfg,
    )?;
    assert!(
        diags_for(&outside, "cyclic-module-dependency").is_empty(),
        "unlisted package outside workspaces globs must not resolve, got: {outside:?}"
    );

    // 2. Deliberate rqcode static-analysis policy (matching runtime Node/bundler resolution without
    //    `node_modules`): a bare specifier declared in `package.json` dependencies (`custom-http`)
    //    is treated as an external package and takes precedence over `baseUrl` bare fallback, while
    //    an undeclared bare import (`shared/fmt`) STILL resolves through `baseUrl: "./src"`.
    let baseurl_src_tsconfig = r#"{
        "compilerOptions": {
            "baseUrl": "./src"
        }
    }"#;
    let external_collision = analyze_project(
        &[
            ("package.json", root_pkg),
            ("tsconfig.json", baseurl_src_tsconfig),
            (
                "src/client.ts",
                "import { send } from 'custom-http';\nexport function run(): number { return send(); }\n",
            ),
            (
                "src/custom-http.ts",
                "import { run } from './client';\nexport function send(): number { return run(); }\n",
            ),
            (
                "src/view.ts",
                "import { fmt } from 'shared/fmt';\nexport function view(): number { return fmt(); }\n",
            ),
            (
                "src/shared/fmt.ts",
                "import { view } from '../view';\nexport function fmt(): number { return view(); }\n",
            ),
        ],
        &cfg,
    )?;
    let cycles = diags_for(&external_collision, "cyclic-module-dependency");
    assert_eq!(
        cycles.len(),
        1,
        "expected exactly 1 cycle (undeclared baseUrl `shared/fmt`), not `custom-http`, got: {external_collision:?}"
    );
    let msg = cycles[0].message();
    assert!(
        msg.contains("src::shared::fmt") && msg.contains("src::view") && !msg.contains("custom"),
        "expected cycle only between src::shared::fmt and src::view, got: {msg}"
    );
    Ok(())
}
