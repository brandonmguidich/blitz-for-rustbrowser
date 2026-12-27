//! Keeps the pixels of an `<img>` at the size it is shown at.
//!
//! A decoded image costs four bytes per pixel, and pages routinely ask for images far
//! larger than the boxes they put them in (a 1280×720 photo in a 300×170 card is 3.7 MB
//! where 0.2 MB is shown). After each layout, [`BaseDocument::fit_images`] scales such an
//! image down to the device pixels its box covers and drops the rest. The image keeps its
//! intrinsic size ([`RasterImageData::width`] and `height`), so layout and scripts see no
//! difference, and it keeps the file it was decoded from, so that it can be decoded
//! again when the box grows (a resize, a zoom, a style change).
//!
//! Elements that show the same image share its pixels, at the size the largest of them
//! needs. Background images are left at full size: they tile and are positioned in ways
//! that make "the size shown" a harder question, and they are rarely photos.

use std::collections::HashMap;
use std::sync::Arc;

use blitz_traits::node_id::NodeId;
use image::{RgbaImage, imageops};
use linebender_resource_handle::Blob;
use rayon::prelude::*;
use style::computed_values::object_fit::T as ObjectFit;
use stylo_taffy::CopyStyleGetters;

use crate::BaseDocument;
use crate::node::{ImageData, Node, RasterImageData};

/// Images with fewer pixels than this are left alone: there is too little to save.
const MIN_PIXELS: u64 = 128 * 128;

/// An image is scaled down only when it has more than this many times the pixels per
/// axis that its box shows, so that a box whose size changes a little (an animation, a
/// window being resized) doesn't have its image scaled again and again.
const SHRINK_SLACK: f32 = 1.5;

/// When an image has to be decoded again for a larger box, it is given this much more
/// than the box needs per axis, for the same reason.
const GROW_HEADROOM: f32 = 1.25;

/// Whether an image of this size is one [`BaseDocument::fit_images`] would look at (and
/// so whether its file is worth keeping).
pub(crate) fn is_worth_fitting(width: u32, height: u32) -> bool {
    u64::from(width) * u64::from(height) >= MIN_PIXELS
}

impl BaseDocument {
    /// Note that `node_id` (an `<img>`) has just been given an image, for
    /// [`BaseDocument::fit_images`] to look at after the next layout.
    pub(crate) fn track_image_fit(&mut self, node_id: NodeId) {
        let Some(image) = self.nodes.get(node_id).and_then(fittable) else {
            return;
        };
        // Count the pixels once per load, not once per element showing them: this is
        // what a host compares with its memory budget.
        if image.data_width == image.width {
            self.unfitted_image_bytes += image.data.len();
        }
        self.fitted_images.push(node_id);
    }

    /// How many bytes of image pixels have arrived since images were last fitted to
    /// their boxes (which happens in [`BaseDocument::resolve`], after layout).
    ///
    /// Images arrive at full size and wait there for the next resolve, so a host that
    /// loads a page without resolving (no window to paint) can watch this and resolve
    /// when it grows, instead of holding every image of the page at full size at once.
    pub fn unfitted_image_bytes(&self) -> usize {
        self.unfitted_image_bytes
    }

    /// How many bytes of decoded pixels the document's images hold (each image once,
    /// however many elements show it).
    pub fn image_bytes(&self) -> usize {
        let mut seen = std::collections::HashSet::new();
        self.image_cache
            .values()
            .filter_map(|image| match image {
                ImageData::Raster(image) if seen.insert(image.data.id()) => Some(image.data.len()),
                _ => None,
            })
            .sum()
    }

    /// Scale the pixels of each `<img>` to the size its box shows (see the module docs).
    /// Runs after layout, when the boxes are known.
    pub(crate) fn fit_images(&mut self) {
        self.unfitted_image_bytes = 0;
        if self.fitted_images.is_empty() {
            return;
        }
        let scale = self.viewport.scale();

        // The share of its own size, per axis, that each image is shown at: the largest
        // among the elements that share its pixels.
        let mut shown: HashMap<u64, (f32, RasterImageData)> = HashMap::new();
        let mut ids = std::mem::take(&mut self.fitted_images);
        ids.sort_unstable();
        ids.dedup();
        ids.retain(|&id| {
            let Some(node) = self.nodes.get(id) else {
                return false;
            };
            let Some(image) = fittable(node) else {
                return false;
            };
            // An element without a box (`display: none`, not in the tree, not laid out
            // yet) keeps what it has: it may be shown at any size later.
            let share = shown_share(node, image, scale)
                .unwrap_or(image.data_width as f32 / image.width as f32);
            shown
                .entry(image.data.id())
                .and_modify(|(largest, _)| *largest = largest.max(share))
                .or_insert_with(|| (share, image.clone()));
            true
        });
        self.fitted_images = ids;

        // Scaling a photo takes about a millisecond and decoding one about ten, so the
        // images that need either are done side by side.
        let refitted: HashMap<u64, RasterImageData> = shown
            .into_par_iter()
            .filter_map(|(blob, (share, image))| Some((blob, refit(&image, share)?)))
            .collect();
        if refitted.is_empty() {
            return;
        }

        for &id in &self.fitted_images {
            let image = self.nodes[id]
                .element_data_mut()
                .and_then(|element| element.raster_image_data_mut());
            if let Some(image) = image {
                if let Some(new) = refitted.get(&image.data.id()) {
                    *image = new.clone();
                }
            }
        }
        // Elements that ask for the image from now on get it at this size too.
        for cached in self.image_cache.values_mut() {
            if let ImageData::Raster(image) = cached {
                if let Some(new) = refitted.get(&image.data.id()) {
                    *image = new.clone();
                }
            }
        }
    }
}

