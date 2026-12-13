# Security

## Supported versions

Screen Mark receives fixes on the latest 2.x release. If you use an older version, check whether the issue still occurs in the current release.

## Reporting

Keep report details private. If **Report a vulnerability** appears under **Security**, send the report there. Otherwise, [request a private contact](https://github.com/Real-Fruit-Snacks/.github/issues/new?title=Private%20contact%20request). That request is public. Leave out the details and any attachments.

In the private report, include the app version, operating system, observed behavior and impact. Use a sample image and remove personal information before sharing logs or screenshots.

I acknowledge reports within 48 hours and give a first assessment within a week. We’ll agree on disclosure timing together.

## In scope

- The updater (`src/update/`): anything that gets screen-mark to install a release that is not signed with the keys in `src/update/keys.rs`, to install an older release, or to run a download before it has been checked
- Command injection, in particular the PowerShell call the self-installer makes for the Start Menu shortcut
- Memory safety in `unsafe` blocks (Win32 capture, X11 capture, clipboard)
- Path traversal in save, history, and pin temp-file handling
- Secret exposure, such as the Imgur client ID or anything written to logs
- Supply chain: dependencies, `Cargo.lock`, and the GitHub Actions workflows

## Previous fixes

- v1.1.0: `rustls-webpki` 0.103.10 → 0.103.13 (RUSTSEC-2026-0098, -0099, -0104)
- v0.5.3: removed the hardcoded Imgur client ID, fixed an OCR temp-file race, pinned GitHub Actions to commit SHAs
- v0.5.2: fixed command injection in the OCR PowerShell call and an integer overflow in capture buffer sizing
