use super::model::FileId;
use crate::ast::item::{ExportOrigin, ImportKind, ImportOrigin, ImportTargetScope};
use crate::ast::{FileAst, FileRole, LanguageId, ModulePath};
use crate::diagnostic::Span;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// Opaque identifier for a logical module node inside [`ModuleGraph`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ModuleId(pub usize);

/// Classification of a directed dependency edge between two modules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModuleEdgeKind {
    /// Production import edge between two non-test modules.
    ProdImport,
    /// Production re-export edge between two non-test modules.
    ProdReexport,
    /// Test-code import edge (from a test file or an inline test module).
    TestImport,
}

/// Directed edge from a source module to a target module in [`ModuleGraph`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleEdge {
    pub target: ModuleId,
    pub kind: ModuleEdgeKind,
    pub span: Span,
}

/// A logical module node aggregating one or more source files sharing `(language, module_path)`.
#[derive(Debug, Clone)]
pub struct ModuleNode {
    pub id: ModuleId,
    pub language: LanguageId,
    pub module_path: ModulePath,
    pub files: Vec<FileId>,
    pub prod_files: Vec<FileId>,
    pub is_test_only: bool,
    pub crossing_exempt: bool,
    pub primary_path: PathBuf,
}

/// Language-agnostic module dependency graph owned by [`super::Codebase`].
#[derive(Debug, Clone)]
pub struct ModuleGraph {
    nodes: Vec<ModuleNode>,
    node_by_key: HashMap<(LanguageId, ModulePath), ModuleId>,
    file_to_module: Vec<ModuleId>,
    prod_outgoing: Vec<Vec<ModuleEdge>>,
    prod_incoming: Vec<Vec<(ModuleId, Span)>>,
    test_outgoing: Vec<Vec<ModuleEdge>>,
    /// Deduplicated production target sets for `ModuleTree` imports/re-exports.
    tree_target_groups: Vec<Vec<ModuleId>>,
    /// Per-module `ModuleTree` production dependencies storing `(group_idx, span)` once per target root.
    prod_tree_outgoing: Vec<Vec<(usize, Span)>>,
}

struct ModuleGroup {
    language: LanguageId,
    module_path: ModulePath,
    files: Vec<FileId>,
    prod_files: Vec<FileId>,
    has_entry_role: bool,
    all_barrel: bool,
    all_empty: bool,
}

struct EdgeBuildBuffers {
    seen_prod: HashSet<ModuleId>,
    seen_prod_trees: HashSet<usize>,
    seen_test: HashSet<ModuleId>,
    tree_group_by_key: HashMap<(LanguageId, ModulePath), usize>,
}

impl ModuleGraph {
    pub(super) fn build(files: &[FileAst]) -> Self {
        let mut graph = Self {
            nodes: Vec::new(),
            node_by_key: HashMap::new(),
            file_to_module: vec![ModuleId(0); files.len()],
            prod_outgoing: Vec::new(),
            prod_incoming: Vec::new(),
            test_outgoing: Vec::new(),
            tree_target_groups: Vec::new(),
            prod_tree_outgoing: Vec::new(),
        };
        graph.populate_nodes(files);
        graph.populate_edges(files);
        graph.populate_prod_incoming();
        graph
    }

    fn populate_nodes(&mut self, files: &[FileAst]) {
        let mut grouped: HashMap<(LanguageId, ModulePath), ModuleGroup> = HashMap::new();
        for (idx, file) in files.iter().enumerate() {
            let file_id = FileId(idx);
            let group = grouped
                .entry((file.language, file.module_path.clone()))
                .or_insert_with(|| ModuleGroup {
                    language: file.language,
                    module_path: file.module_path.clone(),
                    files: Vec::new(),
                    prod_files: Vec::new(),
                    has_entry_role: false,
                    all_barrel: true,
                    all_empty: true,
                });
            group.files.push(file_id);
            if !file.is_test_file() {
                group.prod_files.push(file_id);
                if matches!(
                    file.role,
                    FileRole::LibraryRoot | FileRole::BinaryEntrypoint
                ) {
                    group.has_entry_role = true;
                }
                if !file.is_barrel() {
                    group.all_barrel = false;
                }
                if !file.types.is_empty() || !file.functions.is_empty() {
                    group.all_empty = false;
                }
            }
        }

        let mut nodes: Vec<ModuleNode> = grouped
            .into_values()
            .map(|mut group| {
                group
                    .files
                    .sort_by(|&a, &b| files[a.0].relative_path.cmp(&files[b.0].relative_path));
                group
                    .prod_files
                    .sort_by(|&a, &b| files[a.0].relative_path.cmp(&files[b.0].relative_path));
                let is_test_only = group.prod_files.is_empty();
                let primary_file = group.prod_files.first().copied().unwrap_or(group.files[0]);
                let primary_path = files[primary_file.0].relative_path.clone();
                let crossing_exempt =
                    is_test_only || group.has_entry_role || group.all_barrel || group.all_empty;
                ModuleNode {
                    id: ModuleId(0),
                    language: group.language,
                    module_path: group.module_path,
                    files: group.files,
                    prod_files: group.prod_files,
                    is_test_only,
                    crossing_exempt,
                    primary_path,
                }
            })
            .collect();
        nodes.sort_by(|a, b| {
            a.primary_path
                .cmp(&b.primary_path)
                .then_with(|| a.language.as_str().cmp(b.language.as_str()))
                .then_with(|| a.module_path.segments().cmp(b.module_path.segments()))
        });

        self.node_by_key.reserve(nodes.len());
        for (idx, node) in nodes.iter_mut().enumerate() {
            let id = ModuleId(idx);
            node.id = id;
            self.node_by_key
                .insert((node.language, node.module_path.clone()), id);
            for &file_id in &node.files {
                self.file_to_module[file_id.0] = id;
            }
        }
        let count = nodes.len();
        self.nodes = nodes;
        self.prod_outgoing = vec![Vec::new(); count];
        self.prod_incoming = vec![Vec::new(); count];
        self.test_outgoing = vec![Vec::new(); count];
        self.prod_tree_outgoing = vec![Vec::new(); count];
    }

