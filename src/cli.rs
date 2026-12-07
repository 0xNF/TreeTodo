//! Command line parsing and resolution of the data and config file locations.
//!
//! Both files are located with the same priority order:
//!
//! 1. command line argument (`--data`, `--config`)
//! 2. environment variable (`TREETODO_DATA`, `TREETODO_CONFIG`)
//! 3. XDG base directory (`$XDG_DATA_HOME/treetodo/treetodo.db`,
//!    `$XDG_CONFIG_HOME/treetodo/config.toml`), if the file exists there
//! 4. co-located: the current working directory (`./treetodo.db`,
//!    `./treetodo.toml`)

use std::env;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::parser::ValueSource;
use clap::{ArgMatches, Args, CommandFactory, FromArgMatches, Parser, Subcommand};
use serde::{Deserialize, Serialize};

use crate::db::State;

const APP_DIR: &str = "treetodo";
const DATA_FILE: &str = "treetodo.db";
const XDG_CONFIG_FILE: &str = "config.toml";
const LOCAL_CONFIG_FILE: &str = "treetodo.toml";

const AFTER_HELP: &str = "\
With no COMMAND the window opens. With a COMMAND the program acts on the same
database, prints the result and exits, so scripts and LLM agents can use it.

Items are referred to by the numeric id shown in the outline:

    [ ] 1 Plan trip          [ ] unchecked
      [~] 2 Book flights     [~] in progress
      [x] 3 Renew passport   [x] done

State changes carry up the tree: a parent becomes done when all its children
are, an unchecked or newly added child unchecks its done ancestors, and an
in-progress child marks its ancestors in progress up to the first done one.

Each item records created, modified and accessed times (UTC), printed by
`show` and included in --json output. `show` counts as an access.

Errors go to stderr with a non-zero exit status.

Examples:
    treetodo list
    treetodo list 2 --json
    treetodo show 2
    treetodo add \"Pack bags\" --parent 1 --description \"Carry-on only\"
    treetodo add \"Check in\" --after 2
    treetodo edit 2 --state done
    treetodo move 3 --before 2
    treetodo move 3 --root
    treetodo swap 2
    treetodo delete 1 --recursive";

/// A simple tree-view based todo list.
#[derive(Parser, Debug)]
#[command(version, about, after_help = AFTER_HELP)]
struct Cli {
    /// SQLite database file (created if missing)
    #[arg(short, long, global = true, env = "TREETODO_DATA", value_name = "FILE")]
    data: Option<PathBuf>,

    /// TOML configuration file
    #[arg(
        short,
        long,
        global = true,
        env = "TREETODO_CONFIG",
        value_name = "FILE"
    )]
    config: Option<PathBuf>,

    /// Print command results as JSON instead of text
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Print the tree, or the subtree under one item, as an outline
    List {
        /// Only this item and its descendants
        id: Option<i64>,
    },
    /// Print one item in full, including its description
    Show { id: i64 },
    /// Add an item (at the end of the root level unless placed)
    Add {
        title: String,
        #[command(flatten)]
        position: Position,
        #[arg(long, value_name = "TEXT")]
        description: Option<String>,
        /// #rrggbb
        #[arg(long)]
        color: Option<String>,
        #[arg(long, value_enum)]
        state: Option<State>,
    },
    /// Change an item's title, description, color or state
    Edit {
        id: i64,
        #[arg(long)]
        title: Option<String>,
        #[arg(long, value_name = "TEXT")]
        description: Option<String>,
        /// #rrggbb, or "" to clear
        #[arg(long)]
        color: Option<String>,
        #[arg(long, value_enum)]
        state: Option<State>,
    },
    /// Move an item, together with its descendants
    Move {
        id: i64,
        #[command(flatten)]
        destination: Destination,
    },
    /// Switch an item with its parent: each takes the other's place and children
    Swap { id: i64 },
    /// Delete an item
    Delete {
        id: i64,
        /// Also delete its descendants (required if it has any)
        #[arg(long)]
        recursive: bool,
    },
}

/// Where `add` puts the new item.
#[derive(Args, Debug)]
#[group(multiple = false)]
pub struct Position {
    /// As the last child of this item
    #[arg(long, value_name = "ID")]
    pub parent: Option<i64>,
    /// As the sibling just before this item
    #[arg(long, value_name = "ID")]
    pub before: Option<i64>,
    /// As the sibling just after this item
    #[arg(long, value_name = "ID")]
    pub after: Option<i64>,
}

/// Where `move` puts the item.
#[derive(Args, Debug)]
#[group(required = true, multiple = false)]
pub struct Destination {
    /// As the last child of this item
    #[arg(long, value_name = "ID")]
    pub parent: Option<i64>,
    /// To the end of the root level
    #[arg(long)]
    pub root: bool,
    /// As the sibling just before this item
    #[arg(long, value_name = "ID")]
    pub before: Option<i64>,
    /// As the sibling just after this item
    #[arg(long, value_name = "ID")]
    pub after: Option<i64>,
}

/// Which tier of the priority order a path came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Cli,
    Env,
    Xdg,
    Local,
}

