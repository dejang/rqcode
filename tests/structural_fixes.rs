mod support;

use rqcode::config::Config;
use support::{analyze_project, assert_no_rule, cohesion_only_config, diags_for};

fn swift_package_manifest(name: &str) -> String {
    format!(
        "// swift-tools-version: 5.9\nimport PackageDescription\nlet package = Package(name: \"{name}\", products: [.library(name: \"{name}\", targets: [\"{name}\"])], targets: [.target(name: \"{name}\"), .testTarget(name: \"{name}Tests\", dependencies: [\"{name}\"])])\n"
    )
}

#[test]
fn overload_disambiguation_by_labels_defaults_and_inheritance() {
    let mut cfg = Config::default();
    cfg.cohesion.enabled = false;
    cfg.similarity.enabled = false;
    cfg.overtesting.enabled = false;
    cfg.ast_grep.enabled = false;
    cfg.ast_grep.builtin_rules = false;
    cfg.test_coupling.enabled = true;

    let manifest = swift_package_manifest("Net");
    let diags = analyze_project(
        &[
            ("Package.swift", manifest.as_str()),
            (
                "Sources/Net/Client.swift",
                r"
public struct Response {
    public let code: Int
}

open class BaseClient {
    public var host: String
    public init(host: String) { self.host = host }

    public func send(url: String, retry: Int = 0) -> Response {
        Response(code: retry + url.count)
    }

    private func send(rawCode: Int) -> Response {
        Response(code: rawCode)
    }

    public func ping() -> Response {
        send(rawCode: 200)
    }
}

public final class SubClient: BaseClient {}
",
            ),
            (
                "Tests/NetTests/ClientTests.swift",
                r#"
import Net
import Testing

@Suite
struct ClientTests {
    @Test
    func sendsPublicOverloadThroughSubclass() {
        let client = SubClient(host: "example.com")
        let response = client.send(url: "https://example.com")
        #expect(response.code > 0)
    }
}
"#,
            ),
        ],
        &cfg,
    )
    .expect("analysis succeeds");

    assert_no_rule(&diags, "test-calls-private-api");
    assert_no_rule(&diags, "test-bypasses-public-surface");
}

#[test]
fn computed_property_shadowing_private_field_is_not_private_access() {
    let mut cfg = Config::default();
    cfg.cohesion.enabled = false;
    cfg.similarity.enabled = false;
    cfg.overtesting.enabled = false;
    cfg.ast_grep.enabled = false;
    cfg.ast_grep.builtin_rules = false;
    cfg.test_coupling.enabled = true;

    let manifest = swift_package_manifest("Vault");
    let diags = analyze_project(
        &[
            ("Package.swift", manifest.as_str()),
            (
                "Sources/Vault/Store.swift",
                r"
public class Store {
    private var token: String
    private var internalSecret: String

    public init(token: String) {
        self.token = token
        self.internalSecret = token
    }

    public var exposed: String {
        get { token }
        set { token = newValue }
    }
}

extension Store {
    public var token: String {
        get { exposed }
        set { exposed = newValue }
    }
}
",
            ),
            (
                "Tests/VaultTests/StoreTests.swift",
                r#"
@testable import Vault
import Testing

@Suite
struct StoreTests {
    @Test
    func readsShadowedAndPrivateFields() {
        let store = Store(token: "abc")
        #expect(store.token == "abc")
        #expect(store.internalSecret == "abc")
    }
}
"#,
            ),
        ],
        &cfg,
    )
    .expect("analysis succeeds");

    let hits = diags_for(&diags, "test-accesses-private-field");
    assert_eq!(
        hits.len(),
        1,
        "expected only unshadowed `internalSecret` to be flagged, got: {hits:?}"
    );
    assert!(
        hits[0].message().contains("internalSecret"),
        "unexpected diagnostic message: {}",
        hits[0].message()
    );
}

