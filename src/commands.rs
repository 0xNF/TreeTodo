//! Tauri commands invoked by the frontend.

use std::sync::Mutex;

use serde::Serialize;
use tauri::State;

use crate::config::Theme;
use crate::db::{self, Db, Node, NodePatch};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub data_path: String,
    pub data_source: String,
    pub config_path: Option<String>,
    pub theme: Theme,
}

pub struct AppState {
    pub db: Mutex<Db>,
    pub info: AppInfo,
}

type CmdResult<T> = Result<T, String>;

fn with_db<T>(
    state: &State<'_, AppState>,
    f: impl FnOnce(&mut Db) -> db::Result<T>,
) -> CmdResult<T> {
    let mut db = state
        .db
        .lock()
        .map_err(|_| "database lock poisoned".to_string())?;
    // With `:#`, anyhow prints the causes too.
    f(&mut db).map_err(|e| format!("{:#}", anyhow::Error::from(e)))
}

#[tauri::command]
pub fn app_info(state: State<'_, AppState>) -> AppInfo {
    state.info.clone()
}

#[tauri::command]
pub fn list_nodes(state: State<'_, AppState>) -> CmdResult<Vec<Node>> {
    with_db(&state, |db| db.list())
}

#[tauri::command]
pub fn create_node(
    state: State<'_, AppState>,
    parent_id: Option<i64>,
    index: Option<usize>,
    title: String,
) -> CmdResult<i64> {
    with_db(&state, |db| db.create(parent_id, index, &title))
}

#[tauri::command]
pub fn update_node(state: State<'_, AppState>, id: i64, patch: NodePatch) -> CmdResult<()> {
    with_db(&state, |db| db.update(id, &patch))
}

#[tauri::command]
pub fn swap_with_parent(state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    with_db(&state, |db| db.swap_with_parent(id))
}

/// Record that the node was opened; returns its new accessed time.
#[tauri::command]
pub fn access_node(state: State<'_, AppState>, id: i64) -> CmdResult<String> {
    with_db(&state, |db| db.touch_accessed(id))
}

#[tauri::command]
pub fn delete_node(state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    with_db(&state, |db| db.delete(id))
}

#[tauri::command]
pub fn move_node(
    state: State<'_, AppState>,
    id: i64,
    parent_id: Option<i64>,
    index: Option<usize>,
) -> CmdResult<()> {
    with_db(&state, |db| db.move_node(id, parent_id, index))
}
