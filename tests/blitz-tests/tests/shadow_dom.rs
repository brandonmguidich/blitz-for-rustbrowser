//! Shadow DOM: shadow roots render in place of their host's children, slots take the
//! host's children, and a shadow tree's styles stay inside it (plus `:host` and
//! `::slotted()`).

use blitz_dom::node::{ShadowRootInit, ShadowRootMode};
use blitz_dom::{BaseDocument, CopyStyleGetters, DocumentConfig, NodeId, qual_name};
use blitz_html::{HtmlDocument, HtmlProvider};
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

#[allow(non_snake_case)]
fn BLACK() -> AbsoluteColor {
    AbsoluteColor::srgb_legacy(0, 0, 0, 1.0)
}
