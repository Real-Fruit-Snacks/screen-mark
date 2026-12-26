# screen-mark

Screenshot capture and annotation for Windows and Linux

<picture>
  <source media="(prefers-reduced-motion: reduce) and (prefers-color-scheme: light)" srcset="docs/assets/cover-light.png">
  <source media="(prefers-reduced-motion: reduce)" srcset="docs/assets/cover-dark.png">
  <source media="(prefers-color-scheme: light)" srcset="docs/assets/cover-light.svg">
  <img src="docs/assets/cover-dark.svg" width="100%" alt="Screen Mark. A stylus points out a striped balloon in a selection over an alpine lake.">
</picture>

[Try the tools](https://real-fruit-snacks.github.io/screen-mark/#tools) · [Download v3.0.4](https://github.com/Real-Fruit-Snacks/screen-mark/releases/tag/v3.0.4) · [What changed](CHANGELOG.md)

## Get started

| Platform | Download |
| --- | --- |
| Windows 10 and 11, x64 | [MSI installer](https://github.com/Real-Fruit-Snacks/screen-mark/releases/download/v3.0.4/screen-mark-v3.0.4-windows-x64.msi) or [portable ZIP](https://github.com/Real-Fruit-Snacks/screen-mark/releases/download/v3.0.4/screen-mark-v3.0.4-windows-x64.zip) |
| Linux, x64 · experimental | [tar.gz archive](https://github.com/Real-Fruit-Snacks/screen-mark/releases/download/v3.0.4/screen-mark-v3.0.4-linux-x64.tar.gz) and [dependencies](docs/USAGE.md#offline-and-air-gapped-use) |

Start `screen-mark` and press **Ctrl+Shift+S**. Click a window or drag a region.
Press **A** to draw an arrow, **N** to number a step or **X** to cover private details.
Use **Ctrl+C** to copy or **Ctrl+S** to save.
Check the image before sharing it. If the [local check](docs/USAGE.md#checking-for-secrets) flags a possible secret, press **X** to cover the flagged areas.

On Wayland, bind a desktop shortcut to `screen-mark capture`.

## Capture and edit

- **Ctrl+PrintScreen** saves and copies the monitor under the pointer. **Shift+PrintScreen** repeats the last region.
- **PageDown** starts a [scrolling capture](docs/USAGE.md#scrolling-capture) on Windows and X11.
- **History** keeps up to 20 captures with editable markup. On Windows, [Retake with marks](docs/USAGE.md#retake-with-marks-and-reshoot) can follow controls that moved.
- Run `screen-mark edit image.png` to open a file or `screen-mark edit` to use the clipboard.
- Run `screen-mark verify shot.png` to check a [signed capture](docs/SIGNING.md). Signing is optional.

Captures stay local unless you share them. No account or telemetry.

## Documentation

[Usage and troubleshooting](docs/USAGE.md) · [Configuration](docs/CONFIGURATION.md) · [Issues](https://github.com/Real-Fruit-Snacks/screen-mark/issues)

To build from source, install Rust 1.88 or later and the [platform dependencies](docs/USAGE.md#building-with-no-internet), then run

```sh
cargo install --git https://github.com/Real-Fruit-Snacks/screen-mark --tag v3.0.4 --locked
```

## License

[MIT](LICENSE)
