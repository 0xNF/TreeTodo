# TreeTodo

A tree-structured todo list: a Tauri desktop app and a headless CLI over the same SQLite database.

![TreeTodo window showing a nested todo list with done, in-progress and unchecked items](docs/screenshot.png)

## Usage

```sh
treetodo                     # open the window
treetodo list                # print the tree (see Command line below)
treetodo --help              # all commands
```

### Keyboard (desktop)

![Animated demo: selecting items, cycling states, adding children and siblings, collapsing, moving, renaming and deleting](docs/demo.gif)

| Key | Action |
| --- | --- |
| ↑ / ↓, Tab / Shift+Tab | Select previous / next |
| ← / → | Collapse / expand |
| Alt+arrows | Move, indent, outdent |
| Enter / Shift+Enter | Add sibling / child |
| Space | Cycle state |
| F2 | Rename |
| Delete | Delete |

## Command line

With no command, `treetodo` opens the window. With a command, it acts on the same
database, prints the result and exits, so scripts and LLM agents can use it.

Items are referred to by the numeric id shown in the outline:

```
[ ] 1 Plan trip          [ ] unchecked
  [~] 2 Book flights     [~] in progress
  [x] 3 Renew passport   [x] done
```

| Command | Action |
| --- | --- |
| `list [ID]` | Print the tree, or the subtree under `ID`, as an outline |
| `show ID` | Print one item in full: state, parent, color, timestamps, description, children |
| `add TITLE [PLACE] [--description TEXT] [--color #rrggbb] [--state STATE]` | Add an item; without a place it goes at the end of the root level |
| `edit ID [--title T] [--description TEXT] [--color #rrggbb] [--state STATE]` | Change an item (at least one option is required); `--color ""` clears the color |
| `move ID PLACE` | Move an item with its descendants; `PLACE` may also be `--root` (end of the root level) |
| `swap ID` | Switch an item with its parent: each takes the other's place and children |
| `delete ID [--recursive]` | Delete an item; `--recursive` is required if it has descendants |

`PLACE` is one of `--parent ID` (last child of `ID`), `--before ID` or `--after ID`
(sibling just before or after `ID`). `STATE` is `unchecked`, `in-progress` or `done`.

Global options, accepted before or after the command:

| Option | Meaning |
| --- | --- |
| `-d`, `--data FILE` | SQLite database file, created if missing (env `TREETODO_DATA`) |
| `-c`, `--config FILE` | TOML config file (env `TREETODO_CONFIG`) |
| `--json` | Print results as JSON instead of text |
| `-h`, `--help` / `-V`, `--version` | Help / version |

State changes carry up the tree: a parent becomes done when all its children are,
an unchecked or newly added child unchecks its done ancestors, and an in-progress
child marks its ancestors in progress up to the first done one.

Each item records created, modified and accessed times (UTC), printed by `show` and
included in `--json` output; `show` counts as an access. With `--json`, `list` prints
an array of items with nested `children`, the changing commands print the affected
item, and `delete` prints `{"deleted": ID, "descendantsDeleted": N}`.
Errors go to stderr with a non-zero exit status.

```sh
treetodo list
treetodo list 2 --json
treetodo show 2
treetodo add "Pack bags" --parent 1 --description "Carry-on only"
treetodo add "Check in" --after 2
treetodo edit 2 --state done
treetodo move 3 --before 2
treetodo move 3 --root
treetodo swap 2
treetodo delete 1 --recursive
```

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
