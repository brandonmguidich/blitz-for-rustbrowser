//! Shadow DOM: shadow roots render in place of their host's children, slots take the
//! host's children, and a shadow tree's styles stay inside it (plus `:host` and
//! `::slotted()`).

use blitz_dom::node::{ShadowRootInit, ShadowRootMode, SlotAssignmentMode};
use blitz_dom::{BaseDocument, CopyStyleGetters, DocumentConfig, NodeId, qual_name};
use blitz_html::{HtmlDocument, HtmlProvider};
use blitz_traits::events::DomEventData;
use blitz_traits::shell::{ColorScheme, Viewport};
use std::sync::Arc;
use style::color::AbsoluteColor;

fn layout_doc(html: &str) -> HtmlDocument {
    let mut doc = HtmlDocument::from_html(
        html,
        DocumentConfig {
            viewport: Some(Viewport::new(800, 600, 1.0, ColorScheme::Light)),
            html_parser_provider: Some(Arc::new(HtmlProvider) as _),
            ..Default::default()
        },
    );
    doc.resolve_at_frame_time();
    doc
}

/// Find the element with `id` anywhere, shadow trees included (`getElementById` doesn't
/// look inside them).
fn find(doc: &BaseDocument, id: &str) -> NodeId {
    let mut stack = vec![doc.root_node().id];
    while let Some(node_id) = stack.pop() {
        let node = doc.get_node(node_id).unwrap();
        if node.attr(blitz_dom::local_name!("id")) == Some(id) {
            return node_id;
        }
        stack.extend(node.children.iter().copied());
        stack.extend(node.shadow_root());
    }
    panic!("no element with id {id}");
}

fn size(doc: &BaseDocument, id: &str) -> (f32, f32) {
    let layout = doc.get_node(find(doc, id)).unwrap().final_layout();
    (layout.size.width, layout.size.height)
}

fn y(doc: &BaseDocument, id: &str) -> f32 {
    doc.get_node(find(doc, id))
        .unwrap()
        .absolute_position(0.0, 0.0)
        .y
}

fn color(doc: &BaseDocument, id: &str) -> AbsoluteColor {
    let style = doc
        .get_node(find(doc, id))
        .unwrap()
        .primary_styles()
        .unwrap();
    style.clone_color()
}

#[allow(non_snake_case)]
fn RED() -> AbsoluteColor {
    AbsoluteColor::srgb_legacy(255, 0, 0, 1.0)
}
#[allow(non_snake_case)]
fn GREEN() -> AbsoluteColor {
    AbsoluteColor::srgb_legacy(0, 128, 0, 1.0)
}

#[test]
fn a_shadow_root_renders_instead_of_the_hosts_children() {
    let doc = layout_doc(
        r#"<body style="margin:0">
            <div id="host">
                <template shadowrootmode="open"><div id="inside" style="height:40px"></div></template>
                <div id="light" style="height:100px"></div>
            </div>
            <div id="after" style="height:10px"></div>
        </body>"#,
    );
    assert_eq!(size(&doc, "inside"), (800.0, 40.0));
    assert_eq!(
        size(&doc, "host").1,
        40.0,
        "the unslotted light child takes no space"
    );
    assert_eq!(y(&doc, "after"), 40.0);
    // The shadow tree's ids aren't the document's.
    assert_eq!(doc.query_selector("#inside").unwrap(), None);
}

#[test]
fn slots_take_the_hosts_children_by_name_and_show_fallback_otherwise() {
    let doc = layout_doc(
        r#"<body style="margin:0">
            <div id="host">
                <template shadowrootmode="open">
                    <div id="top" style="height:5px"></div>
                    <slot name="title"></slot>
                    <div id="middle" style="height:5px"></div>
                    <slot></slot>
                    <slot name="missing"><div id="fallback" style="height:7px"></div></slot>
                </template>
                <div id="body" style="height:20px"></div>
                <div id="title" slot="title" style="height:30px"></div>
            </div>
        </body>"#,
    );
    // Flat order: top, title (named slot), middle, body (default slot), fallback.
    assert_eq!(y(&doc, "top"), 0.0);
    assert_eq!(y(&doc, "title"), 5.0);
    assert_eq!(y(&doc, "middle"), 35.0);
    assert_eq!(y(&doc, "body"), 40.0);
    assert_eq!(y(&doc, "fallback"), 60.0);
    assert_eq!(size(&doc, "host").1, 67.0);
}

