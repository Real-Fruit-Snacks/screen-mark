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
    },

    /// Mark up an image file (PNG, JPEG, WebP or BMP), or with no file,
    /// the image on the clipboard
    Edit {
        /// The image to mark up; leave it out to use the clipboard's
        file: Option<std::path::PathBuf>,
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
