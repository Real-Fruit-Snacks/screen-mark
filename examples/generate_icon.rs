//! Regenerate every app icon from the checked-in Screen Mark vector.
//! Set RFS_BRAND_DIR if the brand repository is not next to this checkout.
use std::{env, path::PathBuf, process::Command};

fn main() {
    let brand =
        PathBuf::from(env::var_os("RFS_BRAND_DIR").unwrap_or_else(|| "../rfs-brand".into()));
    let script = brand.join("tools/make-app-icon.py");
    assert!(
        script.is_file(),
        "Set RFS_BRAND_DIR to the rfs-brand checkout"
    );
    let status = Command::new(if cfg!(windows) { "python" } else { "python3" })
        .arg(script)
        .args([
            "--svg",
            "docs/icon.svg",
            "--out",
            "docs",
            "--favicon-pngs",
            "--desktop-ico",
            "assets/icon.ico",
            "--extra-png",
            "assets/icon.png:256",
            "--extra-png",
            "docs/icon_256.png:256",
        ])
        .status()
        .expect("Run the icon generator with Python 3");
    std::process::exit(status.code().unwrap_or(1));
}
