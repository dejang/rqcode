use rqcode::config::Config;
use rqcode::diagnostic::Diagnostic;
use rqcode::rules::ast_grep::AstGrepRuleError;
use rqcode::{AnalyzeError, Analyzer};
use std::error::Error;
use std::path::Path;

#[test]
fn loads_local_ast_grep_rules_dir_from_toml_on_top_of_embedded_rules() -> Result<(), Box<dyn Error>>
{
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("src");
    let rules_dir = dir.path().join(".rqcode").join("rules");
    std::fs::create_dir_all(&src)?;
    std::fs::create_dir_all(&rules_dir)?;

    std::fs::write(
        dir.path().join("rqcode.toml"),
        r#"
[ast_grep]
rules_dir = ".rqcode/rules"
disabled_rules = ["no-dbg-macro"]
"#,
    )?;

    std::fs::write(
        rules_dir.join("no-println.yml"),
        r"
id: no-println-macro
language: Rust
severity: error
message: avoid `println!` in library code
note: Use structured logging instead.
rule:
  pattern: println!($$$ARGS)
",
    )?;

    std::fs::write(
        rules_dir.join("override-todo.yml"),
        r"
id: no-todo-macro
language: Rust
severity: warning
message: team policy forbids `todo!`
rule:
  pattern: todo!($$$ARGS)
",
    )?;

    std::fs::write(
        src.join("lib.rs"),
        r#"
pub fn run() {
    dbg!(42);
    println!("hello");
    todo!("finish later");
}
"#,
    )?;

    let config = Config::load_from_dir(dir.path())?;
    let configured_analyzer = Analyzer::from_config(&config, dir.path())?;
    let reports = [
        configured_analyzer.check_path(dir.path(), &config)?,
        Analyzer::default().check_path(dir.path(), &config)?,
    ];

    let mut by_id: Vec<(&str, &str)> = Vec::new();
    for report in &reports {
        by_id.clear();
        for diag in report.diagnostics() {
            by_id.push((diag.rule_id(), diag.message()));
        }
        by_id.sort_unstable();

        assert_eq!(
            by_id,
            vec![
                ("no-println-macro", "avoid `println!` in library code"),
                ("no-todo-macro", "team policy forbids `todo!`"),
            ]
        );
    }
    Ok(())
}

#[test]
fn disables_all_embedded_ast_grep_rules_and_rejects_missing_rules_dir() -> Result<(), Box<dyn Error>>
{
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("src");
    let custom_dir = dir.path().join("custom-rules");
    std::fs::create_dir_all(&src)?;
    std::fs::create_dir_all(&custom_dir)?;

    std::fs::write(
        src.join("main.rs"),
        "fn main() { todo!(); unimplemented!(); dbg!(1); eprintln!(\"oops\"); }\n",
    )?;

    std::fs::write(
        custom_dir.join("no-eprintln.yaml"),
        r"
id: no-eprintln
language: Rust
severity: warning
message: avoid eprintln!
rule:
  pattern: eprintln!($$$ARGS)
",
    )?;

    let toml_path = dir.path().join("rqcode.toml");
    std::fs::write(
        &toml_path,
        r#"
[ast_grep]
builtin_rules = false
rules_dir = "custom-rules"
"#,
    )?;

    let config = Config::load_file(&toml_path)?;
    let analyzer = Analyzer::from_config(&config, dir.path())?;
    let report = analyzer.check_path(dir.path(), &config)?;

    let ids: Vec<&str> = report
        .diagnostics()
        .iter()
        .map(Diagnostic::rule_id)
        .collect();
    assert_eq!(ids, vec!["no-eprintln"]);

    std::fs::write(&toml_path, "[ast_grep]\nrules_dir = \"does-not-exist\"\n")?;
    let bad_config = Config::load_file(&toml_path)?;
    let result = Analyzer::from_config(&bad_config, dir.path());
    assert!(matches!(
        result,
        Err(AnalyzeError::AstGrepRule(
            AstGrepRuleError::MissingRulesDir(_)
        ))
    ));
    Ok(())
}

