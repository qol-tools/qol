use anyhow::{Context, Result};
use std::path::Path;

const CLIPBOARD_APP: &str = "qol-shot";

pub fn copy_image_to_clipboard(path: &Path) -> Result<()> {
    let png = std::fs::read(path).with_context(|| {
        format!(
            "failed to open screenshot for clipboard: {}",
            path.display()
        )
    })?;
    qol_clipboard_owner::put_png(CLIPBOARD_APP, &png)
}

pub fn copy_path_to_clipboard(path: &Path) -> Result<()> {
    qol_clipboard_owner::put_text(CLIPBOARD_APP, &path.to_string_lossy())
}
