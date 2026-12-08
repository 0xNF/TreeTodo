"use strict";

const { invoke } = window.__TAURI__.core;

const STATES = ["unchecked", "in_progress", "done"];
const COLORS = [
  "", // none
  "#e5484d",
  "#f76b15",
  "#ffc53d",
  "#30a46c",
  "#12a594",
  "#3e63dd",
  "#8e4ec6",
  "#d6409f",
  "#8b8d98",
];
const INDENT = 20;
const SAVE_DELAY_MS = 400;
const DRAG_THRESHOLD_PX = 5;
const STATE_MARKS = { unchecked: "[ ]", in_progress: "[~]", done: "[x]" };
const SUMMARY_MAX_LINES = 12;
const SUMMARY_MAX_TITLE = 60;

const $ = (id) => document.getElementById(id);
const tree = $("tree");
const panel = $("panel");
const fTitle = $("f-title");
const fDesc = $("f-desc");
const fState = $("f-state");
const fColor = $("f-color");

/** id -> node, as returned by the backend */
let nodes = new Map();
/** parent id (null for the root level) -> ordered child nodes */
let kids = new Map();
let selectedId = null;
/** id of the node whose title is being edited inline in the tree */
let editingId = null;
/** For a node just added: { id, returnTo } where returnTo was selected before. */
let added = null;

// ---------------------------------------------------------------- backend

let toastTimer;
function showError(message) {
  const toast = $("toast");
  toast.textContent = message;
  toast.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => (toast.hidden = true), 5000);
}

async function call(cmd, args) {
  try {
    return await invoke(cmd, args);
  } catch (err) {
    showError(String(err));
    throw err;
  }
}

async function reload() {
  await flushSave();
  const list = await call("list_nodes");
  nodes = new Map(list.map((n) => [n.id, n]));
  kids = new Map();
  for (const n of list) {
    if (!kids.has(n.parentId)) kids.set(n.parentId, []);
    kids.get(n.parentId).push(n);
  }
  if (!nodes.has(selectedId)) selectedId = null;
  if (!nodes.has(editingId)) editingId = null;
  render();
}

/** Run a mutating command, then refresh from the database. */
async function mutate(cmd, args) {
  await flushSave();
  try {
    return await call(cmd, args);
  } finally {
    await reload();
  }
}

// Edits typed into the side panel are saved after a short pause.
let pendingSave = null; // { id, patch, timer }

function queueSave(id, patch) {
  if (pendingSave && pendingSave.id !== id) flushSave();
  pendingSave ??= { id, patch: {} };
  Object.assign(pendingSave.patch, patch);
  // Mirror locally what the backend will record when the save lands.
  Object.assign(nodes.get(id), patch, { modifiedAt: new Date().toISOString() });
  clearTimeout(pendingSave.timer);
  pendingSave.timer = setTimeout(flushSave, SAVE_DELAY_MS);
  if ("title" in patch) renderTree();
  renderTimes(nodes.get(id));
}

async function flushSave() {
  if (!pendingSave) return;
  const { id, patch, timer } = pendingSave;
  pendingSave = null;
  clearTimeout(timer);
  await call("update_node", { id, patch }).catch(() => {});
}

// ---------------------------------------------------------------- helpers

const childrenOf = (parentId) => kids.get(parentId) ?? [];
const selected = () => nodes.get(selectedId) ?? null;

/** Visible nodes in display order, with their depth. */
function visibleRows() {
  const rows = [];
  const walk = (parentId, depth) => {
    for (const node of childrenOf(parentId)) {
      rows.push({ node, depth });
      if (!node.collapsed) walk(node.id, depth + 1);
    }
  };
  walk(null, 0);
  return rows;
}

/** Is `id` the node `rootId` or one of its descendants? */
function inSubtree(id, rootId) {
  for (let n = nodes.get(id); n; n = nodes.get(n.parentId)) {
    if (n.id === rootId) return true;
  }
  return false;
}

/**
 * A short text outline of everything under `node`, for the tooltip of a
 * collapsed row: one line per item, indented by depth, cut off after
 * SUMMARY_MAX_LINES with a count of the rest.
 */
