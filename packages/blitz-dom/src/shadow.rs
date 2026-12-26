//! Shadow DOM: attaching shadow roots, assigning slottables to slots, and keeping each
//! shadow tree's stylesheets.
//!
//! The node model is in [`crate::node::ShadowRootData`]. The rest of the engine renders
//! the *flat tree* ([`Node::flat_children`], [`Node::flat_parent`]), so this module's job
//! is to keep the links that tree is made of current:
//!
//! - a host's [`ElementData::shadow_root`](crate::ElementData::shadow_root);
//! - each slot's [`ElementData::assigned_nodes`](crate::ElementData::assigned_nodes) and
//!   each slotted node's [`Node::assigned_slot`].
//!
//! Slot assignment follows the DOM standard's "assign slottables for a tree": a change
//! that can affect it (a host child added or removed, a `slot` or `name` attribute
//! changed, a slot inserted or removed) marks the shadow root, and assignment is
//! recomputed for marked roots when the mutator is dropped and before styling. Links that
//! would dangle once a node leaves its tree are cut at once ([`DocumentMutator::detach_from_slots`]).

use blitz_traits::node_id::NodeId;
use markup5ever::{local_name, ns};
use style::invalidation::element::restyle_hints::RestyleHint;
use style::stylesheets::{CustomMediaMap, DocumentStyleSheet};
use thin_vec::ThinVec;

use crate::layout::damage::ALL_DAMAGE;
use crate::node::{AttachShadowError, NodeFlags, ShadowRootData, ShadowRootInit};
use crate::{BaseDocument, DocumentMutator, Node, NodeData};

/// Elements that may host a shadow root besides autonomous custom elements
/// (<https://dom.spec.whatwg.org/#dom-element-attachshadow>, "valid shadow host name").
const VALID_SHADOW_HOST_NAMES: &[&str] = &[
    "article",
    "aside",
    "blockquote",
    "body",
    "div",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "main",
    "nav",
    "p",
    "section",
    "span",
];

/// Whether `name` is a valid custom element name, as far as hosting a shadow root goes:
/// a lowercase ASCII letter first and a hyphen somewhere, and not one of the reserved
/// names (<https://html.spec.whatwg.org/#valid-custom-element-name>).
fn is_custom_element_name(name: &str) -> bool {
    const RESERVED: &[&str] = &[
        "annotation-xml",
        "color-profile",
        "font-face",
        "font-face-src",
        "font-face-uri",
        "font-face-format",
        "font-face-name",
        "missing-glyph",
    ];
    name.starts_with(|c: char| c.is_ascii_lowercase())
        && name.contains('-')
        && !name.chars().any(|c| c.is_ascii_uppercase())
        && !RESERVED.contains(&name)
}

impl Node {
    /// Whether this is an HTML `<slot>` element.
    #[inline]
    pub fn is_slot_element(&self) -> bool {
        self.element_data().is_some_and(|element| {
            element.name.ns == ns!(html) && element.name.local == local_name!("slot")
        })
    }

    /// The name a slot is found by: its `name` attribute, or the empty string.
    fn slot_name(&self) -> &str {
        self.attr(local_name!("name")).unwrap_or("")
    }

    /// The name of the slot a slottable asks for: an element's `slot` attribute, or the
    /// empty string (the default slot) for elements without one and for text.
    fn requested_slot_name(&self) -> &str {
        self.attr(local_name!("slot")).unwrap_or("")
    }

    /// Whether this node can be assigned to a slot: elements and text
    /// (<https://dom.spec.whatwg.org/#concept-slotable>).
    fn is_slottable(&self) -> bool {
        matches!(self.data, NodeData::Element(_) | NodeData::Text(_))
    }
}

impl BaseDocument {
    /// The shadow root `host_id` hosts, if any (open or closed).
    pub fn shadow_root_of(&self, host_id: NodeId) -> Option<NodeId> {
        self.get_node(host_id)?.shadow_root()
    }

    /// Whether any shadow root was ever attached in this document. While none was, the
    /// mutator skips every shadow-related check, so documents without shadow DOM pay
    /// nothing for it.
    #[inline]
    pub fn has_shadow_roots(&self) -> bool {
        !self.shadow_roots.is_empty()
    }

