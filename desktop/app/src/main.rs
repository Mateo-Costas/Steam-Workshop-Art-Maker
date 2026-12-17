//! WorkshopArt desktop application: a Tauri shell around `wkart-engine`.
//!
//! The interface lives in `desktop/web` (plain HTML, CSS and JavaScript); this
//! crate owns the windows, runs the engine jobs off the UI thread and drives
//! the Steam upload window.
//!
//! `WorkshopArt.exe --upload-tool [--fragments FILE ...] [--preset KEY]` opens
//! only the Upload Tool, like the Python build did.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod jobs;
mod logging;
mod state;
mod uploader;
mod windows;

use std::path::PathBuf;
use std::sync::Arc;

use tauri::{Manager, RunEvent, WindowEvent};
use wkart_engine::{paths, AppPaths, Config, Engine};

/// Version shown to the user (title bar, splash, help, reports).
pub const APP_VERSION: &str = "2.1";

/// Command line of the Upload Tool mode.
#[derive(Debug, Default, PartialEq)]
pub struct Cli {
    pub upload_tool: bool,
    pub fragments: Vec<PathBuf>,
    pub preset: Option<String>,
}

/// `[--upload-tool] [--fragments FILE ...] [--preset KEY]`, parsed like
/// `upload_tool.parse_cli_args`: the file list ends at the next `--` option.
pub fn parse_cli(args: &[String]) -> Cli {
    let mut cli = Cli {
        upload_tool: args.iter().any(|a| a == "--upload-tool"),
        ..Cli::default()
    };
    if let Some(start) = args.iter().position(|a| a == "--fragments") {
        cli.fragments = args[start + 1..]
            .iter()
            .take_while(|a| !a.starts_with("--"))
            .map(PathBuf::from)
            .collect();
    }
    if let Some(at) = args.iter().position(|a| a == "--preset") {
        cli.preset = args.get(at + 1).cloned();
    }
    cli
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cli = parse_cli(&args);

    let app_paths = paths::init(AppPaths::detect());
    app_paths.ensure_dirs();
    logging::init(&app_paths.logs_dir);
    let config = Arc::new(Config::load(&app_paths.config_file));
    let engine = Arc::new(Engine::new(config));
    let upload_only = cli.upload_tool;
    let app_state = state::AppState::new(
        engine,
        state::UploadInit {
            files: cli.fragments,
            preset: cli.preset,
        },
    );

    let built = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(app_state)
        .invoke_handler(commands::handler())
        .setup(move |app| {
            logging::attach(app.handle().clone());
            if upload_only {
                windows::open_upload(app.handle())?;
            } else {
                windows::open_main(app.handle())?;
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::Destroyed = event {
                windows::on_destroyed(window.app_handle(), window.label());
            }
        })
        .build(tauri::generate_context!());

    let app = match built {
        Ok(app) => app,
        Err(e) => {
            log::error!("No se pudo iniciar la interfaz: {e}");
            std::process::exit(1);
        }
    };
    app.run(move |_handle, event| {
        if let RunEvent::Exit = event {
            // The Upload Tool started on its own may run next to the main
            // application: only the main application owns the temp folder.
            if !upload_only {
                let _ = std::fs::remove_dir_all(&paths::get().temp_dir);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn cli_matches_the_python_parser() {
        let cli = parse_cli(&args(&[
            "--upload-tool",
            "--fragments",
            "a.gif",
            "b.gif",
            "--preset",
            "artwork_2part",
        ]));
        assert!(cli.upload_tool);
        assert_eq!(
            cli.fragments,
            vec![PathBuf::from("a.gif"), PathBuf::from("b.gif")]
        );
        assert_eq!(cli.preset.as_deref(), Some("artwork_2part"));

        let cli = parse_cli(&args(&["--preset", "featured_630", "--fragments", "x.gif"]));
        assert!(!cli.upload_tool);
        assert_eq!(cli.fragments, vec![PathBuf::from("x.gif")]);
        assert_eq!(cli.preset.as_deref(), Some("featured_630"));

        assert_eq!(parse_cli(&args(&["--preset"])), Cli::default());
        assert_eq!(parse_cli(&[]), Cli::default());
    }
}
