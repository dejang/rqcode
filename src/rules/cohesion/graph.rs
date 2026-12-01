use super::CohesionRuleId;
use crate::ast::codebase::{ModuleEdge, ModuleGraph, ModuleId};
use crate::config::{CohesionConfig, CrossingConfig};
use crate::diagnostic::{Diagnostic, Span};
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;

struct CrossingThresholds {
    tau_in: usize,
    tau_out: usize,
}

impl CrossingThresholds {
    fn build_diagnostic<'a>(
        &self,
        graph: &'a ModuleGraph,
        u: ModuleId,
        cfg: &CohesionConfig,
        outgoing_buf: &mut Vec<&'a ModuleEdge>,
    ) -> Diagnostic {
        let node = graph.node(u);
        let module_path = &node.module_path;
        let incoming_edges = graph.prod_incoming(u);
        let outgoing_edges = graph.prod_outgoing(u);
        let fan_in = incoming_edges.len();
        let fan_out = outgoing_edges.len();
        let anchor = Span::new(node.primary_path.clone(), 1, 1, 1, 1);

        let mut diag = Diagnostic::new(
            CohesionRuleId::ArchitecturalCrossing.as_str(),
            cfg.advisory_severity,
            anchor,
            format!(
                "module `{module_path}` is an architectural crossing with fan-in {fan_in} (threshold {}) and fan-out {fan_out} (threshold {})",
                self.tau_in, self.tau_out
            ),
        )
        .with_suggestion(format!(
            "Split `{module_path}` into smaller focused modules or extract shared contracts so callers do not transitively couple to all of its dependencies."
        ));

        let max_edges = cfg.crossing.max_related_edges;
        for (src_id, span) in incoming_edges.iter().take(max_edges) {
            diag = diag.with_related(
                span.clone(),
                format!(
                    "incoming dependency from `{}`",
                    graph.node(*src_id).module_path
                ),
            );
        }

        outgoing_buf.clear();
        outgoing_buf.extend(outgoing_edges.iter());
        outgoing_buf.sort_by_key(|edge| edge.target);
        for edge in outgoing_buf.iter().take(max_edges) {
            diag = diag.with_related(
                edge.span.clone(),
                format!(
                    "outgoing dependency to `{}`",
                    graph.node(edge.target).module_path
                ),
            );
        }

        diag
    }
}

pub(super) fn check_cyclic_modules(graph: &ModuleGraph, cfg: &CohesionConfig) -> Vec<Diagnostic> {
    let sccs = graph.find_prod_cycles();
    let mut diagnostics = Vec::new();
    let mut in_scc: HashSet<ModuleId> = HashSet::new();
    let mut cycle_desc = String::new();

    for scc in &sccs {
        in_scc.clear();
        for &member in scc {
            in_scc.insert(member);
        }

        let primary_id = scc[0];
        let Some((primary_target, primary_span)) = graph.first_prod_edge_to(primary_id, &in_scc)
        else {
            continue;
        };

        let message = if scc.len() == 2 {
            format!(
                "cyclic module dependency between `{}` and `{}`",
                graph.node(scc[0]).module_path,
                graph.node(scc[1]).module_path
            )
        } else {
            cycle_desc.clear();
            for (pos, &member) in scc.iter().enumerate() {
                if pos > 0 {
                    cycle_desc.push_str(", ");
                }
                let _ = write!(cycle_desc, "`{}`", graph.node(member).module_path);
            }
            format!(
                "cyclic module dependency across {} modules: {cycle_desc}",
                scc.len()
            )
        };

        let mut diag = Diagnostic::new(
            CohesionRuleId::CyclicModuleDependency.as_str(),
            cfg.severity,
            primary_span.clone(),
            message,
        )
        .with_suggestion(format!(
            "Extract shared types or stateless helpers out of `{}` / `{}` into a lower-level module so dependencies flow in one direction.",
            graph.node(primary_id).module_path,
            graph.node(primary_target).module_path
        ));

        for &other_id in &scc[1..] {
            if let Some((target, span)) = graph.first_prod_edge_to(other_id, &in_scc) {
                diag = diag.with_related(
                    span.clone(),
                    format!(
                        "`{}` imports `{}`",
                        graph.node(other_id).module_path,
                        graph.node(target).module_path
                    ),
                );
            }
        }

        diagnostics.push(diag);
    }

    diagnostics
}

pub(super) fn check_architectural_crossings(
    graph: &ModuleGraph,
    cfg: &CohesionConfig,
) -> Vec<Diagnostic> {
    let mut by_language: BTreeMap<&'static str, Vec<ModuleId>> = BTreeMap::new();
    for node in graph.nodes() {
        if !node.crossing_exempt {
            by_language
                .entry(node.language.as_str())
                .or_default()
                .push(node.id);
        }
    }

    let mut sorted_in: Vec<usize> = Vec::new();
    let mut sorted_out: Vec<usize> = Vec::new();
    let mut flagged: Vec<(ModuleId, CrossingThresholds)> = Vec::new();
    let quantile = if cfg.crossing.quantile.is_nan() {
        CrossingConfig::default().quantile
    } else {
        cfg.crossing.quantile.clamp(0.0, 1.0)
    };

    for candidates in by_language.values() {
        let n = candidates.len();
        if n == 0 || n < cfg.crossing.min_graph_modules {
            continue;
        }
        sorted_in.clear();
        sorted_out.clear();
        for &u in candidates {
            sorted_in.push(graph.prod_incoming(u).len());
            sorted_out.push(graph.prod_outgoing(u).len());
        }
        sorted_in.sort_unstable();
        sorted_out.sort_unstable();

        #[allow(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss
        )]
        let percentile_idx = ((quantile * (n - 1) as f64).floor() as usize).min(n - 1);
        let tau_in = cfg.crossing.min_fan_in.max(sorted_in[percentile_idx]);
        let tau_out = cfg.crossing.min_fan_out.max(sorted_out[percentile_idx]);

        for &u in candidates {
            if graph.prod_incoming(u).len() >= tau_in && graph.prod_outgoing(u).len() >= tau_out {
                flagged.push((u, CrossingThresholds { tau_in, tau_out }));
            }
        }
    }

    flagged.sort_by_key(|&(u, _)| u);
    let mut outgoing_buf: Vec<&ModuleEdge> = Vec::new();
    let mut diagnostics = Vec::with_capacity(flagged.len());
    for (u, thresholds) in flagged {
        diagnostics.push(thresholds.build_diagnostic(graph, u, cfg, &mut outgoing_buf));
    }
    diagnostics
}
