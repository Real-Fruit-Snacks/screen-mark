use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "screen-mark",
    version,
    about = "Screenshot capture and annotation for Windows and Linux"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Subcommand)]
pub enum Commands {
    /// Capture a screenshot
    Capture {
        /// Copy full screen to clipboard (non-interactive)
        #[arg(long)]
        clipboard: bool,

        /// Save full screen to file path (non-interactive)
        #[arg(long)]
        save: Option<String>,

        /// Delay in seconds before capturing
        #[arg(long, default_value_t = 0)]
        delay: u64,

        /// Scrolling capture: drag over the part of a window that scrolls,
        /// then scroll it. The stitched image opens in the editor, or goes
        /// to --clipboard / --save
        #[arg(long)]
        scroll: bool,

        /// With --scroll: scroll automatically from the start
        #[arg(long, requires = "scroll")]
        auto: bool,
    },

    /// Mark up an image file (PNG, JPEG, WebP or BMP), or with no file,
    /// the image on the clipboard
    Edit {
        /// The image to mark up; leave it out to use the clipboard's
        file: Option<std::path::PathBuf>,
    },

    /// Check a saved capture's signature: unsigned, signature invalid, or
    /// valid from an unknown key or from a key you marked as known
    Verify {
        /// The PNG, WebP or BMP file to check
        #[arg(required_unless_present_any = ["trust", "untrust"])]
        file: Option<std::path::PathBuf>,

        /// Mark the key with this fingerprint as known (as `verify` prints it)
        #[arg(long, value_name = "FINGERPRINT")]
        trust: Option<String>,

        /// Stop treating the key with this fingerprint as known
        #[arg(long, value_name = "FINGERPRINT")]
        untrust: Option<String>,
    },

    /// Take the captures recorded in a folder again, with their marks put
    /// back, and write them over their images (Windows only). An image
    /// with a Redact or Pixelate box, anything the check for secrets
    /// finds, or another program's window over it is left for a person
    Reshoot {
        /// The folder that holds the images and their recordings
        /// (*.retake.json, saved from History)
        folder: std::path::PathBuf,

        /// Exit with a code for any image not taken again: 2 left for a
        /// person, 3 not found (see docs/USAGE.md)
        #[arg(long)]
        ci: bool,
    },

    /// Install screen-mark to your system (copies to AppData, adds Start Menu shortcut and PATH)
    Install,

    /// Uninstall screen-mark from your system
    Uninstall,

    /// Update screen-mark to the newest release
    Update {
        /// Only say whether there is a newer release; install nothing
        #[arg(long)]
        check: bool,

        /// Where to look instead of GitHub: a web folder or a folder path
        /// that holds latest.json, its signature and the downloads
        #[arg(long, value_name = "URL_OR_FOLDER")]
        from: Option<String>,
    },
}
