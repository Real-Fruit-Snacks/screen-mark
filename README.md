# screen-mark

Screenshot capture and annotation for Windows and Linux

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/assets/cover-light.svg">
  <img src="docs/assets/cover-dark.svg" width="100%" alt="Screen Mark. A stylus points out a striped balloon in a selection over an alpine lake.">
</picture>

[Try the tools](https://real-fruit-snacks.github.io/screen-mark/#tools) · [Download v3.0.1](https://github.com/Real-Fruit-Snacks/screen-mark/releases/tag/v3.0.1) · [What changed](CHANGELOG.md)

## Get started

| Platform | Download |
| --- | --- |
| Windows 10 and 11, x64 | [MSI installer](https://github.com/Real-Fruit-Snacks/screen-mark/releases/download/v3.0.1/screen-mark-v3.0.1-windows-x64.msi) or [portable ZIP](https://github.com/Real-Fruit-Snacks/screen-mark/releases/download/v3.0.1/screen-mark-v3.0.1-windows-x64.zip) |
| Linux, x64 · experimental | [tar.gz archive](https://github.com/Real-Fruit-Snacks/screen-mark/releases/download/v3.0.1/screen-mark-v3.0.1-linux-x64.tar.gz) and [dependencies](docs/USAGE.md#offline-and-air-gapped-use) |

Start `screen-mark` and press **Ctrl+Shift+S**. Click a window or drag a region.
Press **A** to draw an arrow, **N** to number a step or **X** to cover private details.
Use **Ctrl+C** to copy or **Ctrl+S** to save.
If the capture seems to show a key, password or card number, Screen Mark [asks first](docs/USAGE.md#checking-for-secrets): **X** covers what it found, another **Ctrl+C** copies anyway.

On Wayland, bind a desktop shortcut to `screen-mark capture`.

## Everyday shortcuts

- **Ctrl+PrintScreen** saves and copies the monitor under the pointer.
- **Shift+PrintScreen** captures the last region again.
- **PageDown** on a selection starts a [scrolling capture](docs/USAGE.md#scrolling-capture): scroll, and it stitches one tall image.
- **History** keeps up to 20 captures with editable markup. Turn it off in Settings.
- **`screen-mark edit image.png`** opens a file. Omit the path to annotate a clipboard image.
- **`screen-mark verify shot.png`** checks a [signed capture](docs/SIGNING.md). Signing is off until you turn it on in Settings.
- **Retake with marks** in History takes a capture again with its arrows moved to where their buttons went; `screen-mark reshoot` does a whole folder ([Windows](docs/USAGE.md#retake-with-marks-and-reshoot)).

Captures stay local unless you share them. No account or telemetry.

## Documentation

[Usage and troubleshooting](docs/USAGE.md) · [Configuration](docs/CONFIGURATION.md) · [Issues](https://github.com/Real-Fruit-Snacks/screen-mark/issues)

To build from source, install Rust 1.88 or later and the [platform dependencies](docs/USAGE.md#building-with-no-internet), then run

```sh
cargo install --git https://github.com/Real-Fruit-Snacks/screen-mark --tag v3.0.1 --locked
```

## License

[MIT](LICENSE)
