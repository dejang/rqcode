use super::body::SwiftBodyContext;
use super::{SwiftConventions, SwiftNode, expr, syntax};
use std::collections::{HashMap, HashSet};

/// Pass-1 symbol index of a Swift file's nominal type methods, properties, and test containers.
pub(super) struct SwiftTypeIndex<'a> {
    conventions: &'a SwiftConventions,
    type_methods: HashMap<String, HashSet<String>>,
    type_properties: HashMap<String, HashSet<String>>,
    test_containers: HashMap<String, bool>,
}

impl<'a> SwiftTypeIndex<'a> {
    pub(super) fn new(conventions: &'a SwiftConventions) -> Self {
        Self {
            conventions,
            type_methods: HashMap::new(),
            type_properties: HashMap::new(),
            test_containers: HashMap::new(),
        }
    }

    pub(super) fn index_protocol_members(
        &mut self,
        node: &SwiftNode<'a>,
        parent_path: Option<&str>,
    ) {
        let Some(owner_name) = node
            .field("name")
            .map(|n| qualify_name(parent_path, n.text().as_ref()))
        else {
            return;
        };
        let Some(body) = node.field("body") else {
            return;
        };
        for member in body.children() {
            match member.kind().as_ref() {
                "protocol_function_declaration" => {
                    if let Some(name) = member.field("name").map(|n| n.text().into_owned()) {
                        self.type_methods
                            .entry(owner_name.clone())
                            .or_default()
                            .insert(name);
                    }
                }
                "protocol_property_declaration" if !syntax::is_static_or_class_member(&member) => {
                    if let Some(name_node) = member.field("name")
                        && let Some(prop_name) = expr::extract_pattern_name(&name_node)
                    {
                        self.type_properties
                            .entry(owner_name.clone())
                            .or_default()
                            .insert(prop_name);
                    }
                }
                _ => {}
            }
        }
    }

    pub(super) fn index_type_members(
        &mut self,
        node: &SwiftNode<'a>,
        parent_path: Option<&str>,
        in_test_context: bool,
    ) {
        let Some(kind_node) = node.field("declaration_kind") else {
            return;
        };
        let decl_kind = kind_node.text();
        let is_extension = decl_kind.as_ref() == "extension";
        let owner_name = if is_extension {
            syntax::extract_extension_target_name(node)
        } else {
            node.field("name")
                .map(|n| qualify_name(parent_path, n.text().as_ref()))
        };
        let Some(owner_name) = owner_name else {
            return;
        };

        let is_class = matches!(decl_kind.as_ref(), "class" | "actor");
        if !is_extension
            && let Some(allow_prefix) =
                self.classify_test_container(node, &owner_name, is_class, in_test_context)
        {
            self.test_containers
                .insert(owner_name.clone(), allow_prefix);
        }

        let Some(body) = node.field("body") else {
            return;
        };

        for member in body.children() {
            match member.kind().as_ref() {
                "function_declaration" => {
                    if let Some(name) = member.field("name").map(|n| n.text().into_owned()) {
                        self.type_methods
                            .entry(owner_name.clone())
                            .or_default()
                            .insert(name);
                    }
                }
                "init_declaration" => {
                    self.type_methods
                        .entry(owner_name.clone())
                        .or_default()
                        .insert(String::from("init"));
                }
                "property_declaration" if !syntax::is_static_or_class_member(&member) => {
                    for binding in syntax::extract_property_bindings(&member) {
                        if let Some(prop_name) = expr::extract_pattern_name(&binding.pattern) {
                            self.type_properties
                                .entry(owner_name.clone())
                                .or_default()
                                .insert(prop_name);
                        }
                    }
                }
                "class_declaration" => {
                    self.index_type_members(&member, Some(&owner_name), in_test_context);
                }
                "protocol_declaration" => {
                    self.index_protocol_members(&member, Some(&owner_name));
                }
                _ => {}
            }
        }
    }

    pub(super) fn classify_test_container(
        &self,
        node: &SwiftNode<'a>,
        qualified_name: &str,
        is_class: bool,
        in_test_context: bool,
    ) -> Option<bool> {
        let simple = qualified_name.rsplit("::").next().unwrap_or(qualified_name);
        let inherits_xctest = syntax::inherits_any(node, &self.conventions.test_base_classes);
        let is_suite = syntax::has_any_attribute(node, &self.conventions.test_suite_attributes);
        let has_test_name = self
            .conventions
            .test_container_name_suffixes
            .iter()
            .any(|suffix| simple.ends_with(suffix));
        let has_test_methods = node.field("body").is_some_and(|b| {
            b.children().any(|member| {
                member.kind() == "function_declaration"
                    && syntax::has_any_attribute(&member, &self.conventions.test_method_attributes)
            })
        });

        if inherits_xctest || is_suite || (in_test_context && (has_test_name || has_test_methods)) {
            // XCTest's `func test*()` convention applies to XCTestCase subclasses and
            // suffix-named test classes that are not Swift Testing `@Suite` containers.
            let allow_xctest_prefix = is_class && (inherits_xctest || (!is_suite && has_test_name));
            Some(allow_xctest_prefix)
        } else {
            None
        }
    }

    pub(super) fn test_container_prefix(
        &self,
        owner_name: &str,
        in_test_context: bool,
    ) -> Option<bool> {
        if let Some(&allow_prefix) = self.test_containers.get(owner_name) {
            return Some(allow_prefix);
        }
        if in_test_context {
            let simple = owner_name.rsplit("::").next().unwrap_or(owner_name);
            if self
                .conventions
                .test_container_name_suffixes
                .iter()
                .any(|suffix| simple.ends_with(suffix))
            {
                return Some(true);
            }
        }
        None
    }

    pub(super) fn body_context<'b>(
        &'b self,
        owner_name: Option<&str>,
        is_static_method: bool,
        param_names: &'b [String],
    ) -> SwiftBodyContext<'b> {
        let lookup = |map: &'b HashMap<String, HashSet<String>>| {
            owner_name.and_then(|name| {
                map.get(name)
                    .or_else(|| map.get(name.rsplit("::").next().unwrap_or(name)))
            })
        };
        SwiftBodyContext::new(
            lookup(&self.type_methods),
            lookup(&self.type_properties),
            &self.conventions.transparent_type_wrappers,
            is_static_method,
            param_names,
        )
    }
}

pub(super) fn qualify_name(parent_path: Option<&str>, name: &str) -> String {
    match parent_path {
        Some(parent) if !parent.is_empty() => format!("{parent}::{name}"),
        _ => name.to_string(),
    }
}