#[test]
fn shadow_tree_styles_stay_inside_and_reach_host_and_slotted() {
    let doc = layout_doc(
        r#"<head><style>p { color: green }</style></head>
        <body>
            <div id="host">
                <template shadowrootmode="open">
                    <style>
                        p { color: red }
                        :host { color: green }
                        ::slotted(span) { color: red }
                    </style>
                    <p id="shadow-p">inside</p>
                    <slot></slot>
                </template>
                <span id="slotted">light</span>
            </div>
            <p id="light-p">outside</p>
        </body>"#,
    );
    assert_eq!(color(&doc, "shadow-p"), RED(), "shadow styles apply inside");
    assert_eq!(color(&doc, "light-p"), GREEN(), "and don't leak out");
    assert_eq!(color(&doc, "host"), GREEN(), ":host matches the host");
    assert_eq!(
        color(&doc, "slotted"),
        RED(),
        "::slotted matches slotted elements"
    );
}

#[test]
fn document_styles_dont_reach_into_shadow_trees_but_inheritance_does() {
    let doc = layout_doc(
        r#"<head><style>#host { color: green } p { color: red }</style></head>
        <body>
            <div id="host">
                <template shadowrootmode="open"><p id="inner">inside</p><span id="plain">x</span></template>
            </div>
        </body>"#,
    );
    assert_eq!(
        color(&doc, "inner"),
        GREEN(),
        "`p` in the document doesn't match"
    );
    assert_eq!(
        color(&doc, "plain"),
        GREEN(),
        "colour inherits from the host"
    );
}

#[test]
fn slotted_nodes_inherit_from_their_slot() {
    let doc = layout_doc(
        r#"<body>
            <div id="host">
                <template shadowrootmode="open"><div style="color: green"><slot></slot></div></template>
                <span id="slotted">light</span>
            </div>
        </body>"#,
    );
    assert_eq!(color(&doc, "slotted"), GREEN());
}

#[test]
fn script_made_shadow_trees_and_slot_changes_update_layout() {
    let mut doc = layout_doc(
        r#"<body style="margin:0">
            <div id="host"><div id="a" style="height:10px"></div><div id="b" slot="x" style="height:20px"></div></div>
            <div id="after"></div>
        </body>"#,
    );
    assert_eq!(
        y(&doc, "after"),
        30.0,
        "no shadow root yet: both children render"
    );

    let host = find(&doc, "host");
    let slot = {
        let mut mutator = doc.mutate();
        let root = mutator
            .attach_shadow(host, ShadowRootInit::new(ShadowRootMode::Open))
            .unwrap();
        let slot = mutator.create_element(qual_name!("slot", html), vec![]);
        mutator.append_children(root, &[slot]);
        slot
    };
    doc.resolve_at_frame_time();
    assert_eq!(
        y(&doc, "after"),
        10.0,
        "only the default-slot child renders"
    );
    assert_eq!(
        doc.get_node(slot)
            .unwrap()
            .element_data()
            .unwrap()
            .assigned_nodes
            .len(),
        1
    );

    let b = find(&doc, "b");
    doc.mutate().clear_attribute(b, qual_name!("slot"));
    doc.resolve_at_frame_time();
    assert_eq!(y(&doc, "after"), 30.0, "b moved to the default slot");
    assert_eq!(y(&doc, "b"), 10.0);

    doc.mutate().remove_node(slot);
    doc.resolve_at_frame_time();
    assert_eq!(
        y(&doc, "after"),
        0.0,
        "no slot: nothing from the light tree renders"
    );
    assert_eq!(doc.get_node(b).unwrap().assigned_slot, None);
}

#[test]
fn removing_a_host_child_unassigns_it() {
    let mut doc = layout_doc(
        r#"<body style="margin:0">
            <div id="host">
                <template shadowrootmode="open"><slot id="slot"></slot></template>
                <div id="a" style="height:10px"></div>
            </div>
            <div id="after"></div>
        </body>"#,
    );
    let (a, slot) = (find(&doc, "a"), find(&doc, "slot"));
    assert_eq!(doc.get_node(a).unwrap().assigned_slot, Some(slot));
    let assigned = |doc: &HtmlDocument| {
        doc.get_node(slot)
            .unwrap()
            .element_data()
            .unwrap()
            .assigned_nodes
            .clone()
    };
    // The whitespace around `a` is slotted too.
    assert_eq!(assigned(&doc).len(), 3);
    doc.take_slotchange_slots();

    doc.mutate().remove_and_drop_node(a);
    assert_eq!(assigned(&doc).len(), 2);
    assert!(!assigned(&doc).contains(&a));
    assert_eq!(doc.take_slotchange_slots(), vec![slot]);
    doc.resolve_at_frame_time();
    assert_eq!(y(&doc, "after"), 0.0);
}

