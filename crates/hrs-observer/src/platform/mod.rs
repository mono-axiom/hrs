use std::sync::{Arc, Mutex};

use crate::session::JsonImportKind;

#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(target_arch = "wasm32")]
mod web;

/// Asynchronous event delivered from native file dialogs, Web File API, or drag-and-drop.
#[derive(Debug, Clone)]
pub enum PlatformEvent {
    ImportedFile {
        kind: JsonImportKind,
        name: String,
        contents: String,
    },
    ImportError(String),
    ExportStatus(String),
}

/// Shared event queue polled by the UI thread once per frame.
#[derive(Debug, Clone, Default)]
pub struct PlatformMailbox {
    events: Arc<Mutex<Vec<PlatformEvent>>>,
}

impl PlatformMailbox {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&self, event: PlatformEvent) {
        if let Ok(mut guard) = self.events.lock() {
            guard.push(event);
        }
    }

    #[must_use]
    pub fn drain(&self) -> Vec<PlatformEvent> {
        if let Ok(mut guard) = self.events.lock() {
            core::mem::take(&mut *guard)
        } else {
            Vec::new()
        }
    }
}

/// Monotonically increasing wall-clock seconds used strictly for UI playback pacing
/// (never touches `hrs-core` simulation state).
#[must_use]
pub fn monotonic_seconds() -> f64 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        native::monotonic_seconds()
    }
    #[cfg(target_arch = "wasm32")]
    {
        web::monotonic_seconds()
    }
}

/// Opens a native file dialog or browser `<input type="file">` to import JSON.
pub fn trigger_import_dialog(kind: JsonImportKind, mailbox: PlatformMailbox, ctx: egui::Context) {
    #[cfg(not(target_arch = "wasm32"))]
    native::trigger_import_dialog(kind, mailbox, ctx);
    #[cfg(target_arch = "wasm32")]
    web::trigger_import_dialog(kind, mailbox, ctx);
}

/// Saves or triggers browser download of a UTF-8 JSON payload.
pub fn export_json(filename: &str, json: &str) -> Result<String, String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        native::export_json(filename, json)
    }
    #[cfg(target_arch = "wasm32")]
    {
        web::export_json(filename, json)
    }
}

/// Consumes dropped JSON files from `egui` input on either native or WASM targets.
pub fn ingest_dropped_files(ctx: &egui::Context, mailbox: PlatformMailbox) {
    #[cfg(not(target_arch = "wasm32"))]
    native::ingest_dropped_files(ctx, mailbox);
    #[cfg(target_arch = "wasm32")]
    web::ingest_dropped_files(ctx, mailbox);
}
