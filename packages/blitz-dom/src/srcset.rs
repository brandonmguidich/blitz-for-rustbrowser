//! Choosing an `<img>`'s source from its `srcset` and `sizes` attributes.
//!
//! Without this an image is always fetched from `src`, which responsive pages set to
//! their largest file as a fallback: a news front page whose cards are 100 px wide then
//! downloads and decodes seventy 2400 px wide photographs (about 13 MB of pixels each).
//!
//! This follows the HTML standard's "select an image source" for the common cases: width
//! (`640w`) and density (`2x`) descriptors, and `sizes` entries made of `min-width` /
//! `max-width` conditions and lengths in `px`, `vw`, `em` or `rem`. What it cannot read
//! (`calc()`, other media features) falls back to the standard's default of `100vw`,
//! which errs towards a larger image, never a blurry one.

/// One candidate of a `srcset`.
#[derive(Debug, PartialEq)]
struct Candidate<'a> {
    url: &'a str,
    descriptor: Descriptor,
}

#[derive(Debug, PartialEq, Clone, Copy)]
enum Descriptor {
    /// `640w`: the file is this many pixels wide.
    Width(f32),
    /// `2x` (or nothing, which means `1x`): the file is meant for this pixel density.
    Density(f32),
}

/// The URL to load for an image with this `srcset` (and `sizes`, if any), in a viewport
/// `viewport_width` CSS pixels wide at `scale` device pixels per CSS pixel. `None` when
/// the `srcset` has no usable candidate, and the caller should use `src`.
pub(crate) fn select_source<'a>(
    srcset: &'a str,
    sizes: Option<&str>,
    viewport_width: f32,
    scale: f32,
) -> Option<&'a str> {
    let candidates = parse_srcset(srcset);
    let by_width = candidates
        .iter()
        .any(|c| matches!(c.descriptor, Descriptor::Width(_)));
    // What each candidate offers, and what is wanted, in the same unit: device pixels of
    // width for `w` descriptors, density otherwise.
    let wanted = if by_width {
        source_size(sizes.unwrap_or(""), viewport_width) * scale
    } else {
        scale
    };
    let offered = |c: &Candidate<'_>| match c.descriptor {
        Descriptor::Width(w) if by_width => Some(w),
        Descriptor::Density(d) if !by_width => Some(d),
        // A density candidate among width ones (or the reverse) is an error in the page.
        _ => None,
    };
    let usable = candidates.iter().filter_map(|c| Some((offered(c)?, c.url)));
    // The smallest candidate that is large enough, or else the largest there is.
    let mut best: Option<(f32, &str)> = None;
    for (size, url) in usable {
        best = match best {
            None => Some((size, url)),
            Some((b, _)) if (b < wanted && size > b) || (size >= wanted && size < b) => {
                Some((size, url))
            }
            keep => keep,
        };
    }
    best.map(|(_, url)| url)
}

/// Split a `srcset` into candidates. A URL runs to the next whitespace (URLs may contain
/// commas); its descriptor, if any, runs to the next comma.
fn parse_srcset(srcset: &str) -> Vec<Candidate<'_>> {
    let mut candidates = Vec::new();
    let mut rest = srcset;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
        if rest.is_empty() {
            return candidates;
        }
        let url_end = rest
            .find(|c: char| c.is_ascii_whitespace())
            .unwrap_or(rest.len());
        let (mut url, mut after) = rest.split_at(url_end);
        let descriptor = if url.ends_with(',') {
            // "a.png, b.png 2x": the comma ended the candidate, without a descriptor.
            url = url.trim_end_matches(',');
            ""
        } else {
            let end = after.find(',').unwrap_or(after.len());
            let (descriptor, remaining) = after.split_at(end);
            after = remaining;
            descriptor.trim()
        };
        rest = after;
        let descriptor = match descriptor.as_bytes().last() {
            None => Some(Descriptor::Density(1.0)),
            Some(b'w') => positive(&descriptor[..descriptor.len() - 1]).map(Descriptor::Width),
            Some(b'x') => positive(&descriptor[..descriptor.len() - 1]).map(Descriptor::Density),
            // `h` descriptors and anything else: the candidate is dropped.
            Some(_) => None,
        };
        if let (Some(descriptor), false) = (descriptor, url.is_empty()) {
            candidates.push(Candidate { url, descriptor });
        }
    }
}

fn positive(number: &str) -> Option<f32> {
    number.parse::<f32>().ok().filter(|n| *n > 0.0)
}

/// The width, in CSS pixels, a `sizes` attribute says the image will be shown at: the
/// length of its first entry whose media condition holds, or `100vw`.
fn source_size(sizes: &str, viewport_width: f32) -> f32 {
    for entry in sizes.split(',') {
        let entry = entry.trim();
        // The length is the last token; a condition, if any, is everything before it.
        let (condition, length) = match entry.rfind(|c: char| c.is_ascii_whitespace() || c == ')') {
            Some(at) if entry.ends_with(')') => {
                // The entry ends in a function (`calc(…)`, `min(…)`): not understood.
                let _ = at;
                continue;
            }
            Some(at) => (entry[..=at].trim(), entry[at + 1..].trim()),
            None => ("", entry),
        };
        if !condition_holds(condition, viewport_width) {
            continue;
        }
        if let Some(px) = length_px(length, viewport_width) {
            return px;
        }
    }
    viewport_width
}