#[test]
fn swift_testing_assertions_prevent_assertion_free_test() {
    let mut cfg = Config::default();
    cfg.cohesion.enabled = false;
    cfg.similarity.enabled = false;
    cfg.test_coupling.enabled = false;
    cfg.ast_grep.enabled = false;
    cfg.ast_grep.builtin_rules = false;
    cfg.overtesting.enabled = true;

    let manifest = swift_package_manifest("Checks");
    let diags = analyze_project(
        &[
            ("Package.swift", manifest.as_str()),
            (
                "Sources/Checks/Worker.swift",
                r"
public struct Worker {
    public var count: Int
    public init(count: Int) { self.count = count }
    public func run() -> Int { count + 1 }
}
",
            ),
            (
                "Tests/ChecksTests/WorkerTests.swift",
                r#"
import Checks
import Testing

@Suite
struct WorkerTests {
    @Test
    func usesKnownIssue() {
        withKnownIssue("expected failure") {
            _ = Worker(count: 1).run()
        }
    }

    @Test
    func usesConfirmation() async {
        await confirmation("runs once") { confirm in
            _ = Worker(count: 2).run()
            confirm()
        }
    }

    @Test
    func usesIssueRecord() {
        if Worker(count: 3).run() == 0 {
            Issue.record("unexpected zero")
        }
    }

    @Test
    func genuinelyMissingAssertion() {
        let worker = Worker(count: 4)
        _ = worker.run()
    }
}
"#,
            ),
        ],
        &cfg,
    )
    .expect("analysis succeeds");

    let hits = diags_for(&diags, "assertion-free-test");
    assert_eq!(
        hits.len(),
        1,
        "expected only `genuinelyMissingAssertion` to be flagged, got: {hits:?}"
    );
    assert!(
        hits[0].message().contains("genuinelyMissingAssertion"),
        "unexpected diagnostic message: {}",
        hits[0].message()
    );
}

#[test]
fn stateless_impl_method_and_split_impl_semantic_exemptions() {
    let cfg = cohesion_only_config();
    let manifest = swift_package_manifest("Core");
    let diags = analyze_project(
        &[
            ("Package.swift", manifest.as_str()),
            (
                "Sources/Core/Types.swift",
                r"
public protocol Policy {
    func apply() -> Int
}

public struct DefaultPolicy: Policy {
    public let weight: Int
    public func apply() -> Int { weight }
}

public extension Policy {
    static func standard() -> DefaultPolicy {
        DefaultPolicy(weight: 1)
    }
}

public enum Namespace {
    public static func compute(_ value: Int) -> Int {
        value * 2
    }
}

public struct SpanValue {
    public let millis: Int
    public static func - (lhs: SpanValue, rhs: SpanValue) -> SpanValue {
        SpanValue(millis: lhs.millis - rhs.millis)
    }
}

public struct Wrapper<T> {
    public let inner: T
}

public struct Payload {
    public let size: Int
}

public extension Wrapper where T == Payload {
    static func emptyPayload() -> Payload {
        Payload(size: 0)
    }
}

public struct Stateful {
    public var value: Int
    public func read() -> Int { value }
    public static func unrelatedMath(_ x: Int) -> Int { x + 1 }
}
",
            ),
            (
                "Sources/Core/Stateful+Combine.swift",
                r"
#if canImport(Combine)
public extension Stateful {
    func combinedValue() -> Int { value + 10 }
}
#endif
",
            ),
        ],
        &cfg,
    )
    .expect("analysis succeeds");

    let stateless = diags_for(&diags, "stateless-impl-method");
    assert_eq!(
        stateless.len(),
        1,
        "expected only `Stateful::unrelatedMath` to be flagged, got: {stateless:?}"
    );
    assert!(
        stateless[0].message().contains("unrelatedMath"),
        "unexpected diagnostic message: {}",
        stateless[0].message()
    );
    assert_no_rule(&diags, "split-impl");
}

