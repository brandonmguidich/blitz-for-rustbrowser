//! `<img loading="lazy">`: images that are fetched when they come near the viewport.
//!
//! Pages mark most of their images this way (106 of 107 on a news front page), and a
//! reader sees a handful of them. An image that isn't fetched costs no network, no
//! decoding and no memory, so [`BaseDocument::load_image`] puts a lazy `<img>` aside and
//! [`BaseDocument::load_lazy_images`], after each layout, starts the ones whose boxes are
//! within [`BaseDocument::set_lazy_image_margin`] of the viewport. Scrolling brings a
//! resolve with it, so images further down load as the reader approaches them.
//!
//! An image without a box (`display: none`, or in a subtree that has none) waits until it
//! has one, as in other browsers, and so does one that isn't in the document yet:
//! frameworks build an `<img>` with all its attributes before they insert it, and a
//! lazy image that loaded while detached would make every image of such a page eager.

use blitz_traits::events::DomEventData;
use blitz_traits::node_id::NodeId;
use markup5ever::local_name;

use crate::BaseDocument;
use crate::layout::damage::ALL_DAMAGE;
use crate::node::SpecialElementData;
use crate::util::ImageType;

/// How far from the viewport, in CSS pixels, a lazy image starts loading unless the host
/// says otherwise. About what Chromium uses on a fast connection.
pub const DEFAULT_LAZY_IMAGE_MARGIN: f32 = 1250.0;

impl BaseDocument {
    /// Set how far from the viewport, in CSS pixels, an `<img loading="lazy">` starts
    /// loading. `f32::INFINITY` loads every image that has a box (a host that paints the
    /// whole page at once wants that); the default is [`DEFAULT_LAZY_IMAGE_MARGIN`].
    pub fn set_lazy_image_margin(&mut self, margin: f32) {
        self.lazy_image_margin = margin;
    }

    /// How many lazy images are waiting to come near the viewport.
    pub fn waiting_lazy_images(&self) -> usize {
        self.lazy_images.len()
    }

    /// Load the image of an `<img>`, or the href of an SVG `<image>` or `<feImage>`,
    /// which usvg reads from the image cache when parsing the `<svg>`.
    ///
    /// With `may_wait`, an `<img loading="lazy">` whose image isn't in the cache is put
    /// aside for [`BaseDocument::load_lazy_images`] instead.
    pub(crate) fn load_image(&mut self, target_id: NodeId, may_wait: bool) {
        self.remove_pending_image_waiter(target_id);

        let Some(element) = self.nodes[target_id].element_data() else {
            return;
        };
        let is_html_img = element.is_html_img();
        let raw_src = self.image_source(element);
        let has_src = raw_src.is_some();
        let Some(src) = raw_src
            .filter(|src| !src.is_empty())
            .and_then(|src| self.resolve_url(src))
        else {
            if is_html_img {
                self.nodes[target_id].clear_image_data();
                if has_src {
                    let timestamp = self.frame_time();
                    self.queue_ua_event(target_id, DomEventData::Error, timestamp);
                }
            }
            return;
        };

        // Check cache first
        if let Some(cached_image) = self.image_cache.get(src.as_str()) {
            #[cfg(feature = "tracing")]
            tracing::info!("Loading image {src} from cache");
            let node = &mut self.nodes[target_id];
            node.element_data_mut().unwrap().special_data =
                SpecialElementData::Image(Box::new(cached_image.clone()));
            node.clear_layout_cache();
            node.insert_damage(ALL_DAMAGE);
            if is_html_img {
                let timestamp = self.frame_time();
                self.queue_ua_event(target_id, DomEventData::Load, timestamp);
            }
            self.track_image_fit(target_id);
            return;
        }

        if may_wait && is_html_img && self.is_lazy_image(target_id) {
            if !self.lazy_images.contains(&target_id) {
                self.lazy_images.push(target_id);
            }
            return;
        }

        self.fetch_image(src, target_id, ImageType::Image);
    }

    /// Whether `node_id` is an element that asks for lazy loading.
    fn is_lazy_image(&self, node_id: NodeId) -> bool {
        self.nodes[node_id]
            .attr(local_name!("loading"))
            .is_some_and(|loading| loading.trim().eq_ignore_ascii_case("lazy"))
    }

    /// Start loading the lazy images that have come near the viewport. Runs after layout.
    pub(crate) fn load_lazy_images(&mut self) {
        if self.lazy_images.is_empty() {
            return;
        }
        let scroll = self.viewport_scroll();
        let (_, window_height) = self.viewport.window_size;
        let view_height = window_height as f32 / self.viewport.scale();
        let margin = self.lazy_image_margin;

        let mut due = Vec::new();
        let mut waiting = std::mem::take(&mut self.lazy_images);
        waiting.retain(|&id| {
            // Dropped, or no longer lazy: nothing left to wait for.
            if !self.nodes.get(id).is_some_and(|_| self.is_lazy_image(id)) {
                return false;
            }
            let node = &self.nodes[id];
            if !node.flags.is_in_document() || !self.is_rendered(id) {
                return true;
            }
            // Only the distance down the page counts: an image off to the side is in
            // a carousel, and a reader reaches it without the page scrolling at all.
            let top = node.absolute_position(0.0, 0.0).y - scroll.y as f32;
            let bottom = top + node.final_layout().size.height;
            let near = bottom >= -margin && top <= view_height + margin;
            if near {
                due.push(id);
            }
            !near
        });
        self.lazy_images = waiting;

        for id in due {
            self.load_image(id, false);
        }
    }
}
