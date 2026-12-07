mod cli;
mod commands;
mod db;
mod headless;

use std::sync::Mutex;

use anyhow::{Context, Result};

use commands::{AppInfo, AppState};

fn main() -> Result<()> {
    let settings = cli::Settings::load()?;
    let mut db = db::Db::open(&settings.data.path)?;

    if let Some(command) = settings.command {
        return headless::run(&mut db, command, settings.json);
    }

    eprintln!(
        "treetodo: data {} ({})",
        settings.data.path.display(),
        settings.data.source
    );
    match &settings.config_file {
        Some(file) => eprintln!("treetodo: config {} ({})", file.path.display(), file.source),
        None => eprintln!("treetodo: config defaults (no config file found)"),
    }

    let info = AppInfo {
        data_path: settings.data.path.display().to_string(),
        data_source: settings.data.source.to_string(),
        config_path: settings
            .config_file
            .map(|file| file.path.display().to_string()),
        theme: settings.config.theme,
    };

    tauri::Builder::default()
        .manage(AppState {
            db: Mutex::new(db),
            info,
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_info,
            commands::list_nodes,
            commands::create_node,
            commands::update_node,
            commands::access_node,
            commands::delete_node,
            commands::move_node,
            commands::swap_with_parent,
        ])
        .run(tauri::generate_context!())
        .context("failed to run the application")
}
