//! Layered configuration: command line > config file > environment > defaults.
//!
//! The config file and, unless a layer sets it, the database are looked for in the user's
//! directories first (`$XDG_CONFIG_HOME/treetodo/config.toml`, `$XDG_DATA_HOME/treetodo/treetodo.db`)
//! and then in the working directory (`./treetodo.toml`, `./treetodo.db`).
//!
//! To add a setting: add it to `Settings`, `Settings::defaults`, `Config` and
//! `config.example.toml`. The flag, the variable, the file key and `config show` follow.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::{env, fmt, fs, io};

use clap::{Args, FromArgMatches, ValueEnum};
use directories::BaseDirs;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tracing_subscriber::EnvFilter;

const APP_NAME: &str = env!("CARGO_PKG_NAME");
const ENV_PREFIX: &str = "TREETODO";
const DATA_FILE: &str = "treetodo.db";
const USER_CONFIG_FILE: &str = "config.toml";
const LOCAL_CONFIG_FILE: &str = "treetodo.toml";

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("cannot determine the working directory")]
    WorkingDirectory(#[source] io::Error),
    #[error("no home directory; name a file with --config")]
    NoHome,
    #[error("config file {} does not exist", .0.display())]
    Missing(PathBuf),
    #[error("cannot read config file {}", path.display())]
    Read { path: PathBuf, source: io::Error },
    #[error("invalid config file {}", path.display())]
    Parse {
        path: PathBuf,
        source: Box<toml::de::Error>,
    },
    #[error("invalid environment variable {name}: {reason}")]
    Env { name: String, reason: String },
    #[error("cannot represent the settings as TOML")]
    Serialize(#[from] toml::ser::Error),
    #[error("a setting is missing or has the wrong type")]
    Incomplete(#[source] Box<toml::de::Error>),
    #[error("invalid setting `{name}`: {reason}")]
    Invalid { name: &'static str, reason: String },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

// What one layer may set. All optional, so that "not given" differs from "given as the default".
//
// Do not use clap's `env` or `default_value` here: clap would report such values as if they came
// from the command line, and they would override the config file.
//
// These are plain comments because clap would show a doc comment here as the text of `--help`.
#[derive(Debug, Default, Args, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Settings {
    /// SQLite database file (created if missing)
    #[arg(short, long, global = true, value_name = "FILE")]
    pub data: Option<PathBuf>,

    /// Colors of the window
    #[arg(long, global = true, value_enum)]
    pub theme: Option<Theme>,

    /// Log filter for stderr, such as "info"
    #[arg(long, global = true, value_name = "FILTER")]
    pub log: Option<String>,
}

impl Settings {
    /// Without `data`, whose default depends on which files exist.
    fn defaults() -> Self {
        Self {
            data: None,
            theme: Some(Theme::default()),
            log: Some("warn".into()),
        }
    }
}

/// The merged and validated configuration that the rest of the program uses.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Config {
    pub data: PathBuf,
    pub theme: Theme,
    pub log: String,
}

impl Config {
    /// Rules go here and not into clap value parsers, which never see values from the file.
    fn validate(&self) -> Result<(), ConfigError> {
        EnvFilter::try_new(&self.log).map_err(|e| ConfigError::Invalid {
            name: "log",
            reason: e.to_string(),
        })?;
        Ok(())
    }
}

/// Where a value came from. The window shows it for the database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Default,
    WorkingDirectory,
    UserDirectory,
    Env,
    File,
    CommandLine,
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Default => "default",
            Self::WorkingDirectory => "working directory",
            Self::UserDirectory => "XDG directory",
            Self::Env => "environment",
            Self::File => "config file",
            Self::CommandLine => "command line",
        })
    }
}

/// Every setting that has a value, with the layer it came from.
#[derive(Debug)]
pub struct Merged(BTreeMap<String, (toml::Value, Source)>);

impl Merged {
    /// Layers go from the lowest precedence to the highest.
    fn new(layers: [(Source, &Settings); 5]) -> Result<Self, ConfigError> {
        let mut values = BTreeMap::new();
        for (source, settings) in layers {
            for (key, value) in toml::Table::try_from(settings)? {
                values.insert(key, (value, source));
            }
        }
        Ok(Self(values))
    }

    fn to_config(&self) -> Result<Config, ConfigError> {
        let table: toml::Table = self
            .0
            .iter()
            .map(|(key, (value, _))| (key.clone(), value.clone()))
            .collect();
        let config: Config = table
            .try_into()
            .map_err(|e| ConfigError::Incomplete(Box::new(e)))?;
        config.validate()?;
        Ok(config)
    }
}

