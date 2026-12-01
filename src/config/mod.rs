mod cohesion;
mod overtesting;

pub use self::cohesion::{
    BarrelPolicyConfig, CohesionConfig, CrossingConfig, FeatureEnvyConfig, ModuleBoundaryConfig,
    TypeCohesionConfig,
};
pub use self::overtesting::{OvertestingConfig, OvertestingFlags};

use crate::ast::similarity::{EligibilityConfig, SimilarityParams};
use crate::diagnostic::Severity;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("failed to read config file {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse config TOML: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("invalid configuration: {0}")]
    Invalid(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub exclude: Vec<String>,
    pub similarity: SimilarityConfig,
    pub cohesion: CohesionConfig,
    pub test_coupling: TestCouplingConfig,
    pub overtesting: OvertestingConfig,
    pub ast_grep: AstGrepConfig,
    #[serde(skip)]
    base_dir: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            exclude: vec![".git".to_string()],
            similarity: SimilarityConfig::default(),
            cohesion: CohesionConfig::default(),
            test_coupling: TestCouplingConfig::default(),
            overtesting: OvertestingConfig::default(),
            ast_grep: AstGrepConfig::default(),
            base_dir: None,
        }
    }
}

impl Config {
    /// Load `rqcode.toml` from `root` (or its parent if `root` is a file), otherwise return defaults.
    ///
    /// # Errors
    /// Returns [`ConfigError`] if an existing `rqcode.toml` cannot be read or contains invalid TOML.
    pub fn load_from_dir(root: &Path) -> Result<Self, ConfigError> {
        let base_dir = if root.is_file() {
            root.parent().unwrap_or(root)
        } else {
            root
        };
        let candidate = base_dir.join("rqcode.toml");
        if candidate.is_file() {
            Self::load_file(&candidate)
        } else {
            Ok(Self::default().with_config_dir(base_dir))
        }
    }

    /// Load configuration from a specific TOML file path.
    ///
    /// # Errors
    /// Returns [`ConfigError::Io`] if `path` cannot be read, [`ConfigError::Parse`] if the TOML
    /// is invalid, or [`ConfigError::Invalid`] if numeric bounds are invalid.
    pub fn load_file(path: &Path) -> Result<Self, ConfigError> {
        let content = std::fs::read_to_string(path).map_err(|source| ConfigError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let mut config = Self::from_toml(&content)?;
        if let Some(parent) = path.parent() {
            config.base_dir = Some(if parent.as_os_str().is_empty() {
                PathBuf::from(".")
            } else {
                parent.to_path_buf()
            });
        }
        Ok(config)
    }

    /// Parse configuration from a TOML string.
    ///
    /// # Errors
    /// Returns [`ConfigError::Parse`] if `content` is not valid TOML matching [`Config`],
    /// or [`ConfigError::Invalid`] if numeric configuration bounds are invalid.
    pub fn from_toml(content: &str) -> Result<Self, ConfigError> {
        let config: Self = toml::from_str(content)?;
        if !config.overtesting.has_valid_ratio() {
            return Err(ConfigError::Invalid(format!(
                "overtesting.max_tests_per_branch must be finite and > 0 (got {})",
                config.overtesting.max_tests_per_branch
            )));
        }
        Ok(config)
    }

    #[must_use]
    pub fn config_dir(&self) -> Option<&Path> {
        self.base_dir.as_deref()
    }

    #[must_use]
    pub fn with_config_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.base_dir = Some(dir.into());
        self
    }

