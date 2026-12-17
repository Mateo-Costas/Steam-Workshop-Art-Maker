//! The application windows.
//!
//! Windows are created here, never from the configuration file:
//!
//! | label            | page               | opened by                               |
//! |------------------|--------------------|-----------------------------------------|
//! | `main`           | `index.html`       | start-up                                |
//! | `upload`         | `upload.html`      | start-up (`--upload-tool`) or step 4    |
//! | `steam`          | steamcommunity.com | the Upload Tool (log-in and uploads)    |
//! | `report-{id}`    | `report.html`      | an AI job that produced a report        |
//! | `fragpreview-{id}` | `fragpreview.html` | "how it will look on Steam"           |
//!
//! A secondary page asks for what it shows with [`window_args`], keyed by its
//! own label, so no file path ever travels in a URL.

use serde::Serialize;
use serde_json::{json, Value};
use tauri::window::Color;
use tauri::{
    AppHandle, Emitter, Manager, State, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};
use wkart_engine::presets::Preset;

use crate::state::{lock, AppState};
use crate::APP_VERSION;

pub const MAIN: &str = "main";
pub const UPLOAD: &str = "upload";
pub const STEAM: &str = "steam";
const REPORT_PREFIX: &str = "report-";
const PREVIEW_PREFIX: &str = "fragpreview-";

/// Window background while the page loads (theme `BG_PRIMARY`, #0d1117).
const BACKGROUND: Color = Color(13, 17, 23, 255);

type Builder<'a> = WebviewWindowBuilder<'a, tauri::Wry, AppHandle>;

fn page<'a>(app: &'a AppHandle, label: &str, file: &str) -> Builder<'a> {
    let builder = WebviewWindowBuilder::new(app, label, WebviewUrl::App(file.into()));
    devtools_port(builder.background_color(BACKGROUND))
}