    #[must_use]
    pub fn nodes(&self) -> &[ModuleNode] {
        &self.nodes
    }

    #[must_use]
    pub fn node(&self, id: ModuleId) -> &ModuleNode {
        &self.nodes[id.0]
    }

    #[must_use]
    pub fn module_for_file(&self, file_id: FileId) -> ModuleId {
        self.file_to_module[file_id.0]
    }

    #[must_use]
    pub fn find_module(&self, language: LanguageId, module_path: &ModulePath) -> Option<ModuleId> {
        self.node_by_key
            .get(&(language, module_path.clone()))
            .copied()
    }

    #[must_use]
    pub fn prod_outgoing(&self, id: ModuleId) -> &[ModuleEdge] {
        &self.prod_outgoing[id.0]
    }

    #[must_use]
    pub fn prod_incoming(&self, id: ModuleId) -> &[(ModuleId, Span)] {
        &self.prod_incoming[id.0]
    }

    #[must_use]
    pub fn test_outgoing(&self, id: ModuleId) -> &[ModuleEdge] {
        &self.test_outgoing[id.0]
    }

    /// Return the first production dependency edge (exact or `ModuleTree`) from `from_id`
    /// targeting any module in `targets`.
    #[must_use]
    pub fn first_prod_edge_to(
        &self,
        from_id: ModuleId,
        targets: &HashSet<ModuleId>,
    ) -> Option<(ModuleId, &Span)> {
        for edge in &self.prod_outgoing[from_id.0] {
            if targets.contains(&edge.target) {
                return Some((edge.target, &edge.span));
            }
        }
        for (group_idx, span) in &self.prod_tree_outgoing[from_id.0] {
            for &to_id in &self.tree_target_groups[*group_idx] {
                if targets.contains(&to_id) && self.is_distinct_prod_pair(from_id, to_id) {
                    return Some((to_id, span));
                }
            }
        }
        None
    }

    /// Return all strongly connected components of size >= 2 in the production module graph,
    /// deterministically sorted by [`ModuleId`] (which follows `primary_path` order).
    #[must_use]
    pub fn find_prod_cycles(&self) -> Vec<Vec<ModuleId>> {
        let mut sccs = TarjanScc::new(self.nodes.len()).find_cycles(self);
        for scc in &mut sccs {
            scc.sort_unstable();
        }
        sccs.sort_unstable_by_key(|scc| scc[0]);
        sccs
    }

    fn is_distinct_prod_pair(&self, from_id: ModuleId, to_id: ModuleId) -> bool {
        if to_id == from_id || self.nodes[to_id.0].is_test_only {
            return false;
        }
        let from_mod = &self.nodes[from_id.0].module_path;
        let to_mod = &self.nodes[to_id.0].module_path;
        !(from_mod.is_same_or_child_of(to_mod) || to_mod.is_same_or_child_of(from_mod))
    }

    fn populate_edges(&mut self, files: &[FileAst]) {
        let node_count = self.nodes.len();
        let mut bufs = EdgeBuildBuffers {
            seen_prod: HashSet::new(),
            seen_prod_trees: HashSet::new(),
            seen_test: HashSet::new(),
            tree_group_by_key: HashMap::new(),
        };

        for from_idx in 0..node_count {
            bufs.seen_prod.clear();
            bufs.seen_prod_trees.clear();
            bufs.seen_test.clear();
            let from_id = ModuleId(from_idx);
            let file_ids = self.nodes[from_idx].files.clone();
            for file_id in file_ids {
                let file = &files[file_id.0];
                self.populate_file_imports(from_id, file, &mut bufs);
                self.populate_file_exports(from_id, file, &mut bufs);
            }
        }
    }

