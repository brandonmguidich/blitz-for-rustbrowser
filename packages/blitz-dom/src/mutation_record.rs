//! A log of DOM changes for hosts that implement `MutationObserver`.
//!
//! Recording is off by default and costs one branch per change while off. A host that has
//! observers turns it on with [`BaseDocument::set_record_mutations`], drains the log with
//! [`BaseDocument::take_mutation_records`] at its microtask checkpoint, and matches each
//! record against its observers' targets and options.
//!
//! Changes are recorded where [`DocumentMutator`](crate::DocumentMutator) makes them, so
//! script calls, `innerHTML` and the parser are all covered. Nodes that a change *drops*
//! (`remove_and_drop_*`) are not recorded, because their ids are freed and may be reused
//! before the host reads the log; a host that needs `removedNodes` for them detaches
//! instead of dropping while it records.

use blitz_traits::node_id::NodeId;
use markup5ever::QualName;

use crate::BaseDocument;

/// One change to the document, in the terms of the DOM's `MutationRecord`.
#[derive(Debug, Clone, PartialEq)]
pub enum MutationRecord {
    /// Children were added to or removed from `target`.
    ChildList {
        /// The parent whose child list changed.
        target: NodeId,
        /// The nodes inserted, in order.
        added: Vec<NodeId>,
        /// The nodes removed, in order.
        removed: Vec<NodeId>,
        /// The sibling before the added or removed nodes.
        previous_sibling: Option<NodeId>,
        /// The sibling after the added or removed nodes.
        next_sibling: Option<NodeId>,
    },
    /// An attribute of `target` was set or removed.
    Attribute {
        /// The element.
        target: NodeId,
        /// The attribute's name.
        name: QualName,
        /// Its value before the change (`None` if it was absent).
        old_value: Option<String>,
    },
    /// The text of a text node changed.
    CharacterData {
        /// The text node.
        target: NodeId,
        /// Its text before the change.
        old_value: String,
    },
}

impl BaseDocument {
    /// Start or stop recording changes. Stopping discards records not yet taken.
    pub fn set_record_mutations(&mut self, record: bool) {
        self.mutation_records = record.then(Vec::new);
    }

    /// Whether changes are being recorded.
    pub fn is_recording_mutations(&self) -> bool {
        self.mutation_records.is_some()
    }

    /// Whether records are waiting to be taken.
    pub fn has_mutation_records(&self) -> bool {
        self.mutation_records
            .as_ref()
            .is_some_and(|r| !r.is_empty())
    }

