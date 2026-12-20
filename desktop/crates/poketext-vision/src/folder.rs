//! Explicit post-session screenshot folder batch listing and file loading.
//!
//! Scope (per `desktop/PORTING.md` — "Screenshot folder feature"):
//! - Pure, on-demand functions ONLY (`list_images` and `read_image_file`).
//! - Lists `.png`, `.jpg`, `.jpeg`, `.webp` images in a single folder (non-recursive, newest first).
//! - NO filesystem watcher, NO polling, NO background threads, NO automatic analysis of new files.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::backend::validate_image_size;
use crate::draft::MAX_IMAGE_BYTES;
use crate::{Result, ScreenshotReaderError};

/// File extensions included by [`list_images`] (case-insensitive).
pub const FOLDER_IMAGE_EXTENSIONS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];

/// Metadata for a single image discovered in a user-selected screenshot folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageEntry {
    pub path: PathBuf,
    pub name: String,
    pub modified_ms: u64,
    pub size: u64,
}

fn is_folder_image_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| {
            let lower = ext.to_ascii_lowercase();
            FOLDER_IMAGE_EXTENSIONS.contains(&lower.as_str())
        })
        .unwrap_or(false)
}

/// Map a file path's extension to a supported vision MIME media type.
pub fn media_type_for_path(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        _ => None,
    }
}

/// Detect a supported image MIME type by inspecting file magic bytes (PNG, JPEG, WEBP, GIF).
pub fn sniff_image_media_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 8 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if bytes.len() >= 3 && bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    if bytes.len() >= 6 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        return Some("image/gif");
    }
    None
}

/// List supported screenshot images (`png`, `jpg`, `jpeg`, `webp`) in `dir`,
/// sorted newest first (`modified_ms` descending) and non-recursively.
///
/// Pure one-shot directory read — no watching or polling. Hidden dotfiles (starting with `.`)
/// and broken/non-file entries are skipped.
pub fn list_images(dir: impl AsRef<Path>) -> Result<Vec<ImageEntry>> {
    let dir = dir.as_ref();
    if !dir.exists() {
        return Err(ScreenshotReaderError::new(
            format!("La carpeta no existe: {}", dir.display()),
            404,
        ));
    }
    if !dir.is_dir() {
        return Err(ScreenshotReaderError::bad_request(format!(
            "La ruta no es una carpeta: {}",
            dir.display()
        )));
    }

    let read_dir = fs::read_dir(dir).map_err(|err| {
        ScreenshotReaderError::bad_request(format!(
            "No se pudo leer la carpeta {}: {err}",
            dir.display()
        ))
    })?;

    let mut entries = Vec::new();
    for item in read_dir {
        let Ok(entry) = item else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let entry_path = entry.path();
        if !is_folder_image_extension(&entry_path) {
            continue;
        }
        // Non-recursive: only regular files (or symlinks to regular files) are included.
        let Ok(meta) = fs::metadata(&entry_path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0);
        entries.push(ImageEntry {
            path: entry_path,
            name,
            modified_ms,
            size: meta.len(),
        });
    }

    // Newest first; tie-break deterministically by filename ascending.
    entries.sort_by(|a, b| {
        b.modified_ms
            .cmp(&a.modified_ms)
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(entries)
}

/// Read an image file from disk and return `(bytes, media_type)`, validating supported format
/// and size (`1..=MAX_IMAGE_BYTES`).
pub fn read_image_file(path: impl AsRef<Path>) -> Result<(Vec<u8>, &'static str)> {
    let path = path.as_ref();
    if !path.exists() {
        return Err(ScreenshotReaderError::new(
            format!("No se encontró la imagen: {}", path.display()),
            404,
        ));
    }
    if !path.is_file() {
        return Err(ScreenshotReaderError::bad_request(format!(
            "La ruta no es un archivo de imagen: {}",
            path.display()
        )));
    }

    let Some(media_type) = media_type_for_path(path) else {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("desconocido");
        return Err(ScreenshotReaderError::bad_request(format!(
            "Formato de imagen no soportado ({ext}). Usá PNG, JPEG, WEBP o GIF."
        )));
    };

    let meta = fs::metadata(path).map_err(|err| {
        ScreenshotReaderError::bad_request(format!(
            "No se pudo leer la imagen {}: {err}",
            path.display()
        ))
    })?;
    if meta.len() == 0 {
        return Err(ScreenshotReaderError::bad_request("La imagen está vacía."));
    }
    if meta.len() > MAX_IMAGE_BYTES as u64 {
        return Err(ScreenshotReaderError::new(
            format!(
                "La imagen pesa {:.1} MB; el máximo es {:.0} MB.",
                meta.len() as f64 / 1e6,
                MAX_IMAGE_BYTES as f64 / 1e6
            ),
            413,
        ));
    }

    let bytes = fs::read(path).map_err(|err| {
        ScreenshotReaderError::bad_request(format!(
            "No se pudo leer la imagen {}: {err}",
            path.display()
        ))
    })?;
    validate_image_size(&bytes)?;
    let detected = sniff_image_media_type(&bytes).ok_or_else(|| {
        ScreenshotReaderError::bad_request(
            "La imagen está corrupta o no coincide con un formato soportado (PNG, JPEG, WEBP o GIF).",
        )
    })?;
    let _ = media_type;
    Ok((bytes, detected))
}