/// Debug builds open the web views to the DevTools protocol on the port in
/// `WKART_DEVTOOLS_PORT`, so the windows can be driven by a test. All the web
/// views of the app share one browser, so they must all get the same flags;
/// the first flag is WebView2's default, which setting any flag replaces.
fn devtools_port(builder: Builder<'_>) -> Builder<'_> {
    #[cfg(debug_assertions)]
    if let Some(port) = std::env::var("WKART_DEVTOOLS_PORT")
        .ok()
        .and_then(|port| port.trim().parse::<u16>().ok())
    {
        return builder.additional_browser_args(&format!(
            "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --remote-debugging-port={port}"
        ));
    }
    builder
}

/// The main window: 1150x760, never smaller than 900x600 (app.py).
pub fn open_main(app: &AppHandle) -> tauri::Result<()> {
    page(app, MAIN, "index.html")
        .title(format!("WorkshopArt v{APP_VERSION}"))
        .inner_size(1150.0, 760.0)
        .min_inner_size(900.0, 600.0)
        .center()
        .build()?;
    Ok(())
}

/// The Upload Tool (760x760, upload_tool.py). When it is already open it gets
/// the new files through the `upload-init` event and comes to the front.
pub fn open_upload(app: &AppHandle) -> tauri::Result<()> {
    if let Some(window) = app.get_webview_window(UPLOAD) {
        let init = lock(&app.state::<AppState>().upload_init).clone();
        let _ = window.emit_to(UPLOAD, "upload-init", init);
        let _ = window.unminimize();
        return window.set_focus();
    }
    page(app, UPLOAD, "upload.html")
        .title("WorkshopArt - Upload Tool")
        .inner_size(760.0, 760.0)
        .min_inner_size(620.0, 560.0)
        .center()
        .build()?;
    Ok(())
}

/// The Steam window: the user's own Steam session lives in it, and the
/// uploader fills Steam's form inside it. It loads `url` and is created on
/// first use. Remote pages get no command at all (see the capabilities).
pub fn steam_window(app: &AppHandle, url: Url) -> tauri::Result<WebviewWindow> {
    if let Some(window) = app.get_webview_window(STEAM) {
        window.navigate(url)?;
        return Ok(window);
    }
    devtools_port(WebviewWindowBuilder::new(
        app,
        STEAM,
        WebviewUrl::External(url),
    ))
    .initialization_script(crate::uploader::PAGE_HOOKS)
    .title("Steam - WorkshopArt")
    .inner_size(1000.0, 760.0)
    .center()
    .build()
}

/// One quality report (900x700, quality_report.py), kept above the main window.
pub fn open_report(app: &AppHandle, id: u32) -> tauri::Result<()> {
    let label = format!("{REPORT_PREFIX}{id}");
    lock(&app.state::<AppState>().window_args).insert(label.clone(), json!({ "id": id }));
    let mut builder = page(app, &label, "report.html")
        .title("Quality Report - WorkshopArt")
        .inner_size(900.0, 700.0)
        .min_inner_size(700.0, 520.0)
        .center();
    if let Some(main) = app.get_webview_window(MAIN) {
        builder = builder.parent(&main)?;
    }
    builder.build()?;
    Ok(())
}

/// The fragment preview. It starts hidden: the page sizes the window to the
/// preset's layout, then shows it.
pub fn open_fragment_preview(
    app: &AppHandle,
    id: u32,
    source: &std::path::Path,
    preset: &str,
) -> tauri::Result<()> {
    let label = format!("{PREVIEW_PREFIX}{id}");
    lock(&app.state::<AppState>().window_args)
        .insert(label.clone(), json!({ "source": source, "preset": preset }));
    let mut builder = page(app, &label, "fragpreview.html")
        .title("WorkshopArt")
        .inner_size(740.0, 640.0)
        .resizable(false)
        .visible(false)
        .center();
    if let Some(main) = app.get_webview_window(MAIN) {
        builder = builder.parent(&main)?;
    }
    builder.build()?;
    Ok(())
}

/// What the calling window was opened to show (`null` for main and upload).
#[tauri::command]
pub fn window_args(window: WebviewWindow, state: State<'_, AppState>) -> Value {
    lock(&state.window_args)
        .get(window.label())
        .cloned()
        .unwrap_or(Value::Null)
}

/// Give the calling window an inner size of `width` x `height` and, when
/// given, a title. The first call centres and shows it (the fragment preview,
/// sized to its preset); later calls keep it where the user left it.
#[tauri::command]
pub fn fit_window(
    window: WebviewWindow,
    width: f64,
    height: f64,
    title: Option<String>,
) -> Result<(), String> {
    if let Some(title) = title {
        window.set_title(&title).map_err(|e| e.to_string())?;
    }
    let size = tauri::LogicalSize::new(width.max(1.0), height.max(1.0));
    window.set_size(size).map_err(|e| e.to_string())?;
    if window.is_visible().unwrap_or(true) {
        return Ok(());
    }
    window.center().map_err(|e| e.to_string())?;
    window.show().map_err(|e| e.to_string())?;
    window.set_focus().map_err(|e| e.to_string())
}

/// A window was destroyed: stop what belonged to it.
pub fn on_destroyed(app: &AppHandle, label: &str) {
    let state = app.state::<AppState>();
    lock(&state.window_args).remove(label);
    match label {
        MAIN => {
            if let Some(job) = lock(&state.job).as_ref() {
                job.cancel();
            }
            lock(&state.preview).take();
            for (other, window) in app.webview_windows() {
                if other.starts_with(REPORT_PREFIX) || other.starts_with(PREVIEW_PREFIX) {
                    let _ = window.close();
                }
            }
        }
        UPLOAD => {
            crate::uploader::cancel(&state);
            if let Some(steam) = app.get_webview_window(STEAM) {
                let _ = steam.close();
            }
        }
        // The upload runs inside the Steam window: closing it stops the upload.
        STEAM => crate::uploader::cancel(&state),
        _ => {
            if let Some(id) = label
                .strip_prefix(REPORT_PREFIX)
                .and_then(|id| id.parse::<u32>().ok())
            {
                lock(&state.reports).remove(&id);
            }
        }
    }
}

// ----------------------------------------------------------------------
// Fragment preview layout (fragment_preview.py `_Layout`)
// ----------------------------------------------------------------------

/// Margin around the fragments, gap between them, top bar height and the
/// largest canvas of the preview, in pixels.
pub const PREVIEW_PAD: u32 = 18;
pub const PREVIEW_GAP: u32 = 4;
pub const PREVIEW_BAR_H: u32 = 40;
const PREVIEW_MAX_W: f64 = 700.0;
const PREVIEW_MAX_H: f64 = 520.0;

/// Display geometry of one preset for a given source size.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PreviewLayout {
    /// Size the source is filled and cropped to.
    pub canvas: (u32, u32),
    /// `(left, width)` of each fragment on that canvas.
    pub parts: Vec<(u32, u32)>,
    /// Size of the whole picture: bar, margins, fragments and gaps.
    pub width: u32,
    pub height: u32,
}

