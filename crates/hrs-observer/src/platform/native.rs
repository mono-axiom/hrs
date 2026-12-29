use std::fs;
use std::sync::OnceLock;
use std::thread;
use std::time::Instant;

use super::{PlatformEvent, PlatformMailbox};
use crate::session::JsonImportKind;

fn epoch() -> Instant {
    static START: OnceLock<Instant> = OnceLock::new();
    *START.get_or_init(Instant::now)
}

pub fn monotonic_seconds() -> f64 {
    epoch().elapsed().as_secs_f64()
}

pub fn trigger_import_dialog(kind: JsonImportKind, mailbox: PlatformMailbox, ctx: egui::Context) {
    thread::spawn(move || {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("JSON", &["json"])
            .pick_file()
        else {
            return;
        };
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |s| s.to_string_lossy().into_owned(),
        );
        match fs::read_to_string(&path) {
            Ok(contents) => {
                mailbox.push(PlatformEvent::ImportedFile {
                    kind,
                    name,
                    contents,
                });
            }
            Err(err) => {
                mailbox.push(PlatformEvent::ImportError(format!(
                    "Failed to read '{}': {err}",
                    path.display()
                )));
            }
        }
        ctx.request_repaint();
    });
}

pub fn export_json(filename: &str, json: &str) -> Result<String, String> {
    let Some(path) = rfd::FileDialog::new()
        .set_file_name(filename)
        .add_filter("JSON", &["json"])
        .save_file()
    else {
        return Ok("Export cancelled.".to_owned());
    };
    fs::write(&path, json).map_err(|e| format!("Failed to write '{}': {e}", path.display()))?;
    Ok(format!("Saved '{}'.", path.display()))
}

pub fn ingest_dropped_files(ctx: &egui::Context, mailbox: PlatformMailbox) {
    let dropped = ctx.input(|i| i.raw.dropped_files.clone());
    if dropped.is_empty() {
        return;
    }
    for file in dropped {
        let name = file.path().file_name().map_or_else(
            || "dropped.json".to_owned(),
            |s| s.to_string_lossy().into_owned(),
        );
        match file.bytes() {
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(contents) => mailbox.push(PlatformEvent::ImportedFile {
                    kind: JsonImportKind::Auto,
                    name,
                    contents,
                }),
                Err(err) => mailbox.push(PlatformEvent::ImportError(format!(
                    "Dropped file '{name}' is not valid UTF-8: {err}"
                ))),
            },
            Err(err) => mailbox.push(PlatformEvent::ImportError(format!(
                "Failed to read dropped file '{name}': {err}"
            ))),
        }
    }
}
