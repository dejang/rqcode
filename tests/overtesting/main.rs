mod assertion_free;
mod excessive_tests;
mod trivial_target;

use ast_grep_core::language::Language;
use ast_grep_core::tree_sitter::{LanguageExt, TSLanguage};
use rqcode::Analyzer;
use rqcode::ast::{
    CommentStyle, FileAst, FileRole, LanguageGrammar, LanguageId, LanguageSpec, ModulePath,
    SyntaxTree,
};
use rqcode::config::Config;
use rqcode::diagnostic::{Diagnostic, Severity};
use rqcode::lang::typescript::TypeScriptFrontend;
use rqcode::lang::{LanguageFrontend, LanguageRegistry};
use rqcode::rules::RuleRegistry;
use rqcode::source::{SourceFile, SourceTree};
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn overtesting_config(extra_overtesting_toml: &str) -> Config {
    let toml = format!(
        "[similarity]\nenabled = false\n[cohesion]\nenabled = false\n\
         [test_coupling]\nenabled = false\n[ast_grep]\nenabled = false\n\
         [overtesting]\n{extra_overtesting_toml}\n"
    );
    match Config::from_toml(&toml) {
        Ok(cfg) => cfg,
        Err(err) => panic!("invalid overtesting test TOML `{toml}`: {err}"),
    }
}

fn overtesting_diagnostics(
    analyzer: &Analyzer,
    files: &[(&str, &str)],
    config: &Config,
    rule_id: &str,
) -> Vec<Diagnostic> {
    let sources: Vec<SourceFile> = files
        .iter()
        .map(|(path, src)| {
            let rel = Path::new(path);
            let Some(frontend) = analyzer.languages().frontend_for_path(rel) else {
                panic!("missing frontend for {path}");
            };
            SourceFile::new(
                PathBuf::from(path),
                PathBuf::from(path),
                frontend.grammar_for_path(rel),
                *src,
            )
        })
        .collect();
    analyzer
        .check_sources(&SourceTree::from_files(".", sources), config)
        .diagnostics()
        .iter()
        .filter(|d| d.rule_id() == rule_id)
        .cloned()
        .collect()
}

fn primary_symbol(diag: &Diagnostic) -> &str {
    let Some(quoted) = diag.message().split('`').nth(1) else {
        panic!(
            "expected backtick-quoted symbol in `{}` message: {}",
            diag.rule_id(),
            diag.message()
        );
    };
    quoted
}

fn find_diag<'a>(diags: &'a [Diagnostic], symbol: &str) -> &'a Diagnostic {
    let Some(found) = diags.iter().find(|d| primary_symbol(d) == symbol) else {
        panic!("missing diagnostic for `{symbol}` in {diags:?}");
    };
    found
}

fn flagged_symbols(
    diags: &[Diagnostic],
    expected_severity: Severity,
    require_related: bool,
) -> BTreeSet<String> {
    let mut symbols = BTreeSet::new();
    for diag in diags {
        assert_eq!(
            diag.severity(),
            expected_severity,
            "unexpected severity for `{}`: {}",
            diag.rule_id(),
            diag.message()
        );
        assert!(
            diag.suggestion().is_some(),
            "missing suggestion for `{}`: {}",
            diag.rule_id(),
            diag.message()
        );
        if require_related {
            assert!(
                !diag.related().is_empty(),
                "expected related span(s) for `{}`: {}",
                diag.rule_id(),
                diag.message()
            );
            for rel in diag.related() {
                assert_ne!(
                    rel.span(),
                    diag.span(),
                    "related span must differ from primary span: {}",
                    diag.message()
                );
            }
        }
        let quoted = primary_symbol(diag);
        assert!(
            symbols.insert(quoted.to_string()),
            "duplicate `{}` diagnostic emitted for `{quoted}`: {diags:?}",
            diag.rule_id()
        );
    }
    symbols
}

fn expected_set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|&name| name.to_string()).collect()
}

struct CustomOvertestGrammar {
    base: LanguageSpec,
    id: LanguageId,
    aliases: &'static [&'static str],
    extensions: &'static [&'static str],
}

impl LanguageGrammar for CustomOvertestGrammar {
    fn id(&self) -> LanguageId {
        self.id
    }

    fn aliases(&self) -> &'static [&'static str] {
        self.aliases
    }

    fn extensions(&self) -> &'static [&'static str] {
        self.extensions
    }

    fn comment_style(&self) -> CommentStyle {
        self.base.comment_style()
    }

    fn member_separator(&self) -> &'static str {
        self.base.member_separator()
    }

    fn ts_language(&self) -> TSLanguage {
        self.base.get_ts_language()
    }

    fn kind_to_id(&self, kind: &str) -> u16 {
        self.base.kind_to_id(kind)
    }

    fn field_to_id(&self, field: &str) -> Option<u16> {
        self.base.field_to_id(field)
    }

    fn expando_char(&self) -> char {
        self.base.expando_char()
    }

    fn pre_process_pattern<'q>(&self, query: &'q str) -> Cow<'q, str> {
        self.base.pre_process_pattern(query)
    }
}