    /// Resolve the configured `ast_grep.rules_dir` relative to the config file's directory
    /// (or `fallback_root` if the config was constructed in memory).
    #[must_use]
    pub fn resolve_ast_grep_rules_dir(&self, fallback_root: &Path) -> Option<PathBuf> {
        let dir = self.ast_grep.rules_dir.as_ref()?;
        if dir.is_absolute() {
            return Some(dir.clone());
        }
        let base = self.base_dir.as_deref().unwrap_or_else(|| {
            if fallback_root.is_file() {
                fallback_root.parent().unwrap_or(fallback_root)
            } else {
                fallback_root
            }
        });
        Some(base.join(dir))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SimilarityConfig {
    pub enabled: bool,
    pub function_threshold: f64,
    pub test_threshold: f64,
    /// Minimum folded normalized AST node count required before comparing a function or test.
    pub min_tokens: usize,
    /// Minimum distinct structural kinds / operators / callees (`TKS`) required for eligibility.
    pub min_distinct_kinds: usize,
    /// When `true`, AST `overlapping-tests` spares test pairs whose boundary-literal sequences differ.
    pub boundary_aware_tests: bool,
    /// When `true`, `overlapping-tests` also detects redundant tests via behavioral test signatures.
    pub behavioral_test_overlap: bool,
    /// Maximum character length for shape-based behavioral string matching; longer strings match verbatim.
    pub behavioral_string_shape_max_len: usize,
    /// Maximum transitive call depth walked inside production SUTs to collect threshold and string context.
    pub behavioral_sut_depth: usize,
    pub severity: Severity,
}

impl Default for SimilarityConfig {
    fn default() -> Self {
        let eligibility = EligibilityConfig::default();
        Self {
            enabled: true,
            function_threshold: 0.85,
            test_threshold: 0.88,
            min_tokens: eligibility.min_nodes,
            min_distinct_kinds: eligibility.min_distinct_kinds,
            boundary_aware_tests: true,
            behavioral_test_overlap: true,
            behavioral_string_shape_max_len: 48,
            behavioral_sut_depth: 2,
            severity: Severity::Error,
        }
    }
}

impl SimilarityConfig {
    #[must_use]
    pub fn to_params(&self) -> SimilarityParams {
        SimilarityParams {
            eligibility: EligibilityConfig {
                min_nodes: self.min_tokens,
                min_distinct_kinds: self.min_distinct_kinds,
            },
            ..SimilarityParams::default()
        }
    }
}

/// Controls whether public items are checked for test-only usage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum PublicApiScope {
    /// Only check public items in binary-only packages (packages with a binary entrypoint and no library root).
    #[default]
    BinaryOnly,
    /// Check public items in library packages as well.
    All,
}

/// Toggle flags for test-only production code and private-member coupling checks.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TestCouplingCoreFlags {
    pub flag_test_only_production_api: bool,
    pub flag_test_only_production_field: bool,
    pub flag_private_test_coupling: bool,
}

impl Default for TestCouplingCoreFlags {
    fn default() -> Self {
        Self {
            flag_test_only_production_api: true,
            flag_test_only_production_field: true,
            flag_private_test_coupling: true,
        }
    }
}

/// Toggle flags for public-surface boundary and test-driven overexposure checks.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TestCouplingSurfaceFlags {
    pub flag_test_bypasses_public_surface: bool,
    pub flag_overexposed_for_tests: bool,
}

impl Default for TestCouplingSurfaceFlags {
    fn default() -> Self {
        Self {
            flag_test_bypasses_public_surface: true,
            flag_overexposed_for_tests: true,
        }
    }
}

/// Toggle flags for production test hooks, encapsulation escapes, and representation assertions.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TestCouplingHookFlags {
    pub flag_production_test_hook: bool,
    pub flag_test_encapsulation_escape: bool,
    pub flag_test_asserts_internal_representation: bool,
}

impl Default for TestCouplingHookFlags {
    fn default() -> Self {
        Self {
            flag_production_test_hook: true,
            flag_test_encapsulation_escape: true,
            flag_test_asserts_internal_representation: true,
        }
    }
}

/// Toggle flags for internal-collaborator mocking, SUT spying, and interaction-only tests.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TestCouplingMockFlags {
    pub flag_test_mocks_internal_collaborator: bool,
    pub flag_test_spies_on_sut: bool,
    pub flag_interaction_only_test: bool,
}

impl Default for TestCouplingMockFlags {
    fn default() -> Self {
        Self {
            flag_test_mocks_internal_collaborator: true,
            flag_test_spies_on_sut: true,
            flag_interaction_only_test: true,
        }
    }
}

/// Toggle flags for mock-only abstraction checks.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TestCouplingAbstractionFlags {
    pub flag_mock_only_abstraction: bool,
}

