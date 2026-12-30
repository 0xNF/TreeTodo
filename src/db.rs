//! SQLite storage for the todo tree.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use thiserror::Error;

const SCHEMA_VERSION: i32 = 2;

#[derive(Debug, Error)]
pub enum DbError {
    #[error("cannot open database {}", path.display())]
    Open {
        path: PathBuf,
        source: rusqlite::Error,
    },
    #[error("cannot use database {}", path.display())]
    Unusable { path: PathBuf, source: Box<DbError> },
    #[error("unsupported schema version {0} (this program knows up to {SCHEMA_VERSION})")]
    SchemaTooNew(i32),
    #[error("node {0} does not exist")]
    NotFound(i64),
    #[error("cannot create node (does the parent still exist?)")]
    Create(#[source] rusqlite::Error),
    #[error("cannot move node (does the new parent still exist?)")]
    Move(#[source] rusqlite::Error),
    #[error("cannot move a node into itself or one of its descendants")]
    MoveIntoItself,
    #[error("node {0} is at the root level and has no parent to switch with")]
    NoParent(i64),
    #[error("invalid color {0:?} (expected #rrggbb or empty)")]
    InvalidColor(String),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
}

pub type Result<T> = std::result::Result<T, DbError>;

/// The current time as RFC 3339 UTC with milliseconds, as an SQL expression.
/// All timestamps are stored in this form, so they also sort as text.
const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%fZ', 'now')";

const SCHEMA_V1: &str = "
CREATE TABLE nodes (
    id          INTEGER PRIMARY KEY,
    parent_id   INTEGER REFERENCES nodes(id) ON DELETE CASCADE,
    position    INTEGER NOT NULL,
    title       TEXT NOT NULL DEFAULT '',
    color       TEXT NOT NULL DEFAULT '',
    description TEXT NOT NULL DEFAULT '',
    state       TEXT NOT NULL DEFAULT 'unchecked'
                CHECK (state IN ('unchecked', 'in_progress', 'done')),
    collapsed   INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX nodes_parent ON nodes(parent_id, position);
PRAGMA user_version = 1;
";

/// Version 2 adds the modified/accessed/created times. Nodes that predate it
/// get the time of the upgrade, since their real times were never recorded.
fn migrate_v2() -> String {
    format!(
        "BEGIN;
         ALTER TABLE nodes ADD COLUMN created_at TEXT NOT NULL DEFAULT '';
         ALTER TABLE nodes ADD COLUMN modified_at TEXT NOT NULL DEFAULT '';
         ALTER TABLE nodes ADD COLUMN accessed_at TEXT NOT NULL DEFAULT '';
         UPDATE nodes SET created_at = {NOW}, modified_at = {NOW}, accessed_at = {NOW};
         PRAGMA user_version = 2;
         COMMIT;"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Unchecked,
    #[value(alias = "in_progress")]
    InProgress,
    Done,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Unchecked => "unchecked",
            State::InProgress => "in_progress",
            State::Done => "done",
        }
    }
}

impl ToSql for State {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(self.as_str().into())
    }
}

impl FromSql for State {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value.as_str()? {
            "unchecked" => Ok(State::Unchecked),
            "in_progress" => Ok(State::InProgress),
            "done" => Ok(State::Done),
            other => Err(FromSqlError::Other(
                format!("unknown node state {other:?}").into(),
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    pub id: i64,
    pub parent_id: Option<i64>,
    pub title: String,
    /// `#rrggbb`, or empty for no color.
    pub color: String,
    pub description: String,
    pub state: State,
    pub collapsed: bool,
    /// Times are RFC 3339 UTC, e.g. `2026-12-03T18:40:02.123Z`.
    pub created_at: String,
    /// Last change to the title, description, color, state or place in the
    /// tree (including state changes carried up from children).
    pub modified_at: String,
    /// Last time the node was opened: selected in the window or printed by
    /// the `show` command.
    pub accessed_at: String,
}

/// Fields to change on a node; absent fields are left alone.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NodePatch {
    pub title: Option<String>,
    pub color: Option<String>,
    pub description: Option<String>,
    pub state: Option<State>,
    pub collapsed: Option<bool>,
}

pub struct Db {
    conn: Connection,
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path).map_err(|source| DbError::Open {
            path: path.into(),
            source,
        })?;
        Self::init(conn).map_err(|e| DbError::Unusable {
            path: path.into(),
            source: Box::new(e),
        })
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "foreign_keys", true)?;
        // The window and command line invocations may use the file at once.
        conn.busy_timeout(Duration::from_secs(5))?;
        let version: i32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(DbError::SchemaTooNew(version));
        }
        if version < 1 {
            conn.execute_batch(SCHEMA_V1)?;
        }
        if version < 2 {
            conn.execute_batch(&migrate_v2())?;
        }
        Ok(Db { conn })
    }

    /// All nodes; siblings are adjacent and in display order.
    pub fn list(&self) -> Result<Vec<Node>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, parent_id, title, color, description, state, collapsed,
                    created_at, modified_at, accessed_at
             FROM nodes ORDER BY parent_id, position",
        )?;
        let nodes = stmt
            .query_map([], |r| {
                Ok(Node {
                    id: r.get(0)?,
                    parent_id: r.get(1)?,
                    title: r.get(2)?,
                    color: r.get(3)?,
                    description: r.get(4)?,
                    state: r.get(5)?,
                    collapsed: r.get(6)?,
                    created_at: r.get(7)?,
                    modified_at: r.get(8)?,
                    accessed_at: r.get(9)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(nodes)
    }

    /// Create a node under `parent` (`None` for the root level) at `index`
    /// among its siblings (`None` or out of range appends). Returns its id.
    pub fn create(
        &mut self,
        parent: Option<i64>,
        index: Option<usize>,
        title: &str,
    ) -> Result<i64> {
        let tx = self.conn.transaction()?;
        let mut siblings = child_ids(&tx, parent)?;
        tx.execute(
            &format!(
                "INSERT INTO nodes (parent_id, position, title, created_at, modified_at, accessed_at)
                 VALUES (?1, ?2, ?3, {NOW}, {NOW}, {NOW})"
            ),
            params![parent, siblings.len() as i64, title],
        )
        .map_err(DbError::Create)?;
        let id = tx.last_insert_rowid();
        insert_at(&mut siblings, index, id);
        set_children(&tx, parent, &siblings)?;
        // A new, unchecked child means the parent is no longer done.
        propagate(&tx, parent, State::Unchecked)?;
        tx.commit()?;
        Ok(id)
    }

    pub fn update(&mut self, id: i64, patch: &NodePatch) -> Result<()> {
        if let Some(color) = &patch.color {
            validate_color(color)?;
        }
        let tx = self.conn.transaction()?;
        // COALESCE keeps the current value for fields the patch leaves out.
        // The modified time moves only if a content field really changes;
        // collapsing is view state and does not count.
        let changed = tx.execute(
            &format!(
                "UPDATE nodes SET
                     title = COALESCE(?2, title),
                     color = COALESCE(?3, color),
                     description = COALESCE(?4, description),
                     state = COALESCE(?5, state),
                     collapsed = COALESCE(?6, collapsed),
                     modified_at = CASE
                         WHEN COALESCE(?2, title) != title
                           OR COALESCE(?3, color) != color
                           OR COALESCE(?4, description) != description
                           OR COALESCE(?5, state) != state
                         THEN {NOW} ELSE modified_at END
                 WHERE id = ?1"
            ),
            params![
                id,
                patch.title,
                patch.color,
                patch.description,
                patch.state,
                patch.collapsed
            ],
        )?;
        if changed == 0 {
            return Err(DbError::NotFound(id));
        }
        if let Some(state) = patch.state {
            propagate(&tx, parent_of(&tx, id)?, state)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Record that a node was opened, returning the new accessed time.
    pub fn touch_accessed(&self, id: i64) -> Result<String> {
        self.conn
            .query_row(
                &format!(
                    "UPDATE nodes SET accessed_at = {NOW} WHERE id = ?1 RETURNING accessed_at"
                ),
                [id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(DbError::NotFound(id))
    }

    /// Delete a node and its whole subtree.
    pub fn delete(&mut self, id: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        let parent = parent_of(&tx, id)?;
        tx.execute("DELETE FROM nodes WHERE id = ?1", [id])?;
        // The remaining siblings may now all be done.
        propagate(&tx, parent, State::Done)?;
        tx.commit()?;
        Ok(())
    }

    /// Move a node (its subtree comes along) under `new_parent` at `index`,
    /// where `index` counts the new siblings *without* the moved node.
    pub fn move_node(
        &mut self,
        id: i64,
        new_parent: Option<i64>,
        index: Option<usize>,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        let old_parent = parent_of(&tx, id)?;
        let state: State =
            tx.query_row("SELECT state FROM nodes WHERE id = ?1", [id], |r| r.get(0))?;
        if let Some(parent) = new_parent {
            // Walk up from the new parent; meeting the moved node on the way
            // means the parent is inside its subtree.
            let inside_subtree: bool = tx.query_row(
                "WITH RECURSIVE ancestors(id) AS (
                     SELECT ?1
                     UNION ALL
                     SELECT n.parent_id FROM nodes n JOIN ancestors a ON n.id = a.id
                     WHERE n.parent_id IS NOT NULL
                 )
                 SELECT EXISTS(SELECT 1 FROM ancestors WHERE id = ?2)",
                [parent, id],
                |r| r.get(0),
            )?;
            if inside_subtree {
                return Err(DbError::MoveIntoItself);
            }
        }
        let old_index = child_ids(&tx, old_parent)?
            .iter()
            .position(|&sibling| sibling == id);
        let mut siblings = child_ids(&tx, new_parent)?;
        siblings.retain(|&sibling| sibling != id);
        insert_at(&mut siblings, index, id);
        set_children(&tx, new_parent, &siblings).map_err(DbError::Move)?;
        let new_index = siblings.iter().position(|&sibling| sibling == id);
        if (old_parent, old_index) != (new_parent, new_index) {
            tx.execute(
                &format!("UPDATE nodes SET modified_at = {NOW} WHERE id = ?1"),
                [id],
            )?;
        }
        // The old parent's remaining children may now all be done; the new
        // parent reacts as if the moved node had just entered its state.
        propagate(&tx, old_parent, State::Done)?;
        propagate(&tx, new_parent, state)?;
        tx.commit()?;
        Ok(())
    }

    /// Switch a node with its parent: each takes the other's place in the
    /// tree, and so the other's children. The rest of the tree keeps its shape.
    pub fn swap_with_parent(&mut self, id: i64) -> Result<()> {
        let tx = self.conn.transaction()?;
        let Some(parent) = parent_of(&tx, id)? else {
            return Err(DbError::NoParent(id));
        };
        let grandparent = parent_of(&tx, parent)?;
        let parent_position: i64 =
            tx.query_row("SELECT position FROM nodes WHERE id = ?1", [parent], |r| {
                r.get(0)
            })?;

        let own_children = child_ids(&tx, Some(id))?;
        let mut siblings = child_ids(&tx, Some(parent))?;
        for sibling in &mut siblings {
            if *sibling == id {
                *sibling = parent;
            }
        }
        // The node is expanded so the result of the switch is visible.
        tx.execute(
            &format!(
                "UPDATE nodes SET parent_id = ?2, position = ?3, collapsed = 0, modified_at = {NOW}
                 WHERE id = ?1"
            ),
            params![id, grandparent, parent_position],
        )?;
        set_children(&tx, Some(id), &siblings)?;
        set_children(&tx, Some(parent), &own_children)?;
        tx.execute(
            &format!("UPDATE nodes SET modified_at = {NOW} WHERE id = ?1"),
            [parent],
        )?;

        // Re-apply the state rules bottom-up over the links that changed.
        let state_of = |node: i64| -> rusqlite::Result<State> {
            tx.query_row("SELECT state FROM nodes WHERE id = ?1", [node], |r| {
                r.get(0)
            })
        };
        propagate(&tx, Some(parent), State::Done)?;
        propagate(&tx, Some(id), state_of(parent)?)?;
        propagate(&tx, grandparent, state_of(id)?)?;
        tx.commit()?;
        Ok(())
    }
}

/// The parent of an existing node (`None` at the root level).
fn parent_of(tx: &Transaction<'_>, id: i64) -> Result<Option<i64>> {
    tx.query_row("SELECT parent_id FROM nodes WHERE id = ?1", [id], |r| {
        r.get(0)
    })
    .optional()?
    .ok_or(DbError::NotFound(id))
}

/// Carry a child's state up the tree. `node` is the parent of a child that
/// has just entered `child_state` (or, for `Done`, whose set of children has
/// changed):
///
/// - `Done`: a node whose children are now all done becomes done, and so on
///   upward for as long as that holds.
/// - `Unchecked`: every done ancestor up to the root is unchecked.
/// - `InProgress`: ancestors become in-progress, stopping at the first one
///   that is already done.
fn propagate(tx: &Transaction<'_>, mut node: Option<i64>, child_state: State) -> Result<()> {
    while let Some(id) = node {
        match child_state {
            State::Done => {
                let all_children_done: bool = tx.query_row(
                    "SELECT COUNT(*) > 0 AND COALESCE(SUM(state != 'done'), 0) = 0
                     FROM nodes WHERE parent_id = ?1",
                    [id],
                    |r| r.get(0),
                )?;
                if !all_children_done {
                    break;
                }
                tx.execute(
                    &format!(
                        "UPDATE nodes SET state = 'done', modified_at = {NOW}
                         WHERE id = ?1 AND state != 'done'"
                    ),
                    [id],
                )?;
            }
            State::Unchecked => {
                tx.execute(
                    &format!(
                        "UPDATE nodes SET state = 'unchecked', modified_at = {NOW}
                         WHERE id = ?1 AND state = 'done'"
                    ),
                    [id],
                )?;
            }
            State::InProgress => {
                let changed = tx.execute(
                    &format!(
                        "UPDATE nodes SET
                             modified_at = CASE WHEN state = 'in_progress'
                                           THEN modified_at ELSE {NOW} END,
                             state = 'in_progress'
                         WHERE id = ?1 AND state != 'done'"
                    ),
                    [id],
                )?;
                if changed == 0 {
                    break; // already done: leave it and everything above alone
                }
            }
        }
        node = parent_of(tx, id)?;
    }
    Ok(())
}

pub fn validate_color(color: &str) -> Result<()> {
    let valid = color.is_empty()
        || color
            .strip_prefix('#')
            .is_some_and(|hex| hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()));
    if !valid {
        return Err(DbError::InvalidColor(color.into()));
    }
    Ok(())
}

fn insert_at(ids: &mut Vec<i64>, index: Option<usize>, id: i64) {
    let index = index.map_or(ids.len(), |i| i.min(ids.len()));
    ids.insert(index, id);
}

fn child_ids(tx: &Transaction<'_>, parent: Option<i64>) -> Result<Vec<i64>> {
    let mut stmt = tx.prepare("SELECT id FROM nodes WHERE parent_id IS ?1 ORDER BY position")?;
    let ids = stmt
        .query_map([parent], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(ids)
}

/// Make `ids`, in order, the children of `parent`.
fn set_children(tx: &Transaction<'_>, parent: Option<i64>, ids: &[i64]) -> rusqlite::Result<()> {
    let mut stmt = tx.prepare("UPDATE nodes SET parent_id = ?1, position = ?2 WHERE id = ?3")?;
    for (position, id) in ids.iter().enumerate() {
        stmt.execute(params![parent, position as i64, id])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Db {
        Db::init(Connection::open_in_memory().unwrap()).unwrap()
    }

    /// (title, parent title) pairs in list order, for compact assertions.
    fn shape(db: &Db) -> Vec<(String, Option<String>)> {
        let nodes = db.list().unwrap();
        let title = |id: i64| nodes.iter().find(|n| n.id == id).unwrap().title.clone();
        nodes
            .iter()
            .map(|n| (n.title.clone(), n.parent_id.map(title)))
            .collect()
    }

    fn children(db: &Db, parent: Option<i64>) -> Vec<String> {
        db.list()
            .unwrap()
            .into_iter()
            .filter(|n| n.parent_id == parent)
            .map(|n| n.title)
            .collect()
    }

    #[test]
    fn create_orders_siblings() {
        let mut db = db();
        db.create(None, None, "a").unwrap();
        db.create(None, None, "c").unwrap();
        db.create(None, Some(1), "b").unwrap();
        db.create(None, Some(0), "first").unwrap();
        db.create(None, Some(99), "last").unwrap();
        assert_eq!(children(&db, None), ["first", "a", "b", "c", "last"]);
    }

    #[test]
    fn create_under_missing_parent_fails() {
        assert!(db().create(Some(42), None, "x").is_err());
    }

    #[test]
    fn update_patches_only_given_fields() {
        let mut db = db();
        let id = db.create(None, None, "t").unwrap();
        db.update(
            id,
            &NodePatch {
                state: Some(State::InProgress),
                color: Some("#3e63dd".into()),
                ..Default::default()
            },
        )
        .unwrap();
        db.update(
            id,
            &NodePatch {
                description: Some("d".into()),
                collapsed: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        let node = db.list().unwrap().remove(0);
        assert_eq!(node.title, "t");
        assert_eq!(node.state, State::InProgress);
        assert_eq!(node.color, "#3e63dd");
        assert_eq!(node.description, "d");
        assert!(node.collapsed);

        // An empty color clears it; garbage is rejected.
        db.update(
            id,
            &NodePatch {
                color: Some(String::new()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(db.list().unwrap()[0].color, "");
        for bad in ["red", "#12345", "#12345g", "#1234567"] {
            let patch = NodePatch {
                color: Some(bad.into()),
                ..Default::default()
            };
            assert!(db.update(id, &patch).is_err(), "{bad}");
        }
        assert!(db.update(999, &NodePatch::default()).is_err());
    }

    #[test]
    fn move_takes_subtree_along() {
        let mut db = db();
        let a = db.create(None, None, "a").unwrap();
        let b = db.create(None, None, "b").unwrap();
        let a1 = db.create(Some(a), None, "a1").unwrap();
        db.create(Some(a1), None, "a1x").unwrap();
        db.create(Some(b), None, "b1").unwrap();

        db.move_node(a, Some(b), Some(0)).unwrap();
        assert_eq!(children(&db, None), ["b"]);
        assert_eq!(children(&db, Some(b)), ["a", "b1"]);
        // The subtree below the moved node is untouched.
        assert!(shape(&db).contains(&("a1".into(), Some("a".into()))));
        assert!(shape(&db).contains(&("a1x".into(), Some("a1".into()))));

        // Back out to the root, after b.
        db.move_node(a, None, None).unwrap();
        assert_eq!(children(&db, None), ["b", "a"]);
        assert_eq!(children(&db, Some(b)), ["b1"]);
    }

    #[test]
    fn move_reorders_within_parent() {
        let mut db = db();
        let ids: Vec<i64> = ["a", "b", "c", "d"]
            .iter()
            .map(|t| db.create(None, None, t).unwrap())
            .collect();
        db.move_node(ids[0], None, Some(2)).unwrap();
        assert_eq!(children(&db, None), ["b", "c", "a", "d"]);
        db.move_node(ids[3], None, Some(0)).unwrap();
        assert_eq!(children(&db, None), ["d", "b", "c", "a"]);
    }

    #[test]
    fn move_into_own_subtree_is_rejected() {
        let mut db = db();
        let a = db.create(None, None, "a").unwrap();
        let a1 = db.create(Some(a), None, "a1").unwrap();
        let a1x = db.create(Some(a1), None, "a1x").unwrap();
        let before = shape(&db);
        assert!(db.move_node(a, Some(a), None).is_err());
        assert!(db.move_node(a, Some(a1), None).is_err());
        assert!(db.move_node(a, Some(a1x), None).is_err());
        assert!(db.move_node(a, Some(999), None).is_err());
        assert!(db.move_node(999, None, None).is_err());
        assert_eq!(shape(&db), before);
    }

    fn state_of(db: &Db, id: i64) -> State {
        db.list()
            .unwrap()
            .iter()
            .find(|n| n.id == id)
            .unwrap()
            .state
    }

    fn set_state(db: &mut Db, id: i64, state: State) {
        db.update(
            id,
            &NodePatch {
                state: Some(state),
                ..Default::default()
            },
        )
        .unwrap();
    }

    #[test]
    fn parent_is_checked_when_all_children_are() {
        let mut db = db();
        let root = db.create(None, None, "root").unwrap();
        let mid = db.create(Some(root), None, "mid").unwrap();
        let x = db.create(Some(mid), None, "x").unwrap();
        let y = db.create(Some(mid), None, "y").unwrap();

        set_state(&mut db, x, State::Done);
        assert_eq!(state_of(&db, mid), State::Unchecked);
        set_state(&mut db, y, State::InProgress);
        assert_eq!(state_of(&db, mid), State::InProgress);

        // The last child completes mid, which in turn completes root.
        set_state(&mut db, y, State::Done);
        assert_eq!(state_of(&db, mid), State::Done);
        assert_eq!(state_of(&db, root), State::Done);

        // Unchecking a child unchecks every ancestor up to the root.
        set_state(&mut db, y, State::Unchecked);
        assert_eq!(state_of(&db, mid), State::Unchecked);
        assert_eq!(state_of(&db, root), State::Unchecked);

        // An in-progress ancestor is passed through, not reset.
        set_state(&mut db, y, State::Done);
        let top = db.create(None, None, "top").unwrap();
        db.move_node(root, Some(top), None).unwrap();
        assert_eq!(state_of(&db, top), State::Done);
        set_state(&mut db, mid, State::InProgress);
        assert_eq!(state_of(&db, root), State::Done);
        set_state(&mut db, x, State::Unchecked);
        assert_eq!(state_of(&db, mid), State::InProgress);
        assert_eq!(state_of(&db, root), State::Unchecked);
        assert_eq!(state_of(&db, top), State::Unchecked);

        // A childless node is never checked automatically.
        let leaf = db.create(None, None, "leaf").unwrap();
        db.update(
            leaf,
            &NodePatch {
                title: Some("t".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(state_of(&db, leaf), State::Unchecked);
    }

    #[test]
    fn in_progress_child_marks_ancestors_until_a_done_one() {
        let mut db = db();
        let top = db.create(None, None, "top").unwrap();
        let root = db.create(Some(top), None, "root").unwrap();
        let mid = db.create(Some(root), None, "mid").unwrap();
        let x = db.create(Some(mid), None, "x").unwrap();
        let y = db.create(Some(mid), None, "y").unwrap();

        set_state(&mut db, x, State::InProgress);
        for id in [mid, root, top] {
            assert_eq!(state_of(&db, id), State::InProgress);
        }

        // Completed parents are left alone, whether they were completed by
        // their children...
        set_state(&mut db, x, State::Done);
        set_state(&mut db, y, State::Done);
        for id in [mid, root, top] {
            assert_eq!(state_of(&db, id), State::Done);
        }
        set_state(&mut db, x, State::InProgress);
        for id in [mid, root, top] {
            assert_eq!(state_of(&db, id), State::Done);
        }

        // ...or by hand, and the chain stops there.
        set_state(&mut db, x, State::Unchecked);
        set_state(&mut db, root, State::Done);
        assert_eq!(state_of(&db, top), State::Done);
        set_state(&mut db, top, State::Unchecked);
        set_state(&mut db, y, State::InProgress);
        assert_eq!(state_of(&db, mid), State::InProgress);
        assert_eq!(state_of(&db, root), State::Done);
        assert_eq!(state_of(&db, top), State::Unchecked);

        // Dragging an in-progress item under a parent marks it too.
        let other = db.create(None, None, "other").unwrap();
        db.move_node(y, Some(other), None).unwrap();
        assert_eq!(state_of(&db, other), State::InProgress);
    }

    #[test]
    fn delete_and_move_can_complete_a_parent() {
        let mut db = db();
        let a = db.create(None, None, "a").unwrap();
        let b = db.create(None, None, "b").unwrap();
        let done = db.create(Some(a), None, "done").unwrap();
        let open1 = db.create(Some(a), None, "open1").unwrap();
        let open2 = db.create(Some(a), None, "open2").unwrap();
        set_state(&mut db, done, State::Done);

        db.delete(open1).unwrap();
        assert_eq!(state_of(&db, a), State::Unchecked);
        // Moving the last unchecked child away completes the old parent...
        db.move_node(open2, None, None).unwrap();
        assert_eq!(state_of(&db, a), State::Done);
        // ...and moving a done node into an empty parent completes the new one.
        db.move_node(done, Some(b), None).unwrap();
        assert_eq!(state_of(&db, b), State::Done);

        // Deleting the last unchecked child does too.
        let c = db.create(None, None, "c").unwrap();
        let c1 = db.create(Some(c), None, "c1").unwrap();
        let c2 = db.create(Some(c), None, "c2").unwrap();
        set_state(&mut db, c1, State::Done);
        db.delete(c2).unwrap();
        assert_eq!(state_of(&db, c), State::Done);

        // Deleting the only child leaves a done parent done.
        db.delete(c1).unwrap();
        assert_eq!(state_of(&db, c), State::Done);
    }

    #[test]
    fn adding_an_unfinished_child_unchecks_ancestors() {
        let mut db = db();
        let a = db.create(None, None, "a").unwrap();
        let a1 = db.create(Some(a), None, "a1").unwrap();
        set_state(&mut db, a1, State::Done);
        assert_eq!(state_of(&db, a), State::Done);

        // A new child under a1 unchecks a1 and a.
        db.create(Some(a1), None, "new").unwrap();
        assert_eq!(state_of(&db, a1), State::Unchecked);
        assert_eq!(state_of(&db, a), State::Unchecked);

        // Moving an unfinished node under a done parent does the same.
        let b = db.create(None, None, "b").unwrap();
        let b1 = db.create(Some(b), None, "b1").unwrap();
        set_state(&mut db, b1, State::Done);
        let open = db.create(None, None, "open").unwrap();
        db.move_node(open, Some(b), None).unwrap();
        assert_eq!(state_of(&db, b), State::Unchecked);
    }

    fn node(db: &Db, id: i64) -> Node {
        db.list().unwrap().into_iter().find(|n| n.id == id).unwrap()
    }

    /// Timestamps have millisecond resolution; make the next one differ.
    fn tick() {
        std::thread::sleep(Duration::from_millis(3));
    }

    #[test]
    fn times_are_recorded() {
        let mut db = db();
        let parent = db.create(None, None, "parent").unwrap();
        let id = db.create(Some(parent), None, "t").unwrap();
        let other = db.create(None, None, "other").unwrap();
        let made = node(&db, id);
        assert_eq!(made.created_at.len(), "2026-12-03T18:40:02.123Z".len());
        assert!(made.created_at.ends_with('Z'));
        assert_eq!(made.modified_at, made.created_at);
        assert_eq!(made.accessed_at, made.created_at);

        // Collapsing, and patches that change nothing, are not modifications.
        tick();
        db.update(
            id,
            &NodePatch {
                collapsed: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        db.update(
            id,
            &NodePatch {
                title: Some("t".into()),
                ..Default::default()
            },
        )
        .unwrap();
        set_state(&mut db, id, State::Unchecked);
        db.move_node(id, Some(parent), Some(0)).unwrap();
        assert_eq!(
            node(&db, id),
            Node {
                collapsed: true,
                ..made.clone()
            }
        );

        // A real change moves modified only.
        db.update(
            id,
            &NodePatch {
                title: Some("new".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let edited = node(&db, id);
        assert!(edited.modified_at > made.modified_at);
        assert_eq!(edited.created_at, made.created_at);
        assert_eq!(edited.accessed_at, made.accessed_at);

        // Opening moves accessed only.
        tick();
        let stamp = db.touch_accessed(id).unwrap();
        let opened = node(&db, id);
        assert_eq!(opened.accessed_at, stamp);
        assert!(opened.accessed_at > edited.accessed_at);
        assert_eq!(opened.modified_at, edited.modified_at);
        assert!(db.touch_accessed(999).is_err());

        // A state change carried up to the parent modifies the parent too.
        let parent_before = node(&db, parent);
        tick();
        set_state(&mut db, id, State::InProgress);
        assert!(node(&db, parent).modified_at > parent_before.modified_at);
        let parent_before = node(&db, parent);
        tick();
        let sibling = db.create(Some(parent), None, "s").unwrap();
        set_state(&mut db, sibling, State::InProgress);
        assert_eq!(node(&db, parent).modified_at, parent_before.modified_at);

        // Moving modifies the moved node, not the siblings it passes.
        let (before, other_before) = (node(&db, id), node(&db, other));
        tick();
        db.move_node(id, None, Some(0)).unwrap();
        assert!(node(&db, id).modified_at > before.modified_at);
        assert_eq!(node(&db, other).modified_at, other_before.modified_at);
    }

    #[test]
    fn version_1_database_is_upgraded() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA_V1).unwrap();
        conn.execute("INSERT INTO nodes (position, title) VALUES (0, 'old')", [])
            .unwrap();
        let db = Db::init(conn).unwrap();
        let old = db.list().unwrap().remove(0);
        assert_eq!(old.title, "old");
        assert!(old.created_at.ends_with('Z'));
        assert_eq!(old.modified_at, old.created_at);
        assert_eq!(old.accessed_at, old.created_at);
    }

    #[test]
    fn swap_with_parent_exchanges_places() {
        let mut db = db();
        let g = db.create(None, None, "g").unwrap();
        db.create(Some(g), None, "a").unwrap();
        let p = db.create(Some(g), None, "p").unwrap();
        db.create(Some(g), None, "b").unwrap();
        db.create(Some(p), None, "x").unwrap();
        let c = db.create(Some(p), None, "c").unwrap();
        db.create(Some(p), None, "y").unwrap();
        db.create(Some(c), None, "c1").unwrap();
        db.create(Some(c), None, "c2").unwrap();
        db.update(
            c,
            &NodePatch {
                collapsed: Some(true),
                ..Default::default()
            },
        )
        .unwrap();

        db.swap_with_parent(c).unwrap();
        assert_eq!(children(&db, Some(g)), ["a", "c", "b"]);
        assert_eq!(children(&db, Some(c)), ["x", "p", "y"]);
        assert_eq!(children(&db, Some(p)), ["c1", "c2"]);
        assert!(!node(&db, c).collapsed);

        // Doing it again with the former parent restores the original tree.
        db.swap_with_parent(p).unwrap();
        assert_eq!(children(&db, Some(g)), ["a", "p", "b"]);
        assert_eq!(children(&db, Some(p)), ["x", "c", "y"]);
        assert_eq!(children(&db, Some(c)), ["c1", "c2"]);

        // A root-level parent works too; a root-level node has nothing to switch with.
        db.swap_with_parent(p).unwrap();
        assert_eq!(children(&db, None), ["p"]);
        assert_eq!(children(&db, Some(p)), ["a", "g", "b"]);
        assert_eq!(children(&db, Some(g)), ["x", "c", "y"]);
        assert!(db.swap_with_parent(p).is_err());
        assert!(db.swap_with_parent(999).is_err());
    }

    #[test]
    fn swap_with_parent_reapplies_state_rules() {
        let mut db = db();
        let top = db.create(None, None, "top").unwrap();
        let p = db.create(Some(top), None, "p").unwrap();
        let c = db.create(Some(p), None, "c").unwrap();
        let c1 = db.create(Some(c), None, "c1").unwrap();
        set_state(&mut db, c1, State::Done);
        for id in [c, p, top] {
            assert_eq!(state_of(&db, id), State::Done);
        }
        // Unchecking p by hand leaves c done beneath it (and unchecks top).
        set_state(&mut db, p, State::Unchecked);
        assert_eq!(state_of(&db, top), State::Unchecked);

        // After the switch p holds only done children, so it is done again,
        // which completes c above it and top above that.
        db.swap_with_parent(c).unwrap();
        assert_eq!(children(&db, Some(top)), ["c"]);
        assert_eq!(children(&db, Some(c)), ["p"]);
        assert_eq!(children(&db, Some(p)), ["c1"]);
        for id in [p, c, top] {
            assert_eq!(state_of(&db, id), State::Done);
        }
    }

    #[test]
    fn delete_cascades() {
        let mut db = db();
        let a = db.create(None, None, "a").unwrap();
        let a1 = db.create(Some(a), None, "a1").unwrap();
        db.create(Some(a1), None, "a1x").unwrap();
        db.create(None, None, "b").unwrap();
        db.delete(a).unwrap();
        assert_eq!(shape(&db), [("b".to_string(), None)]);
        assert!(db.delete(a).is_err());
    }

    #[test]
    fn reopening_keeps_data_and_rejects_newer_schema() {
        let path = std::env::temp_dir().join(format!("treetodo-db-test-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        Db::open(&path).unwrap().create(None, None, "kept").unwrap();
        assert_eq!(children(&Db::open(&path).unwrap(), None), ["kept"]);

        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", 99)
            .unwrap();
        assert!(Db::open(&path).is_err());
        std::fs::remove_file(&path).unwrap();
    }
}
