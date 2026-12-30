//! `treetodo config`: never opens or creates the database.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::cli::ConfigAction;
use crate::config::{self, Settings};

pub fn run(action: ConfigAction, file: Option<&Path>, cli: &Settings) -> Result<()> {
    let mut out = io::stdout().lock();
    match action {
        ConfigAction::Show => {
            let loaded = config::load(file, cli)?;
            match loaded.path {
                Some(path) => writeln!(out, "# config file: {}", path.display())?,
                None => writeln!(out, "# config file: none")?,
            }
            write!(out, "{}", loaded.merged)?;
        }
        ConfigAction::Validate => match config::load(file, cli)?.path {
            Some(path) => writeln!(out, "valid: {}", path.display())?,
            None => writeln!(out, "valid (no config file)")?,
        },
        ConfigAction::Path => {
            let path = config::file_in_use(file)?.map_or_else(|| config::file_to_create(file), Ok);
            writeln!(out, "{}", path?.display())?;
        }
        ConfigAction::Init { force } => {
            let path = config::file_to_create(file)?;
            if path.exists() && !force {
                bail!("{} exists; use --force to overwrite it", path.display());
            }
            if let Some(dir) = path.parent() {
                fs::create_dir_all(dir)
                    .with_context(|| format!("cannot create {}", dir.display()))?;
            }
            fs::write(&path, include_str!("../config.example.toml"))
                .with_context(|| format!("cannot write {}", path.display()))?;
            writeln!(out, "created {}", path.display())?;
        }
    }
    Ok(())
}