struct CustomOvertestFrontend {
    delegate: TypeScriptFrontend,
    delegate_extension: &'static str,
    id: LanguageId,
    aliases: &'static [&'static str],
    extensions: &'static [&'static str],
}

impl LanguageFrontend for CustomOvertestFrontend {
    fn grammar(&self) -> LanguageSpec {
        LanguageSpec::new(Arc::new(CustomOvertestGrammar {
            base: self.delegate.grammar(),
            id: self.id,
            aliases: self.aliases,
            extensions: self.extensions,
        }))
    }

    fn module_path(&self, root: &Path, relative_path: &Path) -> ModulePath {
        self.delegate
            .module_path(root, &relative_path.with_extension(self.delegate_extension))
    }

    fn file_role(&self, relative_path: &Path) -> FileRole {
        self.delegate
            .file_role(&relative_path.with_extension(self.delegate_extension))
    }

    fn extract_module(
        &self,
        tree: &SyntaxTree,
        module_path: ModulePath,
        role: FileRole,
    ) -> FileAst {
        self.delegate.extract_module(tree, module_path, role)
    }
}

#[test]
fn overtesting_rules_work_with_custom_language_frontend() {
    let mut languages = LanguageRegistry::empty();
    languages.register(Box::new(CustomOvertestFrontend {
        delegate: TypeScriptFrontend::new(),
        delegate_extension: "ts",
        id: LanguageId::new("customovertest"),
        aliases: &["customovertest", "cot"],
        extensions: &["cot"],
    }));
    let cfg = overtesting_config("");
    let rules = match RuleRegistry::from_config(&cfg, Path::new("."), &languages) {
        Ok(registry) => registry,
        Err(err) => panic!("failed to build rule registry for custom language: {err}"),
    };
    let analyzer = Analyzer::new(languages, rules);

    let prod_src = "\
export class Boxed {
    constructor(private value: number) {}
    public getValue(): number { return this.value; }
}
export function computeRate(amount: number): number {
    return amount > 10 ? amount - 2 : amount;
}
export function computeBonus(amount: number): number {
    return amount > 50 ? amount + 5 : amount;
}
";
    let test_src = "\
import { Boxed, computeBonus, computeRate } from './math';
describe('custom frontend suite', () => {
    it('missing assertion in custom lang', () => { computeBonus(25); });
    it('trivial getter in custom lang', () => {
        const b = new Boxed(7);
        expect(b.getValue()).toBe(7);
    });
    it('rate 1', () => { expect(computeRate(1)).toBe(1); });
    it('rate 2', () => { expect(computeRate(2)).toBe(2); });
    it('rate 3', () => { expect(computeRate(5)).toBe(5); });
    it('rate 4', () => { expect(computeRate(10)).toBe(10); });
    it('rate 5', () => { expect(computeRate(11)).toBe(9); });
    it('rate 6', () => { expect(computeRate(20)).toBe(18); });
    it('rate 7', () => { expect(computeRate(30)).toBe(28); });
    it('rate 8', () => { expect(computeRate(40)).toBe(38); });
    it('rate 9', () => { expect(computeRate(50)).toBe(48); });
});
";

    let files = [("src/math.cot", prod_src), ("src/math.test.cot", test_src)];
    let no_assert = overtesting_diagnostics(&analyzer, &files, &cfg, "assertion-free-test");
    assert_eq!(
        flagged_symbols(&no_assert, Severity::Error, false),
        expected_set(&["missing assertion in custom lang"])
    );
    assert_eq!(no_assert[0].span().file(), Path::new("src/math.test.cot"));

    let trivial = overtesting_diagnostics(&analyzer, &files, &cfg, "trivial-test-target");
    assert_eq!(
        flagged_symbols(&trivial, Severity::Warning, true),
        expected_set(&["trivial getter in custom lang"])
    );
    assert_eq!(trivial[0].span().file(), Path::new("src/math.test.cot"));
    assert!(
        trivial[0]
            .related()
            .iter()
            .all(|r| r.span().file() == Path::new("src/math.cot"))
    );

    let excessive = overtesting_diagnostics(&analyzer, &files, &cfg, "excessive-tests-for-target");
    assert_eq!(
        flagged_symbols(&excessive, Severity::Warning, true),
        expected_set(&["computeRate"])
    );
    assert_eq!(excessive[0].span().file(), Path::new("src/math.cot"));
    assert_eq!(excessive[0].related().len(), 9);
}
