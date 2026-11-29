//! Generate the screen-mark Cyclorama Dawn [dwg] rfs-06 product icon (centered 44x44u
//! mitered capture brackets + Beacon Orange arrow on rising Steel -> Beacon horizon wash)
//! using resvg. Run: cargo run --example generate_icon
//!
//! Palette: Real-Fruit-Snacks/rfs-brand.

fn emblem_svg(small: bool) -> String {
    let wash_op = if small { "0.86" } else { "0.78" };
    let frame_stroke = if small {
        "#3B3E4A"
    } else {
        "rgba(255,255,255,0.22)"
    };
    let bw = if small { 4.2 } else { 3.8 };
    let aw = if small { 5.2 } else { 4.8 };
    let arrow_col = if small { "#FF9254" } else { "#F06E2B" };
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" width="64" height="64">
  <defs>
    <linearGradient id="cyc-h" x1="0%" y1="0%" x2="100%" y2="0%">
      <stop offset="0%" stop-color="#133954"/>
      <stop offset="44%" stop-color="#1F547A"/>
      <stop offset="76%" stop-color="#CC5016"/>
      <stop offset="100%" stop-color="#F06E2B"/>
    </linearGradient>
    <linearGradient id="cyc-f" x1="0%" y1="0%" x2="0%" y2="100%">
      <stop offset="0%" stop-color="#FFFFFF" stop-opacity="0"/>
      <stop offset="42%" stop-color="#FFFFFF" stop-opacity="0.07"/>
      <stop offset="76%" stop-color="#FFFFFF" stop-opacity="0.54"/>
      <stop offset="100%" stop-color="#FFFFFF" stop-opacity="0.96"/>
    </linearGradient>
    <mask id="cyc-m" maskContentUnits="objectBoundingBox">
      <rect width="1" height="1" fill="url(#cyc-f)"/>
    </mask>
  </defs>
  <rect width="64" height="64" rx="14" fill="#050507"/>
  <rect width="64" height="64" rx="14" fill="url(#cyc-h)" opacity="{wash_op}" mask="url(#cyc-m)"/>
  <rect x="0.75" y="0.75" width="62.5" height="62.5" rx="13.25" fill="none" stroke="{frame_stroke}" stroke-width="1.25"/>
  <g fill="none" stroke="#F4F5F8" stroke-width="{bw}" stroke-linecap="square" stroke-linejoin="miter">
    <path d="M11.5 22 V11.5 H22"/>
    <path d="M42 11.5 H52.5 V22"/>
    <path d="M11.5 42 V52.5 H22"/>
    <path d="M42 52.5 H52.5 V42"/>
  </g>
  <line x1="21.0" y1="43.0" x2="38.5" y2="25.5" stroke="{arrow_col}" stroke-width="{aw}" stroke-linecap="square"/>
  <polygon points="45.0,19.0 30.5,22.0 42.0,33.5" fill="{arrow_col}"/>
</svg>"##
    )
}

fn render_png(size: u32, path: &str) {
    let svg = emblem_svg(size <= 32);
    let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default())
        .expect("valid emblem SVG");
    let mut pixmap = tiny_skia::Pixmap::new(size, size).expect("non-zero icon size");
    let scale = size as f32 / 64.0;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    pixmap.save_png(path).expect("save PNG");
}

fn main() {
    render_png(256, "assets/icon.png");
    render_png(256, "docs/icon_256.png");
    println!("Icons generated.");
}