    fn populate_file_imports(
        &mut self,
        from_id: ModuleId,
        file: &FileAst,
        bufs: &mut EdgeBuildBuffers,
    ) {
        let from_idx = from_id.0;
        let language = self.nodes[from_idx].language;
        let from_is_test_only = self.nodes[from_idx].is_test_only;
        let file_is_test = file.is_test_file();

        for imp in &file.imports {
            if imp.origin != ImportOrigin::Project {
                continue;
            }
            let Some(target) = imp.resolved_module.as_ref() else {
                continue;
            };
            let is_test_edge = file_is_test || imp.in_test_module;
            if imp.target_scope == ImportTargetScope::ModuleTree {
                if is_test_edge {
                    if let Some(root_id) = self.exact_tree_root(language, target)
                        && root_id != from_id
                        && bufs.seen_test.insert(root_id)
                    {
                        self.test_outgoing[from_idx].push(ModuleEdge {
                            target: root_id,
                            kind: ModuleEdgeKind::TestImport,
                            span: imp.span.clone(),
                        });
                    }
                } else if !from_is_test_only
                    && !self.nodes[from_idx].module_path.is_same_or_child_of(target)
                {
                    self.add_prod_tree_edge(
                        from_id,
                        target,
                        ModuleEdgeKind::ProdImport,
                        &imp.span,
                        bufs,
                    );
                }
                continue;
            }
            let symbol = (imp.kind == ImportKind::Named && !imp.symbol.is_empty())
                .then_some(imp.symbol.as_str());
            let Some(to_id) = self.resolve_exact_target(language, target, symbol, !is_test_edge)
            else {
                continue;
            };
            if is_test_edge {
                if to_id != from_id && bufs.seen_test.insert(to_id) {
                    self.test_outgoing[from_idx].push(ModuleEdge {
                        target: to_id,
                        kind: ModuleEdgeKind::TestImport,
                        span: imp.span.clone(),
                    });
                }
            } else if !from_is_test_only {
                self.try_add_prod_edge(
                    from_id,
                    to_id,
                    ModuleEdgeKind::ProdImport,
                    &imp.span,
                    &mut bufs.seen_prod,
                );
            }
        }
    }

    fn populate_file_exports(
        &mut self,
        from_id: ModuleId,
        file: &FileAst,
        bufs: &mut EdgeBuildBuffers,
    ) {
        let from_idx = from_id.0;
        let language = self.nodes[from_idx].language;
        if file.is_test_file() || self.nodes[from_idx].is_test_only {
            return;
        }
        for exp in &file.exports {
            if exp.origin != ExportOrigin::DirectInternal {
                continue;
            }
            let Some(target) = exp.source_module.as_ref() else {
                continue;
            };
            if exp.target_scope == ImportTargetScope::ModuleTree {
                if !self.nodes[from_idx].module_path.is_same_or_child_of(target) {
                    self.add_prod_tree_edge(
                        from_id,
                        target,
                        ModuleEdgeKind::ProdReexport,
                        &exp.span,
                        bufs,
                    );
                }
                continue;
            }
            let symbol =
                (!exp.is_wildcard && !exp.symbol.is_empty()).then_some(exp.symbol.as_str());
            if let Some(to_id) = self.resolve_exact_target(language, target, symbol, true) {
                self.try_add_prod_edge(
                    from_id,
                    to_id,
                    ModuleEdgeKind::ProdReexport,
                    &exp.span,
                    &mut bufs.seen_prod,
                );
            }
        }
    }

    fn intern_tree_group(
        &mut self,
        language: LanguageId,
        target: &ModulePath,
        bufs: &mut EdgeBuildBuffers,
    ) -> usize {
        let key = (language, target.clone());
        if let Some(&idx) = bufs.tree_group_by_key.get(&key) {
            return idx;
        }
        let mut members = Vec::new();
        for node in &self.nodes {
            if node.language == language
                && !node.is_test_only
                && node.module_path.is_same_or_child_of(target)
            {
                members.push(node.id);
            }
        }
        let idx = self.tree_target_groups.len();
        self.tree_target_groups.push(members);
        bufs.tree_group_by_key.insert(key, idx);
        idx
    }

    /// Return the exact production module node at `target`, if one exists.
    /// Avoids assigning `ModuleTree` fan-in to an arbitrary member file when no root node exists.
    fn exact_tree_root(&self, language: LanguageId, target: &ModulePath) -> Option<ModuleId> {
        self.node_by_key
            .get(&(language, target.clone()))
            .copied()
            .filter(|id| !self.nodes[id.0].is_test_only)
    }

