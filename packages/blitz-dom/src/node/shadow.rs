//! Shadow roots: the data a [`NodeData::ShadowRoot`](super::NodeData::ShadowRoot) node carries.
//!
//! A shadow root is a node of its own in the slab. Its `parent` is `None` (as in the DOM,
//! where a shadow root has no parent), and it is linked to its host both ways: the host's
//! [`ElementData::shadow_root`](super::ElementData::shadow_root) names the root, and
//! [`ShadowRootData::host`] names the host. Rendering follows the *flat tree*
//! ([`Node::flat_children`](super::Node::flat_children)): a host's boxes come from its
//! shadow root's children, and a `<slot>`'s from the host children assigned to it.
//!
//! Each shadow root keeps its own stylesheets (`<style>` and `<link>` elements inside the
//! shadow tree) and the Stylo cascade data built from them, so that rules inside a shadow
//! tree apply only to that tree (plus `:host` and `::slotted()`).

use std::collections::BTreeMap;
use std::fmt;

use style::author_styles::AuthorStyles;
use style::stylesheets::DocumentStyleSheet;

use blitz_traits::node_id::NodeId;

/// Whether a shadow root is reachable from script through its host
/// (<https://dom.spec.whatwg.org/#shadowroot-mode>).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShadowRootMode {
    /// `element.shadowRoot` returns the root.
    Open,
    /// `element.shadowRoot` returns null.
    Closed,
}

/// How a shadow root's slots find their slottables
/// (<https://dom.spec.whatwg.org/#shadowroot-slot-assignment>).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SlotAssignmentMode {
    /// Host children are assigned by their `slot` attribute matching a slot's `name`.
    #[default]
    Named,
    /// Slots take the nodes given to `HTMLSlotElement.assign()`.
    Manual,
}

/// The options `attachShadow()` (or a declarative `<template shadowrootmode>`) passes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShadowRootInit {
    /// Open or closed.
    pub mode: ShadowRootMode,
    /// Whether focusing the host focuses the first focusable element inside.
    pub delegates_focus: bool,
    /// Named or manual slot assignment.
    pub slot_assignment: SlotAssignmentMode,
    /// Whether `cloneNode` on the host clones the shadow root too.
    pub clonable: bool,
    /// Whether `getHTML({ serializableShadowRoots: true })` serializes the root.
    pub serializable: bool,
}

impl ShadowRootInit {
    /// The options of `attachShadow({ mode })` with every other member at its default.
    pub fn new(mode: ShadowRootMode) -> Self {
        Self {
            mode,
            delegates_focus: false,
            slot_assignment: SlotAssignmentMode::Named,
            clonable: false,
            serializable: false,
        }
    }
}

/// Why [`attach_shadow`](crate::DocumentMutator::attach_shadow) refused
/// (<https://dom.spec.whatwg.org/#concept-attach-a-shadow-root>).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachShadowError {
    /// The element can't host a shadow root (wrong namespace or tag): a `NotSupportedError`.
    NotSupported,
    /// The element already hosts a shadow root that isn't declarative: a `NotSupportedError`.
    AlreadyHost,
}

/// The data of a shadow root node.
pub struct ShadowRootData {
    /// The element this root is attached to.
    pub host: NodeId,
    /// `attachShadow()`'s options.
    pub init: ShadowRootInit,
    /// Whether the root came from a declarative `<template shadowrootmode>`. A later
    /// `attachShadow()` on the host empties and reuses such a root instead of failing.
    pub declarative: bool,
    /// Stylesheets of the `<style>` and `<link>` elements in this shadow tree, keyed (and
    /// so ordered) by their owner node, like the document's own author sheets.
    pub sheets: BTreeMap<NodeId, DocumentStyleSheet>,
    /// The sheets above as Stylo sees them, and the cascade data built from them.
    pub author_styles: AuthorStyles<DocumentStyleSheet>,
    /// Constructed stylesheets this root adopted (`shadowRoot.adoptedStyleSheets`), in
    /// order, by owner node, with the sheet registered in `author_styles` for each. They
    /// come after `sheets` in the cascade.
    pub adopted: Vec<(NodeId, DocumentStyleSheet)>,
    /// Slot assignment must be recomputed before the next read or style pass.
    pub slots_dirty: bool,
}

impl ShadowRootData {
    /// A root for `host` with no children, sheets or slots yet.
    pub fn new(host: NodeId, init: ShadowRootInit, declarative: bool) -> Self {
        Self {
            host,
            init,
            declarative,
            sheets: BTreeMap::new(),
            author_styles: AuthorStyles::new(),
            adopted: Vec::new(),
            slots_dirty: true,
        }
    }

    /// Whether this root's stylesheet set changed since its cascade data was last built.
    pub fn styles_dirty(&self) -> bool {
        self.author_styles.stylesheets.dirty()
    }
}

impl Clone for ShadowRootData {
    /// Clones the root's options and host. The stylesheets belong to the root's own
    /// `<style>` and `<link>` nodes, so a clone starts without any: cloning those nodes
    /// into the new root adds their sheets again. Adopted sheets aren't cloned either, as
    /// in browsers.
    fn clone(&self) -> Self {
        Self::new(self.host, self.init, self.declarative)
    }
}

impl fmt::Debug for ShadowRootData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShadowRootData")
            .field("host", &self.host)
            .field("init", &self.init)
            .field("declarative", &self.declarative)
            .field("sheets", &self.sheets.len())
            .field("adopted", &self.adopted.len())
            .field("slots_dirty", &self.slots_dirty)
            .finish()
    }
}