function hiddenSummary(node) {
  const lines = [];
  let total = 0;
  const walk = (parentId, depth) => {
    for (const child of childrenOf(parentId)) {
      total += 1;
      if (lines.length < SUMMARY_MAX_LINES) {
        let title = child.title || "Untitled";
        if (title.length > SUMMARY_MAX_TITLE) title = `${title.slice(0, SUMMARY_MAX_TITLE - 1)}…`;
        // Non-breaking spaces, so the tooltip keeps the indentation.
        lines.push(`${"\u00a0\u00a0\u00a0".repeat(depth)}${STATE_MARKS[child.state]} ${title}`);
      }
      walk(child.id, depth + 1);
    }
  };
  walk(node.id, 0);
  if (total > lines.length) lines.push(`… and ${total - lines.length} more`);
  return lines.join("\n");
}

function el(tag, className, text) {
  const e = document.createElement(tag);
  if (className) e.className = className;
  if (text !== undefined) e.textContent = text;
  return e;
}

// ---------------------------------------------------------------- render

function render() {
  renderTree();
  renderPanel();
  $("btn-add-child").disabled = $("btn-delete").disabled = selectedId === null;
}

function renderTree() {
  const rows = visibleRows();
  if (rows.length === 0) {
    tree.replaceChildren(el("div", "empty", "Nothing here yet. Press Enter to add an item."));
    return;
  }
  tree.replaceChildren(...rows.map(rowElement));

  const edit = tree.querySelector(".title-edit");
  if (edit) {
    edit.focus();
    edit.select();
  }
  tree.querySelector(".row.selected")?.scrollIntoView({ block: "nearest" });
}

function rowElement({ node, depth }) {
  const row = el("div", "row");
  row.dataset.id = node.id;
  row.dataset.state = node.state;
  row.setAttribute("role", "treeitem");
  const indent = `${8 + depth * INDENT}px`;
  row.style.paddingLeft = indent;
  row.style.setProperty("--indent", indent);
  row.classList.toggle("selected", node.id === selectedId);

  const hasKids = childrenOf(node.id).length > 0;
  if (hasKids && node.collapsed) row.title = hiddenSummary(node);
  const twisty = el("button", "twisty", "▶");
  twisty.tabIndex = -1;
  twisty.classList.toggle("leaf", !hasKids);
  twisty.classList.toggle("open", !node.collapsed);
  row.append(twisty);

  const check = el("button", "check");
  check.tabIndex = -1;
  check.dataset.state = node.state;
  check.title = "Click to cycle: unchecked → in progress → done";
  row.append(check);

  if (node.color) {
    const dot = el("span", "dot");
    dot.style.background = node.color;
    row.append(dot);
  }

  if (node.id === editingId) {
    row.append(titleEditor(node));
  } else {
    const title = el("span", "title", node.title || "Untitled");
    title.classList.toggle("untitled", !node.title);
    row.append(title);
  }
  return row;
}

function titleEditor(node) {
  const input = el("input", "title-edit");
  input.type = "text";
  input.value = node.title;
  input.placeholder = "Untitled";

  /** Stop editing, saving if `save`; then edit `nextId` instead, if given. */
  const finish = async (save, nextId = null) => {
    if (editingId !== node.id) return; // already finished (Enter then blur)
    editingId = null;
    tree.focus();
    const saving = save && input.value !== node.title;
    if (saving) await mutate("update_node", { id: node.id, patch: { title: input.value } });
    if (nextId !== null && nodes.has(nextId)) startEdit(nextId);
    else if (!saving) render();
  };
  input.addEventListener("keydown", (e) => {
    e.stopPropagation(); // keep tree shortcuts out of the text field
    if (e.key === "Enter") finish(true);
    else if (e.key === "Escape") finish(false);
    else if (e.key === "Tab") {
      // Save, and carry on renaming the next (or previous) visible item.
      e.preventDefault();
      const rows = visibleRows();
      const at = rows.findIndex((r) => r.node.id === node.id);
      const next = rows[at + (e.shiftKey ? -1 : 1)];
      if (next) finish(true, next.node.id);
    } else if (
      (e.key === "Delete" || e.key === "Backspace") &&
      !e.repeat && // holding Backspace to clear the text must not delete the item
      input.value === "" &&
      !node.description &&
      childrenOf(node.id).length === 0
    ) {
      // Nothing left in a fully empty item: remove it.
      e.preventDefault();
      editingId = null;
      tree.focus();
      deleteNode(node);
    }
  });
  input.addEventListener("blur", () => finish(true));
  return input;
}