#[test]
fn hit_testing_reaches_shadow_content() {
    let doc = layout_doc(
        r#"<body style="margin:0">
            <div id="host">
                <template shadowrootmode="open"><div id="inside" style="height:40px"></div><slot></slot></template>
                <div id="light" style="height:40px"></div>
            </div>
        </body>"#,
    );
    assert_eq!(
        doc.element_from_point(10.0, 10.0),
        Some(find(&doc, "inside"))
    );
    assert_eq!(
        doc.element_from_point(10.0, 50.0),
        Some(find(&doc, "light"))
    );
}

#[test]
fn attach_shadow_refuses_hosts_the_dom_standard_refuses() {
    let mut doc =
        layout_doc(r#"<body><img id="img"><div id="div"></div><my-el id="custom"></my-el></body>"#);
    let (img, div, custom) = (find(&doc, "img"), find(&doc, "div"), find(&doc, "custom"));
    let mut mutator = doc.mutate();
    let init = ShadowRootInit::new(ShadowRootMode::Open);
    assert!(mutator.attach_shadow(img, init).is_err());
    assert!(mutator.attach_shadow(div, init).is_ok());
    assert!(
        mutator.attach_shadow(div, init).is_err(),
        "only one shadow root"
    );
    assert!(mutator.attach_shadow(custom, init).is_ok());
}

#[test]
fn black_is_the_default_colour() {
    // Sanity check for `color()` above.
    let doc = layout_doc(r#"<body><p id="p">x</p></body>"#);
    assert_eq!(color(&doc, "p"), AbsoluteColor::srgb_legacy(0, 0, 0, 1.0));
}

#[test]
fn cssom_changes_to_a_shadow_trees_sheet_restyle_that_tree() {
    let mut doc = layout_doc(
        r#"<div id="host">
            <template shadowrootmode="open"><style id="sheet"></style><p id="inner">x</p></template>
        </div>"#,
    );
    let style = find(&doc, "sheet");
    assert!(
        doc.node_has_stylesheet(style),
        "a shadow tree's sheet is visible to the CSSOM"
    );
    doc.stylesheet_insert_rule(style, &[], "p { color: rgb(0, 128, 0) }", 0)
        .unwrap();
    doc.resolve_at_frame_time();
    assert_eq!(color(&doc, "inner"), GREEN());
    assert_eq!(
        doc.shadow_stylesheet_owner_nodes(doc.shadow_root_of(find(&doc, "host")).unwrap()),
        vec![style]
    );
}

#[test]
fn an_adopted_sheet_is_shared_by_every_root_and_its_changes_reach_them_all() {
    let mut doc = layout_doc(
        r#"<div id="h1"><template shadowrootmode="open"><p id="p1">x</p></template></div>
           <div id="h2"><template shadowrootmode="open"><p id="p2">x</p></template></div>
           <p id="outside">x</p>"#,
    );
    let roots = [
        doc.shadow_root_of(find(&doc, "h1")).unwrap(),
        doc.shadow_root_of(find(&doc, "h2")).unwrap(),
    ];
    let owner = doc
        .mutate()
        .create_element(qual_name!("style", html), vec![]);
    let sheet = doc.make_stylesheet(
        "p { color: rgb(255, 0, 0) }",
        style::stylesheets::Origin::Author,
    );
    doc.set_constructed_stylesheet(owner, sheet);
    for root in roots {
        doc.set_adopted_stylesheets(Some(root), &[owner]);
    }
    doc.resolve_at_frame_time();
    assert_eq!(color(&doc, "p1"), RED());
    assert_eq!(color(&doc, "p2"), RED());
    assert_eq!(
        color(&doc, "outside"),
        BLACK(),
        "not adopted by the document"
    );

    // `replaceSync`, then a CSSOM edit: both reach every adopter.
    let sheet = doc.make_stylesheet(
        "p { color: rgb(0, 0, 0) }",
        style::stylesheets::Origin::Author,
    );
    doc.set_constructed_stylesheet(owner, sheet);
    doc.stylesheet_insert_rule(owner, &[], "p { color: rgb(0, 128, 0) }", 1)
        .unwrap();
    doc.resolve_at_frame_time();
    assert_eq!(color(&doc, "p1"), GREEN());
    assert_eq!(color(&doc, "p2"), GREEN());

    doc.set_adopted_stylesheets(Some(roots[0]), &[]);
    doc.set_adopted_stylesheets(None, &[owner]);
    doc.resolve_at_frame_time();
    assert_eq!(
        color(&doc, "p1"),
        BLACK(),
        "no longer adopted by the first root"
    );
    assert_eq!(
        color(&doc, "outside"),
        GREEN(),
        "now adopted by the document"
    );
}

#[test]
fn host_does_not_match_inside_its_own_argument() {
    let doc = layout_doc(
        r#"<div id="host" class="a"><template shadowrootmode="open">
            <style>
                :host(.a) { color: rgb(0, 128, 0) }
                :host(:host) { color: rgb(255, 0, 0) }
                :host(:is(:host)) { color: rgb(255, 0, 0) }
            </style>
        </template></div>"#,
    );
    assert_eq!(color(&doc, "host"), GREEN());
}

#[test]
fn manual_slot_assignment_follows_assign_calls() {
    let mut doc = layout_doc(
        r#"<body style="margin:0">
            <div id="host"><div id="a" style="height:10px"></div><div id="b" style="height:20px"></div></div>
            <div id="after"></div>
        </body>"#,
    );
    let (host, a, b) = (find(&doc, "host"), find(&doc, "a"), find(&doc, "b"));
    let (first, second) = {
        let mut mutator = doc.mutate();
        let mut init = ShadowRootInit::new(ShadowRootMode::Open);
        init.slot_assignment = SlotAssignmentMode::Manual;
        let root = mutator.attach_shadow(host, init).unwrap();
        let first = mutator.create_element(qual_name!("slot", html), vec![]);
        let second = mutator.create_element(qual_name!("slot", html), vec![]);
        mutator.append_children(root, &[first, second]);
        (first, second)
    };
    let assigned = |doc: &BaseDocument, slot: NodeId| {
        doc.get_node(slot)
            .unwrap()
            .element_data()
            .unwrap()
            .assigned_nodes
            .to_vec()
    };
    doc.resolve_at_frame_time();
    assert_eq!(y(&doc, "after"), 0.0, "nothing is assigned by name");

    // The order of the arguments wins over tree order.
    doc.mutate().assign_slot_manually(first, &[b, a, b]);
    doc.resolve_at_frame_time();
    assert_eq!(assigned(&doc, first), vec![b, a]);
    assert_eq!(y(&doc, "after"), 30.0);
    assert_eq!(y(&doc, "a"), 20.0, "a renders after b");
    assert_eq!(doc.take_slotchange_slots(), vec![first]);

    // Assigning a node to another slot takes it from the first.
    doc.mutate().assign_slot_manually(second, &[a]);
    doc.resolve_at_frame_time();
    assert_eq!(assigned(&doc, first), vec![b]);
    assert_eq!(assigned(&doc, second), vec![a]);
    assert_eq!(
        y(&doc, "a"),
        20.0,
        "a still renders after b, in the second slot"
    );

    doc.mutate().assign_slot_manually(first, &[]);
    doc.resolve_at_frame_time();
    assert_eq!(y(&doc, "after"), 10.0, "only a is still assigned");
    assert_eq!(doc.get_node(b).unwrap().assigned_slot, None);
}

#[test]
fn part_rules_reach_into_shadow_trees_through_exportparts() {
    let mut doc = layout_doc(
        r#"<style>
            #outer::part(label) { color: rgb(0, 128, 0) }
            #outer::part(renamed) { color: rgb(0, 128, 0) }
            #outer::part(hidden) { color: rgb(255, 0, 0) }
            div { color: rgb(255, 0, 0) }
        </style>
        <div id="outer" style="color: black"><template shadowrootmode="open">
            <span id="direct" part="label other">a</span>
            <span id="plain">b</span>
            <div id="inner" style="color: black" exportparts="deep: renamed"><template shadowrootmode="open">
                <span id="deep" part="deep">c</span>
                <span id="hidden" part="hidden">d</span>
            </template></div>
        </template></div>"#,
    );
    assert_eq!(color(&doc, "direct"), GREEN());
    assert_eq!(color(&doc, "plain"), BLACK());
    assert_eq!(color(&doc, "deep"), GREEN(), "exported under another name");
    assert_eq!(color(&doc, "hidden"), BLACK(), "not exported");

    // Changing `part` and `exportparts` restyles.
    let (plain, inner) = (find(&doc, "plain"), find(&doc, "inner"));
    doc.mutate()
        .set_attribute(plain, qual_name!("part"), "label");
    doc.mutate()
        .set_attribute(inner, qual_name!("exportparts"), "hidden: renamed");
    doc.resolve_at_frame_time();
    assert_eq!(color(&doc, "plain"), GREEN());
    assert_eq!(color(&doc, "deep"), BLACK());
    assert_eq!(color(&doc, "hidden"), GREEN());
}

#[test]
fn focus_is_delegated_into_the_shadow_tree_and_shows_on_the_host() {
    let mut doc = layout_doc(
        r#"<style>#host:focus { color: rgb(0, 128, 0) }</style>
        <input id="before">
        <div id="host"><template shadowrootmode="open" shadowrootdelegatesfocus>
            <span id="text">label</span>
            <div id="nested"><template shadowrootmode="open" shadowrootdelegatesfocus><input id="first"></template></div>
            <input id="second">
        </template></div>
        <div id="plain"><template shadowrootmode="open"><input id="other"></template></div>
        <input id="after">"#,
    );
    let id = |doc: &BaseDocument, name: &str| find(doc, name);
    let (host, first, second) = (id(&doc, "host"), id(&doc, "first"), id(&doc, "second"));
    assert!(doc.delegates_focus(host));
    assert_eq!(doc.focus_delegate(host), Some(first));

    assert!(doc.set_focus_to(host));
    assert_eq!(doc.get_focussed_node_id(), Some(first));
    doc.resolve_at_frame_time();
    assert_eq!(color(&doc, "host"), GREEN(), "the host matches :focus");
    // Each tree sees the focus at its own depth.
    assert_eq!(doc.active_element_in(None), Some(host));
    let host_root = doc.shadow_root_of(host).unwrap();
    assert_eq!(
        doc.active_element_in(Some(host_root)),
        Some(id(&doc, "nested"))
    );
    let plain_root = doc.shadow_root_of(id(&doc, "plain")).unwrap();
    assert_eq!(doc.active_element_in(Some(plain_root)), None);

    // Focus is already inside: focusing the host again changes nothing.
    assert!(doc.set_focus_to(second));
    assert!(!doc.set_focus_to(host));
    assert_eq!(doc.get_focussed_node_id(), Some(second));

    // Tab order follows the rendered tree, through shadow trees.
    let before = id(&doc, "before");
    doc.set_focus_to(before);
    let mut order = Vec::new();
    for _ in 0..5 {
        order.push(doc.focus_next_node().unwrap());
    }
    let expected: Vec<NodeId> = ["first", "second", "other", "after", "before"]
        .iter()
        .map(|name| id(&doc, name))
        .collect();
    assert_eq!(order, expected);
    assert_eq!(doc.focus_prev_node(), Some(id(&doc, "after")));
    assert_eq!(doc.focus_prev_node(), Some(id(&doc, "other")));

    doc.resolve_at_frame_time();
    assert_eq!(color(&doc, "host"), BLACK(), "focus left the host's tree");

    // Removing the focussed element takes `:focus` off its hosts too.
    doc.set_focus_to(first);
    doc.resolve_at_frame_time();
    assert_eq!(color(&doc, "host"), GREEN());
    doc.mutate().remove_node(first);
    doc.resolve_at_frame_time();
    assert_eq!(doc.focussed_element(), None);
    assert_eq!(color(&doc, "host"), BLACK());

    // An element with a negative tabindex takes delegated focus, though Tab skips it.
    let text = id(&doc, "text");
    doc.mutate()
        .set_attribute(text, qual_name!("tabindex"), "-1");
    assert_eq!(doc.focus_delegate(host), Some(text));
    assert!(!doc.get_node(text).unwrap().is_focussable());
}

#[test]
fn cloning_a_host_copies_a_clonable_shadow_root() {
    let mut doc = layout_doc(
        r#"<body style="margin:0">
            <div id="yes"><template shadowrootmode="open" shadowrootclonable>
                <style>div { height: 30px }</style><div></div><slot></slot>
            </template><p style="margin:0;height:5px"></p></div>
            <div id="no"><template shadowrootmode="open"><div style="height:30px"></div></template></div>
            <div id="after"></div>
        </body>"#,
    );
    assert_eq!(y(&doc, "after"), 65.0);
    let (yes, no, body) = (find(&doc, "yes"), find(&doc, "no"), find(&doc, "after"));
    let body = doc.get_node(body).unwrap().parent.unwrap();
    let (yes_clone, no_clone) = {
        let mut mutator = doc.mutate();
        let yes_clone = mutator.deep_clone_node(yes);
        let no_clone = mutator.deep_clone_node(no);
        mutator.append_children(body, &[yes_clone, no_clone]);
        (yes_clone, no_clone)
    };
    doc.resolve_at_frame_time();
    assert!(doc.shadow_root_of(yes_clone).is_some());
    assert!(doc.shadow_root_of(no_clone).is_none());
    let height = |id: NodeId| doc.get_node(id).unwrap().final_layout().size.height;
    assert_eq!(
        height(yes_clone),
        35.0,
        "the copy's own style and slot work"
    );
    assert_eq!(height(no_clone), 0.0);
}

#[allow(non_snake_case)]
fn BLACK() -> AbsoluteColor {
    AbsoluteColor::srgb_legacy(0, 0, 0, 1.0)
}

#[test]
fn an_autofocus_element_is_the_focus_delegate() {
    let mut doc = layout_doc(
        r#"<div id="host"><template shadowrootmode="open" shadowrootdelegatesfocus>
            <input id="first">
            <span id="inert" autofocus>not focusable</span>
            <input id="wanted" autofocus>
        </template></div>
        <div id="plain"><template shadowrootmode="open" shadowrootdelegatesfocus>
            <input id="only">
        </template></div>"#,
    );
    let host = find(&doc, "host");
    assert_eq!(doc.focus_delegate(host), Some(find(&doc, "wanted")));
    // (The parser has focussed it already, as the document's autofocus element.)
    doc.clear_focus();
    assert!(doc.set_focus_to(host));
    assert_eq!(doc.focussed_element(), Some(find(&doc, "wanted")));
    // Without one, the first focusable element is.
    assert_eq!(
        doc.focus_delegate(find(&doc, "plain")),
        Some(find(&doc, "only"))
    );
}

#[test]
fn tab_order_puts_positive_tabindex_first_within_each_scope() {
    let mut doc = layout_doc(
        r#"<input id="a">
        <input id="b" tabindex="2">
        <div id="host" tabindex="1"><template shadowrootmode="open">
            <input id="s1">
            <slot></slot>
            <input id="s2" tabindex="1">
        </template><input id="light" tabindex="5"></div>
        <input id="c" tabindex="2">
        <input id="skipped" tabindex="-1">
        <div id="out" tabindex="-1"><template shadowrootmode="open"><input id="hidden"></template></div>
        <input id="d" tabindex="1">"#,
    );
    let names = |doc: &BaseDocument| -> Vec<String> {
        doc.sequential_focus_order()
            .into_iter()
            .map(|id| {
                let node = doc.get_node(id).unwrap();
                node.attr(blitz_dom::local_name!("id")).unwrap().to_string()
            })
            .collect()
    };
    // tabindex 1 (host, then its scope: s2 first, then s1 and the slotted input), d,
    // then tabindex 2 in tree order, then the rest.
    assert_eq!(
        names(&doc),
        ["host", "s2", "s1", "light", "d", "b", "c", "a"]
    );

    // Tab walks that order and wraps around; Shift+Tab walks it backwards.
    let mut walked = Vec::new();
    for _ in 0..9 {
        let id = doc.focus_next_node().unwrap();
        let node = doc.get_node(id).unwrap();
        walked.push(node.attr(blitz_dom::local_name!("id")).unwrap().to_string());
    }
    assert_eq!(
        walked,
        ["host", "s2", "s1", "light", "d", "b", "c", "a", "host"]
    );
    assert_eq!(doc.focus_prev_node(), Some(find(&doc, "a")));
    assert_eq!(doc.focus_prev_node(), Some(find(&doc, "c")));

    // From an element Tab doesn't stop at, it starts from the beginning.
    let skipped = find(&doc, "skipped");
    doc.set_focus_to(skipped);
    assert_eq!(doc.focus_next_node(), Some(find(&doc, "host")));
}

#[test]
fn a_hidden_element_loses_the_focus_at_the_next_style_pass() {
    let mut doc = layout_doc(
        r#"<style>.gone { display: none } #host:focus { color: rgb(0, 128, 0) }</style>
        <div id="box"><input id="plain"></div>
        <div id="host"><template shadowrootmode="open"><input id="inner"></template></div>
        <div id="slots"><template shadowrootmode="open"><slot name="shown"></slot></template>
            <input id="slotted" slot="shown"></div>"#,
    );
    let class = qual_name!("class");
    let (plain, inner, slotted) = (
        find(&doc, "plain"),
        find(&doc, "inner"),
        find(&doc, "slotted"),
    );

    // Nothing happens while the focussed element is rendered.
    doc.set_focus_to(plain);
    doc.resolve_at_frame_time();
    assert_eq!(doc.focussed_element(), Some(plain));
    assert_eq!(fix_up_blur(&mut doc), None);

    // An ancestor goes away.
    let hidden_box = find(&doc, "box");
    doc.mutate()
        .set_attribute(hidden_box, class.clone(), "gone");
    doc.resolve_at_frame_time();
    assert_eq!(doc.focussed_element(), None);
    assert_eq!(fix_up_blur(&mut doc), Some(plain));
    assert_eq!(fix_up_blur(&mut doc), None, "reported once");

    // The host of the focussed element's shadow tree goes away: the host stops
    // matching :focus too.
    let host = find(&doc, "host");
    doc.set_focus_to(inner);
    doc.resolve_at_frame_time();
    assert_eq!(color(&doc, "host"), GREEN());
    doc.mutate().set_attribute(host, class, "gone");
    doc.resolve_at_frame_time();
    assert_eq!(doc.focussed_element(), None);
    assert_eq!(fix_up_blur(&mut doc), Some(inner));
    assert_eq!(doc.active_element_in(None), None);

    // A slotted element that loses its slot isn't rendered either.
    doc.set_focus_to(slotted);
    doc.resolve_at_frame_time();
    assert_eq!(doc.focussed_element(), Some(slotted));
    doc.mutate()
        .set_attribute(slotted, qual_name!("slot"), "nowhere");
    doc.resolve_at_frame_time();
    assert_eq!(doc.focussed_element(), None);
    assert_eq!(fix_up_blur(&mut doc), Some(slotted));
}

/// Empty the document's event queue and return the element whose `blur` is the last
/// focus event in it: the one the focus fix-up took the focus from, if nothing was
/// focussed after it.
fn fix_up_blur(doc: &mut BaseDocument) -> Option<NodeId> {
    let mut blurred = None;
    while let Some(event) = doc.pop_pending_event() {
        match event.data {
            DomEventData::Blur(_) => blurred = Some(event.target),
            DomEventData::Focus(_) => blurred = None,
            _ => {}
        }
    }
    blurred
}

#[test]
fn a_disabled_control_loses_the_focus_at_the_next_style_pass() {
    let mut doc = layout_doc(
        r#"<input id="own">
        <fieldset id="set"><legend><input id="legend"></legend><input id="inside"></fieldset>
        <div id="plain" tabindex="0" disabled>not a form control</div>"#,
    );
    let disabled = qual_name!("disabled");
    let (own, inside, legend) = (
        find(&doc, "own"),
        find(&doc, "inside"),
        find(&doc, "legend"),
    );

    doc.set_focus_to(own);
    doc.mutate().set_attribute(own, disabled.clone(), "");
    doc.resolve_at_frame_time();
    assert_eq!(doc.focussed_element(), None);
    assert_eq!(fix_up_blur(&mut doc), Some(own));

    // A disabled fieldset disables the controls in it, except those in its first legend.
    let set = find(&doc, "set");
    doc.set_focus_to(legend);
    doc.mutate().set_attribute(set, disabled, "");
    doc.resolve_at_frame_time();
    assert_eq!(doc.focussed_element(), Some(legend));
    doc.set_focus_to(inside);
    doc.resolve_at_frame_time();
    assert_eq!(doc.focussed_element(), None);
    assert_eq!(fix_up_blur(&mut doc), Some(inside));

    // `disabled` means nothing on other elements.
    let plain = find(&doc, "plain");
    doc.set_focus_to(plain);
    doc.resolve_at_frame_time();
    assert_eq!(doc.focussed_element(), Some(plain));
}