    /// The slots in shadow root `root_id`'s tree, in tree order. Nested shadow trees are
    /// their own trees, so their slots aren't included.
    pub fn slots_in(&self, root_id: NodeId) -> Vec<NodeId> {
        let mut slots = Vec::new();
        let mut stack: Vec<NodeId> = self.nodes[root_id].children.iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            let node = &self.nodes[id];
            if node.is_slot_element() {
                slots.push(id);
            }
            stack.extend(node.children.iter().rev().copied());
        }
        slots
    }

    /// Mark `root_id`'s slot assignment as stale.
    pub(crate) fn mark_slots_dirty(&mut self, root_id: NodeId) {
        if let Some(data) = self.nodes[root_id].shadow_root_data_mut() {
            data.slots_dirty = true;
            self.dirty_shadow_roots.insert(root_id);
        }
    }

    /// Recompute slot assignment for every shadow root whose assignment is stale. The
    /// mutator calls this when it is dropped, and styling calls it first, so reads
    /// through the flat tree always see current slots.
    pub fn assign_slots(&mut self) {
        if self.dirty_shadow_roots.is_empty() {
            return;
        }
        let roots: Vec<NodeId> = self.dirty_shadow_roots.iter().copied().collect();
        for root_id in roots {
            let stale = self
                .get_node(root_id)
                .and_then(Node::shadow_root_data)
                .is_some_and(|data| data.slots_dirty);
            if stale {
                self.assign_slots_in(root_id);
            }
        }
        // Roots whose styles are stale stay listed until `flush_shadow_styles`.
        self.dirty_shadow_roots.retain(|id| {
            self.nodes
                .get(*id)
                .and_then(Node::shadow_root_data)
                .is_some_and(ShadowRootData::styles_dirty)
        });
    }

    /// "Assign slottables for a tree" for one shadow root
    /// (<https://dom.spec.whatwg.org/#assign-slotables-for-a-tree>), restyling and
    /// re-laying-out whatever moved.
    fn assign_slots_in(&mut self, root_id: NodeId) {
        let Some(data) = self.nodes[root_id].shadow_root_data_mut() else {
            return;
        };
        data.slots_dirty = false;
        let host_id = data.host;
        let manual = data.init.slot_assignment == crate::node::SlotAssignmentMode::Manual;

        let slots = self.slots_in(root_id);
        // In named mode the first slot (in tree order) with a name takes everything that
        // asks for that name. Manual assignment isn't supported yet: such slots stay empty.
        let mut assignment: Vec<ThinVec<NodeId>> = vec![ThinVec::new(); slots.len()];
        let mut slot_of_child: Vec<(NodeId, Option<NodeId>)> = Vec::new();
        for &child_id in self.nodes[host_id].children.iter() {
            let child = &self.nodes[child_id];
            if !child.is_slottable() {
                continue;
            }
            let wanted = child.requested_slot_name();
            let index = (!manual)
                .then(|| {
                    slots
                        .iter()
                        .position(|&slot| self.nodes[slot].slot_name() == wanted)
                })
                .flatten();
            if let Some(index) = index {
                assignment[index].push(child_id);
            }
            slot_of_child.push((child_id, index.map(|index| slots[index])));
        }

        let mut changed_slots = Vec::new();
        for (slot_id, assigned) in slots.iter().copied().zip(assignment) {
            let element = self.nodes[slot_id]
                .element_data_mut()
                .expect("slots_in returns elements");
            if element.assigned_nodes == assigned {
                continue;
            }
            element.assigned_nodes = assigned;
            changed_slots.push(slot_id);
        }

        for (child_id, slot_id) in slot_of_child {
            let child = &mut self.nodes[child_id];
            if child.assigned_slot == slot_id {
                continue;
            }
            child.assigned_slot = slot_id;
            // Its inherited styles now come from another flat-tree parent.
            child.insert_damage(ALL_DAMAGE);
            child.set_restyle_hint(RestyleHint::restyle_subtree());
        }

        let connected = self.nodes[host_id].flags.is_in_document();
        for &slot_id in &changed_slots {
            let slot = &mut self.nodes[slot_id];
            // Fallback content may be shown (or hidden) now: style it and rebuild the
            // slot's boxes, like a change to a parent's children.
            slot.insert_damage(ALL_DAMAGE);
            slot.set_restyle_hint(RestyleHint::RESTYLE_DESCENDANTS);
        }
        if connected && !changed_slots.is_empty() {
            self.pending_slotchange.extend(changed_slots);
        }
    }

    /// Take the slots whose assigned nodes changed since the last call, for a script host
    /// to fire `slotchange` at (in the order the changes happened).
    pub fn take_slotchange_slots(&mut self) -> Vec<NodeId> {
        std::mem::take(&mut self.pending_slotchange)
    }

    /// Add `node_id`'s stylesheet to shadow root `root_id` (instead of the document).
    pub(crate) fn add_shadow_stylesheet(
        &mut self,
        root_id: NodeId,
        node_id: NodeId,
        sheet: DocumentStyleSheet,
    ) {
        // No device: Stylo then skips computing per-selector invalidations, which
        // `flush_shadow_styles` doesn't use (it restyles the whole shadow tree).
        let (device, custom_media) = (None, &CustomMediaMap::default());
        let guard = self.guard.read();
        let data = self.nodes[root_id]
            .shadow_root_data_mut()
            .expect("add_shadow_stylesheet is given a shadow root");
        let set = &mut data.author_styles.stylesheets;
        if let Some(old) = data.sheets.insert(node_id, sheet.clone()) {
            set.remove_stylesheet(device, custom_media, old, &guard);
        }
        // Keep tree order (approximated by node id, like the document's own sheets).
        let next = data
            .sheets
            .range((
                std::ops::Bound::Excluded(node_id),
                std::ops::Bound::Unbounded,
            ))
            .next()
            .map(|(_, sheet)| sheet.clone())
            // Adopted sheets come after all of the tree's own.
            .or_else(|| data.adopted.first().map(|(_, sheet)| sheet.clone()));
        match next {
            Some(next) => set.insert_stylesheet_before(device, custom_media, sheet, next, &guard),
            None => set.append_stylesheet(device, custom_media, sheet, &guard),
        }
        drop(guard);
        self.shadow_sheet_owners.insert(node_id, root_id);
        self.dirty_shadow_roots.insert(root_id);
    }

    /// Remove `node_id`'s stylesheet from the shadow root it was added to. Returns
    /// whether the node had a shadow-tree stylesheet.
    pub(crate) fn remove_shadow_stylesheet(&mut self, node_id: NodeId) -> bool {
        let Some(root_id) = self.shadow_sheet_owners.remove(&node_id) else {
            return false;
        };
        let (device, custom_media) = (None, &CustomMediaMap::default());
        let guard = self.guard.read();
        if let Some(data) = self
            .nodes
            .get_mut(root_id)
            .and_then(Node::shadow_root_data_mut)
        {
            if let Some(old) = data.sheets.remove(&node_id) {
                data.author_styles
                    .stylesheets
                    .remove_stylesheet(device, custom_media, old, &guard);
                self.dirty_shadow_roots.insert(root_id);
            }
        }
        true
    }

    /// Rebuild the cascade data of every shadow root whose stylesheets changed, and
    /// restyle those shadow trees (and their hosts, for `:host` rules). Called before
    /// each style pass.
    pub(crate) fn flush_shadow_styles(&mut self) {
        self.assign_slots();
        if self.dirty_shadow_roots.is_empty() {
            return;
        }
        let guard = self.guard.clone();
        let guard = guard.read();
        for root_id in std::mem::take(&mut self.dirty_shadow_roots) {
            let Some(data) = self
                .nodes
                .get_mut(root_id)
                .and_then(Node::shadow_root_data_mut)
            else {
                continue;
            };
            if !data.styles_dirty() {
                continue;
            }
            let host_id = data.host;
            // The invalidation set it returns describes which elements the changed sheets
            // can affect; restyling the whole shadow tree is simpler and changes of a
            // shadow tree's sheets are rare after it is first built.
            let _ = data.author_styles.flush(&mut self.stylist, &guard);
            if let Some(host) = self.nodes.get_mut(host_id) {
                host.set_restyle_hint(RestyleHint::restyle_subtree());
            }
        }
    }

    /// Mark every shadow tree's styles stale, as when the device (viewport, media type)
    /// changes and `@media` rules inside them may now match differently.
    pub(crate) fn invalidate_shadow_styles(&mut self) {
        for &root_id in &self.shadow_roots {
            if let Some(data) = self
                .nodes
                .get_mut(root_id)
                .and_then(Node::shadow_root_data_mut)
            {
                if !data.author_styles.stylesheets.is_empty() {
                    data.author_styles.stylesheets.force_dirty();
                    self.dirty_shadow_roots.insert(root_id);
                }
            }
        }
    }

    /// Whether the subtree at `node_id` (shadow trees inside it excluded) has a slot.
    fn subtree_has_slot(&self, node_id: NodeId) -> bool {
        let mut stack = vec![node_id];
        while let Some(id) = stack.pop() {
            let node = &self.nodes[id];
            if node.is_slot_element() {
                return true;
            }
            stack.extend(node.children.iter().copied());
        }
        false
    }

    /// The shadow root whose tree `node_id` belongs to, counting a shadow root as in its
    /// own tree. Always `None` in documents without shadow roots.
    pub(crate) fn tree_shadow_root(&self, node_id: NodeId) -> Option<NodeId> {
        if !self.has_shadow_roots() {
            return None;
        }
        let node = &self.nodes[node_id];
        if node.is_shadow_root() {
            return Some(node_id);
        }
        node.containing_shadow_root()
    }
}