    /// The changes recorded since the last call, oldest first.
    pub fn take_mutation_records(&mut self) -> Vec<MutationRecord> {
        self.mutation_records
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// How many records are waiting, so a host can later merge the ones one of its
    /// operations made (see [`BaseDocument::merge_child_list_since`]).
    pub fn mutation_record_count(&self) -> usize {
        self.mutation_records.as_ref().map_or(0, Vec::len)
    }

    /// Merge the `childList` records from `start` on into one record per run of
    /// changes to one parent, as the DOM reports a single operation that replaces
    /// children (`textContent =`, `innerHTML =`, `replaceChildren()`): consecutive
    /// removals of neighbouring children become one record listing them all, insertions
    /// that continue the previous record's insertion join it, and an insertion where the
    /// previous record removed nodes (same siblings) joins that record. A host calls it
    /// only around one such operation: separate calls stay separate records in browsers.
    pub fn merge_child_list_since(&mut self, start: usize) {
        let Some(records) = self.mutation_records.as_mut() else {
            return;
        };
        if start >= records.len() {
            return;
        }
        let mut merged: Vec<MutationRecord> = Vec::with_capacity(1);
        for record in records.drain(start..) {
            if let (
                Some(MutationRecord::ChildList {
                    target: last_target,
                    added: last_added,
                    removed: last_removed,
                    previous_sibling: last_previous,
                    next_sibling: last_next,
                }),
                MutationRecord::ChildList {
                    target,
                    added,
                    removed,
                    previous_sibling,
                    next_sibling,
                },
            ) = (merged.last_mut(), &record)
                && *last_target == *target
            {
                // More neighbouring children removed.
                if last_added.is_empty()
                    && added.is_empty()
                    && *last_next == removed.first().copied()
                {
                    last_removed.extend_from_slice(removed);
                    *last_next = *next_sibling;
                    continue;
                }
                // Inserted where the previous record removed, or right after its
                // insertion.
                let continues = if last_added.is_empty() {
                    *last_previous == *previous_sibling && *last_next == *next_sibling
                } else {
                    last_added.last().copied() == *previous_sibling && *last_next == *next_sibling
                };
                if removed.is_empty() && continues {
                    last_added.extend_from_slice(added);
                    continue;
                }
            }
            merged.push(record);
        }
        records.extend(merged);
    }

    /// Append a record if recording is on.
    pub(crate) fn record_mutation(&mut self, record: impl FnOnce(&Self) -> MutationRecord) {
        if self.mutation_records.is_some() {
            let record = record(self);
            if let Some(records) = self.mutation_records.as_mut() {
                records.push(record);
            }
        }
    }

    /// The value of attribute `name` on `node_id`, if it has it.
    pub(crate) fn attribute_value(&self, node_id: NodeId, name: &QualName) -> Option<String> {
        self.nodes[node_id]
            .attrs()?
            .iter()
            .find(|attr| attr.name == *name)
            .map(|attr| attr.value.clone())
    }

    /// The siblings around `node_id` in its parent's child list, for a removal record.
    pub(crate) fn siblings_of(
        &self,
        parent_id: NodeId,
        node_id: NodeId,
    ) -> (Option<NodeId>, Option<NodeId>) {
        let children = &self.nodes[parent_id].children;
        match children.iter().position(|&id| id == node_id) {
            Some(i) => (
                i.checked_sub(1).map(|p| children[p]),
                children.get(i + 1).copied(),
            ),
            None => (None, None),
        }
    }
}

#[cfg(test)]
mod tests {
    use markup5ever::{QualName, local_name, ns};

    use super::MutationRecord;
    use crate::{BaseDocument, DocumentConfig};

    fn name(local: &str) -> QualName {
        QualName::new(None, ns!(), local.into())
    }

    #[test]
    fn removals_of_consecutive_children_merge() {
        let mut doc = BaseDocument::new(DocumentConfig::default());
        let (parent, kids) = {
            let mut m = doc.mutate();
            let parent = m.create_element(name("div"), Vec::new());
            let kids: Vec<_> = (0..3)
                .map(|_| m.create_element(name("p"), Vec::new()))
                .collect();
            m.append_children(parent, &kids);
            (parent, kids)
        };
        doc.set_record_mutations(true);
        let start = doc.mutation_record_count();
        {
            let mut m = doc.mutate();
            for &kid in &kids {
                m.remove_node(kid);
            }
        }
        assert_eq!(doc.mutation_record_count(), 3);
        doc.merge_child_list_since(start);
        assert_eq!(
            doc.take_mutation_records(),
            vec![MutationRecord::ChildList {
                target: parent,
                added: Vec::new(),
                removed: kids,
                previous_sibling: None,
                next_sibling: None,
            }]
        );
    }