#[test]
fn behavioral_gating_distinguishes_distinct_targets_and_assertions() {
    let mut cfg = Config::default();
    cfg.cohesion.enabled = false;
    cfg.test_coupling.enabled = false;
    cfg.overtesting.enabled = false;
    cfg.ast_grep.enabled = false;
    cfg.ast_grep.builtin_rules = false;
    cfg.similarity.enabled = true;

    let manifest = swift_package_manifest("Codec");
    let diags = analyze_project(
        &[
            ("Package.swift", manifest.as_str()),
            (
                "Sources/Codec/Decoder.swift",
                r#"
public struct Decoder {
    public init() {}
    public func decodeJson(_ text: String) -> Bool { text.contains("{") }
    public func decodeXml(_ text: String) -> Bool { text.contains("<") }
    public func encodeInt<T: FixedWidthInteger>(_ val: T) -> Int { Int(val) }
}
"#,
            ),
            (
                "Tests/CodecTests/DecoderTests.swift",
                r#"
import Codec
import Testing

@Suite
struct DecoderTests {
    @Test
    func decodesJsonPayload() {
        let decoder = Decoder()
        let ok = decoder.decodeJson("{\"a\":1}")
        let result = ok && true
        #expect(result == true)
    }

    @Test
    func decodesXmlPayload() {
        let decoder = Decoder()
        let ok = decoder.decodeXml("<a/>")
        let result = ok && true
        #expect(result == true)
    }

    @Test
    func encodesInt8Value() {
        let decoder = Decoder()
        let value: Int8 = 7
        let out = decoder.encodeInt(value)
        #expect(out == 7)
    }

    @Test
    func encodesInt16Value() {
        let decoder = Decoder()
        let value: Int16 = 7
        let out = decoder.encodeInt(value)
        #expect(out == 7)
    }
}
"#,
            ),
        ],
        &cfg,
    )
    .expect("analysis succeeds");

    assert_no_rule(&diags, "overlapping-tests");
}

#[test]
fn scattered_tests_ignores_collaborator_only_usage_with_dedicated_suite() {
    let mut cfg = Config::default();
    cfg.cohesion.enabled = false;
    cfg.similarity.enabled = false;
    cfg.test_coupling.enabled = false;
    cfg.ast_grep.enabled = false;
    cfg.ast_grep.builtin_rules = false;
    cfg.overtesting.enabled = true;

    let manifest = swift_package_manifest("App");
    let diags = analyze_project(
        &[
            ("Package.swift", manifest.as_str()),
            (
                "Sources/App/Models.swift",
                r"
public struct Settings {
    public let timeout: Int
    public init(timeout: Int) { self.timeout = timeout }
    public func isFast() -> Bool { timeout < 5 }
}
public struct AlphaService {
    public let settings: Settings
    public init(settings: Settings) { self.settings = settings }
    public func runAlpha() -> Int { settings.timeout + 1 }
}
public struct BetaService {
    public let settings: Settings
    public init(settings: Settings) { self.settings = settings }
    public func runBeta() -> Int { settings.timeout + 2 }
}
public struct GammaService {
    public let settings: Settings
    public init(settings: Settings) { self.settings = settings }
    public func runGamma() -> Int { settings.timeout + 3 }
}
",
            ),
            (
                "Tests/AppTests/SettingsTests.swift",
                r"
import App
import Testing
@Suite struct SettingsTests {
    @Test func checksFastTimeout() {
        let settings = Settings(timeout: 2)
        #expect(settings.isFast() == true)
    }
}
",
            ),
            (
                "Tests/AppTests/AlphaTests.swift",
                r"
import App
import Testing
@Suite struct AlphaTests {
    @Test func runsAlphaService() {
        let svc = AlphaService(settings: Settings(timeout: 10))
        #expect(svc.runAlpha() == 11)
    }
}
",
            ),
            (
                "Tests/AppTests/BetaTests.swift",
                r"
import App
import Testing
@Suite struct BetaTests {
    @Test func runsBetaService() {
        let svc = BetaService(settings: Settings(timeout: 10))
        #expect(svc.runBeta() == 12)
    }
}
",
            ),
            (
                "Tests/AppTests/GammaTests.swift",
                r"
import App
import Testing
@Suite struct GammaTests {
    @Test func runsGammaService() {
        let svc = GammaService(settings: Settings(timeout: 10))
        #expect(svc.runGamma() == 13)
    }
}
",
            ),
        ],
        &cfg,
    )
    .expect("analysis succeeds");

    assert_no_rule(&diags, "scattered-tests");
}
