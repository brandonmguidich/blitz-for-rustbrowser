//! Shadow DOM bindings: `Element.attachShadow()`/`shadowRoot`, the `ShadowRoot`
//! interface, slots (`assignedNodes()`, `assignedElements()`, `assignedSlot`) and
//! `Node.getRootNode()`.
//!
//! The shadow trees themselves (slot assignment, scoped styles, rendering) live in
//! blitz-dom; these are thin wrappers over its API. Like other document fragments in
//! this crate, a shadow root's prototype chain goes through the element prototype, so it
//! has `innerHTML`, `querySelector()`, `append()` and the rest.

use blitz_dom::NodeId;
use blitz_dom::node::{AttachShadowError, ShadowRootInit, ShadowRootMode, SlotAssignmentMode};
use boa_engine::object::JsObject;
use boa_engine::value::JsValue;
use boa_engine::{Context, JsNativeError, JsResult, js_string};

use super::{
    define_accessor, define_method, dom_ctx, dom_exception, js_str, node_or_null, node_wrapper,
    this_node_id, to_rust_string,
};
use crate::state::DomCtx;

/// `attachShadow`, `shadowRoot`, `slot`, `name` and the slot methods on the element
/// prototype.
pub(crate) fn init_element_shadow_api(proto: &JsObject, context: &mut Context) {
    define_method(proto, "attachShadow", 1, attach_shadow, context);
    define_accessor(proto, "shadowRoot", Some(shadow_root), None, context);
    define_accessor(proto, "slot", Some(get_slot), Some(set_slot), context);
    define_accessor(proto, "name", Some(get_name), Some(set_name), context);
    define_method(proto, "assignedNodes", 0, assigned_nodes, context);
    define_method(proto, "assignedElements", 0, assigned_elements, context);
    define_method(proto, "assign", 0, assign, context);
}

/// `assignedSlot` and `getRootNode()` on the node prototype (text is slottable too).
pub(crate) fn init_node_shadow_api(proto: &JsObject, context: &mut Context) {
    define_accessor(proto, "assignedSlot", Some(assigned_slot), None, context);
    define_method(proto, "getRootNode", 0, get_root_node, context);
}

/// The `ShadowRoot` interface's own members.
pub(crate) fn init_shadow_root_proto(proto: &JsObject, context: &mut Context) {
    define_accessor(proto, "host", Some(host), None, context);
    define_accessor(proto, "mode", Some(mode), None, context);
    define_accessor(
        proto,
        "delegatesFocus",
        Some(delegates_focus),
        None,
        context,
    );
    define_accessor(
        proto,
        "slotAssignment",
        Some(slot_assignment),
        None,
        context,
    );
    define_accessor(proto, "clonable", Some(clonable), None, context);
    define_accessor(proto, "activeElement", Some(active_element), None, context);
    define_accessor(proto, "serializable", Some(serializable), None, context);
    define_method(proto, "getElementById", 1, get_element_by_id, context);
}

/// Read a boolean member of an options dictionary (`undefined` → `false`).
fn bool_member(options: &JsValue, name: &str, context: &mut Context) -> JsResult<bool> {
    match options.as_object() {
        Some(object) => Ok(object.get(js_str_key(name), context)?.to_boolean()),
        None => Ok(false),
    }
}

fn js_str_key(name: &str) -> boa_engine::JsString {
    boa_engine::JsString::from(name)
}

/// `Element.attachShadow(init)` (<https://dom.spec.whatwg.org/#dom-element-attachshadow>).
fn attach_shadow(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let options = args.first().cloned().unwrap_or_default();
    let Some(object) = options.as_object() else {
        return Err(JsNativeError::typ()
            .with_message("attachShadow: the init dictionary is required")
            .into());
    };
    let mode = to_rust_string(&object.get(js_string!("mode"), context)?, context)?;
    let mode = match mode.as_str() {
        "open" => ShadowRootMode::Open,
        "closed" => ShadowRootMode::Closed,
        _ => {
            return Err(JsNativeError::typ()
                .with_message(format!("attachShadow: '{mode}' is not a valid mode"))
                .into());
        }
    };
    let slot_assignment = object.get(js_string!("slotAssignment"), context)?;
    let slot_assignment = if slot_assignment.is_undefined() {
        SlotAssignmentMode::Named
    } else {
        match to_rust_string(&slot_assignment, context)?.as_str() {
            "named" => SlotAssignmentMode::Named,
            "manual" => SlotAssignmentMode::Manual,
            other => {
                return Err(JsNativeError::typ()
                    .with_message(format!("attachShadow: '{other}' is not a slot assignment"))
                    .into());
            }
        }
    };
    let init = ShadowRootInit {
        mode,
        delegates_focus: bool_member(&options, "delegatesFocus", context)?,
        slot_assignment,
        clonable: bool_member(&options, "clonable", context)?,
        serializable: bool_member(&options, "serializable", context)?,
    };

    let result = ctx.doc.borrow_mut().mutate().attach_shadow(node_id, init);
    match result {
        Ok(root_id) => Ok(node_wrapper(&ctx, root_id, context).into()),
        Err(AttachShadowError::NotSupported) => Err(dom_exception(
            context,
            "NotSupportedError",
            "This element does not support attachShadow",
        )),
        Err(AttachShadowError::AlreadyHost) => Err(dom_exception(
            context,
            "NotSupportedError",
            "This element already hosts a shadow root",
        )),
    }
}

