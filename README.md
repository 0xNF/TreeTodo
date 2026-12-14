# TreeTodo

A tree-structured todo list: a Tauri desktop app and a headless CLI over the same SQLite database.

## Usage

```sh
treetodo                     # open the window
treetodo list                # print the tree
treetodo add "Pack bags" --parent 1
treetodo edit 2 --state done
treetodo --help              # all commands; add --json for machine-readable output
```

Item states are unchecked, in progress and done; state changes carry up the tree.

### Keyboard (desktop)

| Key | Action |
| --- | --- |
| ↑ / ↓, Tab / Shift+Tab | Select previous / next |
| ← / → | Collapse / expand |
| Alt+arrows | Move, indent, outdent |
| Enter / Shift+Enter | Add sibling / child |
| Space | Cycle state |
| F2 | Rename |
| Delete | Delete |

## Files

The database (`treetodo.db`) and config are found via `--data` / `--config`, then
`TREETODO_DATA` / `TREETODO_CONFIG`, then `$XDG_DATA_HOME/treetodo/treetodo.db` /
`$XDG_CONFIG_HOME/treetodo/config.toml` if they exist, else `./treetodo.db` / `./treetodo.toml`.

Config currently has one option:

```toml
theme = "system"  # or "light", "dark"
```

## Building

```sh
just build      # cargo build
just check      # fmt, clippy, tests
just install    # install into your Nix profile
```

Run `just` to list all recipes.
