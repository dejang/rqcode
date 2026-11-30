mod behavioral;
mod boundary;

use rqcode::Analyzer;
use rqcode::config::Config;
use rqcode::diagnostic::Diagnostic;
use rqcode::source::{SourceFile, SourceTree};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn sim_config(extra_similarity_toml: &str) -> Config {
    let toml = format!(
        "[cohesion]\nenabled = false\n[test_coupling]\nenabled = false\n\
         [ast_grep]\nenabled = false\n[similarity]\nenabled = true\n{extra_similarity_toml}\n"
    );
    match Config::from_toml(&toml) {
        Ok(cfg) => cfg,
        Err(err) => panic!("invalid similarity test TOML `{toml}`: {err}"),
    }
}

fn overlap_diagnostics(
    analyzer: &Analyzer,
    files: &[(&str, &str)],
    config: &Config,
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
        .filter(|d| d.rule_id() == "overlapping-tests")
        .cloned()
        .collect()
}

fn sorted_pair(left: &str, right: &str) -> (String, String) {
    if left <= right {
        (left.to_string(), right.to_string())
    } else {
        (right.to_string(), left.to_string())
    }
}

fn pair_set(diags: &[Diagnostic], config: &Config) -> BTreeSet<(String, String)> {
    let pairs: BTreeSet<(String, String)> = diags
        .iter()
        .map(|diag| {
            assert_eq!(diag.severity(), config.similarity.severity);
            assert!(
                diag.suggestion().is_some(),
                "missing suggestion: {}",
                diag.message()
            );
            assert_eq!(
                diag.related().len(),
                1,
                "expected 1 peer span: {}",
                diag.message()
            );
            assert_ne!(diag.related()[0].span(), diag.span());
            let quoted: Vec<&str> = diag
                .message()
                .split('`')
                .skip(1)
                .step_by(2)
                .take(2)
                .collect();
            assert_eq!(
                quoted.len(),
                2,
                "expected 2 test names in: {}",
                diag.message()
            );
            sorted_pair(quoted[0], quoted[1])
        })
        .collect();
    assert_eq!(
        pairs.len(),
        diags.len(),
        "duplicate overlapping-tests pairs emitted: {diags:?}"
    );
    pairs
}

fn expected_pairs(pairs: &[(&str, &str)]) -> BTreeSet<(String, String)> {
    pairs.iter().map(|&(a, b)| sorted_pair(a, b)).collect()
}