#[test]
fn cfg_test_out_of_line_module_is_classified_as_unit_test_transitively()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let src = dir.path().join("src");
    let testutil_dir = src.join("testutil");
    std::fs::create_dir_all(&testutil_dir)?;

    std::fs::write(
        src.join("lib.rs"),
        r"
#[cfg(test)]
mod testutil;
pub mod worker;

pub fn greet(x: i32) -> i32 {
    x + 1
}
",
    )?;

    std::fs::write(
        testutil_dir.join("mod.rs"),
        r"
mod sub;

pub fn run_check(x: i32) {
    sub::verify(x);
}
",
    )?;

    std::fs::write(
        testutil_dir.join("sub.rs"),
        r"
pub fn verify(x: i32) {
    let val = Some(crate::greet(x));
    assert_eq!(val.unwrap(), x + 1);
}
",
    )?;

    std::fs::write(
        src.join("worker.rs"),
        r"
pub fn work(x: i32) -> i32 {
    crate::greet(x)
}

#[cfg(test)]
mod tests {
    use crate::testutil;

    #[test]
    fn checks_greet_via_testutil() {
        testutil::run_check(1);
    }
}
",
    )?;

    let report = Analyzer::default().check_path(dir.path(), &Config::default())?;
    let bad: Vec<&Diagnostic> = report
        .diagnostics()
        .iter()
        .filter(|d| {
            matches!(
                d.rule_id(),
                "test-bypasses-public-surface"
                    | "test-only-production-api"
                    | "assertion-free-test"
                    | "unwrap-or-expect"
            )
        })
        .collect();
    assert!(
        bad.is_empty(),
        "expected no false positives for #[cfg(test)] mod testutil, got:\n{}",
        report.render_text()
    );
    Ok(())
}

#[test]
fn private_ancestor_trait_impl_called_from_sibling_module_is_reachable()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let flags_dir = dir.path().join("src").join("flags");
    std::fs::create_dir_all(&flags_dir)?;

    std::fs::write(
        dir.path().join("src").join("lib.rs"),
        r"
pub mod flags;

pub fn run() -> usize {
    flags::parse::execute()
}
",
    )?;

    std::fs::write(
        flags_dir.join("mod.rs"),
        r"
mod defs;
pub mod parse;

trait Flag {
    fn update(&self, cfg: &mut Config);
}

pub struct Config {
    pub mode: usize,
}

impl Config {
    pub fn set_mode(&mut self, value: usize) {
        self.mode = value;
    }
}
",
    )?;

    std::fs::write(
        flags_dir.join("defs.rs"),
        r"
use super::{Config, Flag};

pub struct ModeFlag;

impl Flag for ModeFlag {
    fn update(&self, cfg: &mut Config) {
        cfg.set_mode(1);
    }
}
",
    )?;

    std::fs::write(
        flags_dir.join("parse.rs"),
        r"
use super::{Config, Flag, defs::ModeFlag};

pub fn execute() -> usize {
    let mut cfg = Config { mode: 0 };
    let flag: &dyn Flag = &ModeFlag;
    flag.update(&mut cfg);
    cfg.mode
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updates_mode_directly() {
        let mut cfg = Config { mode: 0 };
        cfg.set_mode(2);
        assert_eq!(cfg.mode, 2);
    }
}
",
    )?;

    let report = Analyzer::default().check_path(dir.path(), &Config::default())?;
    let test_only: Vec<&Diagnostic> = report
        .diagnostics()
        .iter()
        .filter(|d| d.rule_id() == "test-only-production-api")
        .collect();
    assert!(
        test_only.is_empty(),
        "expected Flag::update callee to be reachable in production, got:\n{}",
        report.render_text()
    );
    Ok(())
}

#[test]
fn rqcode_passes_its_own_quality_gate() -> Result<(), Box<dyn Error>> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let config = Config::load_from_dir(manifest_dir)?;
    let report = Analyzer::from_config(&config, manifest_dir)?.check_path(manifest_dir, &config)?;

    assert!(
        report.is_clean(),
        "rqcode failed its own quality gate:\n{}",
        report.render_text()
    );
    Ok(())
}
