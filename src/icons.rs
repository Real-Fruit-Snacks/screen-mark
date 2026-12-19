//! Screen Mark uses one local sprite for the capture overlay and the web demo.
//! Render each size and theme on first use, then reuse the raster.
use std::collections::HashMap;

const TOOLS: &str = include_str!("../docs/assets/tools.svg");

fn get_svg(name: &str) -> Option<String> {
    let prefix = format!(r#"<symbol id="i-{name}" "#);
    let (_, rest) = TOOLS.split_once(&prefix)?;
    let (body, _) = rest.split_once("</symbol>")?;
    Some(format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" {body}</svg>"#
    ))
}

/// A small product identifier for app-owned chrome. Never draw it into saved pixels.
pub fn draw_mark(dst: &mut tiny_skia::Pixmap, x: f32, y: f32, size: f32) {
    use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};
    static MARK: std::sync::LazyLock<Pixmap> = std::sync::LazyLock::new(|| {
        Pixmap::decode_png(include_bytes!("../docs/favicon-48.png")).expect("embedded product icon")
    });
    let paint = PixmapPaint {
        quality: FilterQuality::Bilinear,
        ..Default::default()
    };
    let scale = size / MARK.width() as f32;
    dst.draw_pixmap(
        0,
        0,
        MARK.as_ref(),
        &paint,
        Transform::from_row(scale, 0., 0., scale, x.round(), y.round()),
        None,
    );
}

/// Dark ink exceeds 4.5:1 on each of the five fixed annotation colours.
/// Leave a shape cue even when the swatch and its surrounding frame look alike.
pub fn mark_swatch(dst: &mut tiny_skia::Pixmap, cx: f32, cy: f32) {
    use tiny_skia::{Paint, PathBuilder, Stroke, Transform};
    let mut tick = PathBuilder::new();
    tick.move_to(cx - 5., cy);
    tick.line_to(cx - 1., cy + 4.);
    tick.line_to(cx + 6., cy - 4.);
    if let Some(path) = tick.finish() {
        let mut paint = Paint::default();
        paint.set_color_rgba8(5, 5, 7, 255);
        paint.anti_alias = true;
        let stroke = Stroke {
            width: 2.,
            ..Stroke::default()
        };
        dst.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

/// Render an SVG string to a tiny_skia::Pixmap at the given size and color.
fn render_icon_svg(svg_data: &str, size: u32, color: &str) -> Option<tiny_skia::Pixmap> {
    let colored_svg = svg_data.replace("currentColor", color);

    let options = resvg::usvg::Options::default();
    let tree = resvg::usvg::Tree::from_str(&colored_svg, &options).ok()?;

    let mut pixmap = tiny_skia::Pixmap::new(size, size)?;
    let scale = size as f32 / 24.0;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );

    Some(pixmap)
}

/// Cache for rendered icon pixmaps, keyed by (name_color, size).
#[derive(Default)]
pub struct IconCache {
    icons: HashMap<(String, u32), tiny_skia::Pixmap>,
}

impl IconCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Get a cached icon or render it on first access.
    pub fn get_or_render(
        &mut self,
        name: &str,
        size: u32,
        color: &str,
    ) -> Option<&tiny_skia::Pixmap> {
        use std::collections::hash_map::Entry;
        let key = (format!("{}_{}", name, color), size);
        match self.icons.entry(key) {
            Entry::Occupied(e) => Some(e.into_mut()),
            Entry::Vacant(e) => {
                let svg_data = get_svg(name)?;
                let pixmap = render_icon_svg(&svg_data, size, color)?;
                Some(e.insert(pixmap))
            }
        }
    }
}

/// Alpha-blend `src` pixmap onto `dst` pixmap at the given offset.
pub fn blend_pixmap(
    dst: &mut tiny_skia::Pixmap,
    src: &tiny_skia::Pixmap,
    offset_x: i32,
    offset_y: i32,
) {
    let dst_w = dst.width() as i32;
    let dst_h = dst.height() as i32;
    let src_w = src.width() as i32;
    let src_h = src.height() as i32;

    let dst_data = dst.data_mut();
    let src_data = src.data();

    for sy in 0..src_h {
        let dy = offset_y + sy;
        if dy < 0 || dy >= dst_h {
            continue;
        }
        for sx in 0..src_w {
            let dx = offset_x + sx;
            if dx < 0 || dx >= dst_w {
                continue;
            }

            let si = ((sy * src_w + sx) * 4) as usize;
            let di = ((dy * dst_w + dx) * 4) as usize;

            let sa = src_data[si + 3] as u32;
            if sa == 0 {
                continue;
            }
            if sa == 255 {
                dst_data[di..di + 4].copy_from_slice(&src_data[si..si + 4]);
                continue;
            }

            // Standard alpha compositing (src is premultiplied from resvg).
            // +127 rounds to nearest instead of truncating toward darker.
            let inv_sa = 255 - sa;
            for c in 0..3 {
                let s = src_data[si + c] as u32;
                let d = dst_data[di + c] as u32;
                dst_data[di + c] = (s + (d * inv_sa + 127) / 255).min(255) as u8;
            }
            let da = dst_data[di + 3] as u32;
            dst_data[di + 3] = (sa + (da * inv_sa + 127) / 255).min(255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_tool_symbols_draw_at_toolbar_sizes() {
        let names: Vec<_> = TOOLS
            .split("id=\"i-")
            .skip(1)
            .map(|s| s.split('"').next().unwrap())
            .collect();
        assert_eq!(names.len(), 25);
        for name in names {
            for size in [16, 20, 24] {
                let icon = render_icon_svg(&get_svg(name).unwrap(), size, "#F4F5F8").unwrap();
                assert!(
                    icon.pixels().iter().any(|p| p.alpha() > 128),
                    "{name} at {size}"
                );
            }
        }
    }
}