impl Default for TestCouplingAbstractionFlags {
    fn default() -> Self {
        Self {
            flag_mock_only_abstraction: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TestCouplingConfig {
    pub enabled: bool,
    #[serde(flatten)]
    pub core: TestCouplingCoreFlags,
    #[serde(flatten)]
    pub surface: TestCouplingSurfaceFlags,
    #[serde(flatten)]
    pub hooks: TestCouplingHookFlags,
    #[serde(flatten)]
    pub mocking: TestCouplingMockFlags,
    #[serde(flatten)]
    pub abstractions: TestCouplingAbstractionFlags,
    pub public_api_scope: PublicApiScope,
    pub max_reexport_depth: usize,
    pub severity: Severity,
}

impl Default for TestCouplingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            core: TestCouplingCoreFlags::default(),
            surface: TestCouplingSurfaceFlags::default(),
            hooks: TestCouplingHookFlags::default(),
            mocking: TestCouplingMockFlags::default(),
            abstractions: TestCouplingAbstractionFlags::default(),
            public_api_scope: PublicApiScope::BinaryOnly,
            max_reexport_depth: 16,
            severity: Severity::Error,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AstGrepConfig {
    pub enabled: bool,
    /// Whether built-in ast-grep YAML rules embedded in the binary are active.
    pub builtin_rules: bool,
    /// Optional folder containing project-specific ast-grep YAML rules to load on top of built-ins.
    pub rules_dir: Option<PathBuf>,
    /// Rule IDs (embedded or custom) explicitly turned off via configuration.
    pub disabled_rules: Vec<String>,
    /// Optional inline TOML pattern rules.
    pub rules: Vec<PatternRuleConfig>,
}

impl Default for AstGrepConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            builtin_rules: true,
            rules_dir: None,
            disabled_rules: Vec::new(),
            rules: Vec::new(),
        }
    }
}