/// The node's image, if it is one whose pixels are kept at their displayed size.
fn fittable(node: &Node) -> Option<&RasterImageData> {
    node.element_data()?
        .raster_image_data()
        .filter(|image| image.encoded.is_some())
}

/// The share of the image's own size (per axis, at most 1) that `node`'s box shows it
/// at, in device pixels. `None` when the node has no box.
fn shown_share(node: &Node, image: &RasterImageData, scale: f32) -> Option<f32> {
    let layout = node.final_layout();
    let width = layout.size.width
        - layout.padding.left
        - layout.padding.right
        - layout.border.left
        - layout.border.right;
    let height = layout.size.height
        - layout.padding.top
        - layout.padding.bottom
        - layout.border.top
        - layout.border.bottom;
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let styles = node.primary_styles()?;
    if styles.clone_object_fit() == ObjectFit::None {
        // Painted at its own size whatever the box.
        return Some(1.0);
    }
    // The larger of the two ratios covers the box (`object-fit: cover`); every other
    // value paints the image at that size or smaller.
    let share = (width * scale / image.width as f32).max(height * scale / image.height as f32);
    Some(share.min(1.0))
}

/// The image with its pixels at `share` of its own size, or `None` when what it has is
/// close enough.
fn refit(image: &RasterImageData, share: f32) -> Option<RasterImageData> {
    let size_at = |share: f32| {
        let axis = |full: u32| ((full as f32 * share).ceil() as u32).clamp(1, full);
        (axis(image.width), axis(image.height))
    };
    let (width, height) = size_at(share);

    let data = if image.data_width as f32 > width as f32 * SHRINK_SLACK {
        let pixels = image::ImageBuffer::<image::Rgba<u8>, &[u8]>::from_raw(
            image.data_width,
            image.data_height,
            image.data.data(),
        )?;
        (width, height, imageops::thumbnail(&pixels, width, height))
    } else if image.data_width < width || image.data_height < height {
        let full = image::load_from_memory(image.encoded.as_ref()?)
            .ok()?
            .into_rgba8();
        let (width, height) = size_at((share * GROW_HEADROOM).min(1.0));
        if (width, height) == (image.width, image.height) {
            (width, height, full)
        } else {
            (width, height, imageops::thumbnail(&full, width, height))
        }
    } else {
        return None;
    };

    let (data_width, data_height, pixels): (u32, u32, RgbaImage) = data;
    Some(RasterImageData {
        data: Blob::new(Arc::new(pixels.into_raw())),
        data_width,
        data_height,
        ..image.clone()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use blitz_traits::net::Bytes;

    /// A `width` × `height` image of one colour, with a PNG of it as its file.
    fn image(width: u32, height: u32) -> RasterImageData {
        let pixels = RgbaImage::from_pixel(width, height, image::Rgba([200, 100, 50, 255]));
        let mut png = std::io::Cursor::new(Vec::new());
        pixels
            .write_to(&mut png, image::ImageFormat::Png)
            .expect("a PNG can be written to memory");
        RasterImageData::with_encoded(
            width,
            height,
            Arc::new(pixels.into_raw()),
            Bytes::from(png.into_inner()),
        )
    }

    #[test]
    fn an_image_shown_small_keeps_only_the_pixels_it_shows() {
        let fitted = refit(&image(800, 400), 0.25).expect("a quarter is worth scaling to");
        assert_eq!((fitted.data_width, fitted.data_height), (200, 100));
        assert_eq!((fitted.width, fitted.height), (800, 400));
        assert_eq!(fitted.data.len(), 200 * 100 * 4);
        assert_eq!(&fitted.data.data()[..4], &[200, 100, 50, 255]);
    }

    #[test]
    fn an_image_close_to_its_shown_size_is_left_alone() {
        assert!(refit(&image(800, 400), 0.8).is_none());
        assert!(refit(&image(800, 400), 1.0).is_none());
    }

    #[test]
    fn a_fitted_image_is_decoded_again_when_it_is_shown_larger() {
        let small = refit(&image(800, 400), 0.25).expect("scaled down");
        // A little larger: decoded with headroom, so the next small growth is free.
        let larger = refit(&small, 0.5).expect("200 pixels can't show 400");
        assert_eq!((larger.data_width, larger.data_height), (500, 250));
        assert!(refit(&larger, 0.6).is_none());
        // Near full size: the image as decoded.
        let full = refit(&small, 0.9).expect("grown");
        assert_eq!((full.data_width, full.data_height), (800, 400));
        assert_eq!(&full.data.data()[..4], &[200, 100, 50, 255]);
    }

    #[test]
    fn small_images_are_not_worth_fitting() {
        assert!(!is_worth_fitting(64, 64));
        assert!(is_worth_fitting(1280, 720));
    }
}