/// Whether a media condition made of `(min-width: N)` and `(max-width: N)` joined by
/// `and` holds. Anything else is treated as not holding, so its entry is skipped.
fn condition_holds(condition: &str, viewport_width: f32) -> bool {
    let condition = condition.to_ascii_lowercase();
    condition.split(" and ").all(|part| {
        let part = part.trim();
        if part.is_empty() {
            return true;
        }
        let Some(inner) = part.strip_prefix('(').and_then(|p| p.strip_suffix(')')) else {
            return false;
        };
        let Some((feature, value)) = inner.split_once(':') else {
            return false;
        };
        let Some(limit) = length_px(value.trim(), viewport_width) else {
            return false;
        };
        match feature.trim() {
            "min-width" => viewport_width >= limit,
            "max-width" => viewport_width <= limit,
            _ => false,
        }
    })
}

/// A CSS length in pixels: `px`, `vw`, and `em`/`rem` at the default 16 px font size.
fn length_px(length: &str, viewport_width: f32) -> Option<f32> {
    let length = length.trim().to_ascii_lowercase();
    let (number, factor) = if let Some(n) = length.strip_suffix("px") {
        (n, 1.0)
    } else if let Some(n) = length.strip_suffix("vw") {
        (n, viewport_width / 100.0)
    } else if let Some(n) = length
        .strip_suffix("rem")
        .or_else(|| length.strip_suffix("em"))
    {
        (n, 16.0)
    } else {
        return None;
    };
    number
        .trim()
        .parse::<f32>()
        .ok()
        .filter(|n| *n >= 0.0)
        .map(|n| n * factor)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDTHS: &str = "a.jpg?crop=0,0&w=96 96w, b.jpg 256w,c.jpg 640w, d.jpg 2400w";

    #[test]
    fn a_srcset_splits_into_candidates_whose_urls_may_hold_commas() {
        let urls: Vec<_> = parse_srcset(WIDTHS).iter().map(|c| c.url).collect();
        assert_eq!(urls, ["a.jpg?crop=0,0&w=96", "b.jpg", "c.jpg", "d.jpg"]);
        assert_eq!(
            parse_srcset("one.png, two.png 2x, bad.png 3q, tall.png 100h"),
            [
                Candidate {
                    url: "one.png",
                    descriptor: Descriptor::Density(1.0)
                },
                Candidate {
                    url: "two.png",
                    descriptor: Descriptor::Density(2.0)
                },
            ]
        );
    }

    #[test]
    fn the_smallest_candidate_that_is_wide_enough_is_chosen() {
        // A 100 px slot at 1x and 2x, a slot wider than every candidate, and no `sizes`.
        assert_eq!(
            select_source(WIDTHS, Some("100px"), 1280.0, 1.0),
            Some("b.jpg")
        );
        assert_eq!(
            select_source(WIDTHS, Some("100px"), 1280.0, 2.0),
            Some("b.jpg")
        );
        assert_eq!(
            select_source(WIDTHS, Some("300px"), 1280.0, 2.0),
            Some("c.jpg")
        );
        assert_eq!(
            select_source(WIDTHS, Some("3000px"), 1280.0, 1.0),
            Some("d.jpg")
        );
        assert_eq!(select_source(WIDTHS, None, 600.0, 1.0), Some("c.jpg"));
        assert_eq!(select_source(WIDTHS, None, 1280.0, 1.0), Some("d.jpg"));
    }

    #[test]
    fn sizes_conditions_pick_the_length_for_the_viewport() {
        let sizes = "(max-width: 768px) 100vw, (max-width: 1180px) 50vw, 640px";
        assert_eq!(source_size(sizes, 500.0), 500.0);
        assert_eq!(source_size(sizes, 1000.0), 500.0);
        assert_eq!(source_size(sizes, 1280.0), 640.0);
        assert_eq!(
            source_size("(min-width: 40em) and (max-width: 60em) 10rem, 5vw", 800.0),
            160.0
        );
        // Not understood: the default, the whole viewport.
        assert_eq!(source_size("calc(100vw - 32px)", 1280.0), 1280.0);
        assert_eq!(source_size("(orientation: landscape) 10px", 1280.0), 1280.0);
        assert_eq!(source_size("", 1280.0), 1280.0);
    }

    #[test]
    fn density_candidates_follow_the_device_scale() {
        let srcset = "small.png, big.png 2x, huge.png 3x";
        assert_eq!(select_source(srcset, None, 1280.0, 1.0), Some("small.png"));
        assert_eq!(select_source(srcset, None, 1280.0, 1.5), Some("big.png"));
        assert_eq!(select_source(srcset, None, 1280.0, 4.0), Some("huge.png"));
        assert_eq!(select_source("  ", None, 1280.0, 1.0), None);
    }
}