function renderPanel() {
  const node = selected();
  panel.hidden = !node;
  if (!node) {
    delete panel.dataset.id;
    return;
  }

  // Never overwrite a field the user is typing in, unless it now shows a
  // different node.
  const switched = panel.dataset.id !== String(node.id);
  panel.dataset.id = node.id;
  if (switched || document.activeElement !== fTitle) fTitle.value = node.title;
  if (switched || document.activeElement !== fDesc) fDesc.value = node.description;
  renderTimes(node);
  if (switched) markAccessed(node);
  for (const button of fState.children) {
    button.classList.toggle("active", button.dataset.state === node.state);
  }
  for (const swatch of fColor.children) {
    swatch.classList.toggle("active", swatch.dataset.color === node.color);
  }
}

const formatTime = (iso) => (iso ? new Date(iso).toLocaleString() : "");

function renderTimes(node) {
  $("t-created").textContent = formatTime(node.createdAt);
  $("t-modified").textContent = formatTime(node.modifiedAt);
  $("t-accessed").textContent = formatTime(node.accessedAt);
}

/** Opening a node in the panel counts as accessing it. */
async function markAccessed(node) {
  try {
    node.accessedAt = await invoke("access_node", { id: node.id });
  } catch {
    return; // e.g. deleted meanwhile; nothing worth reporting
  }
  if (node.id === selectedId) renderTimes(node);
}

// ---------------------------------------------------------------- actions

async function select(id) {
  if (id === selectedId) return;
  await flushSave();
  selectedId = id;
  render();
}

function startEdit(id) {
  selectedId = id;
  editingId = id;
  render();
}

async function addSibling() {
  const sel = selected();
  const parentId = sel ? sel.parentId : null;
  const index = sel ? childrenOf(parentId).indexOf(sel) + 1 : null;
  const returnTo = selectedId;
  const id = await mutate("create_node", { parentId, index, title: "" });
  added = { id, returnTo };
  startEdit(id);
}

/** Add an item at the end of the root level, whatever is selected. */
async function addRoot() {
  const returnTo = selectedId;
  const id = await mutate("create_node", { parentId: null, index: null, title: "" });
  added = { id, returnTo };
  startEdit(id);
}

async function addChild() {
  const sel = selected();
  if (!sel) return;
  if (sel.collapsed) await call("update_node", { id: sel.id, patch: { collapsed: false } });
  const id = await mutate("create_node", { parentId: sel.id, index: null, title: "" });
  added = { id, returnTo: sel.id };
  startEdit(id);
}

function confirmDialog(text) {
  const dialog = $("confirm");
  $("confirm-text").textContent = text;
  return new Promise((resolve) => {
    const listeners = new AbortController();
    const finish = (ok) => {
      listeners.abort();
      dialog.close();
      resolve(ok);
    };
    const on = (target, type, ok) =>
      target.addEventListener(type, () => finish(ok), { signal: listeners.signal });
    on($("confirm-ok"), "click", true);
    on($("confirm-cancel"), "click", false);
    on(dialog, "cancel", false); // Escape
    dialog.showModal();
  });
}

function countDescendants(id) {
  return childrenOf(id).reduce((sum, child) => sum + 1 + countDescendants(child.id), 0);
}

async function removeSelected() {
  const sel = selected();
  if (!sel) return;
  // Only a blank item (no title, description or children) goes without asking.
  const below = countDescendants(sel.id);
  if (sel.title || sel.description || below > 0) {
    const name = `“${sel.title || "Untitled"}”`;
    const kids = below === 1 ? " and its 1 child item" : below > 1 ? ` and its ${below} child items` : "";
    const ok = await confirmDialog(`Delete ${name}${kids}?`);
    tree.focus();
    if (!ok) return;
  }
  await deleteNode(sel);
}