impl fmt::Display for Merged {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (key, (value, source)) in &self.0 {
            writeln!(f, "{key} = {value}  # {source}")?;
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct Loaded {
    pub config: Config,
    pub data_source: Source,
    pub merged: Merged,
    /// The config file that was read, if there was one.
    pub path: Option<PathBuf>,
}

/// Merge all layers. `explicit` is the file named with `--config`, which must exist.
pub fn load(explicit: Option<&Path>, cli: &Settings) -> Result<Loaded, ConfigError> {
    let path = file_in_use(explicit)?;
    let file = match &path {
        Some(path) => read(path, BaseDirs::new().as_ref().map(BaseDirs::home_dir))?,
        None => Settings::default(),
    };
    let env = env_layer(|name| env::var_os(name))?;

    let user_file = BaseDirs::new().map(|d| d.data_dir().join(APP_NAME).join(DATA_FILE));
    let (data, found_in) = default_data(user_file, &working_directory()?);
    let found = Settings {
        data: Some(data),
        ..Settings::default()
    };

    let merged = Merged::new([
        (Source::Default, &Settings::defaults()),
        (found_in, &found),
        (Source::Env, &env),
        (Source::File, &file),
        (Source::CommandLine, cli),
    ])?;
    Ok(Loaded {
        config: merged.to_config()?,
        data_source: merged.0["data"].1,
        merged,
        path,
    })
}

fn working_directory() -> Result<PathBuf, ConfigError> {
    env::current_dir().map_err(ConfigError::WorkingDirectory)
}

/// The user's own file only counts if it exists already, so a fresh setup uses the working
/// directory.
fn default_data(user_file: Option<PathBuf>, working_directory: &Path) -> (PathBuf, Source) {
    match user_file.filter(|path| path.is_file()) {
        Some(path) => (path, Source::UserDirectory),
        None => (working_directory.join(DATA_FILE), Source::WorkingDirectory),
    }
}

fn user_config_file() -> Option<PathBuf> {
    BaseDirs::new().map(|d| d.config_dir().join(APP_NAME).join(USER_CONFIG_FILE))
}

/// The config file to read: the one that was named, or else the first that exists.
pub fn file_in_use(explicit: Option<&Path>) -> Result<Option<PathBuf>, ConfigError> {
    if let Some(path) = explicit {
        return Ok(Some(path.into()));
    }
    let local = working_directory()?.join(LOCAL_CONFIG_FILE);
    Ok([user_config_file(), Some(local)]
        .into_iter()
        .flatten()
        .find(|path| path.is_file()))
}

/// Where `config init` writes.
pub fn file_to_create(explicit: Option<&Path>) -> Result<PathBuf, ConfigError> {
    explicit
        .map(Path::to_path_buf)
        .or_else(user_config_file)
        .ok_or(ConfigError::NoHome)
}

fn read(path: &Path, home: Option<&Path>) -> Result<Settings, ConfigError> {
    let text = fs::read_to_string(path).map_err(|source| match source.kind() {
        io::ErrorKind::NotFound => ConfigError::Missing(path.into()),
        _ => ConfigError::Read {
            path: path.into(),
            source,
        },
    })?;
    let mut settings: Settings = toml::from_str(&text).map_err(|e| ConfigError::Parse {
        path: path.into(),
        source: Box::new(e),
    })?;
    // No shell expands `~` in a file, and a path in it must not depend on where the program starts.
    settings.data = settings
        .data
        .map(|data| match (data.strip_prefix("~"), home) {
            (Ok(rest), Some(home)) => home.join(rest),
            _ => path.parent().unwrap_or(Path::new("")).join(data),
        });
    Ok(settings)
}

/// `--some-flag` is `TREETODO_SOME_FLAG`.
fn env_name(long: &str) -> String {
    format!("{ENV_PREFIX}_{}", long.replace('-', "_").to_uppercase())
}

/// Read each setting's variable and parse it as if it were given as a flag, so that both accept
/// the same values. An empty variable counts as unset.
fn env_layer(get: impl Fn(&str) -> Option<OsString>) -> Result<Settings, ConfigError> {
    let command = Settings::augment_args(clap::Command::new(APP_NAME).no_binary_name(true));
    let mut names = Vec::new();
    let mut flags = Vec::new();
    for long in command.get_arguments().filter_map(clap::Arg::get_long) {
        let name = env_name(long);
        if let Some(value) = get(&name).filter(|v| !v.is_empty()) {
            let mut flag = OsString::from(format!("--{long}="));
            flag.push(value);
            // One at a time first, so that an error can name the variable.
            if let Err(e) = command.clone().try_get_matches_from([&flag]) {
                return Err(ConfigError::Env {
                    name,
                    reason: first_line(&e),
                });
            }
            names.push(name);
            flags.push(flag);
        }
    }
    command
        .try_get_matches_from(flags)
        .and_then(|matches| Settings::from_arg_matches(&matches))
        .map_err(|e| ConfigError::Env {
            name: names.join(", "),
            reason: first_line(&e),
        })
}

fn first_line(error: &clap::Error) -> String {
    let text = error.to_string();
    let line = text.lines().next().unwrap_or_default();
    line.trim_start_matches("error: ").to_owned()
}

/// `[env: TREETODO_X] [default: y]` for a setting, `None` for any other argument.
pub fn help_suffix(arg: &clap::Arg) -> Option<String> {
    let long = arg.get_long()?;
    let settings = Settings::augment_args(clap::Command::new(APP_NAME));
    settings
        .get_arguments()
        .find(|a| a.get_id() == arg.get_id())?;
    let default = toml::Table::try_from(Settings::defaults())
        .ok()
        .and_then(|t| t.get(long).map(|v| format!(" [default: {v}]")))
        .unwrap_or_default();
    Some(format!("[env: {}]{default}", env_name(long)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn theme(theme: Theme) -> Settings {
        Settings {
            theme: Some(theme),
            ..Settings::default()
        }
    }

    #[test]
    fn each_layer_overrides_the_ones_below() {
        let found = Settings {
            data: Some("found.db".into()),
            ..Settings::default()
        };
        let winner = |env: &Settings, file: &Settings, cli: &Settings| {
            let merged = Merged::new([
                (Source::Default, &Settings::defaults()),
                (Source::WorkingDirectory, &found),
                (Source::Env, env),
                (Source::File, file),
                (Source::CommandLine, cli),
            ])
            .unwrap();
            assert_eq!(merged.0["data"].1, Source::WorkingDirectory);
            (merged.to_config().unwrap().theme, merged.0["theme"].1)
        };
        let none = Settings::default();
        let (light, dark, system) = (
            theme(Theme::Light),
            theme(Theme::Dark),
            theme(Theme::System),
        );
        assert_eq!(
            winner(&none, &none, &none),
            (Theme::System, Source::Default)
        );
        assert_eq!(winner(&light, &none, &none), (Theme::Light, Source::Env));
        assert_eq!(winner(&light, &dark, &none), (Theme::Dark, Source::File));
        assert_eq!(
            winner(&light, &dark, &system),
            (Theme::System, Source::CommandLine)
        );
    }

    #[test]
    fn the_users_own_database_counts_only_when_it_exists() {
        let dir = tempfile::tempdir().unwrap();
        let user_file = dir.path().join("user.db");
        let find = || default_data(Some(user_file.clone()), dir.path());
        assert_eq!(
            find(),
            (dir.path().join(DATA_FILE), Source::WorkingDirectory)
        );
        fs::write(&user_file, "").unwrap();
        assert_eq!(find(), (user_file.clone(), Source::UserDirectory));
    }

    #[test]
    fn paths_in_the_file_do_not_depend_on_the_working_directory() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        for (written, expected) in [
            ("todo.db", dir.path().join("todo.db")),
            ("~/todo.db", "/home/ann/todo.db".into()),
            ("/srv/todo.db", "/srv/todo.db".into()),
        ] {
            fs::write(&file, format!("data = {written:?}")).unwrap();
            let settings = read(&file, Some(Path::new("/home/ann"))).unwrap();
            assert_eq!(settings.data, Some(expected));
        }
    }

    #[test]
    fn mistakes_in_the_file_are_errors() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        assert!(matches!(read(&file, None), Err(ConfigError::Missing(_))));
        fs::write(&file, "bogus = 1").unwrap();
        assert!(matches!(read(&file, None), Err(ConfigError::Parse { .. })));
    }

    #[test]
    fn variables_are_parsed_like_flags() {
        let env = env_layer(|name| match name {
            "TREETODO_DATA" => Some("a.db".into()),
            "TREETODO_THEME" => Some("dark".into()),
            "TREETODO_LOG" => Some("".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(
            (env.data, env.theme, env.log),
            (Some("a.db".into()), Some(Theme::Dark), None)
        );
    }

    #[test]
    fn a_bad_variable_is_named() {
        let error = env_layer(|name| (name == "TREETODO_THEME").then(|| "pink".into()));
        let text = error.unwrap_err().to_string();
        assert!(text.contains("TREETODO_THEME"), "{text}");
    }

    #[test]
    fn the_example_file_parses_and_names_every_setting() {
        let example = include_str!("../config.example.toml");
        toml::from_str::<Settings>(example).unwrap();
        let command = Settings::augment_args(clap::Command::new(APP_NAME));
        for key in command.get_arguments().filter_map(clap::Arg::get_long) {
            assert!(
                example.contains(&format!("# {key} = ")),
                "{key} is not in config.example.toml"
            );
        }
    }
}
