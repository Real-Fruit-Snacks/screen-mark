# Screen Mark usage guide

Complete CLI commands, annotation tools, workflow details, updater verification, offline/air-gapped instructions, tested environments, and known issues for `screen-mark`. See [CONFIGURATION.md](CONFIGURATION.md) for all `config.toml` keys.

<picture>
  <source media="(prefers-reduced-motion: reduce) and (prefers-color-scheme: light)" srcset="assets/panel-light-still.svg">
  <source media="(prefers-reduced-motion: reduce)" srcset="assets/panel-dark-still.svg">
  <source media="(prefers-color-scheme: light)" srcset="assets/panel-light.svg">
  <img src="assets/panel-dark.svg" width="100%" alt="Select a region, mark it with an arrow, a box and a numbered step, then copy it.">
</picture>

## Commands & Hotkeys

| Command | Does |
|---|---|
| `screen-mark` | Starts in the tray. `Ctrl+PrintScreen` saves a PNG of the monitor under the mouse and copies it, in one press. `Ctrl+Shift+S` opens the capture overlay. `Shift+PrintScreen` captures the last region again |
| `screen-mark capture --clipboard` | Captures the full screen to the clipboard, no UI |
| `screen-mark capture --save out.png` | Captures the full screen to a file, no UI |
| `screen-mark capture --delay 5` | Counts down five seconds on screen, then opens the overlay; with a flag above, captures instead |
| `screen-mark capture --scroll` | Opens the overlay to draw an area, then stitches it into one tall image as it scrolls (see [Scrolling Capture](#scrolling-capture)). `--auto` scrolls it for you. The image opens in the editor; with `--clipboard` or `--save out.png` it goes there instead, and a cancelled capture then exits with 1. `--delay` counts down before the screen is frozen to draw the area |
| `screen-mark edit photo.png` | Opens an image file to mark up; with no file, the image on the clipboard |
| `screen-mark install` / `uninstall` | Copies the exe to AppData with a Start Menu entry and PATH; the portable exe asks before doing this |
| `screen-mark update` | Looks for a newer release and installs it; `--check` only looks. See [Updating](#updating) |
| `screen-mark verify shot.png` | Checks a saved capture's signature: unsigned, signature invalid, or valid from an unknown key or a key you marked as known. `--trust <fingerprint>` marks a key as known. See [Signed Captures](#signed-captures) |
| `screen-mark reshoot shots\` | Takes every capture recorded in the folder again, puts its marks back and writes it over its image, leaving for a person any that could show something private. `--ci` exits with a code when one isn't taken again. Windows only. See [Retake with Marks and Reshoot](#retake-with-marks-and-reshoot) |

The one-press screenshot saves to `Pictures\screen-mark` (or the folder you pick in Settings › Capture) under a timestamped name that never overwrites, then puts the same image on the clipboard. `Shift+PrintScreen` does the same for the area of the last region you captured, so a window or a chart you capture every day is one key; screen-mark remembers that area across restarts. A small popup in the corner says what happened; click it to open the folder with the file selected. Settings › Capture can switch the popup to system notifications or turn it off; errors always show.

In the overlay: drag for a region, click for a window, `Escape` cancels. `Enter` or `Ctrl+C` copies the selection with annotations, `Ctrl+S` saves, `Ctrl+Z` / `Ctrl+Shift+Z` undo and redo, scroll wheel changes tool size (marking up an image, `Ctrl` + wheel zooms; see [Marking Up an Existing Image](#marking-up-an-existing-image)). From the toolbar: pin the capture as an always-on-top window, upload it anonymously to Imgur (needs your own client ID, see [Configuration](CONFIGURATION.md)), read its text and copy it (see [OCR](#ocr)), or hand it to a command of your own (see [Send](#send)). Two switches in Settings › Capture change the region flow: *Save a file every time I copy* writes a PNG alongside each copy, and *Copy as soon as a region is drawn* skips the markup toolbar so drag-and-release is the whole job. Before a capture leaves the overlay it is checked for keys, passwords and other secrets; see [Checking for Secrets](#checking-for-secrets).

A window that another window covers in part is captured from the window itself on Windows 10 version 2004 and later, so the picture is the whole window and not what was in front of it. That picture is taken when you click, through Windows' own window capture, and holds the window alone: its menus and tooltips are separate windows and are left out, its title bar has the look of a window that isn't active, and the pointer isn't in it. While it is taken the pointer shows it is busy and clicks and keys wait, usually for a tenth of a second or less. A window that nothing covers, or that only its own open menu, tooltip or drop-down list covers, is taken from the frozen screen as before, menu and all. Windows 10 draws a yellow border around a window while it is being captured; Windows 11 is asked to leave it off. If the window blocks capture (some password managers and video players do), has closed or been minimized since, changed size, or sends no picture within half a second, the frozen screen is used instead, with whatever covered the window, and a note in the overlay says why. The overlay then stays open, even with *Copy as soon as a region is drawn* on, so you see what you would get before you copy it. On Linux, and on Windows before 10 version 2004, every window comes from the frozen screen.

For pixel-exact work a magnifier follows the pointer while you place the region, and the arrow keys move the pointer one pixel at a time (ten with `Shift`). Once a region exists the arrows move it and `Ctrl`+arrows resize it; with an annotation selected they move that instead. Hold `Shift` while dragging for a square region, squares, circles, and lines at 15° steps.

## Annotation Tools

Fifteen annotation tools, one key each:

| Key | Tool | Key | Tool |
|---|---|---|---|
| `V` | Select / move | `H` | Highlight (multiply blend) |
| `A` | Arrow | `F` | Spotlight |
| `R` | Rectangle | `T` | Text (`Shift+Enter` new line, `Ctrl+V` pastes) |
| `C` | Circle | `B` | Pixelate |
| `O` | Rounded rectangle | `N` | Step marker, auto-numbered |
| `L` | Line | `I` | Eyedropper |
| `P` | Pencil | `M` | Measurement |
| `X` | Redact (solid box) | | |

Rectangles, circles, rounded rectangles, lines and arrows can be drawn as an outline, dashed, or filled (lines and arrows have no filled kind). `D` or the style button next to the colours switches between them; with a shape selected, it changes that shape. `shape_style` in the config picks the style each capture starts with.

Redact is the one for passwords and addresses: Pixelate keeps an average of what is under it, Redact keeps nothing, in History too (see below). OCR reads the capture with Redact boxes applied, so it never copies text a box covers. While typing text, `Enter` finishes, the arrow keys, `Home` and `End` move the caret, and a click anywhere else finishes the text and carries on. Characters the built-in font lacks (Chinese, Japanese, Korean and so on) are drawn with a font from the system.

Every key above is rebindable in Settings › Keys: click a binding, press the new combination. `Esc` cancels, `Backspace` leaves it unbound. Settings refuses a combination another binding already uses, one Windows keeps for itself (`Alt+Tab`, `Win+L`, ...), or a global hotkey another app has registered, and says which. A global hotkey with a single modifier (`Alt+S`) or a bare F-key is allowed, with a note that other apps won't see it while screen-mark runs. Pin, upload, OCR and Send start unbound and can be given keys there too. Zoom to fit and Zoom to 100% (see [Marking Up an Existing Image](#marking-up-an-existing-image)) start on `Ctrl+0` and `Ctrl+1`, unless a config from an earlier version already uses those keys for something else; then they start unbound.

Settings and History work without a mouse: `Tab` or the arrow keys move between controls, `Enter` or `Space` presses one, `Ctrl+Tab` changes tab, `Ctrl+Enter` saves. On Windows both windows are described to screen readers.

Dark and light modes, switched in Settings › General or with `theme` in the config file. Five annotation color presets (red, blue, green, yellow, mauve) or any `#rrggbb`.

## Marking Up an Existing Image

*Mark up an image...* in the tray menu opens a PNG, JPEG, WebP or BMP file in the same editor, and *Mark up the clipboard image* takes whatever image was copied last. `screen-mark edit photo.png` does the first from a terminal, and `screen-mark edit` the second. *Mark up* in History opens a capture the same way. The image opens in the middle of the screen, selected; shrink the selection to crop it. Save suggests `photo (marked up).png`, so the original isn't overwritten by accident.

The image keeps its own size: one bigger than the screen is shown smaller to fit, and copied, saved, pinned, uploaded, sent and kept in History at full size all the same. To work on it close up:

| Key | Action |
|-----|--------|
| `Ctrl` + scroll wheel | Zoom in or out, about the pointer (from 1/16 to 16 times) |
| `Space` + drag, or middle-button drag | Move the image about |
| `Ctrl+0` | Zoom to fit: the whole image, as it opened |
| `Ctrl+1` | Zoom to 100%: one image pixel to a screen pixel |

The scroll wheel without `Ctrl` still changes the tool size, and while text is being typed `Space` types a space. Marks, the selection and the arrow keys work in the image's own pixels at any zoom: an arrow key moves a mark or the selection one image pixel, and the selection's size, the magnifier and the measurement tool give image pixels. `Ctrl+0` and `Ctrl+1` can be rebound in Settings › Keys. A capture of the screen is always shown as it is, so none of this applies there.

## Scrolling Capture

Scrolling capture grabs one area of the screen again and again while what is in it scrolls, and stitches the frames into one tall image: a long chat, a log, a document, a web page longer than the window. It needs Windows or an X11 session; Wayland doesn't let one app scroll another or watch the screen, so there it isn't offered.

To start one, draw the part of the window that scrolls in the capture overlay (below the window's toolbar and above anything fixed at its bottom), then press the *Scrolling capture* button or `PageDown`. *Scrolling capture* in the tray menu opens the overlay for this: letting go of the drag starts it, and so does `Enter` after `Ctrl+A`. A global hotkey for the same is unbound until you set one in Settings › Keys. Marks don't carry into a scrolling capture: it won't start while the overlay has any. Undo them, and mark up the stitched image instead.

While it runs, a thin frame shows the area and a bar of controls beside it shows how tall the image is so far. Neither is ever inside the area, so neither ends up in the picture, and neither takes the focus from the app you scroll. On Windows 10 version 2004 and later both are also kept out of every screen grab, so one that Windows moves over the area still can't show; screen sharing and other screenshot tools don't show them either. The capture overlay is kept out of grabs the same way while it fades away at the start. When nothing on screen is outside the area (a whole monitor with no other beside it, or `Ctrl+A`), the area is made smaller by the frame's width (3 pixels at 100% scale) on each side and by the controls' height at the top or the bottom, whichever leaves more, and the controls say so. Popups wait until the capture is over. Screen readers on Windows hear the mode, the height (at most every five seconds while only that changes) and how to finish, and can press the buttons.

There are two ways to scroll:

- **By hand**, the way it starts. Scroll with the wheel, the scrollbar or the keyboard, at any pace: frames are taken about fifteen times a second, and stopping to read is fine. Only scrolling down adds to the image. Scroll by less than the area shows at once; if a frame can't be lined up, the controls say so and scrolling back up a little picks it up again. Five minutes with nothing moving ends the capture, with what it has.
- **Automatic**: *Auto-scroll* on the controls, or `capture --scroll --auto`. Screen Mark scrolls a step at a time, waits for each step to finish drawing, and stops at the end of the content. It uses UI Automation where the app offers it (many Windows lists and editors) and the mouse wheel elsewhere (browsers, Electron apps, X11): the wheel goes where the pointer is, so the pointer jumps into the area for each step and back. Moving the mouse, holding a button, another window coming up over the area, or a step that moves too far to line up hands the scrolling back to you, and the controls say why. *Scroll myself* stops it. Windows sends the wheel to the window under the pointer only while *Scroll inactive windows when I hover over them* is on in its mouse settings; with it off, click into the window first.

*Finish*, or `Ctrl+Alt+Enter` in any app, ends the capture; *Cancel* or `Ctrl+Alt+Esc` throws it away. Pressing the scrolling capture hotkey again finishes too. Those two keys are only registered while a capture runs and can be changed in Settings › Keys; if one can't be registered (another app has it), the controls say so and the buttons still work. The stitched image opens in the editor at its own size, with a line saying how big it is and, if it stopped short, why. From there it is copied, saved, signed, kept in History and redacted like any other capture.

Limits:

- The image keeps to the size Screen Mark handles (see [Saving and Big Images](#saving-and-big-images)): at most 65,535 pixels tall and 134 million pixels in all, 512 MB in memory, held twice for a moment when it ends. An area 3,840 pixels wide stops at 34,952. The capture ends by itself at the limit and keeps what it has.
- The area must be at least 32 × 64 pixels.
- A window's own sticky header and footer (rows that stay put while the rest scrolls) appear once, at the top and the bottom.
- Many lists, File Explorer's among them, light up the line under the pointer, and the pointer stays over the list while you scroll it. The lit line is taken from a frame that shows it unlit, and moving the pointer over the list without scrolling adds nothing. It stays lit only where no frame shows it otherwise: at the very top when the pointer was over it as the capture started, and at the bottom, as it was on screen when the capture ended.

What doesn't work:

- Content that scrolls by a fraction of a pixel, as smooth scrolling can at some display scales and zoom levels: frames line up to whole rows only, so they may not line up at all.
- An animation or video wider than a few dozen pixels in the area: it changes between frames, which then don't match.
- A blank stretch taller than the area (a gap between sections, an empty page): there is nothing in it to line up with, so frames after it are dropped until something with detail is in view again with what came before.
- Rows that repeat exactly (an empty table): a frame that fits in more than one place is dropped rather than guessed. Lines that only look alike, such as the numbered lines of a log or a list, line up by the numbers or words that differ.

## Whole Web Pages

[Scrolling capture](#scrolling-capture) stitches a long page from the screen. The browsers' own full-page screenshots draw the page in one go instead, which is exact even for pages with animations or blank stretches; take one, then mark it up in the editor:

- Firefox: right-click the page, *Take Screenshot*, *Save full page*, then *Copy*. Run `screen-mark edit` (or *Mark up the clipboard image* in the tray menu) to open it.
- Edge: *Settings and more* (`...`), *Screenshot*, *Capture full page*, then copy it. Open it the same way.
- Chrome: open DevTools (`F12`), press `Ctrl+Shift+P`, run *Capture full size screenshot*. Chrome saves a PNG to Downloads; open it with `screen-mark edit <file>` or *Mark up an image...*.

Firefox and Edge use `Ctrl+Shift+S` for their own screenshot tools, and screen-mark takes that combination for its capture overlay while it runs, so in those browsers it opens screen-mark. Use the browser menus above, or give screen-mark's *Capture a region* another key in Settings › Keys to get the browser shortcut back.

## Saving and Big Images

`Ctrl+S` opens a save dialog unless `ask_where_to_save` is off (see [Configuration](CONFIGURATION.md)). It offers PNG, JPEG and WebP, but only the formats that can hold the capture: WebP holds at most 16,383 pixels a side and JPEG 65,535, so a long capture is offered as PNG and JPEG, or PNG alone. A name typed with an extension that can't hold the image is refused before any file is made, with a message that says why and offers PNG; `screen-mark capture --save` refuses the same way and exits with 1. If writing the file fails anyway (a full disk, a folder you can't write to), the capture isn't lost: with History on it is kept there and the message says so, and with History off the dialog opens again to save it as a PNG. A failed write leaves no empty or broken file behind.

Screen Mark opens images up to 65,535 pixels a side and 134 million pixels in all: 16,384 × 8,192, or a page 2,048 wide and 65,535 tall. Reading one may take at most 512 MB, so a 16-bit image can only be half as big. A file or clipboard image past that is refused with its size, before it is decoded. Screen grabs are not limited: a desktop that big would take five 8K monitors.

## History

The last 20 captures are kept in the History window (tray menu). Click one to copy it again. The buttons along the bottom act on the one clicked last: *Copy*, *Mark up* to open it in the editor again, *Save as...*, *Show in folder*, and *Delete*. A capture copied, saved, pinned, uploaded or sent with annotations on it keeps them, so *Mark up* brings back the arrows and text as they were, to move, restyle or fix, not a flat picture. What a Redact box covers is not kept: the copy History keeps is blacked out under each box, so moving the box later shows black. Annotations drawn before a Redact box and under it, and annotations the selection's edge cuts through, are drawn into the picture and can't be changed again; a Redact box and a Spotlight stay editable. Captures kept by version 2.5.1 and earlier still hold what was under their Redact boxes until they leave History or are deleted. From the keyboard, with a capture focused: `Enter` copies, `E` marks up, `S` saves as, `O` shows it in its folder, `Delete` deletes. While a capture has recorded UI elements, a row above the buttons adds *Retake with marks* (`R`) and *Save with recording...* (`W`); see [Retake with Marks and Reshoot](#retake-with-marks-and-reshoot). History lives in `%LocalAppData%\screen-mark\history` (Windows) or `~/.local/share/screen-mark/history` (Linux), never in a roaming profile; *Keep the last 20 captures in History* in Settings turns it off.

History opens at once and fills in the thumbnails as they are read, off the window's thread. A very tall capture shows its top, as wide as the cell, instead of a sliver of the whole page, and so does the popup after a capture; a file that can't be read shows *Can't show* in its place (and a screen reader hears that it can't be shown). A capture saved as JPEG, WebP or BMP is kept in History as a PNG of the same pixels, not a copy of the file: version 2.5.1 kept the file's bytes under a `.png` name, and History now shows, copies and opens those entries too.

## Retake with Marks and Reshoot

A screenshot in a how-to goes stale when the app changes. With *Record UI elements with my captures* on in Settings › Capture (`record_ui_elements = true` under `[general]`; off by default, and Windows only in 3.0; see [Recording UI Elements](#recording-ui-elements)), a capture kept in History also keeps which UI element each arrow, step number, rectangle, ellipse and highlight points at. *Retake with marks* takes that capture again: it finds the window it came from, brings it to the front if another program's window covers the capture, grabs the screen as it is now, and moves each of those marks to where its element went.

**From History and the tray.** While some capture in History has recorded UI elements, a row above the buttons along the bottom shows *Retake with marks* (`R`), which takes the picked capture again and opens the overlay on it, and *Save with recording...* (`W`), which saves a copy and writes `name.retake.json` beside it for `screen-mark reshoot`. Both are greyed out for a capture without recorded UI elements, and a screen reader hears why. The tray menu has *Retake with marks* too, for the newest capture that has them, and hides it while none has. Both work with the setting off; the new capture then keeps no UI elements of its own.

While screen-mark finds the window, grabs the screen and waits for the window's elements (about two seconds at most), no other capture starts, and the tray item reads *Cancel retake*: click it to drop the retake. `Shift+PrintScreen` still captures the last region you drew.

**How it is found again.** The window is found by its program's file name and window class, never its title: of the windows of that program and class, the one whose corner is where it was, or the only one. If it isn't open, several windows could be it, or the capture would be partly off the screens, screen-mark says so rather than guess. On a monitor with another scale, the region and the marks scale with it. A mark whose element is gone, or matches two elements, stays where it was in the region, and so does every text, pencil, line, measurement and spotlight mark, which point at nothing. A capture with a Redact box keeps no UI elements and no window, since the hidden element's size gives away how long the hidden text was and its program what was hidden: it is taken again from the same place on the screen, with every mark where it was.

**Checking before it leaves.** The retaken capture is held until you have looked. Its Redact and Pixelate boxes are outlined with an amber dashed line: they stayed where they were, and may no longer cover what they should. The first Copy, Save, Pin, Upload, Send or Copy text shows the card the [check for secrets](#checking-for-secrets) uses, saying what to check and naming each mark that stayed where it was, by number, kind and control type. Pressing the same action again lets it go, under the same rules: a new press, not a held key, and not within a moment of the card showing. When the check for secrets finds something too, it is on the same card and the same press lets both go. Upload's own question comes after. Drawing a new region with *Copy as soon as a region is drawn* on asks like Copy instead of copying at once.

**The recording.** `name.retake.json` holds where the capture was on the screen; the program file name, window class and scale of the window it came from; the marks, with the words of any Text mark; and for each element a mark points at, its control type, where it sits among its window's elements, its bounds, and its name and AutomationId. It holds no pixels. It is made from what History keeps, so a mark under a Redact box or cut by the crop is not in it, a capture with a Redact or Pixelate box records no names, and an element the crop cuts through keeps none. Its `holds` list says all this in words. Element names can hold any text the program shows, so read the file before you share the folder.

**`screen-mark reshoot <folder>`** takes every recording in the folder again, in name order, as *Retake with marks* would, and writes each over the image it names, in that file's format. It never writes an image on its own, and leaves it for a person instead, when the image has a Redact or Pixelate box, the check for secrets finds anything, there is no OCR engine to check with, or a window of another program is still over the region after its window was brought to the front: one that stays on top, or any window when Windows doesn't let reshoot bring its window forward. Its images are not signed, and a signature file left beside an image it rewrites is removed. It prints one line per image and per mark not found, then a summary:

```
[ok] login.png: taken again, 3 of 3 marks on their elements
[person] billing.png: it has a Redact or Pixelate box; check where it goes by hand
[not found] settings.png: mark 2 (Arrow on a Button): not found
Took 1 of 3 images again; 1 need a person, 1 couldn't be placed.
```

Marks are named by number, kind and control type, never by an element's name or AutomationId or a window's title, so the output can go in a public CI log. The log gets counts only.

| Exit code | Means |
| --- | --- |
| 0 | The run finished. With `--ci`: every image was taken again |
| 1 | Something couldn't be done: there are no recordings in the folder, a recording can't be read (made by a newer version, or naming an image outside the folder), an image couldn't be written, or this isn't Windows. The other recordings are still taken |
| 2 | With `--ci`: an image was left for a person, and every window and element was found |
| 3 | With `--ci`: a window or a mark's element wasn't found |
| 4 | There is no desktop to take pictures of |

Reshoot takes pictures of the screen, so it needs a signed-in, unlocked desktop. Run as a service (as many self-hosted CI runners are), with the session locked or with nobody signed in, it exits with 4 before taking anything. A Remote Desktop session that is minimized or disconnected stops drawing, so keep its window open, or run the runner in a console session that signs in by itself.

On Linux, Retake with marks and reshoot aren't offered in 3.0: History and the tray don't show them, and `screen-mark reshoot` says why and exits with 1. They need UI Automation to find the elements again.

## Pins

*Pin* on the toolbar keeps the capture on screen in an always-on-top window, where it was captured. Drag it to move it, middle-click to copy it, right-click to show its file, `Escape` to close it. A capture bigger than the monitor, such as a selection across two monitors or a long image being marked up, opens fit to the screen: as wide as the work area allows (never enlarged) and no taller than it, at the top. The wheel, the arrow keys, `Page Up`, `Page Down`, `Home` and `End` scroll it, `Shift`+wheel scrolls sideways, and `Ctrl`+wheel or `Ctrl`+`+` and `Ctrl`+`-` zoom between the whole capture and 1:1. Middle-click copies the whole capture at full size, whatever is in view.

## File Names

Captures are saved as `screen-mark_2026-11-11_143012.png` unless `file_name` in the config says otherwise, and never overwrite: a second capture in the same second gets `_2`. The placeholders are `{date}` (2026-11-11), `{time}` (143012), `{year}`, `{month}`, `{day}`, `{hour}`, `{minute}`, `{second}`, `{width}` and `{height}`; `file_name = "{date} bug report {width}x{height}"` gives `2026-11-11 bug report 1280x720.png`. Characters a file name can't hold become `-`. Settings › Capture shows what the next name will be.

## Signed Captures

With *Sign the files I save* on in Settings › Capture, every PNG, WebP or BMP you save carries a signature: the SHA-256 of its pixels and a record of the marks as drawn, the crop, the time and the version, signed with a key made on your computer. `screen-mark verify shot.png` then says whether the file has changed since, and prints the key's fingerprint. A PNG holds the signature itself; a WebP or BMP has it in `shot.webp.screen-mark-signature.json` beside it. JPEG files and anything copied to the clipboard are never signed.

It's off by default because every signed file carries the same public key, so the signed files you share can be linked to each other. The record leaves out what Redact boxes cover, just as History does. [SIGNING.md](SIGNING.md) covers what a signature proves, the key, and the format, with a script that checks a file without screen-mark.

## Recording UI Elements

*Record UI elements with my captures* in Settings › Capture (`record_ui_elements = true` under `[general]` in `config.toml`) is off by default, and Windows only. When it is on, each region or window capture reads which buttons, fields, lists and other UI elements are in the window under the pointer and the window you were using, right after the screen is grabbed and before the overlay shows: for each one its name, its kind, the ID the app gave it, and where it was. They let [Retake with marks](#retake-with-marks-and-reshoot) move your marks with them when you take the capture again.

What History keeps: when a capture with marks is kept in History, only the elements its marks point at are kept with it. An arrow points at the element under its head and a step marker at the one under its centre; a rectangle, ellipse or highlight drawn around an element points at it. Text, Pencil, Line, Measurement and Spotlight marks point at nothing. With them go the program and kind of window they were in (the program's file name and the window's class, never its title) and where the capture was in that window. The marks are matched to elements again each time the capture is saved: a mark moved in *Mark up* keeps an element only while it still points at one that was kept.

Element names can hold anything the app shows, including text outside the selection: a list item's name can be a whole line. They are kept in History on this computer only, and never in a saved file, the clipboard, an upload, Send, a signature or the log, except a recording you save on purpose with *Save with recording...* (see [Retake with Marks and Reshoot](#retake-with-marks-and-reshoot)), which says what it holds. An element the selection's edge cuts through keeps no name. A capture with a Redact box keeps no elements and no window at all, since an element's size gives away the width of the text it hides and its program says which app it was; one with a Pixelate box keeps no names.

What it can't record:

- A window that changed while it was read (something in it was added or removed, scrolled or moved) keeps nothing; the other window keeps its part. Reading takes up to 1.5 seconds, while you already mark up. Copy and Save don't wait for it, and History waits for it a moment longer.
- A capture of an open menu usually loses the menu's elements: the overlay takes the focus, and the app closes the menu.
- Live web pages often get no elements. A page that changes by itself (an animation, a ticker, a page still loading) changes while it is read, and a browser window whose page no accessibility tool has read before gives only its frame the first time, then fills in.
- Screen Mark's own windows and windows that aren't responding are never read. Scrolling captures, a covered window's capture taken from its own picture, and images opened in the editor record nothing.
- A History entry with elements still opens in 2.5.x, which ignores them; marking it up there and keeping it again drops them.

## Send

Send hands the capture to a command of your own: an upload script, a copy to a share, a chat tool's command line. Set `command` under `[send]` and a Send button appears on the toolbar (give it a key in Settings › Keys):

```toml
[send]
command = "curl -s -F file=@{file} https://paste.example/upload"
name = "Paste"   # what the button and popups call it; "Send" if empty
```

The capture is written to a PNG in a temporary folder and `{file}` is replaced by its path; with no `{file}`, the path goes last. The command line is split like a shell would (`"..."` and `'...'` keep spaces) but no shell runs it, so for pipes or `&&` run one yourself: `sh -c '...' {file}` or `cmd /C ...`. Whatever the command prints is copied, so a script that prints a link leaves the link on the clipboard. A command that fails shows its exit code and last line of output; one still running after two minutes is stopped. The temporary PNGs are removed after a day.

## OCR

The OCR button on the toolbar (give it a key in Settings › Keys) reads the text in the selection and copies it, a line at a time. It reads the capture with Redact boxes applied and without your other annotations. A capture bigger than the engine reads in one go is read in overlapping tiles, across and down, so text at the far edge of a three-monitor capture or near the bottom of a tall image is read at full size rather than shrunk.

- **Windows** uses the engine built into Windows 10 and later, inside screen-mark, so the picture goes to no other program. It needs a language with optical character recognition installed (Settings › Time & language › Language & region).
- **Linux** uses Tesseract 4.0 or later when it is installed: `sudo apt install tesseract-ocr` (Debian, Ubuntu), `sudo dnf install tesseract` (Fedora) or `sudo pacman -S tesseract tesseract-data-eng` (Arch). Without it, OCR says what to install. The picture is piped to Tesseract, so no copy is written to disk, but unlike on Windows another program reads it. screen-mark runs `tesseract` only from a system folder (`/usr/bin`, `/usr/local/bin`, `/bin`, `/run/current-system/sw/bin`, `/snap/bin`), never from the current folder or your `PATH`, and runs it in a folder of its own (`~/.local/share/screen-mark/ocr`, or `ocr` in `SCREEN_MARK_HOME`). It reads English; for other languages set `SCREEN_MARK_OCR_LANG` to Tesseract's names joined with `+` (`deu+eng`) and install their data (`tesseract-ocr-deu` on Debian and Ubuntu). A missing language is reported apart from a missing Tesseract. Tesseract gets two minutes for each image or tile before it is stopped.

## Checking for Secrets

Before Copy, Save, Pin, Upload or Send in the overlay, or while marking up an image, screen-mark reads the capture with OCR and looks for what could be a secret: a private key block, an API key or token (AWS, GitHub, Slack, Stripe, JWT and other known shapes, a bearer token, or a long random-looking string), a password given to a setting or written in a URL, a card number that passes the Luhn check, or an email address. It reads the capture as it will leave: cropped to the selection, with Redact and Pixelate boxes applied and your other marks drawn, so it never flags what a Redact box already covers. Nothing leaves the computer for this. On Windows the text is read inside screen-mark; on Linux the picture is piped to Tesseract, as for [OCR](#ocr). The log gets how many finds there were and their kinds, never what they say.

While it reads, a card beside the toolbar says so and the overlay keeps working; `Esc` cancels the waiting action. Reading a full 4K screen took about 0.8 s on Windows in testing, and a smaller region is quicker. If nothing turns up, the action goes ahead as before.

If something does, the action waits and the overlay stays open. Each find is outlined in red, and the card says how many of each kind it found. Then:

- The Redact tool's key (`X` unless you changed it) puts a Redact box over every find, as one step for `Ctrl+Z`, and the capture is checked again.
- Pressing the same action again (its key or its toolbar button) goes ahead without redacting, for a false alarm. It has to be a new press after the warning shows: a held key repeating, the second click of a double-click, or a key that was already down when the overlay got focus back doesn't count. The card's two buttons do the same as the two keys.
- `Esc` withdraws the waiting action, and a second `Esc` closes the overlay. Switching to another window withdraws it too.
- A change to the capture (a mark, an undo, a move of the selection) checks it again, and a go-ahead lasts only until the capture changes. Pressing another action while one waits makes that the one waiting.

Upload's own question, "Click Upload again to share to Imgur (public)", comes after the check: once the check lets an upload through, one more Upload press shares it, without the warning coming back. A change to the capture withdraws both.

With no OCR engine (Linux without Tesseract or its language data, or Windows with no OCR language installed), captures can't be checked. The first time, the action waits once with a card that says so and what to install; press it again to go ahead. After that, actions go through unchecked without a word. If a check works later and the engine goes missing again, it says so once more ([CONFIGURATION.md](CONFIGURATION.md#secret-check-notice) has how to be told again sooner). If the engine is there but reading fails, the card says so each time, and pressing again goes ahead. A capture under 8 pixels on a side isn't checked.

Screen readers hear the card: what it is doing, how many of each kind it found, and the keys. The card's buttons come after the toolbar's.

Turn the check off with *Check for secrets before a capture leaves* in Settings › Capture, or `check_for_secrets = false` under `[general]` in `config.toml`.

These never open the overlay, or close it at once, so they aren't checked: `Ctrl+PrintScreen`, `Shift+PrintScreen`, *Copy as soon as a region is drawn*, `screen-mark capture --clipboard` or `--save` (with `--scroll` too), Copy and Save as in History, and a middle-click on a pinned capture, which copies it.

## Updating

screen-mark contacts nothing unless you ask it to. *Check for updates* in the tray menu, or `screen-mark update --check`, asks GitHub for the newest release. If there is one, the same menu item becomes *Install screen-mark X.Y.Z*: it downloads the release, puts it in place and restarts. `screen-mark update` does the same from a terminal.

*Check for a new version once a day* in Settings › General (`auto_check` in the config) looks a minute after screen-mark starts and once a day after that. It tells you when there is a new version and installs nothing by itself.

What gets installed is checked four ways:

- The release's `latest.json` has to carry an Ed25519 signature made with one of two keys compiled into screen-mark (`src/update/keys.rs`). Where it was downloaded from doesn't count for anything.
- Each download has to have the size and SHA-256 that signed file gives.
- The new program is run once, to see that it starts and is the version the release says, before it replaces the old one.
- A release that isn't newer than the running one is never installed.

The version that was replaced stays beside the new one, as `screen-mark.old.exe`, until the new one has started.

How a copy updates depends on how it was installed. One screen-mark installed itself, or one unpacked from the zip or tar.gz, has its program file replaced. One installed with the MSI runs the new MSI, so Windows' list of installed apps stays right. A copy from Scoop, winget or Chocolatey, or in a folder screen-mark can't write to, is left alone: screen-mark says there is a new version and leaves installing it to the package manager, or to you.

To update from somewhere other than GitHub, set `url` under `[updates]` to a web folder or a folder path that holds `latest.json`, `latest.json.sig` and the release's downloads. A folder or share can also be picked with *Folder* next to *From* in Settings › General, and *GitHub* goes back. The signature is checked the same way, so plain `http://` or a file share is fine. `screen-mark update --from <folder or URL>` updates from somewhere else once, without changing the setting.

Behind a proxy, updates use the one in `HTTPS_PROXY` / `HTTP_PROXY` (with `NO_PROXY`) or, on Windows, the one in Settings › Network & internet › Proxy. A proxy that a setup script (PAC) or automatic detection provides isn't read: put it in `proxy` under `[updates]` (`proxy = "http://proxy.example:8080"`), or `proxy = "none"` to go direct. Connections to GitHub are checked against the certificates built into screen-mark, not the ones Windows trusts, so a network that inspects HTTPS breaks them; on one of those, serve updates from an internal `http://` folder or a file share instead.

## Offline and Air-Gapped Use

Everything on the release page works with no internet access. Only Imgur upload and looking for updates need a connection, and neither happens unless you ask for it. Send runs only the command you set.

- **Windows:** the exe needs Windows 10 or later and nothing else, not even the Visual C++ Redistributable. The `.zip` and the MSI also carry the README, the changelog, the licence and `THIRD-PARTY-LICENSES.txt`.
- **Linux:** the binary needs glibc 2.39 or later: Ubuntu 24.04, Debian 13, Fedora 40 or newer. On an older system, [build it yourself](#building-with-no-internet). It uses the system's GTK 3, libxdo, the X11 part of libxkbcommon (for the keyboard) and an AppIndicator library for the tray. Without libxkbcommon-x11 it stops at start with "Library libxkbcommon-x11.so could not be loaded". On Ubuntu, install them with `sudo apt install libxdo3 libxkbcommon-x11-0 libayatana-appindicator3-1` (GTK 3 comes with the desktop) before going offline.
- **Updates:** copy a release's downloads, `latest.json` and `latest.json.sig` into one folder on an internal web server or a file share, and that folder can serve updates. Point screen-mark at it with `url` under `[updates]` (see [Updating](#updating)).
- **Checksums:** `SHA256SUMS.txt` lists the release's downloads. Check with `sha256sum -c SHA256SUMS.txt --ignore-missing` on Linux, or compare `Get-FileHash <file>` in PowerShell.
- **Build provenance:** for releases after 3.0.2, `gh attestation verify <file> --repo Real-Fruit-Snacks/screen-mark` confirms that GitHub built the download from this repository, and shows the commit. It needs the [GitHub CLI](https://cli.github.com) and a connection.

### Linux application menu

The Linux archive includes the executable, a desktop entry and a 256 px icon.
Run `./screen-mark` from the extracted folder, or install all three files for your account.
For the launcher, make sure `~/.local/bin` is on your desktop session’s `PATH`. From the extracted folder, run

```sh
install -Dm755 screen-mark ~/.local/bin/screen-mark
install -Dm644 screen-mark.png ~/.local/share/icons/hicolor/256x256/apps/screen-mark.png
install -Dm644 screen-mark.desktop ~/.local/share/applications/screen-mark.desktop
```

### Building With No Internet

A release carries only the built downloads, so fetch the source and the crates it depends on while online, then carry the folder across:

```sh
git clone --branch vX.Y.Z https://github.com/Real-Fruit-Snacks/screen-mark
cd screen-mark
cargo vendor --locked vendor >> .cargo/config.toml
```

`cargo vendor` puts every crate in `vendor/` and the lines it adds to `.cargo/config.toml` point cargo there. Bring these onto the machine too:

- **Rust** 1.88 or later. The [standalone installers](https://forge.rust-lang.org/infra/other-installation-methods.html#standalone-installers) work offline.
- **Windows:** Visual Studio Build Tools with the *Desktop development with C++* workload. `vs_buildtools.exe --layout <folder>` makes an offline installer.
- **Linux:** `libgtk-3-dev libxdo-dev libxkbcommon-dev libwayland-dev libglib2.0-dev` (Ubuntu package names).
- **The MSI only:** `cargo-wix` and the WiX Toolset 3. Install `cargo-wix` while online (`cargo install cargo-wix`). The exe itself needs neither. Before building the MSI, run `python .github/scripts/package-guides.py` from the repository root to prepare the offline guides. Use `cargo about generate --locked --fail about.hbs -o THIRD-PARTY-LICENSES.txt` to generate the license file that the installer includes.

```sh
cargo build --release --offline
cargo test --offline
```

## Tested On

- Windows 11 · Rust stable — daily machine, every release used in anger before tagging
- Windows Server 2025 · Rust stable — CI (`windows-latest`) builds, tests, and runs clippy on every push
- Ubuntu 24.04 · X11 · Rust stable — CI (`ubuntu-latest`) builds and tests, then drives the real binary on a virtual X display with two monitors (`tests/e2e/`): hotkeys, popups, rebinding, the tray menu, unwritable folders, system notifications
- Wayland: capture goes through the desktop's screenshot portal and is tested against a stand-in for it on CI, not yet on a real GNOME or KDE session. macOS — does not build.

## Known Issues

- Upgrading from HydroShot 1.x: config and history are migrated on first run. Set *Start on login* again in the tray menu; if it is ticked already, untick it first. The old self-installed copy is not removed; run `hydroshot uninstall` once, or let the 2.0 MSI replace the 1.x MSI.
- Linux capture is experimental; multi-monitor and HiDPI are not verified there.
- Wayland: screen-mark's windows run through XWayland, and the picture comes from the screenshot portal (`xdg-desktop-portal` with the GNOME, KDE or wlr backend), which may ask once whether screen-mark may take screenshots. Wayland gives no program global hotkeys, so bind a shortcut in the desktop's keyboard settings to `screen-mark capture` (or `screen-mark capture --save ~/Pictures/shot.png`). The picture is scaled to XWayland's screen size when the two differ, which loses detail with fractional scaling. `SCREEN_MARK_CAPTURE=x11` or `=portal` overrides the choice.
- OCR on Windows needs a language with OCR installed (Settings › Time & language). Small text (around 12 px and under) can come out with mistakes, a very long, thin strip (roughly fifty times wider than tall) can come out empty, and Windows can drop a whole line with long runs of the digit 1 in it: `Card 4111 1111 1111 1111` in screen-mark's own font comes back as nothing.
- OCR on Linux through Tesseract is new in 3.0. It has been run against a stand-in for Tesseract, on Windows and in CI, not yet against a real Tesseract, and how long it takes on a large capture has not been measured.
- The check for secrets is new in 3.0. Its prompt has been tested with simulated overlays and key presses, not yet by hand, and on Linux it has never run against a real Tesseract. It finds only what OCR reads: Windows drops a line with long runs of the digit 1, so a test card number like `4111 1111 1111 1111` isn't found, small text can be misread, and whatever OCR misses the check misses too. Its shapes are loose on purpose, so long IDs, hashes and example keys can come up as tokens; press the action again to go ahead. Each copy, save, pin, upload or send waits for the read, about 0.8 s for a full 4K screen on Windows.
- Typing with an input method (IME) in a text annotation is new in 2.2 and has had little real use yet.
- The updater is new in 2.3. Replacing the exe has been run end to end on Windows. Updating a copy installed with the MSI has only been run with a stand-in for the installer, and the Linux side only in tests.
- Screen readers get Settings, History and the capture overlay on Windows only. In the overlay they hear the toolbar's buttons, which tool and colour are on, and a status line (the selection's size, the tool, how many annotations, and the keys); placing a region still takes a mouse or the arrow keys.
- What 3.0 adds for screen readers hasn't been tried with Narrator or another screen reader by hand: the scrolling capture's bar (its buttons, and the note when a key is taken by another app), the *Record UI elements with my captures* switch in Settings with its note, and History's *Retake with marks* row. The bar's names and roles have been read back through UI Automation on Windows 11.
- Imgur upload ships with no client ID. Register one at api.imgur.com and set it in Settings or `SCREEN_MARK_IMGUR_CLIENT_ID`. Imgur takes images up to 10 MB, the limit its API documentation gives (its help pages have said 20 MB); a capture bigger than that as a PNG is refused before anything is sent, and the message gives its size.
- Window capture skips cloaked UWP windows on purpose; some Store apps will not be selectable by click.
- Capturing a covered window from the window itself is new in 3.0 and has only been run on a locked Windows 11 desktop, against test windows. Whether Windows 11 leaves the yellow border off the screen, and how real apps' title bars and menus come out, have not been checked by eye. The window's picture is taken when you click, not when the overlay opened, so a window that changed in between (a video, a progress bar) is shown in its later state beside the rest of the capture in its earlier one. Any window in front counts as covering, even a see-through one. An app's windows without a title bar (menus, tooltips, drop-down lists) never count as covering its other windows, so an app that draws its own title bars in windows without one is taken from the frozen screen when one of its windows covers another.
- CLI `--save` writes PNG, JPEG, WebP or BMP, picked by the file extension; anything else is refused, and so is a format too small for the capture: WebP holds 16,383 pixels a side, JPEG 65,535, a BMP file 4 GB. PNG holds any capture.
- `Ctrl+PrintScreen` and `Shift+PrintScreen` are already taken on some machines (Greenshot, ShareX, and some keyboard utilities register them; Greenshot uses `Shift+PrintScreen` for its own last region). screen-mark shows a popup when a hotkey can't be registered; click it to pick another in Settings › Keys.
- Linux: `screen-mark capture --clipboard` loses the image when the command exits, because X11 clipboards live in the owning process. The tray app's clipboard is fine.
- Scrolling capture is new in 3.0. It has been run by hand on one Windows 11 PC with one monitor at 100% scale: Notepad and File Explorer scrolled through UI Automation, File Explorer scrolled by hand with the pointer over the list, a long web page in Firefox scrolled by the wheel and by hand, and the whole screen with `Ctrl+A`. Monitors with different scale factors haven't been tried by hand yet, and neither has any of it on X11. On Wayland it isn't offered (no button, tray item or hotkey); `capture --scroll` says why and exits with 1.
- Retake with marks and `screen-mark reshoot` are new in 3.0. They have been run by hand on one Windows 11 PC with one monitor at 100% scale, against File Explorer: Retake with marks from the tray and from History after the window moved and changed size, the card that holds the capture, the tray's *Cancel retake*, *Save with recording...*, and `reshoot --ci` on that folder (exit codes 0, 2 and 3). Monitors with different scale factors haven't been tried by hand yet.
- Signed captures are new in 3.0. A signature survives only a byte-for-byte copy: an image editor, a chat app or a website that re-saves the picture, even losslessly, usually drops it, and a renamed WebP or BMP needs its `.screen-mark-signature.json` renamed with it.
- Recording UI elements is new in 3.0 and off by default. Reading real windows has been tried on one Windows 11 machine: by hand from the overlay with File Explorer (a file and a toolbar button), and with a test program (File Explorer, Edge, Electron apps). It hasn't been tried on WPF or WinUI apps, a captured open menu, or monitors with different scale factors.
