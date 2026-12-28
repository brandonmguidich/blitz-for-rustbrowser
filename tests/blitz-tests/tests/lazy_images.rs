//! `<img loading="lazy">` is fetched when it comes near the viewport, not before.

use blitz_dom::{DocumentConfig, QualName, local_name, ns};
use blitz_html::HtmlDocument;
use blitz_traits::net::{NetHandler, NetProvider, Request};
use blitz_traits::shell::{ColorScheme, Viewport};
use std::sync::{Arc, Mutex};

/// A `NetProvider` which records the urls it is asked for.
#[derive(Default)]
struct RecordingNetProvider {
    requests: Mutex<Vec<String>>,
}

impl RecordingNetProvider {
    /// The file names requested so far, in order.
    fn names(&self) -> Vec<String> {
        let requests = self.requests.lock().unwrap();
        requests
            .iter()
            .map(|url| url.rsplit('/').next().unwrap().to_string())
            .collect()
    }
}

impl NetProvider for RecordingNetProvider {
    fn fetch(&self, _doc_id: usize, request: Request, _handler: Box<dyn NetHandler>) {
        self.requests.lock().unwrap().push(request.url.to_string());
    }
}

fn attr(name: &str) -> QualName {
    QualName::new(None, ns!(), name.into())
}

/// `body` in an 800×600 viewport, with a recording net provider.
fn doc(body: &str) -> (HtmlDocument, Arc<RecordingNetProvider>) {
    let net = Arc::new(RecordingNetProvider::default());
    let doc = HtmlDocument::from_html(
        &format!("<!doctype html><html><body style='margin: 0'>{body}</body></html>"),
        DocumentConfig {
            base_url: Some("http://example.com/".to_string()),
            net_provider: Some(Arc::clone(&net) as _),
            viewport: Some(Viewport::new(800, 600, 1.0, ColorScheme::Light)),
            ..Default::default()
        },
    );
    (doc, net)
}

const PAGE: &str = r#"
    <img src="eager.png" width="100" height="100">
    <img loading="lazy" src="near.png" width="100" height="100" style="display: block">
    <div style="height: 5000px"></div>
    <img loading="LAZY" src="far.png" width="100" height="100" style="display: block">
    <img loading="lazy" src="hidden.png" style="display: none">"#;

#[test]
fn a_lazy_image_waits_for_a_layout_that_puts_it_near_the_viewport() {
    let (mut doc, net) = doc(PAGE);
    assert_eq!(net.names(), ["eager.png"]);

    doc.resolve_at_time_origin();
    assert_eq!(net.names(), ["eager.png", "near.png"]);
    assert_eq!(doc.waiting_lazy_images(), 2);
}

#[test]
fn scrolling_towards_a_lazy_image_loads_it() {
    let (mut doc, net) = doc(PAGE);
    doc.resolve_at_time_origin();

    // Still more than the margin away
    doc.set_viewport_scroll(blitz_dom::util::Point { x: 0.0, y: 2000.0 });
    doc.resolve_at_frame_time();
    assert_eq!(net.names(), ["eager.png", "near.png"]);

    doc.set_viewport_scroll(blitz_dom::util::Point { x: 0.0, y: 3500.0 });
    doc.resolve_at_frame_time();
    assert_eq!(net.names(), ["eager.png", "near.png", "far.png"]);
}

#[test]
fn an_unlimited_margin_loads_every_lazy_image_that_has_a_box() {
    let (mut doc, net) = doc(PAGE);
    doc.set_lazy_image_margin(f32::INFINITY);
    doc.resolve_at_time_origin();
    assert_eq!(net.names(), ["eager.png", "near.png", "far.png"]);
    assert_eq!(doc.waiting_lazy_images(), 1);
}

#[test]
fn a_waiting_image_loads_when_it_stops_being_lazy() {
    let (mut doc, net) = doc(PAGE);
    doc.resolve_at_time_origin();
    let hidden = doc.query_selector("[src='hidden.png']").unwrap().unwrap();

    doc.mutate().set_attribute(hidden, attr("loading"), "eager");
    assert_eq!(net.names(), ["eager.png", "near.png", "hidden.png"]);
    doc.resolve_at_frame_time();
    assert_eq!(doc.waiting_lazy_images(), 1);
}

#[test]
fn a_lazy_image_built_outside_the_document_waits_until_it_is_shown() {
    let (mut doc, net) =
        doc("<div id='top'></div><div style='height: 5000px'></div><div id='far'></div>");
    doc.resolve_at_time_origin();
    let top = doc.query_selector("#top").unwrap().unwrap();
    let far = doc.query_selector("#far").unwrap().unwrap();

    // As a framework does it: every attribute first, then the insertion.
    let mut image = |name: &str, parent| {
        let mut mutator = doc.mutate();
        let img =
            mutator.create_element(QualName::new(None, ns!(html), local_name!("img")), vec![]);
        mutator.set_attribute(img, attr("loading"), "lazy");
        mutator.set_attribute(img, attr("src"), name);
        mutator.append_children(parent, &[img]);
    };
    image("top.png", top);
    image("bottom.png", far);
    assert!(net.names().is_empty());

    doc.resolve_at_frame_time();
    assert_eq!(net.names(), ["top.png"]);
}
