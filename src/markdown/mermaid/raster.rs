//! Rasterize the local Form renderer's static SVG, not arbitrary Markdown images.

use std::sync::{Arc, LazyLock};

use gpui::RenderImage;
use resvg::{tiny_skia, usvg};

const MAX_EDGE: u32 = 1800;
const MAX_PIXELS: u32 = 1_500_000; // At most 6 MB of BGRA per diagram.

// Override presentation attributes, never rewrite the SVG string: a label
// can itself contain a color name or text that looks like an attribute.
const DARK: &str = r##"
    svg > rect { fill: #101216; }
    polyline { stroke: #acbdd1; }
    marker path { fill: #acbdd1; }
    rect[fill="#edf5ff"] { fill: #17283d; stroke: #81aee0; }
    rect[fill="#dcf7f0"], circle { fill: #112f2c; stroke: #5dc7b7; }
    polygon { fill: #3a2c16; stroke: #e3b96f; }
    g > rect[fill="#fff"] { fill: #101216; stroke: #425168; }
    text { fill: #edf2f9; }
"##;

static FONTS: LazyLock<Arc<usvg::fontdb::Database>> = LazyLock::new(|| {
    // Form's family list ends in `monospace`. Match its 500/600 weights using
    // only the app's embedded faces, shared across diagrams without copying.
    let mut db = usvg::fontdb::Database::new();
    db.set_monospace_family(crate::theme::FONT);
    for face in [
        include_bytes!("../../../assets/fonts/JetBrainsMono-Medium.ttf").as_slice(),
        include_bytes!("../../../assets/fonts/JetBrainsMono-Bold.ttf").as_slice(),
    ] {
        db.load_font_source(usvg::fontdb::Source::Binary(Arc::new(face)));
    }
    Arc::new(db)
});

fn parse(svg: &[u8], dark: bool) -> Option<usvg::Tree> {
    // Parse plain XML only (no SVGZ or DTDs) and keep the vocabulary limited
    // to Form's shapes, text and local arrowhead markers.
    const ELEMENTS: &[&str] = &[
        "svg", "defs", "marker", "path", "g", "rect", "circle", "polygon", "polyline", "text",
    ];
    if svg.len() > 65_536 {
        return None;
    }
    let xml = usvg::roxmltree::Document::parse(std::str::from_utf8(svg).ok()?).ok()?;
    for node in xml.descendants().filter(|node| node.is_element()) {
        if !ELEMENTS.contains(&node.tag_name().name()) {
            return None;
        }
    }
    let options = usvg::Options {
        font_family: crate::theme::FONT.into(),
        fontdb: FONTS.clone(),
        style_sheet: dark.then(|| DARK.to_owned()),
        // By default usvg will try to open local paths even with no resources_dir.
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    usvg::Tree::from_xmltree(&xml, &options).ok()
}

pub(super) fn raster(svg: &[u8], dark: bool) -> Option<RenderImage> {
    let tree = parse(svg, dark)?;
    let size = tree.size();
    let (w, h) = (size.width(), size.height());
    // Target 3x for phone displays. Use a single scale for both axes and
    // round the allocation down so neither limit can be exceeded.
    let scale = 3.0_f32
        .min(MAX_EDGE as f32 / w.max(h))
        .min((MAX_PIXELS as f32 / (w * h)).sqrt());
    let (width, height) = ((w * scale) as u32, (h * scale) as u32);
    let mut pixmap = tiny_skia::Pixmap::new(width, height)?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );

    // Reuse the pixmap allocation. tiny-skia gives premultiplied RGBA, while
    // GPUI sprites use straight BGRA. Form's white paper is normally opaque.
    let mut bytes = pixmap.take();
    for pixel in bytes.chunks_exact_mut(4) {
        pixel.swap(0, 2);
        let alpha = u16::from(pixel[3]);
        if (1..255).contains(&alpha) {
            for c in &mut pixel[..3] {
                *c = ((u16::from(*c) * 255 + alpha / 2) / alpha) as u8;
            }
        }
    }
    let image = image::RgbaImage::from_raw(width, height, bytes)?;
    Some(RenderImage::new(vec![image::Frame::new(image)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_node_and_edge_labels_have_visible_ink() {
        let source = r#"graph LR; A["x < y & z"] -->|"a > b & c"| B("It's [OK]!")"#;
        let svg = form_mermaid::render(source).unwrap();
        let image = raster(&svg, false).unwrap();
        let bytes = image.as_bytes(0).unwrap();
        // Only text uses these two ink colors, so a successful parse with
        // missing glyphs must fail even when the boxes and lines render.
        for ink in [[0x4e, 0x32, 0x18, 255], [0x78, 0x59, 0x40, 255]] {
            let pixels = bytes.chunks_exact(4).filter(|p| *p == ink).count();
            assert!(pixels > 100, "only {pixels} label pixels of {ink:?}");
        }
    }

    #[test]
    fn dark_paint_preserves_geometry_and_draws_every_shape_and_label() {
        let svg = form_mermaid::render("graph TB; A(Box) --> B{Next?} -->|OK| C[End]").unwrap();
        let dark = raster(&svg, true).unwrap();
        assert_eq!(dark.size(0), raster(&svg, false).unwrap().size(0));
        let pixels = dark.as_bytes(0).unwrap();
        for color in [0x101216, 0x17283d, 0x112f2c, 0x3a2c16, 0xedf2f9, 0xacbdd1] {
            let bgra = (color | 0xff00_0000u32).to_le_bytes();
            assert!(
                pixels.chunks_exact(4).any(|p| p == bgra),
                "missing {color:x}"
            );
        }
    }

    #[test]
    fn gpui_pixels_are_straight_bgra() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2">
            <rect width="2" height="2" fill="#ff0000" fill-opacity="0.5"/>
        </svg>"##;
        let image = raster(svg, false).unwrap();
        let pixel = &image.as_bytes(0).unwrap()[..4];
        assert_eq!(&pixel[..3], &[0, 0, 255]);
        assert!((127..=128).contains(&pixel[3]));
    }

    #[test]
    fn large_diagrams_fit_both_limits_without_stretching() {
        for (w, h) in [(36000, 12000), (12000, 36000), (36000, 36000)] {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}">
                <rect width="100%" height="100%"/>
            </svg>"#
            );
            let image = raster(svg.as_bytes(), false).unwrap();
            let size = image.size(0);
            let (width, height) = (u32::from(size.width), u32::from(size.height));
            assert!(width.max(height) <= MAX_EDGE);
            assert!(width * height <= MAX_PIXELS);
            assert_eq!(width * h, height * w);
            assert!(width.max(height) >= 1200);
            assert_eq!(
                image.as_bytes(0).unwrap().len(),
                (4 * width * height) as usize
            );
        }
    }

    #[test]
    fn rejects_non_form_input_and_image_resources() {
        assert!(raster(b"not an SVG", false).is_none());
        assert!(
            raster(
                br#"<svg xmlns="http://www.w3.org/2000/svg"><image href="logo.svg"/></svg>"#,
                false
            )
            .is_none()
        );
    }
}
