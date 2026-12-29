use js_sys::{Array, Uint8Array};
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{Blob, BlobPropertyBag, HtmlAnchorElement, HtmlInputElement, Url};

use super::{PlatformEvent, PlatformMailbox};
use crate::session::JsonImportKind;

pub fn monotonic_seconds() -> f64 {
    web_sys::window()
        .and_then(|w| w.performance())
        .map_or(0.0, |p| p.now() / 1000.0)
}

pub fn trigger_import_dialog(kind: JsonImportKind, mailbox: PlatformMailbox, ctx: egui::Context) {
    let Some(window) = web_sys::window() else {
        mailbox.push(PlatformEvent::ImportError(
            "No browser window available.".to_owned(),
        ));
        return;
    };
    let Some(document) = window.document() else {
        mailbox.push(PlatformEvent::ImportError(
            "No browser document available.".to_owned(),
        ));
        return;
    };
    let Ok(el) = document.create_element("input") else {
        mailbox.push(PlatformEvent::ImportError(
            "Failed to create file input element.".to_owned(),
        ));
        return;
    };
    let Ok(input) = el.dyn_into::<HtmlInputElement>() else {
        mailbox.push(PlatformEvent::ImportError(
            "Input element cast failed.".to_owned(),
        ));
        return;
    };
    input.set_type("file");
    input.set_accept(".json,application/json");
    let _ = input.set_attribute("style", "display:none");

    let input_for_cb = input.clone();
    let on_change = Closure::<dyn FnMut()>::new(move || {
        let Some(files) = input_for_cb.files() else {
            return;
        };
        let Some(file) = files.get(0) else {
            return;
        };
        let name = file.name();
        let mb = mailbox.clone();
        let ctx_clone = ctx.clone();
        spawn_local(async move {
            match JsFuture::from(file.array_buffer()).await {
                Ok(buf) => {
                    let bytes = Uint8Array::new(&buf).to_vec();
                    match String::from_utf8(bytes) {
                        Ok(contents) => mb.push(PlatformEvent::ImportedFile {
                            kind,
                            name,
                            contents,
                        }),
                        Err(err) => mb.push(PlatformEvent::ImportError(format!(
                            "File '{name}' is not valid UTF-8: {err}"
                        ))),
                    }
                }
                Err(err) => mb.push(PlatformEvent::ImportError(format!(
                    "Failed to read browser file '{name}': {err:?}"
                ))),
            }
            ctx_clone.request_repaint();
        });
        input_for_cb.remove();
    });

    input.set_onchange(Some(on_change.as_ref().unchecked_ref()));
    // Intentionally forgotten because the one-shot browser file chooser event
    // may fire asynchronously after this function returns.
    on_change.forget();

    if let Some(body) = document.body() {
        let _ = body.append_child(&input);
    }
    input.click();
}

pub fn export_json(filename: &str, json: &str) -> Result<String, String> {
    let window = web_sys::window().ok_or_else(|| "No browser window available.".to_owned())?;
    let document = window
        .document()
        .ok_or_else(|| "No browser document available.".to_owned())?;

    let bag = BlobPropertyBag::new();
    bag.set_type("application/json;charset=utf-8");
    let parts = Array::of1(&wasm_bindgen::JsValue::from_str(json));
    let blob = Blob::new_with_str_sequence_and_options(&parts, &bag)
        .map_err(|e| format!("Failed to create JSON Blob: {e:?}"))?;
    let url = Url::create_object_url_with_blob(&blob)
        .map_err(|e| format!("Failed to create object URL: {e:?}"))?;

    let el = document
        .create_element("a")
        .map_err(|e| format!("Failed to create download link: {e:?}"))?;
    let anchor = el
        .dyn_into::<HtmlAnchorElement>()
        .map_err(|_| "Anchor cast failed.".to_owned())?;
    anchor.set_href(&url);
    anchor.set_download(filename);
    let _ = anchor.set_attribute("style", "display:none");
    if let Some(body) = document.body() {
        let _ = body.append_child(&anchor);
    }
    anchor.click();
    anchor.remove();
    let _ = Url::revoke_object_url(&url);

    Ok(format!("Triggered download for '{filename}'."))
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
        let mb = mailbox.clone();
        let ctx_clone = ctx.clone();
        spawn_local(async move {
            match file.bytes_async().await {
                Ok(bytes) => match String::from_utf8(bytes) {
                    Ok(contents) => mb.push(PlatformEvent::ImportedFile {
                        kind: JsonImportKind::Auto,
                        name,
                        contents,
                    }),
                    Err(err) => mb.push(PlatformEvent::ImportError(format!(
                        "Dropped file '{name}' is not valid UTF-8: {err}"
                    ))),
                },
                Err(err) => mb.push(PlatformEvent::ImportError(format!(
                    "Failed to read dropped file '{name}': {err}"
                ))),
            }
            ctx_clone.request_repaint();
        });
    }
}