/**
 * Delete without asking. The selection goes back to the node that was
 * selected when this one was added, if it was just added; otherwise to a
 * neighbour.
 */
async function deleteNode(node) {
  const siblings = childrenOf(node.parentId);
  const i = siblings.indexOf(node);
  const origin = added?.id === node.id ? nodes.get(added.returnTo) : null;
  const next = origin ?? siblings[i + 1] ?? siblings[i - 1] ?? nodes.get(node.parentId);
  selectedId = next ? next.id : null;
  await mutate("delete_node", { id: node.id });
}

function patchNode(id, patch) {
  return mutate("update_node", { id, patch });
}

function cycleState(node) {
  const next = STATES[(STATES.indexOf(node.state) + 1) % STATES.length];
  return patchNode(node.id, { state: next });
}

/** Move the selection among its siblings by `delta` (-1 or +1). */
async function moveSelectedBy(delta) {
  const sel = selected();
  if (!sel) return;
  const siblings = childrenOf(sel.parentId);
  const index = siblings.indexOf(sel) + delta;
  if (index < 0 || index >= siblings.length) return;
  await mutate("move_node", { id: sel.id, parentId: sel.parentId, index });
}

/** Make the selection the last child of its previous sibling. */
async function indentSelected() {
  const sel = selected();
  if (!sel) return;
  const siblings = childrenOf(sel.parentId);
  const newParent = siblings[siblings.indexOf(sel) - 1];
  if (!newParent) return;
  if (newParent.collapsed) await call("update_node", { id: newParent.id, patch: { collapsed: false } });
  await mutate("move_node", { id: sel.id, parentId: newParent.id, index: null });
}

/** Make the selection the next sibling of its parent. */
async function outdentSelected() {
  const sel = selected();
  const parent = sel && nodes.get(sel.parentId);
  if (!parent) return;
  const index = childrenOf(parent.parentId).indexOf(parent) + 1;
  await mutate("move_node", { id: sel.id, parentId: parent.parentId, index });
}

// ---------------------------------------------------------------- tree events

const rowNode = (target) => {
  const row = target.closest?.(".row");
  return row ? nodes.get(Number(row.dataset.id)) : null;
};

tree.addEventListener("click", (e) => {
  const node = rowNode(e.target);
  if (!node) {
    if (e.target === tree) select(null);
    return;
  }
  if (e.target.closest(".twisty")) patchNode(node.id, { collapsed: !node.collapsed });
  else if (e.target.closest(".check")) cycleState(node);
  else if (!e.target.closest("input")) select(node.id);
});

tree.addEventListener("dblclick", (e) => {
  const node = rowNode(e.target);
  if (node && e.target.closest(".title")) startEdit(node.id);
});

tree.addEventListener("keydown", (e) => {
  if (e.target !== tree || drag) return;
  const sel = selected();
  const rows = visibleRows().map((r) => r.node);
  const at = rows.indexOf(sel);
  const mod = e.ctrlKey || e.metaKey;
  /** Select the visible row `delta` away, stopping at either end. */
  const step = (delta) =>
    select((rows[at + delta] ?? (delta < 0 ? rows[0] : rows[rows.length - 1]))?.id ?? null);

  const actions = {
    ArrowUp: () => (e.altKey ? moveSelectedBy(-1) : step(-1)),
    ArrowDown: () => (e.altKey ? moveSelectedBy(1) : step(1)),
    ArrowLeft: () => {
      if (e.altKey) return outdentSelected();
      if (!sel) return;
      if (!sel.collapsed && childrenOf(sel.id).length) patchNode(sel.id, { collapsed: true });
      else if (sel.parentId !== null) select(sel.parentId);
    },
    ArrowRight: () => {
      if (e.altKey) return indentSelected();
      if (!sel || !childrenOf(sel.id).length) return;
      if (sel.collapsed) patchNode(sel.id, { collapsed: false });
      else select(childrenOf(sel.id)[0].id);
    },
    Enter: () => (e.shiftKey || mod ? addChild() : addSibling()),
    "+": () => (mod ? addSibling() : addChild()),
    // Ctrl-+ without Shift arrives as "=" on layouts where + is Shift+=.
    "=": () => mod && addSibling(),
    Tab: () => step(e.shiftKey ? -1 : 1),
    " ": () => sel && cycleState(sel),
    F2: () => sel && startEdit(sel.id),
    Delete: () => !e.repeat && removeSelected(),
    Escape: () => select(null),
  };
  const action = actions[e.key];
  if (action) {
    e.preventDefault();
    action();
  }
});

