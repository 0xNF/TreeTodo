mod cli;
mod commands;
mod config;
mod config_command;
mod db;
mod headless;
mod logging;

use std::io;
use std::path::Path;
use std::sync::Mutex;

use anyhow::{Context, Result};

use cli::{Cli, Command};
use commands::{AppInfo, AppState};
use config::Loaded;
use db::Db;

fn main() -> Result<()> {
    match run() {
        // The reader of our output has gone away, as in `treetodo list | head -1`.
        Err(e) if is_broken_pipe(&e) => Ok(()),
        result => result,
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse_with_env_help();
    let file = cli.config.as_deref();

    // `config` has to work while the configuration is broken, and without a database.
    let command = match cli.command {
        Some(Command::Config { action }) => {
            return config_command::run(action, file, &cli.settings);
        }
        Some(Command::Item(command)) => Some(command),
        None => None,
    };

    let loaded = config::load(file, &cli.settings)?;
    logging::init(&loaded.config.log)?;
    tracing::info!(path = %loaded.config.data.display(), source = %loaded.data_source, "data");
    match &loaded.path {
        Some(path) => tracing::info!(path = %path.display(), "config"),
        None => tracing::info!("no config file found, using defaults"),
    }

    let mut db = open(&loaded.config.data)?;
    match command {
        Some(command) => headless::run(&mut db, command, cli.json),
        None => window(db, loaded),
    }
}

fn open(path: &Path) -> Result<Db> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("cannot create data directory {}", dir.display()))?;
    }
    Ok(Db::open(path)?)
}

fn window(db: Db, loaded: Loaded) -> Result<()> {
    let info = AppInfo {
        data_path: loaded.config.data.display().to_string(),
        data_source: loaded.data_source.to_string(),
        config_path: loaded.path.map(|path| path.display().to_string()),
        theme: loaded.config.theme,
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

fn is_broken_pipe(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<io::Error>()
        .is_some_and(|e| e.kind() == io::ErrorKind::BrokenPipe)
}
