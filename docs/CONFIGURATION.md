# screen-mark Configuration & Architecture

Written on first run to `%APPDATA%\screen-mark\config.toml` (Windows) or `~/.config/screen-mark/config.toml` (Linux). Every key is optional; missing keys take the defaults below. Set `SCREEN_MARK_HOME` to keep the config and history in one folder of your choosing instead (portable use; the test suite uses it too).

## `config.toml`

```toml
[general]
default_color = "blue"        # red | blue | green | yellow | mauve | "#rrggbb"
default_thickness = 3.0
save_directory = ""           # where captures go; empty means Pictures/screen-mark
ask_where_to_save = true      # Ctrl+S opens a PNG/JPEG/WebP dialog; false saves straight to the folder
                              # (left unset, it asks only while save_directory is empty)
copy_also_saves = false       # every copy also writes a PNG to save_directory
finish_on_release = false     # copy as soon as a region is drawn, no markup toolbar
magnifier = true              # magnified pixels beside the pointer while placing a region
screenshot_area = "monitor"   # monitor (under the mouse) | all
notifications = "toast"       # toast | system | off; errors always show
imgur_client_id = ""          # or SCREEN_MARK_IMGUR_CLIENT_ID in the environment
history_enabled = true
theme = "dark"                # dark | light
shape_style = "outline"       # outline | dashed | filled; D switches while marking up
file_name = "screen-mark_{date}_{time}"  # see USAGE.md#file-names
sign_saved_captures = false   # sign the PNG, WebP and BMP files you save; every signed file carries
                              # this computer's public key, so they can be linked. See SIGNING.md
check_for_secrets = true      # before Copy, Save, Pin, Upload or Send in the overlay, read the capture
                              # and warn about keys, tokens, passwords, card numbers and email addresses.
                              # See USAGE.md#checking-for-secrets
record_ui_elements = false    # Windows only: at each region or window capture, read the UI elements of the
                              # window under the pointer and the one in front, and keep the ones your marks
                              # point at, names included, in History on this computer only, so Retake with
                              # marks can move the marks with them. See USAGE.md#recording-ui-elements

[hotkey]                      # global; "" leaves one unbound
region = "Ctrl+Shift+S"       # was `capture` in 2.0; that name still works
screenshot = "Ctrl+PrintScreen"
last_region = "Shift+PrintScreen"  # the last region's area again, saved and copied
scroll_capture = ""           # open the overlay to draw a scrolling capture's area; unbound at first
scroll_finish = "Ctrl+Alt+Enter"   # only while a scrolling capture runs: finish it
scroll_cancel = "Ctrl+Alt+Esc"     # only while a scrolling capture runs: throw it away

[keys]                        # while marking up
copy = "Ctrl+C"
save = "Ctrl+S"
undo = "Ctrl+Z"
redo = "Ctrl+Shift+Z"
select_all = "Ctrl+A"
pin = ""
ocr = ""
upload = ""
send = ""                     # runs [send] command
scroll = "PageDown"           # scrolling capture of the selection
zoom_fit = "Ctrl+0"           # marking up an image: show all of it
zoom_100 = "Ctrl+1"           # marking up an image: one image pixel to a screen pixel
style = "d"                   # outline / dashed / filled; one key, like a tool

[shortcuts]                   # one key per tool; defaults are in USAGE.md#annotation-tools
select = "v"

[toolbar]                     # hide tools you never use
measurement = false

[updates]
auto_check = false            # look for a new release after starting and once a day; never installs by itself
url = ""                      # where releases are, when not GitHub: a web folder or a folder path
proxy = ""                    # empty: HTTPS_PROXY / NO_PROXY, then Windows' proxy setting; or "http://host:port", or "none"

[send]
command = ""                  # empty: no Send button. See USAGE.md#send
name = ""
```

## Logs

The log is `%LocalAppData%\screen-mark\screen-mark.log` (Windows), `~/.local/share/screen-mark/screen-mark.log` (Linux), or `screen-mark.log` in `SCREEN_MARK_HOME`. When a capture can't start, the popup says why and a click on it shows the file. It holds messages and file paths, never image data, text OCR read, what the check for secrets matched (only how many and what kind) or the names of recorded UI elements (only how many), starts afresh at 1 MB, and keeps the one before as `.old`. `RUST_LOG=debug` makes it say more.

## Secret Check Notice

With no OCR engine to check captures with, the overlay says so once and notes that in `secret-check-notice.txt`, in the same folder as the log (or `SCREEN_MARK_HOME`). Delete the file to be told again. It holds no capture data.

## Signing Key

With `sign_saved_captures` on, the first signed save makes a key: `signing-key.pk8` in `%LocalAppData%\screen-mark` (Windows), `~/.local/share/screen-mark` (Linux) or `SCREEN_MARK_HOME`, readable by your account only and never in a roaming profile. Keys marked as known with `screen-mark verify --trust` are listed in `trusted-keys.txt` beside it. Move the key away to start a new one. See [SIGNING.md](SIGNING.md).

## Source Layout

- `src/capture/` — one capture backend per platform (Windows, X11, Wayland portal).
- `src/window_detect.rs`, `src/covered_window.rs` — window capture: the windows on screen, and a covered window taken from its own picture (`src/capture/window_frame.rs`, Windows.Graphics.Capture).
- `src/tools/` — one file per annotation tool.
- `src/overlay/` — selection UI, rendering, and keyboard/mouse input (`input.rs`); `hold.rs` holds an output back while the capture is checked for secrets.
- `src/state.rs` — annotation command stack that undo and redo replay.
- `src/ocr/` — OCR with word positions: the Windows engine, Tesseract on Linux, and reading big images in tiles.
- `src/scan.rs` — finds keys, tokens, passwords, card numbers and email addresses in OCR's words.
- `src/update/` — Ed25519-signed release updater.
- `src/signing.rs` — signed captures and `screen-mark verify`; the format is in [SIGNING.md](SIGNING.md).
- `src/anchors.rs`, `src/walker.rs` — UI elements recorded with a capture: the walk on a UI Automation thread of its own (`src/uia.rs`, which also scrolls other apps), and which element each mark points at.
- `src/scroll_session.rs` — a scrolling capture: grabbing, automatic scrolling and where its windows go, with `stitch.rs` (lining frames up), `scroll_input.rs` (scrolling other apps), `scroll_frame.rs` (the frame and controls) and `scrolling_app.rs` (the app's side).
- `docs/` — the [project website](https://real-fruit-snacks.github.io/screen-mark/), deployed by `pages.yml` on every push to `main` (`.gitlab-ci.yml` mirrors it for air-gapped hosting).
