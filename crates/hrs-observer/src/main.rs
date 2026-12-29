#![forbid(unsafe_code)]
#![deny(clippy::disallowed_types)]

#[cfg(not(target_arch = "wasm32"))]
fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("HRS Observer — 2D Debugger & Fork Sandbox")
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([960.0, 640.0]),
        ..eframe::NativeOptions::default()
    };
    eframe::run_native(
        "hrs-observer",
        options,
        Box::new(|cc| Ok(Box::new(hrs_observer::ObserverApp::new(cc)))),
    )
}

#[cfg(target_arch = "wasm32")]
fn main() {
    use wasm_bindgen::JsCast;

    eframe::WebLogger::init(log::LevelFilter::Info).ok();
    let web_options = eframe::WebOptions::default();

    wasm_bindgen_futures::spawn_local(async move {
        let Some(window) = web_sys::window() else {
            return;
        };
        let Some(document) = window.document() else {
            return;
        };
        let loading_el = document.get_element_by_id("hrs_loading");
        let loading_msg = document.get_element_by_id("hrs_loading_msg");

        let canvas = match document
            .get_element_by_id("hrs_observer_canvas")
            .and_then(|el| el.dyn_into::<web_sys::HtmlCanvasElement>().ok())
        {
            Some(c) => c,
            None => {
                set_loading_error(
                    loading_el.as_ref(),
                    loading_msg.as_ref(),
                    "Missing <canvas id=\"hrs_observer_canvas\"> element.",
                );
                return;
            }
        };

        let start_result = eframe::WebRunner::new()
            .start(
                canvas,
                web_options,
                Box::new(|cc| Ok(Box::new(hrs_observer::ObserverApp::new(cc)))),
            )
            .await;

        match start_result {
            Ok(()) => {
                if let Some(el) = loading_el {
                    let _ = el.set_attribute("class", "is-hidden");
                }
            }
            Err(err) => {
                set_loading_error(
                    loading_el.as_ref(),
                    loading_msg.as_ref(),
                    &format!("Failed to start WebGL2/WASM observer: {err:?}"),
                );
            }
        }
    });
}

#[cfg(target_arch = "wasm32")]
fn set_loading_error(
    loading_el: Option<&web_sys::Element>,
    loading_msg: Option<&web_sys::Element>,
    message: &str,
) {
    if let Some(el) = loading_el {
        let _ = el.set_attribute("class", "is-error");
    }
    if let Some(msg) = loading_msg {
        msg.set_text_content(Some(message));
    }
}