/// The shadow root data of the node `this` wraps, if it is a shadow root.
fn with_shadow_root<T>(
    this: &JsValue,
    context: &mut Context,
    f: impl FnOnce(&blitz_dom::node::ShadowRootData) -> T,
) -> JsResult<Option<T>> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let doc = ctx.doc.borrow();
    Ok(doc
        .get_node(node_id)
        .and_then(|node| node.shadow_root_data())
        .map(f))
}

/// `Element.shadowRoot`: the open shadow root, or null.
fn shadow_root(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let root_id = {
        let doc = ctx.doc.borrow();
        doc.shadow_root_of(node_id).filter(|&root_id| {
            doc.get_node(root_id)
                .and_then(|node| node.shadow_root_data())
                .is_some_and(|data| data.init.mode == ShadowRootMode::Open)
        })
    };
    Ok(node_or_null(&ctx, root_id, context))
}

fn host(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let host_id = with_shadow_root(this, context, |data| data.host)?;
    Ok(node_or_null(&ctx, host_id, context))
}

fn mode(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mode = with_shadow_root(this, context, |data| data.init.mode)?;
    Ok(match mode {
        Some(ShadowRootMode::Open) => js_str("open"),
        Some(ShadowRootMode::Closed) => js_str("closed"),
        None => JsValue::undefined(),
    })
}

fn delegates_focus(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let value = with_shadow_root(this, context, |data| data.init.delegates_focus)?;
    Ok(value.map_or(JsValue::undefined(), JsValue::from))
}

fn slot_assignment(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let value = with_shadow_root(this, context, |data| data.init.slot_assignment)?;
    Ok(match value {
        Some(SlotAssignmentMode::Named) => js_str("named"),
        Some(SlotAssignmentMode::Manual) => js_str("manual"),
        None => JsValue::undefined(),
    })
}

fn clonable(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let value = with_shadow_root(this, context, |data| data.init.clonable)?;
    Ok(value.map_or(JsValue::undefined(), JsValue::from))
}

fn serializable(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let value = with_shadow_root(this, context, |data| data.init.serializable)?;
    Ok(value.map_or(JsValue::undefined(), JsValue::from))
}

/// `ShadowRoot.getElementById()`: the first element in the shadow tree with that id.
fn get_element_by_id(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let root_id = this_node_id(this)?;
    let id = to_rust_string(&args.first().cloned().unwrap_or_default(), context)?;
    let found = {
        let doc = ctx.doc.borrow();
        let mut stack: Vec<NodeId> = doc.get_node(root_id).map_or(Vec::new(), |node| {
            node.children.iter().rev().copied().collect()
        });
        let mut found = None;
        while let Some(node_id) = stack.pop() {
            let node = &doc.tree()[node_id];
            if node.attr(blitz_dom::local_name!("id")) == Some(id.as_str()) {
                found = Some(node_id);
                break;
            }
            stack.extend(node.children.iter().rev().copied());
        }
        found
    };
    Ok(node_or_null(&ctx, found, context))
}

/// A reflected string content attribute.
fn reflect_get(this: &JsValue, context: &mut Context, name: &str) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let value = super::element::read_attr(&ctx, node_id, name).unwrap_or_default();
    Ok(js_str(&value))
}

fn reflect_set(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
    name: &str,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let value = to_rust_string(&args.first().cloned().unwrap_or_default(), context)?;
    super::element::write_attr(&ctx, node_id, name, &value);
    Ok(JsValue::undefined())
}

fn get_slot(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    reflect_get(this, context, "slot")
}

fn set_slot(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    reflect_set(this, args, context, "slot")
}

fn get_name(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    reflect_get(this, context, "name")
}

fn set_name(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    reflect_set(this, args, context, "name")
}

