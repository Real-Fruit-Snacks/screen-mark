# Screen Mark design and release checks

## Product identity

Use the capture frame and Beacon Orange arrow in `docs/icon.svg` on the tray, in desktop windows, in notifications and on the web. Keep `screen-mark` as the executable, package, configuration folder and window identifier. Use Screen Mark in page headings and app chrome.

Use the v3.3 Afterglow and Alpine Day stills in the website introduction. The frame encloses the sun and the arrow points into the selection. Keep the text and downloads on a solid surface. On small screens the artwork sits below the links. The demo keeps its opening scene while the theme changes so marks stay on the same image. Never put example artwork over a desktop capture.

## App and website

- `src/theme.rs` holds native colours for dark and light modes. Keep them aligned with `docs/rfs.css`. The default is dark. The five drawing colours remain the same across themes.
- `docs/assets/tools.svg` supplies both the native and web toolbars. Use a 24-unit view box, square ends, miter joins and a 1.75-unit stroke. Each symbol has an `i-` prefix. The app embeds the sprite at build time.
- `src/overlay/toolbar.rs` positions buttons and resolves the configured shortcuts. Painting, input and accessibility must agree on each button’s rectangle at the edges of a display.
- `docs/script.js` draws on a bundled landscape. It keeps the crop guide, cursor and pending edits out of the exported PNG. Region selects the export bounds in the sample. The desktop Select tool also moves existing annotations.
- Static HTML carries every download and documentation link. The demo runs entirely in the browser. Fonts, scripts and artwork ship with the page.

## Reproduce the assets

Use the v3.3.2 sources of `Real-Fruit-Snacks/rfs-brand` next to this repository. Install its generator requirements and the dependencies in `docs/art/requirements.txt`. Run the following from the Screen Mark repository root.

```sh
cargo run --locked --example generate_icon
python ../rfs-brand/tools/make-cover.py docs/assets/cover.toml
python docs/art/make-panel.py
cargo run --locked --example render_theme
```

The two cover drawings in `docs/assets/cover-art*.svg` use three Afterglow geese against the sun. Keep their beaks pointing along the flight path, clear of the balloon, frame and sun stripes. Check both endpoints and a frame in between at 400 px wide.

The README pairs the SVG covers with still PNGs for reduced motion. The website and GitHub preview use `social-dark.png`. Keep the light social export local. The usage guide has its own animated and still SVGs. Copy the two landscape WebPs from the brand kit into `docs/assets/` without resampling.

Run `python .github/scripts/package-guides.py` before packaging. It copies the README and three guides to `release/`, removes the website illustrations and checks the local links. All three downloads use the same guides.

## Before a release

1. Run the [contributor checks](../CONTRIBUTING.md#before-you-open-a-pr). Inspect the test snapshots in `target/` and the two `theme-*.png` overlays. Check Settings, History, notifications and the toolbar in both themes. Verify window, tray and installer icons.
2. Try the website with keyboard and pointer input. Check tool shortcuts, crop, labels, undo, redo and download. Test narrow screens, dark and light themes and reduced motion.
3. Check the package version, changelog, project links, page metadata and README together. Verify all three download filenames against the release workflow.
4. From the repository root, run `python ../rfs-brand/skills/rfs-brand/scripts/verify-brand.py --repo .`. Verify the release archive checksums and signed update manifest before publication.