// ---------------------------------------------------------------- drag & drop
//
// Implemented with pointer events rather than HTML5 drag-and-drop, which is
// unreliable inside webviews. Dropping on the middle of a row makes the
// dragged node its child; dropping near the top or bottom edge places it
// before or after that row. The dragged node's subtree always moves with it.
// The exception is dropping a node onto the middle of its own parent, which
// switches the two: each takes the other's place and children.

/** { id, x, y, active, ghost, drop: { parentId, index, expandId } | { swap } | null } */
let drag = null;

tree.addEventListener("pointerdown", (e) => {
  if (e.button !== 0 || editingId !== null) return;
  const node = rowNode(e.target);
  if (!node || e.target.closest("button, input")) return;
  drag = { id: node.id, x: e.clientX, y: e.clientY, active: false, ghost: null, drop: null };
});

window.addEventListener("pointermove", (e) => {
  if (!drag) return;
  if (!drag.active) {
    if (Math.hypot(e.clientX - drag.x, e.clientY - drag.y) < DRAG_THRESHOLD_PX) return;
    drag.active = true;
    drag.ghost = el("div", "", nodes.get(drag.id)?.title || "Untitled");
    drag.ghost.id = "drag-ghost";
    document.body.append(drag.ghost);
    document.body.classList.add("drag-active");
    tree.querySelector(`.row[data-id="${drag.id}"]`)?.classList.add("dragging");
  }
  drag.ghost.style.left = `${e.clientX + 12}px`;
  drag.ghost.style.top = `${e.clientY + 8}px`;

  // Scroll when hovering near the top or bottom edge of the tree.
  const bounds = tree.getBoundingClientRect();
  if (e.clientY < bounds.top + 24) tree.scrollTop -= 12;
  else if (e.clientY > bounds.bottom - 24) tree.scrollTop += 12;

  updateDropTarget(e.clientX, e.clientY);
});

function clearDropMarks() {
  for (const row of tree.querySelectorAll(".drop-before, .drop-after, .drop-inside")) {
    row.classList.remove("drop-before", "drop-after", "drop-inside");
  }
}

function updateDropTarget(x, y) {
  clearDropMarks();
  drag.drop = null;

  const under = document.elementFromPoint(x, y);
  if (!under || !tree.contains(under)) return;
  const row = under.closest(".row");
  const without = (list) => list.filter((n) => n.id !== drag.id);

  if (!row) {
    // Empty space below the rows: move to the end of the root level.
    drag.drop = { parentId: null, index: without(childrenOf(null)).length };
    tree.querySelector(".row:last-child")?.classList.add("drop-after");
    return;
  }

  const target = nodes.get(Number(row.dataset.id));
  if (!target || inSubtree(target.id, drag.id)) return; // can't drop into itself

  const rect = row.getBoundingClientRect();
  const where = (y - rect.top) / rect.height;
  const targetKids = without(childrenOf(target.id));

  if (where >= 0.25 && where <= 0.75 && target.id === nodes.get(drag.id).parentId) {
    // Dropped onto its own parent: the two switch places.
    drag.drop = { swap: true };
    row.classList.add("drop-inside");
  } else if (where >= 0.25 && where <= 0.75) {
    drag.drop = {
      parentId: target.id,
      index: targetKids.length,
      expandId: target.collapsed ? target.id : null,
    };
    row.classList.add("drop-inside");
  } else if (where > 0.75 && !target.collapsed && targetKids.length > 0) {
    // Just below an open parent is visually its first child slot.
    drag.drop = { parentId: target.id, index: 0 };
    row.classList.add("drop-after");
  } else {
    const after = where > 0.75;
    const siblings = without(childrenOf(target.parentId));
    drag.drop = { parentId: target.parentId, index: siblings.indexOf(target) + (after ? 1 : 0) };
    row.classList.add(after ? "drop-after" : "drop-before");
  }
}