impl DocumentMutator<'_> {
    /// Attach a shadow root to `host_id` (<https://dom.spec.whatwg.org/#concept-attach-a-shadow-root>).
    ///
    /// The host's children stop being rendered (unless a slot in the new tree takes them)
    /// and the shadow root's children are rendered in their place. Returns the shadow
    /// root's node id.
    pub fn attach_shadow(
        &mut self,
        host_id: NodeId,
        init: ShadowRootInit,
    ) -> Result<NodeId, AttachShadowError> {
        self.attach_shadow_impl(host_id, init, false)
    }

    /// Attach a shadow root for a declarative `<template shadowrootmode>` (what the HTML
    /// parser does). Unlike [`DocumentMutator::attach_shadow`], this fails on a host that
    /// already has any shadow root.
    pub fn attach_declarative_shadow(
        &mut self,
        host_id: NodeId,
        init: ShadowRootInit,
    ) -> Result<NodeId, AttachShadowError> {
        if self.doc.shadow_root_of(host_id).is_some() {
            return Err(AttachShadowError::AlreadyHost);
        }
        self.attach_shadow_impl(host_id, init, true)
    }

    fn attach_shadow_impl(
        &mut self,
        host_id: NodeId,
        init: ShadowRootInit,
        declarative: bool,
    ) -> Result<NodeId, AttachShadowError> {
        let host = &self.doc.nodes[host_id];
        let Some(element) = host.element_data() else {
            return Err(AttachShadowError::NotSupported);
        };
        let name = element.name.local.as_ref();
        if element.name.ns != ns!(html)
            || !(VALID_SHADOW_HOST_NAMES.contains(&name) || is_custom_element_name(name))
        {
            return Err(AttachShadowError::NotSupported);
        }

        if let Some(root_id) = element.shadow_root {
            // A declarative root is replaced by the first attachShadow() call with the
            // same mode: emptied and returned.
            let data = self.doc.nodes[root_id]
                .shadow_root_data()
                .expect("shadow_root names a shadow root");
            if !data.declarative || data.init.mode != init.mode || declarative {
                return Err(AttachShadowError::AlreadyHost);
            }
            self.remove_and_drop_all_children(root_id);
            let data = self.doc.nodes[root_id]
                .shadow_root_data_mut()
                .expect("shadow_root names a shadow root");
            data.declarative = false;
            return Ok(root_id);
        }

        let connected = host.flags.is_in_document();
        let root_id = self
            .doc
            .create_node(NodeData::ShadowRoot(Box::new(ShadowRootData::new(
                host_id,
                init,
                declarative,
            ))));
        if connected {
            self.doc.nodes[root_id]
                .flags
                .insert(NodeFlags::IS_IN_DOCUMENT);
        }
        self.doc.shadow_roots.insert(root_id);
        self.doc.mark_slots_dirty(root_id);

        let host = &mut self.doc.nodes[host_id];
        host.element_data_mut().expect("checked above").shadow_root = Some(root_id);
        // The host's flat children are now the (empty) shadow tree.
        host.insert_damage(ALL_DAMAGE);
        host.set_restyle_hint(RestyleHint::restyle_subtree());
        self.note_shadow_change(connected);
        Ok(root_id)
    }

    /// Record that a shadow-related change touched the rendered document.
    fn note_shadow_change(&mut self, connected: bool) {
        if connected {
            self.mark_mutations_occurred();
        }
    }

    /// Before `child_id` leaves `parent_id`: cut its slot links, which would otherwise
    /// dangle once it is moved or dropped, and mark the shadow roots whose slot
    /// assignment the removal changes.
    pub(crate) fn detach_from_slots(&mut self, child_id: NodeId, parent_id: NodeId) {
        if !self.doc.has_shadow_roots() {
            return;
        }
        // A host's child leaves its slot.
        if let Some(root_id) = self.doc.nodes[parent_id].shadow_root() {
            if let Some(slot_id) = self.doc.nodes[child_id].assigned_slot.take() {
                if let Some(slot) = self.doc.nodes[slot_id].element_data_mut() {
                    slot.assigned_nodes.retain(|id| *id != child_id);
                }
                let slot = &mut self.doc.nodes[slot_id];
                slot.insert_damage(ALL_DAMAGE);
                slot.set_restyle_hint(RestyleHint::RESTYLE_DESCENDANTS);
                if self.doc.nodes[host_of(self.doc, root_id)]
                    .flags
                    .is_in_document()
                {
                    self.doc.pending_slotchange.push(slot_id);
                }
            }
            self.doc.mark_slots_dirty(root_id);
        }
        // Slots leaving a shadow tree give up what was assigned to them.
        if let Some(root_id) = self.doc.tree_shadow_root(parent_id) {
            let mut stack = vec![child_id];
            let mut found = false;
            while let Some(id) = stack.pop() {
                let node = &mut self.doc.nodes[id];
                stack.extend(node.children.iter().copied());
                if !node.is_slot_element() {
                    continue;
                }
                found = true;
                let assigned = std::mem::take(
                    &mut node
                        .element_data_mut()
                        .expect("slots are elements")
                        .assigned_nodes,
                );
                for assigned_id in assigned {
                    let assigned = &mut self.doc.nodes[assigned_id];
                    assigned.assigned_slot = None;
                }
            }
            if found {
                self.doc.mark_slots_dirty(root_id);
            }
        }
    }

    /// After nodes were added under `parent_id`: mark the shadow roots whose slot
    /// assignment that can change (a host got a child, or a shadow tree got a slot).
    pub(crate) fn note_children_added(&mut self, parent_id: NodeId, child_ids: &[NodeId]) {
        if !self.doc.has_shadow_roots() {
            return;
        }
        if let Some(root_id) = self.doc.nodes[parent_id].shadow_root() {
            self.doc.mark_slots_dirty(root_id);
        }
        if let Some(root_id) = self.doc.tree_shadow_root(parent_id) {
            if child_ids.iter().any(|&id| self.doc.subtree_has_slot(id)) {
                self.doc.mark_slots_dirty(root_id);
            }
        }
    }

    /// After attribute `name` of `node_id` changed: a slottable's `slot` attribute or a
    /// slot's `name` attribute decides slot assignment.
    pub(crate) fn note_attribute_changed(
        &mut self,
        node_id: NodeId,
        name: &markup5ever::LocalName,
    ) {
        if !self.doc.has_shadow_roots() {
            return;
        }
        let node = &self.doc.nodes[node_id];
        if *name == local_name!("slot") {
            if let Some(root_id) = node
                .parent
                .and_then(|parent| self.doc.nodes[parent].shadow_root())
            {
                self.doc.mark_slots_dirty(root_id);
            }
        } else if *name == local_name!("name") && node.is_slot_element() {
            if let Some(root_id) = node.containing_shadow_root() {
                self.doc.mark_slots_dirty(root_id);
            }
        }
    }
}

/// The host of shadow root `root_id`.
fn host_of(doc: &BaseDocument, root_id: NodeId) -> NodeId {
    doc.nodes[root_id]
        .shadow_root_data()
        .expect("host_of is given a shadow root")
        .host
}
