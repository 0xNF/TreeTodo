//! The command line interface for scripts and LLM agents: each subcommand
//! acts on the database, prints the result and exits without opening a window.

use std::fmt::Write as _;
use std::io::{self, Write as _};

use anyhow::{Context, Result, bail};
use serde::Serialize;

use crate::cli::{Destination, ItemCommand, Position};
use crate::db::{self, Db, Node, NodePatch, State};

/// An item with its descendants nested, as printed by every command.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    id: i64,
    parent_id: Option<i64>,
    title: String,
    state: State,
    color: String,
    description: String,
    created_at: String,
    modified_at: String,
    accessed_at: String,
    children: Vec<Item>,
}

impl Item {
    fn descendants(&self) -> usize {
        self.children.iter().map(|c| 1 + c.descendants()).sum()
    }

    /// One outline line: state marker, id, title.
    fn line(&self) -> String {
        let marker = match self.state {
            State::Unchecked => "[ ]",
            State::InProgress => "[~]",
            State::Done => "[x]",
        };
        let title = if self.title.is_empty() {
            "(untitled)"
        } else {
            &self.title
        };
        format!("{marker} {} {title}", self.id)
    }
}

/// A snapshot of all nodes, for lookups and for building nested [`Item`]s.
struct Tree(Vec<Node>);

impl Tree {
    fn load(db: &Db) -> Result<Self> {
        Ok(Tree(db.list()?))
    }

    fn get(&self, id: i64) -> Result<&Node> {
        self.0
            .iter()
            .find(|n| n.id == id)
            .with_context(|| format!("item {id} does not exist"))
    }

    /// Children of `parent` in display order.
    fn children(&self, parent: Option<i64>) -> impl Iterator<Item = &Node> {
        self.0.iter().filter(move |n| n.parent_id == parent)
    }

    fn item(&self, node: &Node) -> Item {
        Item {
            id: node.id,
            parent_id: node.parent_id,
            title: node.title.clone(),
            state: node.state,
            color: node.color.clone(),
            description: node.description.clone(),
            created_at: node.created_at.clone(),
            modified_at: node.modified_at.clone(),
            accessed_at: node.accessed_at.clone(),
            children: self.children(Some(node.id)).map(|c| self.item(c)).collect(),
        }
    }

    /// Turn `--before`/`--after`/`--parent` into the parent and sibling index
    /// that [`Db::create`] and [`Db::move_node`] take. `moving` is the item
    /// being moved, which those indexes do not count.
    fn place(
        &self,
        moving: Option<i64>,
        parent: Option<i64>,
        before: Option<i64>,
        after: Option<i64>,
    ) -> Result<(Option<i64>, Option<usize>)> {
        let Some(anchor) = before.or(after) else {
            if let Some(parent) = parent {
                self.get(parent)?;
            }
            return Ok((parent, None));
        };
        if moving == Some(anchor) {
            bail!("cannot place item {anchor} relative to itself");
        }
        let parent = self.get(anchor)?.parent_id;
        let index = self
            .children(parent)
            .filter(|n| Some(n.id) != moving)
            .position(|n| n.id == anchor)
            .expect("anchor is among its parent's children");
        Ok((parent, Some(index + usize::from(after.is_some()))))
    }
}

pub fn run(db: &mut Db, command: ItemCommand, json: bool) -> Result<()> {
    match command {
        ItemCommand::List { id } => {
            let tree = Tree::load(db)?;
            let items: Vec<Item> = match id {
                Some(id) => vec![tree.item(tree.get(id)?)],
                None => tree.children(None).map(|n| tree.item(n)).collect(),
            };
            if json {
                print_json(&items)
            } else if items.is_empty() {
                print("(no items)\n")
            } else {
                print(&outline(&items))
            }
        }

        ItemCommand::Show { id } => {
            Tree::load(db)?.get(id)?;
            db.touch_accessed(id)?;
            let tree = Tree::load(db)?;
            let item = tree.item(tree.get(id)?);
            if json {
                print_json(&item)
            } else {
                print(&details(&item))
            }
        }

        ItemCommand::Add {
            title,
            position,
            description,
            color,
            state,
        } => {
            if let Some(color) = &color {
                db::validate_color(color)?;
            }
            let Position {
                parent,
                before,
                after,
            } = position;
            let (parent, index) = Tree::load(db)?.place(None, parent, before, after)?;
            let id = db.create(parent, index, &title)?;
            if description.is_some() || color.is_some() || state.is_some() {
                let patch = NodePatch {
                    description,
                    color,
                    state,
                    ..Default::default()
                };
                db.update(id, &patch)?;
            }
            report(db, id, json)
        }

        ItemCommand::Edit {
            id,
            title,
            description,
            color,
            state,
        } => {
            if title.is_none() && description.is_none() && color.is_none() && state.is_none() {
                bail!("nothing to change: give --title, --description, --color or --state");
            }
            let patch = NodePatch {
                title,
                description,
                color,
                state,
                ..Default::default()
            };
            db.update(id, &patch)?;
            report(db, id, json)
        }

        ItemCommand::Move { id, destination } => {
            let Destination {
                parent,
                root: _,
                before,
                after,
            } = destination;
            let tree = Tree::load(db)?;
            tree.get(id)?;
            let (parent, index) = tree.place(Some(id), parent, before, after)?;
            db.move_node(id, parent, index)?;
            report(db, id, json)
        }

        ItemCommand::Swap { id } => {
            Tree::load(db)?.get(id)?;
            db.swap_with_parent(id)?;
            report(db, id, json)
        }

        ItemCommand::Delete { id, recursive } => {
            let tree = Tree::load(db)?;
            let item = tree.item(tree.get(id)?);
            let descendants = item.descendants();
            if descendants > 0 && !recursive {
                bail!(
                    "item {id} has {descendants} descendant(s); pass --recursive to delete them too"
                );
            }
            db.delete(id)?;
            if json {
                print_json(&serde_json::json!({ "deleted": id, "descendantsDeleted": descendants }))
            } else {
                match descendants {
                    0 => print(&format!("deleted {id}\n")),
                    n => print(&format!("deleted {id} and {n} descendant(s)\n")),
                }
            }
        }
    }
}

