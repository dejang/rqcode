use crate::diagnostic::Severity;
use serde::{Deserialize, Serialize};

/// Individual rule toggle flags for overtesting detection.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct OvertestingFlags {
    pub flag_assertion_free_test: bool,
    pub flag_trivial_test_target: bool,
    pub flag_excessive_tests_for_target: bool,
}

impl Default for OvertestingFlags {
    fn default() -> Self {
        Self {
            flag_assertion_free_test: true,
            flag_trivial_test_target: true,
            flag_excessive_tests_for_target: true,
        }
    }
}

/// Configuration for overtesting detection rules (`assertion-free-test`,
/// `trivial-test-target`, and `excessive-tests-for-target`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct OvertestingConfig {
    pub enabled: bool,
    #[serde(flatten)]
    pub flags: OvertestingFlags,
    /// Maximum body-only `NormalizedTree` node count for a production function to qualify as trivial.
    pub max_trivial_nodes: usize,
    /// Minimum focused tests required before flagging a target for excessive tests per branch.
    pub min_excessive_tests: usize,
    /// Maximum focused tests allowed per unit of effective cyclomatic complexity.
    pub max_tests_per_branch: f64,
    /// Maximum same-module private-helper call depth folded into effective complexity.
    pub max_helper_depth: usize,
    /// Severity for high-confidence overtesting findings (`assertion-free-test`).
    pub severity: Severity,
    /// Severity for advisory overtesting findings (`trivial-test-target`, `excessive-tests-for-target`).
    pub advisory_severity: Severity,
}

impl Default for OvertestingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            flags: OvertestingFlags::default(),
            max_trivial_nodes: 20,
            min_excessive_tests: 8,
            max_tests_per_branch: 2.0,
            max_helper_depth: 4,
            severity: Severity::Error,
            advisory_severity: Severity::Warning,
        }
    }
}

impl OvertestingConfig {
    /// Whether `max_tests_per_branch` is finite and strictly positive.
    #[must_use]
    pub fn has_valid_ratio(&self) -> bool {
        self.max_tests_per_branch.is_finite() && self.max_tests_per_branch > 0.0
    }
}