/// Python's `round()`: halves go to the even neighbour.
fn py_round(value: f64) -> u32 {
    value.round_ties_even().max(0.0) as u32
}

impl PreviewLayout {
    pub fn new(preset: &Preset, src_w: u32, src_h: u32) -> Self {
        let total_w = preset.total_w as f64;
        let canvas_h = match preset.fixed_h {
            Some(h) if h > 0 => h as f64,
            _ => (2 * py_round(src_h as f64 * total_w / src_w.max(1) as f64 / 2.0)).max(2) as f64,
        };
        let count = preset.parts.len().max(1) as u32;
        let gaps = PREVIEW_GAP * (count - 1);
        let scale = ((PREVIEW_MAX_W - gaps as f64) / total_w).min(PREVIEW_MAX_H / canvas_h);
        let canvas = (
            py_round(total_w * scale).max(1),
            py_round(canvas_h * scale).max(1),
        );
        let parts: Vec<(u32, u32)> = preset
            .parts
            .iter()
            .map(|part| {
                (
                    py_round(part.left as f64 * scale),
                    py_round(part.width as f64 * scale).max(1),
                )
            })
            .collect();
        let width = parts.iter().map(|(_, w)| w).sum::<u32>() + gaps + 2 * PREVIEW_PAD;
        let height = PREVIEW_BAR_H + canvas.1 + 2 * PREVIEW_PAD;
        PreviewLayout {
            canvas,
            parts,
            width,
            height,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wkart_engine::presets;

    fn layout(key: &str, w: u32, h: u32) -> PreviewLayout {
        PreviewLayout::new(&presets::builtin(key).unwrap(), w, h)
    }

    /// Expected values printed by fragment_preview.py `_Layout` with the default configuration.
    #[test]
    fn preview_layout_matches_python() {
        type Case = (
            &'static str,
            u32,
            u32,
            (u32, u32),
            &'static [(u32, u32)],
            u32,
            u32,
        );
        let cases: &[Case] = &[
            (
                "workshop_5part",
                1920,
                1080,
                (684, 380),
                &[(0, 136), (136, 136), (272, 136), (408, 136), (545, 136)],
                732,
                456,
            ),
            (
                "artwork_2part",
                1000,
                1500,
                (347, 520),
                &[(0, 290), (290, 57)],
                387,
                596,
            ),
            (
                "artwork_2part",
                1920,
                1080,
                (696, 390),
                &[(0, 581), (581, 115)],
                736,
                466,
            ),
            (
                "panorama_5_630",
                3000,
                360,
                (684, 78),
                &[(0, 137), (137, 137), (274, 137), (410, 137), (547, 137)],
                737,
                154,
            ),
            ("featured_630", 640, 361, (700, 396), &[(0, 700)], 736, 472),
            (
                "workshop_5slot_119",
                500,
                500,
                (684, 137),
                &[(0, 137), (137, 137), (274, 137), (410, 137), (547, 137)],
                737,
                213,
            ),
            (
                "artwork_4grid",
                980,
                2000,
                (688, 172),
                &[(0, 172), (172, 172), (344, 172), (516, 172)],
                736,
                248,
            ),
            (
                "screenshot_4grid",
                1,
                0,
                (688, 95),
                &[(0, 172), (172, 172), (344, 172), (516, 172)],
                736,
                171,
            ),
        ];
        for &(key, w, h, canvas, parts, width, height) in cases {
            let got = layout(key, w, h);
            assert_eq!(
                got,
                PreviewLayout {
                    canvas,
                    parts: parts.to_vec(),
                    width,
                    height
                },
                "{key} {w}x{h}"
            );
        }
    }

    #[test]
    fn python_round_sends_halves_to_even() {
        assert_eq!(py_round(0.5), 0);
        assert_eq!(py_round(1.5), 2);
        assert_eq!(py_round(2.5), 2);
        assert_eq!(py_round(2.6), 3);
    }
}