/// Print an item after a change: its outline line, or all of it as JSON.
fn report(db: &Db, id: i64, json: bool) -> Result<()> {
    let tree = Tree::load(db)?;
    let item = tree.item(tree.get(id)?);
    if json {
        print_json(&item)
    } else {
        print(&(item.line() + "\n"))
    }
}

fn print_json(value: &impl Serialize) -> Result<()> {
    print(&(serde_json::to_string_pretty(value)? + "\n"))
}

/// Not `print!`, which panics when the reader of a pipe goes away.
fn print(text: &str) -> Result<()> {
    Ok(io::stdout().lock().write_all(text.as_bytes())?)
}

fn outline(items: &[Item]) -> String {
    fn walk(items: &[Item], depth: usize, out: &mut String) {
        for item in items {
            let _ = writeln!(out, "{:indent$}{}", "", item.line(), indent = depth * 2);
            walk(&item.children, depth + 1, out);
        }
    }
    let mut out = String::new();
    walk(items, 0, &mut out);
    out
}

fn details(item: &Item) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "id: {}", item.id);
    let _ = writeln!(out, "title: {}", item.title);
    let _ = writeln!(out, "state: {}", item.state.as_str());
    match item.parent_id {
        Some(parent) => _ = writeln!(out, "parent: {parent}"),
        None => _ = writeln!(out, "parent: none"),
    }
    if !item.color.is_empty() {
        let _ = writeln!(out, "color: {}", item.color);
    }
    let _ = writeln!(out, "created: {}", item.created_at);
    let _ = writeln!(out, "modified: {}", item.modified_at);
    let _ = writeln!(out, "accessed: {}", item.accessed_at);
    if !item.description.is_empty() {
        let _ = writeln!(out, "description:");
        for line in item.description.lines() {
            let _ = writeln!(out, "  {line}");
        }
    }
    if !item.children.is_empty() {
        let _ = writeln!(out, "children:");
        for line in outline(&item.children).lines() {
            let _ = writeln!(out, "  {line}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// a(a1, a2), b
    fn sample() -> (Db, [i64; 4]) {
        let mut db = Db::open(std::path::Path::new(":memory:")).unwrap();
        let a = db.create(None, None, "a").unwrap();
        let b = db.create(None, None, "b").unwrap();
        let a1 = db.create(Some(a), None, "a1").unwrap();
        let a2 = db.create(Some(a), None, "a2").unwrap();
        (db, [a, b, a1, a2])
    }

    #[test]
    fn place_resolves_anchors() {
        let (db, [a, b, a1, a2]) = sample();
        let tree = Tree::load(&db).unwrap();
        assert_eq!(tree.place(None, None, None, None).unwrap(), (None, None));
        assert_eq!(
            tree.place(None, Some(a), None, None).unwrap(),
            (Some(a), None)
        );
        assert_eq!(
            tree.place(None, None, Some(a1), None).unwrap(),
            (Some(a), Some(0))
        );
        assert_eq!(
            tree.place(None, None, None, Some(a1)).unwrap(),
            (Some(a), Some(1))
        );
        assert_eq!(
            tree.place(None, None, None, Some(b)).unwrap(),
            (None, Some(2))
        );
        // The moved item is not counted among its future siblings.
        assert_eq!(
            tree.place(Some(a1), None, None, Some(a2)).unwrap(),
            (Some(a), Some(1))
        );
        assert_eq!(
            tree.place(Some(a), None, Some(b), None).unwrap(),
            (None, Some(0))
        );
        assert!(tree.place(Some(a1), None, Some(a1), None).is_err());
        assert!(tree.place(None, Some(99), None, None).is_err());
        assert!(tree.place(None, None, Some(99), None).is_err());
    }

    #[test]
    fn outline_and_details() {
        let (mut db, [a, _, a1, _]) = sample();
        let patch = NodePatch {
            state: Some(State::InProgress),
            description: Some("one\ntwo".into()),
            ..Default::default()
        };
        db.update(a1, &patch).unwrap();
        let tree = Tree::load(&db).unwrap();
        let roots: Vec<Item> = tree.children(None).map(|n| tree.item(n)).collect();
        assert_eq!(
            outline(&roots),
            format!("[~] {a} a\n  [~] {a1} a1\n  [ ] 4 a2\n[ ] 2 b\n")
        );
        assert_eq!(roots[0].descendants(), 2);
        let item = tree.item(tree.get(a1).unwrap());
        let (c, m, acc) = (&item.created_at, &item.modified_at, &item.accessed_at);
        assert_eq!(
            details(&item),
            format!(
                "id: {a1}\ntitle: a1\nstate: in_progress\nparent: {a}\n\
                 created: {c}\nmodified: {m}\naccessed: {acc}\ndescription:\n  one\n  two\n"
            )
        );
    }
}
