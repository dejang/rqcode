#[path = "../support/mod.rs"]
mod support;

mod real_world_regressions;
mod rust_and_swift_manifests;
mod strict_symbol_resolution;
mod ts_packages;
mod ts_rule_consumers;
mod ts_tsconfig;

use support::{analyze_project, assert_no_rule, cohesion_only_config, diags_for};

use rqcode::config::{Config, PublicApiScope};

fn test_coupling_only_config() -> Config {
    let mut cfg = Config::default();
    cfg.cohesion.enabled = false;
    cfg.similarity.enabled = false;
    cfg.test_coupling.enabled = true;
    cfg.test_coupling.public_api_scope = PublicApiScope::All;
    cfg.overtesting.enabled = false;
    cfg.ast_grep.enabled = false;
    cfg.ast_grep.builtin_rules = false;
    cfg
}

fn overtesting_only_config() -> Config {
    let mut cfg = Config::default();
    cfg.cohesion.enabled = false;
    cfg.similarity.enabled = false;
    cfg.test_coupling.enabled = false;
    cfg.overtesting.enabled = true;
    cfg.ast_grep.enabled = false;
    cfg.ast_grep.builtin_rules = false;
    cfg
}
