//! Depth-first flattening of self-referential hierarchies.
//!
//! Flattening to a contiguous `Vec` lets the same virtual windowing math used
//! for flat tables render 100k+ tree nodes at 60 FPS.

use crate::resource::AdminResource;
use crate::types::RecordId;
use std::collections::{HashMap, HashSet};

/// Implemented by resources with a self-referential parent pointer.
pub trait HierarchicalResource: AdminResource {
    /// `Some(parent)` for child nodes, `None` for roots.
    fn parent_id(&self) -> Option<RecordId>;
}

#[derive(Debug, Clone, PartialEq)]
pub struct FlattenedTreeNode<T> {
    pub record: T,
    pub depth: usize,
    pub has_children: bool,
    pub is_expanded: bool,
    pub child_count: usize,
}

/// Every `AdminResource` is hierarchical through [`AdminResource::parent_id`],
/// so the tree grid can render any resource (flat when no parent is set).
impl<T: AdminResource> HierarchicalResource for T {
    fn parent_id(&self) -> Option<RecordId> {
        <T as AdminResource>::parent_id(self)
    }
}

impl<T> FlattenedTreeNode<T> {
    pub fn indent_px(&self, per_level: f64) -> f64 {
        self.depth as f64 * per_level
    }
}

/// Flattens `items` into the visible DFS order.
///
/// Children are only emitted for nodes present in `expanded_ids`. Cycles are
/// guarded with a visited set so malformed data cannot hang the UI.
pub fn flatten_visible_tree<T: HierarchicalResource>(
    items: &[T],
    expanded_ids: &HashSet<RecordId>,
) -> Vec<FlattenedTreeNode<T>> {
    let mut children_map: HashMap<Option<RecordId>, Vec<&T>> = HashMap::new();
    let mut known_ids: HashSet<RecordId> = HashSet::with_capacity(items.len());

    for item in items {
        known_ids.insert(item.record_id());
    }

    for item in items {
        let parent = HierarchicalResource::parent_id(item).filter(|p| known_ids.contains(p));
        children_map.entry(parent).or_default().push(item);
    }

    let mut out = Vec::with_capacity(items.len());
    let mut visited: HashSet<RecordId> = HashSet::with_capacity(items.len());

    fn dfs<T: HierarchicalResource>(
        parent_key: Option<RecordId>,
        depth: usize,
        children_map: &HashMap<Option<RecordId>, Vec<&T>>,
        expanded_ids: &HashSet<RecordId>,
        visited: &mut HashSet<RecordId>,
        out: &mut Vec<FlattenedTreeNode<T>>,
    ) {
        let Some(siblings) = children_map.get(&parent_key) else {
            return;
        };

        for node in siblings {
            let id = node.record_id();
            if !visited.insert(id.clone()) {
                continue;
            }

            let child_count = children_map
                .get(&Some(id.clone()))
                .map(|children| children.len())
                .unwrap_or(0);
            let has_children = child_count > 0;
            let is_expanded = expanded_ids.contains(&id);

            out.push(FlattenedTreeNode {
                record: (*node).clone(),
                depth,
                has_children,
                is_expanded,
                child_count,
            });

            if has_children && is_expanded {
                dfs(
                    Some(id),
                    depth + 1,
                    children_map,
                    expanded_ids,
                    visited,
                    out,
                );
            }
        }
    }

    dfs(None, 0, &children_map, expanded_ids, &mut visited, &mut out);
    out
}

/// Collects every descendant of `root` (useful for cascade selection).
pub fn descendant_ids<T: HierarchicalResource>(items: &[T], root: &RecordId) -> HashSet<RecordId> {
    let mut out = HashSet::new();
    let mut frontier = vec![root.clone()];

    while let Some(current) = frontier.pop() {
        for item in items {
            if HierarchicalResource::parent_id(item).as_ref() == Some(&current) {
                let id = item.record_id();
                if out.insert(id.clone()) {
                    frontier.push(id);
                }
            }
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::ColumnDef;

    #[derive(Clone, Debug)]
    struct Node {
        id: u64,
        parent: Option<u64>,
        name: String,
    }

    impl AdminResource for Node {
        const RESOURCE_NAME: &'static str = "nodes";
        const RESOURCE_LABEL: &'static str = "Nodes";
        const RESOURCE_ICON: &'static str = "▤";

        fn record_id(&self) -> RecordId {
            RecordId::Number(self.id)
        }

        fn columns() -> Vec<ColumnDef> {
            vec![ColumnDef {
                key: "name",
                label: "Name",
                sortable: false,
                searchable: true,
                is_badge: false,
                readonly: false,
            }]
        }

        fn field_value(&self, key: &str) -> String {
            if key == "name" {
                self.name.clone()
            } else {
                String::new()
            }
        }

        fn parent_id(&self) -> Option<RecordId> {
            self.parent.map(RecordId::Number)
        }
    }

    fn nodes() -> Vec<Node> {
        vec![
            Node {
                id: 1,
                parent: None,
                name: "Root A".into(),
            },
            Node {
                id: 2,
                parent: Some(1),
                name: "Child A1".into(),
            },
            Node {
                id: 3,
                parent: Some(2),
                name: "Grandchild A1a".into(),
            },
            Node {
                id: 4,
                parent: None,
                name: "Root B".into(),
            },
        ]
    }

    #[test]
    fn collapsed_tree_only_shows_roots() {
        let flat = flatten_visible_tree(&nodes(), &HashSet::new());
        assert_eq!(flat.len(), 2);
        assert_eq!(flat[0].depth, 0);
        assert!(flat[0].has_children);
        assert_eq!(flat[0].child_count, 1);
    }

    #[test]
    fn expanded_tree_is_depth_first() {
        let expanded: HashSet<RecordId> = [RecordId::Number(1), RecordId::Number(2)].into();
        let flat = flatten_visible_tree(&nodes(), &expanded);
        let order: Vec<u64> = flat.iter().map(|n| n.record.id).collect();
        assert_eq!(order, vec![1, 2, 3, 4]);
        assert_eq!(flat[2].depth, 2);
    }

    #[test]
    fn cycles_do_not_hang() {
        let cyclic = vec![
            Node {
                id: 1,
                parent: Some(2),
                name: "A".into(),
            },
            Node {
                id: 2,
                parent: Some(1),
                name: "B".into(),
            },
        ];
        let expanded: HashSet<RecordId> = [RecordId::Number(1), RecordId::Number(2)].into();
        let flat = flatten_visible_tree(&cyclic, &expanded);
        assert!(flat.len() <= 2);
    }

    #[test]
    fn descendants_are_collected() {
        let ids = descendant_ids(&nodes(), &RecordId::Number(1));
        assert_eq!(ids.len(), 2);
    }
}
