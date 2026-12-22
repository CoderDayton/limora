//! The open-source notices behind About's Licenses button.
use anyhow::{Context, Result};
use std::{fs, path::PathBuf};

/// Written by `scripts/licenses.py`.
const NOTICES: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/licenses.txt"));

/// Every notice, with those of the syntax highlighting definitions.
fn text() -> String {
    let mut text = NOTICES.to_owned();
    let rule = "=".repeat(78);
    for license in two_face::acknowledgement::listing().for_syntaxes() {
        if license.needs_acknowledgement() {
            text += &format!(
                "\n\n{rule}\n{}\n{rule}\n\n{}\n",
                license.rel_path.display(),
                license.text.trim()
            );
        }
    }
    text
}

/// Put the notices in the cache folder, to be opened as a file.
pub(crate) fn write() -> Result<PathBuf> {
    let folder = crate::desktop::platform::sound::dirs_cache()
        .context("No cache directory")?
        .join("limora");
    fs::create_dir_all(&folder)?;
    let path = folder.join("licenses.txt");
    fs::write(&path, text())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_notices_cover_crates_bundled_files_and_syntaxes() {
        let text = super::text();
        for part in [
            "Apache License",
            "Geist",
            "Lucide",
            "\nserde 1.",
            "syntaxes/",
        ] {
            assert!(text.contains(part), "{part}");
        }
    }
}