    #[test]
    fn a_replacement_of_all_children_is_one_record() {
        let mut doc = BaseDocument::new(DocumentConfig::default());
        let (parent, old) = {
            let mut m = doc.mutate();
            let parent = m.create_element(name("div"), Vec::new());
            let old = m.create_text_node("old");
            m.append_children(parent, &[old]);
            (parent, old)
        };
        doc.set_record_mutations(true);
        let start = doc.mutation_record_count();
        let new = {
            let mut m = doc.mutate();
            m.remove_node(old);
            let a = m.create_element(name("a"), Vec::new());
            let b = m.create_element(name("b"), Vec::new());
            m.append_children(parent, &[a]);
            m.append_children(parent, &[b]);
            vec![a, b]
        };
        doc.merge_child_list_since(start);
        assert_eq!(
            doc.take_mutation_records(),
            vec![MutationRecord::ChildList {
                target: parent,
                added: new,
                removed: vec![old],
                previous_sibling: None,
                next_sibling: None,
            }]
        );
    }

    #[test]
    fn records_only_while_recording() {
        let mut doc = BaseDocument::new(DocumentConfig::default());
        let root = doc.root_node().id;
        let mut m = doc.mutate();
        let a = m.create_element(QualName::new(None, ns!(html), local_name!("div")), vec![]);
        m.append_children(root, &[a]);
        drop(m);
        assert!(!doc.has_mutation_records());

        doc.set_record_mutations(true);
        let mut m = doc.mutate();
        let b = m.create_text_node("x");
        let c = m.create_text_node("y");
        m.append_children(a, &[b, c]);
        m.set_attribute(a, name("id"), "one");
        m.set_attribute(a, name("id"), "two");
        m.clear_attribute(a, name("id"));
        m.clear_attribute(a, name("missing"));
        m.set_node_text(b, "z");
        m.remove_node(b);
        // Moving c into a new parent: removed from `a`, then added to `d`.
        let d = m.create_element(QualName::new(None, ns!(html), local_name!("p")), vec![]);
        m.append_children(d, &[c]);
        drop(m);

        let records = doc.take_mutation_records();
        assert_eq!(
            records,
            vec![
                MutationRecord::ChildList {
                    target: a,
                    added: vec![b, c],
                    removed: vec![],
                    previous_sibling: None,
                    next_sibling: None
                },
                MutationRecord::Attribute {
                    target: a,
                    name: name("id"),
                    old_value: None
                },
                MutationRecord::Attribute {
                    target: a,
                    name: name("id"),
                    old_value: Some("one".into())
                },
                MutationRecord::Attribute {
                    target: a,
                    name: name("id"),
                    old_value: Some("two".into())
                },
                MutationRecord::CharacterData {
                    target: b,
                    old_value: "x".into()
                },
                MutationRecord::ChildList {
                    target: a,
                    added: vec![],
                    removed: vec![b],
                    previous_sibling: None,
                    next_sibling: Some(c)
                },
                MutationRecord::ChildList {
                    target: a,
                    added: vec![],
                    removed: vec![c],
                    previous_sibling: None,
                    next_sibling: None
                },
                MutationRecord::ChildList {
                    target: d,
                    added: vec![c],
                    removed: vec![],
                    previous_sibling: None,
                    next_sibling: None
                },
            ]
        );
        assert!(!doc.has_mutation_records());
        doc.set_record_mutations(false);
        assert!(!doc.is_recording_mutations());
    }
}

#[cfg(test)]
mod image_tests {
    use markup5ever::{QualName, local_name, ns};

    use crate::{BaseDocument, DocumentConfig};

    #[test]
    fn failed_image_fetches_are_reported_to_the_host() {
        // The default net provider fetches nothing: it drops each handler, which reports
        // the fetch as failed.
        let mut doc = BaseDocument::new(DocumentConfig {
            base_url: Some("https://example.com/".into()),
            ..Default::default()
        });
        doc.set_report_image_loads(true);
        let mut m = doc.mutate();
        let img = m.create_element(QualName::new(None, ns!(html), local_name!("img")), vec![]);
        m.set_attribute(img, QualName::new(None, ns!(), local_name!("src")), "a.png");
        drop(m);
        doc.handle_messages();
        assert_eq!(doc.take_image_load_events(), vec![(img, false)]);
        assert!(doc.take_image_load_events().is_empty());
    }
}
