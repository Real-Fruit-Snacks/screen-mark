//! Imgur anonymous image upload.

/// The largest image Imgur takes, in bytes. Imgur's API documentation
/// gives 10 MB for an image that isn't animated. Its help pages have also
/// said 20 MB, and the current figure couldn't be confirmed, so this keeps
/// the lower documented one, counted in decimal megabytes.
pub const IMGUR_MAX_BYTES: usize = 10_000_000;

/// Whether a PNG of `len` bytes is small enough for Imgur. Checked on the
/// PNG itself, before base64 makes it a third bigger.
pub fn check_size(len: usize) -> Result<(), String> {
    if len <= IMGUR_MAX_BYTES {
        return Ok(());
    }
    Err(format!(
        "It is {:.1} MB as a PNG, and Imgur takes images up to {} MB. \
         Save it instead, or select a smaller area.",
        len as f64 / 1_000_000.0,
        IMGUR_MAX_BYTES / 1_000_000
    ))
}

fn imgur_client_id(config_id: &str) -> Result<String, String> {
    // Environment variable overrides config. The 1.x name still works.
    for var in ["SCREEN_MARK_IMGUR_CLIENT_ID", "HYDROSHOT_IMGUR_CLIENT_ID"] {
        if let Ok(env_id) = std::env::var(var) {
            if !env_id.is_empty() {
                return Ok(env_id);
            }
        }
    }
    // Fall back to config setting
    if !config_id.is_empty() {
        return Ok(config_id.to_string());
    }
    Err(
        "No Imgur client ID configured. Set one in Settings > General, \
         or via the SCREEN_MARK_IMGUR_CLIENT_ID environment variable."
            .to_string(),
    )
}

pub fn upload_to_imgur(png_data: &[u8], config_client_id: &str) -> Result<String, String> {
    check_size(png_data.len())?;
    let base64_image = {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.encode(png_data)
    };

    let client_id = imgur_client_id(config_client_id)?;
    let response = ureq::post("https://api.imgur.com/3/image")
        .set("Authorization", &format!("Client-ID {}", client_id))
        .timeout(std::time::Duration::from_secs(30))
        .send_form(&[("image", &base64_image), ("type", "base64")])
        .map_err(|e| format!("Upload failed: {}", e))?;

    let body: String = response.into_string().map_err(|e| e.to_string())?;

    extract_link(&body).ok_or_else(|| "Failed to parse Imgur response".to_string())
}

fn extract_link(json: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    v["data"]["link"].as_str().map(|s| s.to_string())
}
