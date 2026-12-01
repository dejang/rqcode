use super::{analyze_project, diags_for, test_coupling_only_config};
use std::error::Error;

#[test]
fn nested_rust_crates_and_scoped_paths_resolve_without_test_only_false_positives()
-> Result<(), Box<dyn Error>> {
    let files: &[(&str, &str)] = &[
        ("package.json", r#"{"name": "desktop-ui"}"#),
        (
            "src/app.ts",
            "export function boot(): number { return 1; }\n",
        ),
        (
            "src-tauri/Cargo.toml",
            "[package]\nname = \"desktop-app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[lib]\nname = \"desktop_app_lib\"\n\n[dependencies]\napp-core = { path = \"core\" }\n",
        ),
        (
            "src-tauri/src/main.rs",
            "fn main() {\n    desktop_app_lib::run();\n}\n",
        ),
        (
            "src-tauri/src/lib.rs",
            "mod commands;\nmod inject;\npub fn run() {\n    let _ = tauri::generate_handler![commands::process_audio];\n}\n",
        ),
        (
            "src-tauri/src/commands.rs",
            "use app_core::text_format::clean_text;\nuse crate::inject::TextInjector;\npub fn process_audio(s: &str) -> String {\n    let _ = app_core::recording::write_wav(s);\n    let out = clean_text(s);\n    TextInjector::new().type_text(&out);\n    out\n}\n",
        ),
        (
            "src-tauri/src/inject/mod.rs",
            "#[cfg(target_os = \"macos\")]\nmod macos;\n#[cfg(target_os = \"windows\")]\nmod windows;\n#[cfg(target_os = \"macos\")]\nuse macos::MacosInjector as PlatformInjector;\n#[cfg(target_os = \"windows\")]\nuse windows::WindowsInjector as PlatformInjector;\npub(crate) trait TextInject {\n    fn type_text(&self, text: &str);\n}\npub(crate) struct TextInjector {\n    inner: PlatformInjector,\n}\nimpl TextInjector {\n    pub(crate) fn new() -> Self {\n        Self { inner: PlatformInjector::new() }\n    }\n    pub(crate) fn type_text(&self, text: &str) {\n        self.inner.type_text(text);\n    }\n}\n",
        ),
        (
            "src-tauri/src/inject/macos.rs",
            "use super::TextInject;\npub(crate) struct TransientPasteboard;\nimpl TransientPasteboard {\n    pub(crate) fn new() -> Self { Self }\n    pub(crate) fn with_text(&self, _text: &str) {\n        self.restore();\n    }\n    fn restore(&self) {}\n}\npub(crate) struct MacosInjector;\nimpl MacosInjector {\n    pub(crate) fn new() -> Self { Self }\n    fn paste(&self, text: &str) {\n        TransientPasteboard::new().with_text(text);\n    }\n}\nimpl TextInject for MacosInjector {\n    fn type_text(&self, text: &str) {\n        self.paste(text);\n    }\n}\n#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn restores_pasteboard() {\n        TransientPasteboard::new().with_text(\"hi\");\n    }\n}\n",
        ),
        (
            "src-tauri/src/inject/windows.rs",
            "use super::TextInject;\npub(crate) struct WindowsInjector;\nimpl WindowsInjector {\n    pub(crate) fn new() -> Self { Self }\n}\nimpl TextInject for WindowsInjector {\n    fn type_text(&self, _text: &str) {}\n}\n",
        ),
        (
            "src-tauri/core/Cargo.toml",
            "[package]\nname = \"app-core\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "src-tauri/core/src/lib.rs",
            "mod conventions;\npub mod recording;\npub mod text_format;\nfn inline_shared() -> i32 {\n    1\n}\n#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn checks_root_shared() {\n        assert_eq!(inline_shared(), 1);\n    }\n}\n",
        ),
        (
            "src-tauri/core/src/conventions.rs",
            "pub(crate) fn apply_conventions(s: &str) -> String {\n    let g = number_gap(s);\n    space(g)\n}\nfn space(s: &str) -> String {\n    s.to_string()\n}\nfn number_gap(s: &str) -> &str {\n    s\n}\nfn truly_dead_helper() -> usize {\n    42\n}\n#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn converts_numbers() {\n        assert_eq!(apply_conventions(\"1\"), \"1\");\n        assert_eq!(truly_dead_helper(), 42);\n    }\n}\n",
        ),
        (
            "src-tauri/core/src/recording.rs",
            "pub fn write_wav(path: &str) -> bool {\n    !path.is_empty()\n}\n#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn writes_wav() {\n        assert!(write_wav(\"a.wav\"));\n    }\n}\n",
        ),
        (
            "src-tauri/core/src/text_format.rs",
            "pub fn clean_text(s: &str) -> String {\n    let trimmed = remove_repeats(s);\n    crate::conventions::apply_conventions(trimmed)\n}\nfn remove_repeats(s: &str) -> &str {\n    s\n}\nfn inline_shared() -> i32 {\n    2\n}\nfn macro_shared() -> i32 {\n    3\n}\nconst _INLINE_ENTRY: fn() -> i32 = inner::run_inline;\npub mod inner {\n    pub fn run_inline() -> i32 {\n        debug_assert_eq!(super::macro_shared(), 3);\n        super::inline_shared()\n    }\n}\n#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn cleans_repeats() {\n        assert_eq!(clean_text(\"hi\"), \"hi\");\n        assert_eq!(inline_shared(), 2);\n        assert_eq!(macro_shared(), 3);\n    }\n}\n",
        ),
        (
            "src/native/Cargo.toml",
            "[package]\nname = \"native-addon\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "src/native/src/main.rs",
            "fn main() {\n    let _ = native_addon::a::invoke_native(&native_addon::Worker);\n}\n",
        ),
        (
            "src/native/src/lib.rs",
            "pub mod a;\nmod util;\npub trait Runner {\n    fn run_job(&self) -> i32;\n}\npub struct Worker;\n",
        ),
        (
            "src/native/src/util.rs",
            "pub(crate) fn native_helper() -> i32 {\n    7\n}\n#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn checks_helper() {\n        assert_eq!(native_helper(), 7);\n    }\n}\n",
        ),
        (
            "src/native/src/a.rs",
            "impl super::Runner for super::Worker {\n    fn run_job(&self) -> i32 {\n        super::util::native_helper()\n    }\n}\npub fn invoke_native(w: &super::Worker) -> i32 {\n    w.run_job()\n}\n",
        ),
    ];

    let mut cfg = test_coupling_only_config();
    cfg.test_coupling.core.flag_test_only_production_api = true;
    cfg.test_coupling.public_api_scope = rqcode::config::PublicApiScope::All;

    let diags = analyze_project(files, &cfg)?;
    let test_only = diags_for(&diags, "test-only-production-api");
    let flagged: Vec<&str> = test_only.iter().map(|d| d.message()).collect();
    assert_eq!(
        test_only.len(),
        2,
        "expected ONLY `truly_dead_helper` and root `lib.rs::inline_shared` to be flagged, got: {flagged:?}"
    );
    assert!(
        test_only
            .iter()
            .any(|d| d.message().contains("`truly_dead_helper`")),
        "expected `truly_dead_helper` to be flagged, got: {flagged:?}"
    );
    assert!(
        test_only.iter().any(|d| {
            d.span().file().ends_with("core/src/lib.rs") && d.message().contains("`inline_shared`")
        }),
        "non-test inline `mod inner` calling `super::inline_shared()` must resolve to `text_format.rs`, got: {flagged:?}"
    );
    Ok(())
}

#[test]
fn cargo_workspace_preserves_inline_module_super_imports_and_normalized_types()
-> Result<(), Box<dyn Error>> {
    let files: &[(&str, &str)] = &[
        ("Cargo.toml", "[workspace]\nmembers = [\"core\"]\n"),
        (
            "core/Cargo.toml",
            "[package]\nname = \"core\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "core/src/main.rs",
            "fn main() {\n    let _ = core::boot();\n}\n",
        ),
        (
            "core/src/lib.rs",
            "pub mod text_format;\nmod util;\npub struct Widget;\nimpl Widget {\n    pub fn render_widget(&self) -> i32 {\n        0\n    }\n}\npub fn boot() -> i32 {\n    root_inner::run_root() + text_format::run_all()\n}\npub mod root_inner {\n    use super::util::root_helper;\n    pub fn run_root() -> i32 {\n        root_helper()\n    }\n}\n#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn checks_root_widget() {\n        assert_eq!(Widget.render_widget(), 0);\n    }\n}\n",
        ),
        (
            "core/src/util.rs",
            "pub(crate) fn root_helper() -> i32 {\n    7\n}\n#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn checks_root_helper() {\n        assert_eq!(root_helper(), 7);\n    }\n}\n",
        ),
        (
            "core/src/text_format/widgets.rs",
            "pub fn render() -> i32 {\n    1\n}\n#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn renders_widget() {\n        assert_eq!(render(), 1);\n    }\n}\n",
        ),
        (
            "core/src/text_format.rs",
            "mod widgets;\npub struct Widget;\npub fn run_all() -> i32 {\n    inner::run(&Widget)\n}\nfn nested_test_only() -> i32 {\n    9\n}\npub mod inner {\n    use super::widgets::render;\n    impl super::Widget {\n        pub fn render_widget(&self) -> i32 {\n            render()\n        }\n    }\n    pub fn run(w: &super::Widget) -> i32 {\n        w.render_widget()\n    }\n}\n#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn renders_local_widget() {\n        assert_eq!(Widget.render_widget(), 1);\n    }\n    mod nested {\n        use super::super::nested_test_only;\n        #[test]\n        fn checks_nested_super() {\n            assert_eq!(nested_test_only(), 9);\n        }\n    }\n}\n",
        ),
    ];

    let mut cfg = test_coupling_only_config();
    cfg.test_coupling.core.flag_test_only_production_api = true;
    cfg.test_coupling.public_api_scope = rqcode::config::PublicApiScope::All;

    let diags = analyze_project(files, &cfg)?;
    let test_only = diags_for(&diags, "test-only-production-api");
    let flagged: Vec<&str> = test_only.iter().map(|d| d.message()).collect();
    assert_eq!(
        test_only.len(),
        2,
        "expected ONLY `nested_test_only` and root `lib.rs::Widget::render_widget` to be flagged, got: {flagged:?}"
    );
    assert!(
        test_only
            .iter()
            .any(|d| d.message().contains("`nested_test_only`")),
        "nested `mod tests {{ mod nested {{ use super::super::nested_test_only; }} }}` must resolve to `text_format.rs`, got: {flagged:?}"
    );
    assert!(
        test_only.iter().any(|d| {
            d.span().file().ends_with("core/src/lib.rs")
                && d.message().contains("`Widget::render_widget`")
        }),
        "inline `mod inner` `impl super::Widget` and `w: &super::Widget` must bind to `text_format::Widget`, leaving root `lib.rs::Widget::render_widget` test-only, got: {flagged:?}"
    );
    Ok(())
}

#[test]
fn ts_unresolved_project_alias_preserves_production_reachability_without_weakening_tests()
-> Result<(), Box<dyn Error>> {
    let files: &[(&str, &str)] = &[
        (
            "package.json",
            r#"{"name":"web-lib","devDependencies":{"vitest":"^2.0.0"}}"#,
        ),
        ("tsconfig.json", r#"{"compilerOptions":{"strict":true}}"#),
        (
            "src/lib/format.ts",
            "export function formatPrice(n: number): string {\n  return `$${n}`;\n}\nexport function formatTax(n: number): string {\n  return `${n}%`;\n}\nexport function formatBarrelTax(n: number): string {\n  return `${n}%`;\n}\nexport function formatDirectTax(n: number): string {\n  return `${n}%`;\n}\nexport function formatStarTax(n: number): string {\n  return `${n}%`;\n}\nexport function onlyViaAlias(n: number): number {\n  return n + 10;\n}\nexport function onlyViaBarrelAlias(n: number): number {\n  return n + 20;\n}\nexport function onlyViaDirectAlias(n: number): number {\n  return n + 30;\n}\nexport function unusedHelper(n: number): number {\n  return n + 1;\n}\nfunction secretTax(n: number): number {\n  return n * 2;\n}\nfunction hiddenDirect(n: number): number {\n  return n * 3;\n}\nexport function readSecret(n: number): number {\n  return secretTax(n) + hiddenDirect(n);\n}\n",
        ),
        (
            "src/tax-barrel.ts",
            "import { formatBarrelTax, onlyViaBarrelAlias } from '#custom/tax';\nexport { formatBarrelTax, onlyViaBarrelAlias };\n",
        ),
        (
            "src/direct-barrel.ts",
            "export { formatDirectTax, onlyViaDirectAlias } from '#custom/tax';\n",
        ),
        (
            "src/direct-star-barrel.ts",
            "export * from '#custom/tax';\n",
        ),
        (
            "src/checkout.ts",
            "import { formatPrice, readSecret } from '@/lib/format';\nimport { formatTax } from '#custom/tax';\nimport { formatBarrelTax } from './tax-barrel';\nimport { formatDirectTax } from './direct-barrel';\nimport * as directStar from './direct-star-barrel';\nexport function main(n: number): string {\n  return formatPrice(readSecret(n)) + formatTax(n) + formatBarrelTax(n) + formatDirectTax(n) + directStar.formatStarTax(n);\n}\n",
        ),
        (
            "tests/format.test.ts",
            "import { describe, it, expect } from 'vitest';\nimport { formatPrice, formatTax, formatBarrelTax, formatDirectTax, formatStarTax, unusedHelper } from '../src/lib/format';\nimport { secretTax } from '@/lib/format';\nimport { onlyViaAlias } from '#custom/tax';\nimport { onlyViaBarrelAlias } from '../src/tax-barrel';\nimport { onlyViaDirectAlias } from '../src/direct-barrel';\nimport * as directStar from '../src/direct-star-barrel';\ndescribe('format', () => {\n  it('formats values', () => {\n    expect(formatPrice(10)).toBe('$10');\n    expect(formatTax(5)).toBe('5%');\n    expect(formatBarrelTax(5)).toBe('5%');\n    expect(formatDirectTax(5)).toBe('5%');\n    expect(formatStarTax(5)).toBe('5%');\n    expect(unusedHelper(1)).toBe(2);\n    expect(secretTax(2)).toBe(4);\n    expect(onlyViaAlias(1)).toBe(11);\n    expect(onlyViaBarrelAlias(1)).toBe(21);\n    expect(onlyViaDirectAlias(1)).toBe(31);\n    expect(directStar.hiddenDirect(1)).toBe(3);\n  });\n});\n",
        ),
    ];

    let mut cfg = test_coupling_only_config();
    cfg.test_coupling.core.flag_test_only_production_api = true;
    cfg.test_coupling.core.flag_private_test_coupling = true;
    cfg.test_coupling.surface.flag_test_bypasses_public_surface = false;
    cfg.test_coupling.surface.flag_overexposed_for_tests = false;

    let diags = analyze_project(files, &cfg)?;
    let test_only = diags_for(&diags, "test-only-production-api");
    let flagged: Vec<&str> = test_only.iter().map(|d| d.message()).collect();
    assert!(
        test_only.len() == 1 && test_only[0].message().contains("`unusedHelper`"),
        "expected ONLY `unusedHelper` to be flagged (prod `@/`, `#custom/tax`, and direct/star barrel re-exports keep reachability, while test aliases stay strict), got: {flagged:?}"
    );
    let priv_diags = diags_for(&diags, "test-calls-private-api");
    assert!(
        priv_diags.len() == 1 && priv_diags[0].message().contains("`secretTax`"),
        "paths-free tsconfig `@/lib/format` fallback must flag private `secretTax` without falsely matching unresolved direct-star `hiddenDirect`, got: {priv_diags:?}"
    );
    Ok(())
}

#[test]
fn rust_unresolved_field_and_method_initializers_never_fall_back_to_free_or_scoped_calls()
-> Result<(), Box<dyn Error>> {
    let files: &[(&str, &str)] = &[
        (
            "Cargo.toml",
            "[package]\nname = \"init-strict\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "src/lib.rs",
            "pub mod client;\npub mod db;\npub struct Report {\n    secret: i32,\n}\nimpl Report {\n    fn leak(&self) -> i32 {\n        self.secret\n    }\n    pub fn public_read(&self) -> i32 {\n        self.leak()\n    }\n}\n",
        ),
        (
            "src/db.rs",
            "use crate::Report;\npub fn connect() -> Report {\n    Report { secret: 1 }\n}\n",
        ),
        (
            "src/client.rs",
            "use crate::Report;\nuse crate::db;\nfn get(_url: &str) -> Report {\n    Report { secret: 1 }\n}\npub struct Harness {\n    pub http: ext::Http,\n}\nimpl Harness {\n    pub fn ping(&self) -> i32 {\n        get(\"x\").public_read()\n    }\n    #[cfg(test)]\n    fn unresolved_field_and_method(&self, db: ext::Db) {\n        let resp = self.http.get(\"https://example.com\");\n        let _ = resp.secret;\n        let _ = resp.leak();\n        let conn = db.connect();\n        let _ = conn.secret;\n        let _ = conn.leak();\n    }\n    #[cfg(test)]\n    fn resolved_scoped_control() {\n        let real = db::connect();\n        let _ = real.secret;\n        let _ = real.leak();\n    }\n}\n",
        ),
    ];

    let mut cfg = test_coupling_only_config();
    cfg.test_coupling.core.flag_private_test_coupling = true;
    cfg.test_coupling.core.flag_test_only_production_api = false;
    cfg.test_coupling.surface.flag_test_bypasses_public_surface = false;
    cfg.test_coupling.surface.flag_overexposed_for_tests = false;

    let diags = analyze_project(files, &cfg)?;
    let priv_fields = diags_for(&diags, "test-accesses-private-field");
    assert_eq!(
        priv_fields.len(),
        1,
        "only scoped `db::connect()` should infer Report and flag Report.secret, got: {priv_fields:?}"
    );
    assert!(
        priv_fields[0]
            .message()
            .contains("`Harness::resolved_scoped_control`"),
        "unresolved `self.http.get(...)` and `db.connect()` must not infer Report, got: {priv_fields:?}"
    );
    let priv_calls = diags_for(&diags, "test-calls-private-api");
    assert_eq!(
        priv_calls.len(),
        1,
        "only scoped `db::connect()` should infer Report and flag Report::leak, got: {priv_calls:?}"
    );
    assert!(
        priv_calls[0]
            .message()
            .contains("`Harness::resolved_scoped_control`"),
        "unresolved `self.http.get(...)` and `db.connect()` must not infer Report, got: {priv_calls:?}"
    );
    Ok(())
}

#[test]
fn swift_self_and_implicit_self_method_initializers_do_not_fall_back_to_free_functions()
-> Result<(), Box<dyn Error>> {
    let files: &[(&str, &str)] = &[
        (
            "Package.swift",
            "// swift-tools-version: 5.9\nimport PackageDescription\nlet package = Package(name: \"Store\", targets: [.executableTarget(name: \"Store\"), .testTarget(name: \"StoreTests\", dependencies: [\"Store\"])])\n",
        ),
        (
            "Sources/Store/Repo.swift",
            "public struct Cache {\n    public init() {}\n    private func cacheSecret() -> Int { 1 }\n    public func readExplicit() -> Int { cacheSecret() }\n    public func readImplicit() -> Int { cacheSecret() }\n    public func readNamed() -> Int { cacheSecret() }\n}\npublic struct Blob {\n    public init() {}\n    private func blobSecret() -> Int { 2 }\n    public func readExplicit() -> Int { blobSecret() }\n    public func readImplicit() -> Int { blobSecret() }\n    public func readNamed() -> Int { blobSecret() }\n}\npublic func load() -> Blob { Blob() }\npublic final class Repo {\n    public init() {}\n    public func load() -> Cache { Cache() }\n    public func runExplicit() -> Int {\n        let a = self.load()\n        return a.readExplicit()\n    }\n    public func runImplicit() -> Int {\n        let b = load()\n        return b.readImplicit()\n    }\n    public func runNamed(_ other: Repo) -> Int {\n        let c = other.load()\n        return c.readNamed()\n    }\n}\n",
        ),
        (
            "Sources/Store/main.swift",
            "let repo = Repo()\nlet _ = repo.runExplicit() + repo.runImplicit() + repo.runNamed(repo)\n",
        ),
        (
            "Tests/StoreTests/RepoTests.swift",
            "import XCTest\n@testable import Store\nfinal class RepoTests: XCTestCase {\n    func testReachabilityAndStrictReceivers() {\n        let cache = Cache()\n        XCTAssertEqual(cache.readExplicit(), 1)\n        XCTAssertEqual(cache.readImplicit(), 1)\n        XCTAssertEqual(cache.readNamed(), 1)\n        let blob = load()\n        XCTAssertEqual(blob.readExplicit(), 2)\n        XCTAssertEqual(blob.readImplicit(), 2)\n        XCTAssertEqual(blob.readNamed(), 2)\n        let unresolved = self.load()\n        XCTAssertEqual(unresolved.blobSecret(), 2)\n        let repo = Repo()\n        let viaRepo = repo.load()\n        XCTAssertEqual(viaRepo.cacheSecret(), 1)\n        XCTAssertEqual(viaRepo.blobSecret(), 2)\n    }\n}\n",
        ),
    ];

    let mut cfg = test_coupling_only_config();
    cfg.test_coupling.core.flag_private_test_coupling = true;
    cfg.test_coupling.core.flag_test_only_production_api = true;
    cfg.test_coupling.surface.flag_test_bypasses_public_surface = false;
    cfg.test_coupling.surface.flag_overexposed_for_tests = false;

    let diags = analyze_project(files, &cfg)?;
    let test_only = diags_for(&diags, "test-only-production-api");
    let test_only_msgs: Vec<&str> = test_only.iter().map(|d| d.message()).collect();
    for expected_reachable in [
        "`Cache.readExplicit`",
        "`Cache.readImplicit`",
        "`Cache.readNamed`",
        "`Repo.load`",
    ] {
        assert!(
            !test_only_msgs
                .iter()
                .any(|m| m.contains(expected_reachable)),
            "expected {expected_reachable} to be production-reachable via self.load()/load()/other.load(), got: {test_only_msgs:?}"
        );
    }
    for expected_test_only in [
        "`Blob.readExplicit`",
        "`Blob.readImplicit`",
        "`Blob.readNamed`",
    ] {
        assert!(
            test_only_msgs
                .iter()
                .any(|m| m.contains(expected_test_only)),
            "expected {expected_test_only} to remain test-only (not bound from Repo self.load()/load()/other.load()), got: {test_only_msgs:?}"
        );
    }

    let priv_calls = diags_for(&diags, "test-calls-private-api");
    let priv_msgs: Vec<&str> = priv_calls.iter().map(|d| d.message()).collect();
    assert_eq!(
        priv_calls.len(),
        1,
        "expected only `repo.load()` -> `Cache.cacheSecret` (never `self.load()` or `repo.load()` falling back to free `load() -> Blob`), got: {priv_msgs:?}"
    );
    assert!(
        priv_msgs[0].contains("`Cache.cacheSecret`"),
        "expected `Cache.cacheSecret` diagnostic, got: {priv_msgs:?}"
    );
    Ok(())
}