    fn add_prod_tree_edge(
        &mut self,
        from_id: ModuleId,
        target: &ModulePath,
        kind: ModuleEdgeKind,
        span: &Span,
        bufs: &mut EdgeBuildBuffers,
    ) {
        let language = self.nodes[from_id.0].language;
        let group_idx = self.intern_tree_group(language, target, bufs);
        if !self.tree_target_groups[group_idx].is_empty() && bufs.seen_prod_trees.insert(group_idx)
        {
            self.prod_tree_outgoing[from_id.0].push((group_idx, span.clone()));
            if let Some(root_id) = self.exact_tree_root(language, target) {
                self.try_add_prod_edge(from_id, root_id, kind, span, &mut bufs.seen_prod);
            }
        }
    }

    fn resolve_exact_target(
        &self,
        language: LanguageId,
        target: &ModulePath,
        symbol: Option<&str>,
        prod_only: bool,
    ) -> Option<ModuleId> {
        if let Some(sym) = symbol {
            let child = target.push(sym);
            if let Some(&id) = self.node_by_key.get(&(language, child))
                && (!prod_only || !self.nodes[id.0].is_test_only)
            {
                return Some(id);
            }
        }
        self.node_by_key
            .get(&(language, target.clone()))
            .copied()
            .filter(|id| !prod_only || !self.nodes[id.0].is_test_only)
    }

    fn try_add_prod_edge(
        &mut self,
        from_id: ModuleId,
        to_id: ModuleId,
        kind: ModuleEdgeKind,
        span: &Span,
        seen_targets: &mut HashSet<ModuleId>,
    ) {
        if !self.is_distinct_prod_pair(from_id, to_id) {
            return;
        }
        if seen_targets.insert(to_id) {
            self.prod_outgoing[from_id.0].push(ModuleEdge {
                target: to_id,
                kind,
                span: span.clone(),
            });
        }
    }

    fn populate_prod_incoming(&mut self) {
        for (src_idx, outgoing) in self.prod_outgoing.iter().enumerate() {
            let src_id = ModuleId(src_idx);
            for edge in outgoing {
                self.prod_incoming[edge.target.0].push((src_id, edge.span.clone()));
            }
        }
    }
}

struct TarjanScc {
    next_index: usize,
    indices: Vec<Option<usize>>,
    lowlinks: Vec<usize>,
    on_stack: Vec<bool>,
    stack: Vec<usize>,
    sccs: Vec<Vec<ModuleId>>,
}

impl TarjanScc {
    fn new(count: usize) -> Self {
        Self {
            next_index: 0,
            indices: vec![None; count],
            lowlinks: vec![0; count],
            on_stack: vec![false; count],
            stack: Vec::with_capacity(count),
            sccs: Vec::new(),
        }
    }

    fn find_cycles(mut self, graph: &ModuleGraph) -> Vec<Vec<ModuleId>> {
        for node in 0..graph.nodes.len() {
            if self.indices[node].is_none() {
                self.strongconnect(node, graph);
            }
        }
        self.sccs
    }

    fn visit_neighbor(&mut self, v: usize, w: usize, graph: &ModuleGraph) {
        if let Some(w_idx) = self.indices[w] {
            if self.on_stack[w] && w_idx < self.lowlinks[v] {
                self.lowlinks[v] = w_idx;
            }
        } else {
            self.strongconnect(w, graph);
            if self.lowlinks[w] < self.lowlinks[v] {
                self.lowlinks[v] = self.lowlinks[w];
            }
        }
    }

    fn strongconnect(&mut self, v: usize, graph: &ModuleGraph) {
        let idx = self.next_index;
        self.next_index += 1;
        self.indices[v] = Some(idx);
        self.lowlinks[v] = idx;
        let stack_start = self.stack.len();
        self.stack.push(v);
        self.on_stack[v] = true;

        for edge in &graph.prod_outgoing[v] {
            self.visit_neighbor(v, edge.target.0, graph);
        }
        let from_id = ModuleId(v);
        for &(group_idx, _) in &graph.prod_tree_outgoing[v] {
            for &to_id in &graph.tree_target_groups[group_idx] {
                if graph.is_distinct_prod_pair(from_id, to_id) {
                    self.visit_neighbor(v, to_id.0, graph);
                }
            }
        }

        if self.lowlinks[v] == idx {
            let scc = self.stack.split_off(stack_start);
            for &member in &scc {
                self.on_stack[member] = false;
            }
            if scc.len() >= 2 {
                self.sccs.push(scc.into_iter().map(ModuleId).collect());
            }
        }
    }
}