impl AstGrepConfig {
    #[must_use]
    pub fn is_rule_disabled(&self, rule_id: &str) -> bool {
        self.disabled_rules.iter().any(|id| id == rule_id)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PatternRuleConfig {
    pub id: String,
    pub language: String,
    pub pattern: String,
    pub message: String,
    pub suggestion: Option<String>,
    pub severity: Severity,
    pub skip_tests: bool,
}

impl Default for PatternRuleConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            language: String::new(),
            pattern: String::new(),
            message: String::new(),
            suggestion: None,
            severity: Severity::Error,
            skip_tests: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_partial_toml_preserving_defaults() {
        let toml = r"
            [similarity]
            function_threshold = 0.92
            min_tokens = 40
        ";

        let config = Config::from_toml(toml).expect("valid partial TOML");
        assert!((config.similarity.function_threshold - 0.92).abs() < f64::EPSILON);
        assert_eq!(config.similarity.min_tokens, 40);
        assert_eq!(config.similarity.min_distinct_kinds, 4);
        assert!(config.cohesion.enabled);
        assert!(config.test_coupling.enabled);
        assert!(config.test_coupling.core.flag_test_only_production_api);
        assert!(config.test_coupling.core.flag_test_only_production_field);
        assert_eq!(
            config.test_coupling.public_api_scope,
            PublicApiScope::BinaryOnly
        );
        assert!(config.overtesting.enabled);
        assert!(config.overtesting.flags.flag_assertion_free_test);
        assert!(config.overtesting.flags.flag_trivial_test_target);
        assert!(config.overtesting.flags.flag_excessive_tests_for_target);
        assert_eq!(config.overtesting.max_trivial_nodes, 20);
        assert_eq!(config.overtesting.min_excessive_tests, 8);
        assert!(config.ast_grep.enabled);
        assert!(config.ast_grep.builtin_rules);
        assert!(config.ast_grep.rules_dir.is_none());
        assert_eq!(config.ast_grep.disabled_rules, Vec::<String>::new());
    }

    #[test]
    fn parses_flattened_test_coupling_flags_from_toml() {
        let toml = r"
            [test_coupling]
            flag_test_only_production_field = false
        ";
        let config = Config::from_toml(toml).expect("valid test_coupling config");
        assert!(config.test_coupling.enabled);
        assert!(config.test_coupling.core.flag_test_only_production_api);
        assert!(!config.test_coupling.core.flag_test_only_production_field);
        assert!(config.test_coupling.core.flag_private_test_coupling);
    }

    #[test]
    fn parses_ast_grep_rules_dir_and_disabling_options() {
        let toml = r#"
            [ast_grep]
            builtin_rules = false
            rules_dir = "custom/rules"
            disabled_rules = ["no-dbg-macro", "no-unwrap"]
        "#;

        let config = Config::from_toml(toml).expect("valid ast_grep config");
        assert!(!config.ast_grep.builtin_rules);
        assert_eq!(
            config.ast_grep.rules_dir.as_deref(),
            Some(Path::new("custom/rules"))
        );
        assert!(config.ast_grep.is_rule_disabled("no-dbg-macro"));
        assert!(config.ast_grep.is_rule_disabled("no-unwrap"));
        assert!(!config.ast_grep.is_rule_disabled("no-todo-macro"));
    }

    #[test]
    fn resolves_relative_rules_dir_against_config_file_directory() {
        let temp = tempfile::tempdir().expect("tempdir");
        let cfg_dir = temp.path().join("config");
        std::fs::create_dir_all(&cfg_dir).unwrap();
        let cfg_file = cfg_dir.join("rqcode.toml");
        std::fs::write(&cfg_file, "[ast_grep]\nrules_dir = \"../ast-rules\"\n").unwrap();

        let cfg = Config::load_file(&cfg_file).expect("load config file");
        assert_eq!(cfg.config_dir(), Some(cfg_dir.as_path()));
        assert_eq!(
            cfg.resolve_ast_grep_rules_dir(Path::new("/unrelated")),
            Some(cfg_dir.join("../ast-rules"))
        );
    }

    #[test]
    fn rejects_malformed_toml() {
        let err = Config::from_toml("[similarity\nnot valid");
        assert!(matches!(err, Err(ConfigError::Parse(_))));
    }

    #[test]
    fn returns_defaults_when_config_file_is_absent() {
        let temp = tempfile::tempdir().expect("tempdir");
        let cfg = Config::load_from_dir(temp.path()).expect("default load");
        assert_eq!(cfg.cohesion.min_external_modules, 2);
        assert!(cfg.test_coupling.enabled);
        assert!(cfg.overtesting.enabled);
        assert!((cfg.overtesting.max_tests_per_branch - 2.0).abs() < f64::EPSILON);
        assert_eq!(cfg.overtesting.max_helper_depth, 4);
        assert_eq!(cfg.overtesting.severity, Severity::Error);
        assert_eq!(cfg.overtesting.advisory_severity, Severity::Warning);
        assert!(cfg.ast_grep.builtin_rules);
    }

    #[test]
    fn parses_flattened_overtesting_flags_and_validates_ratio() {
        let toml = r#"
            [overtesting]
            flag_assertion_free_test = false
            flag_trivial_test_target = true
            flag_excessive_tests_for_target = false
            max_trivial_nodes = 15
            min_excessive_tests = 6
            max_tests_per_branch = 1.5
            max_helper_depth = 3
            severity = "warning"
            advisory_severity = "error"
        "#;
        let cfg = Config::from_toml(toml).expect("valid overtesting config");
        assert!(!cfg.overtesting.flags.flag_assertion_free_test);
        assert!(cfg.overtesting.flags.flag_trivial_test_target);
        assert!(!cfg.overtesting.flags.flag_excessive_tests_for_target);
        assert_eq!(cfg.overtesting.max_trivial_nodes, 15);
        assert_eq!(cfg.overtesting.min_excessive_tests, 6);
        assert!((cfg.overtesting.max_tests_per_branch - 1.5).abs() < f64::EPSILON);
        assert_eq!(cfg.overtesting.max_helper_depth, 3);
        assert_eq!(cfg.overtesting.severity, Severity::Warning);
        assert_eq!(cfg.overtesting.advisory_severity, Severity::Error);

        let int_ratio = Config::from_toml("[overtesting]\nmax_tests_per_branch = 2\n")
            .expect("integer ratio should parse as f64");
        assert!((int_ratio.overtesting.max_tests_per_branch - 2.0).abs() < f64::EPSILON);

        for bad in ["0.0", "-1.0", "nan", "inf"] {
            let bad_toml = format!("[overtesting]\nmax_tests_per_branch = {bad}\n");
            assert!(
                matches!(Config::from_toml(&bad_toml), Err(ConfigError::Invalid(_))),
                "expected invalid config error for max_tests_per_branch = {bad}"
            );
        }
    }
}
