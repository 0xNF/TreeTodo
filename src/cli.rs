//! Command line definitions. The settings shared with the config file are in `config::Settings`.

use std::path::PathBuf;

use clap::builder::FalseyValueParser;
use clap::{Args, CommandFactory, FromArgMatches, Parser, Subcommand};

use crate::config::{self, Settings};
use crate::db::State;

/// The version and the commit it was built from, as `build.rs` found it.
const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), " (", env!("GIT_COMMIT"), ")");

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
// `config` and `json` use clap's `env`: the config file cannot set them, so there is no file layer
// that the variable could wrongly override.
#[derive(Parser, Debug)]
#[command(version = VERSION, about, after_help = AFTER_HELP)]
pub struct Cli {
    /// TOML configuration file
    #[arg(
        short,
        long,
        global = true,
        env = "TREETODO_CONFIG",
        value_name = "FILE"
    )]
    pub config: Option<PathBuf>,

    /// Print command results as JSON instead of text
    #[arg(long, global = true, env = "TREETODO_JSON", value_parser = FalseyValueParser::new())]
    pub json: bool,

    #[command(flatten)]
    pub settings: Settings,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    #[command(flatten)]
    Item(ItemCommand),
    /// Inspect or create the configuration
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
}

#[derive(Subcommand, Debug)]
pub enum ConfigAction {
    /// Show every setting and where its value comes from
    Show,
    /// Check the configuration
    Validate,
    /// Print the path of the config file
    Path,
    /// Create a commented config file
    Init {
        /// Overwrite an existing file
        #[arg(long)]
        force: bool,
    },
}

/// The commands that act on the database.
#[derive(Subcommand, Debug)]
pub enum ItemCommand {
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

impl Cli {
    /// Like `Cli::parse()`, with each setting's variable and default added to its help.
    pub fn parse_with_env_help() -> Self {
        let matches = Self::command_with_env_help().get_matches();
        Self::from_arg_matches(&matches).unwrap_or_else(|e| e.exit())
    }

    fn command_with_env_help() -> clap::Command {
        Self::command().mut_args(|arg| match config::help_suffix(&arg) {
            Some(suffix) => {
                let help = arg.get_help().map(ToString::to_string).unwrap_or_default();
                let long = arg.get_long_help().map(|h| format!("{h}\n\n{suffix}"));
                let arg = arg.help(format!("{help} {suffix}"));
                match long {
                    Some(long) => arg.long_help(long),
                    None => arg,
                }
            }
            None => arg,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definitions_are_consistent() {
        Cli::command_with_env_help().debug_assert();
    }

    #[test]
    fn help_describes_the_program_and_its_variables() {
        let help = Cli::command_with_env_help().render_long_help().to_string();
        assert!(
            help.starts_with("A simple tree-view based todo list"),
            "{help}"
        );
        assert!(help.contains("[env: TREETODO_THEME]"), "{help}");
    }
}