/// `slot.assign(...nodes)`: manual slot assignment.
fn assign(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let slot_id = this_node_id(this)?;
    let nodes = args
        .iter()
        .map(this_node_id)
        .collect::<JsResult<Vec<_>>>()?;
    let mut doc = ctx.doc.borrow_mut();
    if doc
        .get_node(slot_id)
        .is_some_and(|node| node.is_slot_element())
    {
        doc.mutate().assign_slot_manually(slot_id, &nodes);
    }
    Ok(JsValue::undefined())
}

/// `shadowRoot.activeElement`: the focused element as this shadow tree sees it.
fn active_element(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let root_id = this_node_id(this)?;
    let focus_id = ctx.doc.borrow().active_element_in(Some(root_id));
    Ok(node_or_null(&ctx, focus_id, context))
}

/// `assignedSlot`: the slot a slottable is assigned to, unless it is in a closed tree.
fn assigned_slot(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let slot_id = {
        let doc = ctx.doc.borrow();
        doc.get_node(node_id)
            .and_then(|node| node.assigned_slot)
            .filter(|&slot_id| {
                let root = doc.tree()[slot_id].containing_shadow_root();
                root.and_then(|root| doc.get_node(root))
                    .and_then(|root| root.shadow_root_data())
                    .is_some_and(|data| data.init.mode == ShadowRootMode::Open)
            })
    };
    Ok(node_or_null(&ctx, slot_id, context))
}

/// The nodes assigned to slot `slot_id`; with `flatten`, slots among them are replaced
/// by their own assigned nodes (or fallback children), recursively
/// (<https://dom.spec.whatwg.org/#find-flattened-slotables>).
fn find_slottables(
    doc: &blitz_dom::BaseDocument,
    slot_id: NodeId,
    flatten: bool,
    out: &mut Vec<NodeId>,
) {
    let node = &doc.tree()[slot_id];
    let Some(element) = node.element_data() else {
        return;
    };
    if !flatten {
        out.extend(element.assigned_nodes.iter().copied());
        return;
    }
    let in_shadow_tree = node.containing_shadow_root().is_some();
    if !in_shadow_tree {
        return;
    }
    let list: Vec<NodeId> = if element.assigned_nodes.is_empty() {
        node.children
            .iter()
            .copied()
            .filter(|&id| doc.tree()[id].is_element() || doc.tree()[id].is_text_node())
            .collect()
    } else {
        element.assigned_nodes.to_vec()
    };
    for id in list {
        let child = &doc.tree()[id];
        if child.is_slot_element() && child.containing_shadow_root().is_some() {
            find_slottables(doc, id, true, out);
        } else {
            out.push(id);
        }
    }
}

fn assigned(
    this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
    elements_only: bool,
) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let flatten = bool_member(
        &args.first().cloned().unwrap_or_default(),
        "flatten",
        context,
    )?;
    let ids = {
        let doc = ctx.doc.borrow();
        let is_slot = doc
            .get_node(node_id)
            .is_some_and(|node| node.is_slot_element());
        let mut ids = Vec::new();
        if is_slot {
            find_slottables(&doc, node_id, flatten, &mut ids);
        }
        if elements_only {
            ids.retain(|&id| doc.tree()[id].is_element());
        }
        ids
    };
    let values: Vec<JsValue> = ids
        .into_iter()
        .map(|id| node_wrapper(&ctx, id, context).into())
        .collect();
    Ok(boa_engine::object::builtins::JsArray::from_iter(values, context).into())
}

fn assigned_nodes(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    assigned(this, args, context, false)
}

fn assigned_elements(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    assigned(this, args, context, true)
}

/// `Node.getRootNode({ composed })`: the root of the node's tree, or with `composed`,
/// the root past every shadow root (its hosts' roots).
fn get_root_node(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ctx = dom_ctx(context)?;
    let node_id = this_node_id(this)?;
    let composed = bool_member(
        &args.first().cloned().unwrap_or_default(),
        "composed",
        context,
    )?;
    let root_id = root_node(&ctx, node_id, composed);
    Ok(node_wrapper(&ctx, root_id, context).into())
}

fn root_node(ctx: &DomCtx, mut node_id: NodeId, composed: bool) -> NodeId {
    let doc = ctx.doc.borrow();
    loop {
        let node = &doc.tree()[node_id];
        if let Some(parent_id) = node.parent {
            node_id = parent_id;
        } else if let Some(host_id) = node
            .shadow_root_data()
            .filter(|_| composed)
            .map(|data| data.host)
        {
            node_id = host_id;
        } else {
            return node_id;
        }
    }
}