function endDrag() {
  const finished = drag;
  drag = null;
  if (finished?.active) {
    finished.ghost.remove();
    document.body.classList.remove("drag-active");
    clearDropMarks();
    tree.querySelector(".row.dragging")?.classList.remove("dragging");
  }
  return finished;
}

window.addEventListener("pointerup", async () => {
  const finished = endDrag();
  if (!finished?.active || !finished.drop) return;
  selectedId = finished.id;
  if (finished.drop.swap) {
    await mutate("swap_with_parent", { id: finished.id });
    return;
  }
  const { parentId, index, expandId } = finished.drop;
  if (expandId != null) await call("update_node", { id: expandId, patch: { collapsed: false } });
  await mutate("move_node", { id: finished.id, parentId, index });
});

window.addEventListener("pointercancel", endDrag);
window.addEventListener("blur", endDrag);
window.addEventListener(
  "keydown",
  (e) => {
    if (e.key === "Escape" && drag?.active) {
      e.stopPropagation();
      endDrag();
    }
  },
  true,
);

// ---------------------------------------------------------------- toolbar & panel

$("btn-add-root").addEventListener("click", addRoot);
$("btn-add").addEventListener("click", addSibling);
$("btn-add-child").addEventListener("click", addChild);
$("btn-delete").addEventListener("click", removeSelected);

function setPanelCollapsed(collapsed) {
  panel.classList.toggle("collapsed", collapsed);
  localStorage.setItem("panelCollapsed", collapsed ? "1" : "");
}
setPanelCollapsed(localStorage.getItem("panelCollapsed") === "1");
$("panel-toggle").addEventListener("click", () =>
  setPanelCollapsed(!panel.classList.contains("collapsed")),
);

fTitle.addEventListener("input", () => queueSave(selectedId, { title: fTitle.value }));
fDesc.addEventListener("input", () => queueSave(selectedId, { description: fDesc.value }));
fTitle.addEventListener("blur", flushSave);
fDesc.addEventListener("blur", flushSave);
fTitle.addEventListener("keydown", (e) => {
  if (e.key === "Enter" || e.key === "Escape") tree.focus();
});
fDesc.addEventListener("keydown", (e) => {
  if (e.key === "Escape") tree.focus();
});

fState.addEventListener("click", (e) => {
  const state = e.target.dataset.state;
  if (state && selectedId !== null) patchNode(selectedId, { state });
});

for (const color of COLORS) {
  const swatch = el("button", color ? "swatch" : "swatch none");
  swatch.dataset.color = color;
  swatch.title = color || "No color";
  if (color) swatch.style.background = color;
  fColor.append(swatch);
}
fColor.addEventListener("click", (e) => {
  const color = e.target.dataset.color;
  if (color !== undefined && selectedId !== null) patchNode(selectedId, { color });
});

// Don't lose a pending description edit when the window goes away.
window.addEventListener("pagehide", flushSave);
document.addEventListener("visibilitychange", flushSave);

// Pick up changes made from the command line while the window was in the
// background, unless that would interrupt an edit or a drag.
window.addEventListener("focus", () => {
  if (editingId === null && !drag) reload();
});

// ---------------------------------------------------------------- start

(async () => {
  const info = await call("app_info");
  if (info.theme !== "system") document.documentElement.dataset.theme = info.theme;
  $("status").textContent = `${info.dataPath} (${info.dataSource})`;
  $("status").title = info.configPath ? `Config: ${info.configPath}` : "No config file; using defaults";
  await reload();
  tree.focus();
})();
