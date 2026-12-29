//! Plane-2 Anchored Trivia & Display Hints Sidecar (100% isolated from Semantic Plane 0).

use crate::node::NodeId;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnitDisplayHint {
    PlainDecimal,
    Hex,
    KiB,
    MiB,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NodeTrivia {
    pub doc_lines: Vec<String>,
    pub pre_comments: Vec<String>,
    pub inline_comment: Option<String>,
    pub blank_line_before: bool,
    pub unit_hint: Option<UnitDisplayHint>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TriviaSidecar {
    pub by_node: BTreeMap<NodeId, NodeTrivia>,
}

impl TriviaSidecar {
    pub fn attach_doc(&mut self, node: NodeId, line: impl Into<String>) {
        self.by_node
            .entry(node)
            .or_default()
            .doc_lines
            .push(line.into());
    }

    pub fn attach_pre(&mut self, node: NodeId, comment: impl Into<String>) {
        self.by_node
            .entry(node)
            .or_default()
            .pre_comments
            .push(comment.into());
    }
}