impl Source {
    fn is_explicit(self) -> bool {
        matches!(self, Source::Cli | Source::Env)
    }
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Source::Cli => "command line",
            Source::Env => "environment",
            Source::Xdg => "XDG directory",
            Source::Local => "working directory",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Located {
    pub path: PathBuf,
    pub source: Source,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub theme: Theme,
}

pub struct Settings {
    pub data: Located,
    /// `None` when no config file was found and defaults are in use.
    pub config_file: Option<Located>,
    pub config: Config,
    /// The subcommand to run instead of opening the window, if any.
    pub command: Option<Command>,
    pub json: bool,
}

impl Settings {
    /// Parse the command line (exiting on `--help` or bad usage) and resolve
    /// the data and config locations.
    pub fn load() -> Result<Self> {
        let matches = Cli::command().get_matches();
        let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());
        let cwd = env::current_dir().context("cannot determine the working directory")?;

        let data = locate(
            explicit(&matches, "data"),
            xdg_home("XDG_DATA_HOME", ".local/share").map(|d| d.join(APP_DIR).join(DATA_FILE)),
            cwd.join(DATA_FILE),
        );
        if let Some(dir) = data.path.parent().filter(|d| !d.as_os_str().is_empty()) {
            fs::create_dir_all(dir)
                .with_context(|| format!("cannot create data directory {}", dir.display()))?;
        }

        let config_file = locate(
            explicit(&matches, "config"),
            xdg_home("XDG_CONFIG_HOME", ".config").map(|d| d.join(APP_DIR).join(XDG_CONFIG_FILE)),
            cwd.join(LOCAL_CONFIG_FILE),
        );
        let (config, config_file) = match load_config(&config_file)? {
            Some(config) => (config, Some(config_file)),
            None => (Config::default(), None),
        };

        Ok(Settings {
            data,
            config_file,
            config,
            command: cli.command,
            json: cli.json,
        })
    }
}

/// The value of a path argument given on the command line or via its
/// environment variable, if any.
fn explicit(matches: &ArgMatches, id: &str) -> Option<Located> {
    let path = matches.get_one::<PathBuf>(id)?.clone();
    let source = match matches.value_source(id)? {
        ValueSource::EnvVariable => Source::Env,
        _ => Source::Cli,
    };
    Some(Located { path, source })
}

/// An XDG base directory: `$var` if set to an absolute path (the spec says
/// relative values must be ignored), otherwise `$HOME/default`.
fn xdg_home(var: &str, default: &str) -> Option<PathBuf> {
    env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").map(|home| Path::new(&home).join(default)))
}

/// Apply the priority order. The XDG candidate only wins if the file already
/// exists, so a fresh setup falls through to the co-located file.
fn locate(explicit: Option<Located>, xdg: Option<PathBuf>, local: PathBuf) -> Located {
    if let Some(located) = explicit {
        return located;
    }
    if let Some(path) = xdg.filter(|p| p.is_file()) {
        return Located {
            path,
            source: Source::Xdg,
        };
    }
    Located {
        path: local,
        source: Source::Local,
    }
}

/// Read the config file. A missing file is only an error when the user named
/// it explicitly; otherwise `None` means "use defaults".
fn load_config(file: &Located) -> Result<Option<Config>> {
    let path = &file.path;
    if !path.is_file() {
        if file.source.is_explicit() {
            bail!("config file {} does not exist", path.display());
        }
        return Ok(None);
    }
    let text = fs::read_to_string(path)
        .with_context(|| format!("cannot read config file {}", path.display()))?;
    let config =
        toml::from_str(&text).with_context(|| format!("invalid config file {}", path.display()))?;
    Ok(Some(config))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("treetodo-test-{}-{name}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn explicit_beats_everything() {
        let dir = tmp("explicit");
        let xdg = dir.join("xdg.db");
        fs::write(&xdg, "").unwrap();
        let given = Located {
            path: "given.db".into(),
            source: Source::Env,
        };
        assert_eq!(
            locate(Some(given.clone()), Some(xdg), dir.join("local.db")),
            given
        );
    }

    #[test]
    fn xdg_wins_only_when_file_exists() {
        let dir = tmp("xdg");
        let xdg = dir.join("xdg.db");
        let local = dir.join("local.db");

        let located = locate(None, Some(xdg.clone()), local.clone());
        assert_eq!(
            (located.path, located.source),
            (local.clone(), Source::Local)
        );

        fs::write(&xdg, "").unwrap();
        let located = locate(None, Some(xdg.clone()), local);
        assert_eq!((located.path, located.source), (xdg, Source::Xdg));
    }

    #[test]
    fn cli_and_env_sources_are_distinguished() {
        let m = Cli::command().get_matches_from(["treetodo", "--data", "a.db"]);
        assert_eq!(explicit(&m, "data").unwrap().source, Source::Cli);
        assert!(explicit(&m, "config").is_none() || env::var_os("TREETODO_CONFIG").is_some());
    }

    #[test]
    fn config_parsing() {
        let dir = tmp("config");
        let path = dir.join("c.toml");
        let file = |source| Located {
            path: path.clone(),
            source,
        };

        assert!(load_config(&file(Source::Local)).unwrap().is_none());
        assert!(load_config(&file(Source::Cli)).is_err());

        fs::write(&path, "theme = \"dark\"\n").unwrap();
        let config = load_config(&file(Source::Cli)).unwrap().unwrap();
        assert_eq!(config.theme, Theme::Dark);

        fs::write(&path, "bogus = 1\n").unwrap();
        assert!(load_config(&file(Source::Local)).is_err());
    }
}
