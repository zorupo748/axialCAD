//! Object browser folders: user organization of the drawing's entities into folders and
//! subfolders. Pure document organization — independent of layers, blocks and geometry: assigning
//! an entity to a folder changes no layer, color, position or dimension, and deleting a folder
//! never deletes entities (they become unclassified). All commands are undoable, so folder
//! changes integrate with the existing UNDO/REDO and the operation history like any other
//! document change.
//!
//! Every command validates fully against an immutable borrow before taking `doc_mut()`: taking
//! the mutable borrow re-identifies the drawing's `Arc`, and the engine records an undo step
//! whenever the `Arc` changed — so a command that failed after `doc_mut()` would leave a spurious
//! undo step and desynchronize UNDO from the operation history.

use cadcraft_doc::FolderNode;
use serde_json::{Value, json};

use super::*;
use crate::{Result, Session};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("browser.folder.new", "New Browser Folder", run_new)
            .params("{name, parent?: folder id (default: root)} → {id}"),
        CommandSpec::new("browser.folder.rename", "Rename Browser Folder", run_rename).params("{id, name}"),
        CommandSpec::new("browser.folder.delete", "Delete Browser Folder", run_delete)
            .params("{id} (entities become unclassified, subfolders move to the parent)"),
        CommandSpec::new("browser.folder.move", "Move Browser Folder", run_move).params("{id, parent?: folder id | null (root); cycles are refused}"),
        CommandSpec::new("browser.folder.assign", "Assign to Browser Folder", run_assign)
            .params("{folder: id | null (unclassified), handles: [hex]} (an entity belongs to at most one folder)"),
        CommandSpec::new("browser.folder.list", "List Browser Folders", run_list).params("{} → folders").noundo(),
    ]
}

fn id_param(p: &Value, key: &str) -> Result<u64> {
    p.get(key)
        .and_then(Value::as_u64)
        .filter(|id| *id > 0)
        .ok_or_else(|| bad("browser.folder", format!("`{key}` must be a positive folder id")))
}

fn name_param(p: &Value) -> Result<String> {
    let name = p.get("name").and_then(Value::as_str).unwrap_or_default().trim().to_string();
    if name.is_empty() {
        return Err(bad("browser.folder", "the folder name must not be empty"));
    }
    if name.chars().count() > 128 {
        return Err(bad("browser.folder", "the folder name is limited to 128 characters"));
    }
    Ok(name)
}

fn folder<'a>(d: &'a cadcraft_doc::Drawing, id: u64) -> Result<&'a FolderNode> {
    d.folders.iter().find(|f| f.id == id).ok_or_else(|| bad("browser.folder", format!("no folder with id {id}")))
}

/// Would making `id` a child of `parent` create a cycle? Walk the parent's ancestor chain.
fn creates_cycle(d: &cadcraft_doc::Drawing, id: u64, parent: u64) -> bool {
    let mut cur = Some(parent);
    let mut steps = 0usize;
    while let Some(pid) = cur {
        if pid == id {
            return true;
        }
        steps += 1;
        if steps > d.folders.len() {
            return true; // defensive: a chain longer than the folder count is a cycle
        }
        cur = d.folders.iter().find(|f| f.id == pid).and_then(|f| f.parent);
    }
    false
}

fn run_new(s: &mut Session, p: &Value) -> Result<Value> {
    let name = name_param(p)?;
    let parent = p.get("parent").and_then(Value::as_u64);
    // Validate everything against the immutable drawing first (see the module docs).
    {
        let d = s.doc()?;
        if let Some(pid) = parent {
            folder(d, pid)?;
        }
        if d.folders.len() >= cadcraft_doc::MAX_FOLDERS {
            return Err(bad("browser.folder.new", "the drawing already has the maximum number of folders"));
        }
    }
    let d = s.doc_mut()?;
    let id = d.next_folder_id.max(1);
    d.next_folder_id = id.saturating_add(1);
    d.folders.push(FolderNode { id, name: name.clone(), parent, entities: Vec::new() });
    Ok(json!({ "id": id, "name": name }))
}

fn run_rename(s: &mut Session, p: &Value) -> Result<Value> {
    let id = id_param(p, "id")?;
    let name = name_param(p)?;
    {
        let d = s.doc()?;
        folder(d, id)?;
    }
    let d = s.doc_mut()?;
    let f = d.folders.iter_mut().find(|f| f.id == id).ok_or_else(|| bad("browser.folder.rename", format!("no folder with id {id}")))?;
    f.name = name.clone();
    Ok(json!({ "id": id, "name": name }))
}

fn run_delete(s: &mut Session, p: &Value) -> Result<Value> {
    let id = id_param(p, "id")?;
    let parent = {
        let d = s.doc()?;
        let f = folder(d, id)?;
        f.parent
    };
    let d = s.doc_mut()?;
    let Some(pos) = d.folders.iter().position(|f| f.id == id) else {
        return Err(bad("browser.folder.delete", format!("no folder with id {id}")));
    };
    // Deleting a folder never deletes entities: its entities become unclassified (they simply
    // lose their assignment) and its subfolders move up to the deleted folder's parent.
    d.folders.remove(pos);
    for f in d.folders.iter_mut() {
        if f.parent == Some(id) {
            f.parent = parent;
        }
    }
    Ok(json!({ "deleted": id }))
}

fn run_move(s: &mut Session, p: &Value) -> Result<Value> {
    let id = id_param(p, "id")?;
    let parent = match p.get("parent") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_u64().filter(|id| *id > 0).ok_or_else(|| bad("browser.folder.move", "`parent` must be a folder id or null"))?),
    };
    {
        let d = s.doc()?;
        folder(d, id)?;
        if let Some(pid) = parent {
            folder(d, pid)?;
            if pid == id || creates_cycle(d, id, pid) {
                return Err(bad("browser.folder.move", "moving the folder there would create a cycle"));
            }
        }
    }
    let d = s.doc_mut()?;
    let f = d.folders.iter_mut().find(|f| f.id == id).ok_or_else(|| bad("browser.folder.move", format!("no folder with id {id}")))?;
    f.parent = parent;
    Ok(json!({ "id": id, "parent": parent }))
}

fn run_assign(s: &mut Session, p: &Value) -> Result<Value> {
    let folder_id = match p.get("folder") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_u64().filter(|id| *id > 0).ok_or_else(|| bad("browser.folder.assign", "`folder` must be a folder id or null"))?),
    };
    let handles = p
        .get("handles")
        .and_then(Value::as_array)
        .ok_or_else(|| bad("browser.folder.assign", "`handles` must be an array of entity handles"))?;
    if handles.len() > cadcraft_doc::MAX_FOLDER_ENTITIES {
        return Err(bad("browser.folder.assign", "too many handles in one assignment"));
    }
    let mut parsed = Vec::with_capacity(handles.len());
    for h in handles {
        let hex = h.as_str().ok_or_else(|| bad("browser.folder.assign", "handles must be hex strings"))?;
        let handle = cadcraft_doc::Handle::parse_hex(hex).ok_or_else(|| bad("browser.folder.assign", format!("invalid handle `{hex}`")))?;
        parsed.push(handle);
    }
    // Validate everything against the immutable drawing first (see the module docs): the folder
    // exists and every handle names an existing entity.
    {
        let d = s.doc()?;
        if let Some(fid) = folder_id {
            folder(d, fid)?;
        }
        for h in &parsed {
            if d.model.get(*h).is_none() {
                return Err(bad("browser.folder.assign", format!("no entity with handle {}", h.hex())));
            }
        }
    }
    let d = s.doc_mut()?;
    // An entity belongs to at most one folder, so it is removed from any other folder first.
    for f in d.folders.iter_mut() {
        f.entities.retain(|h| !parsed.contains(h));
    }
    if let Some(fid) = folder_id {
        let f = d.folders.iter_mut().find(|f| f.id == fid).ok_or_else(|| bad("browser.folder.assign", format!("no folder with id {fid}")))?;
        for h in &parsed {
            if !f.entities.contains(h) {
                f.entities.push(*h);
            }
        }
    }
    Ok(json!({ "folder": folder_id, "assigned": parsed.len() }))
}

fn run_list(s: &mut Session, _p: &Value) -> Result<Value> {
    let d = s.doc()?;
    let folders: Vec<Value> = d
        .folders
        .iter()
        .map(|f| json!({ "id": f.id, "name": f.name, "parent": f.parent, "entities": f.entities.iter().map(|h| h.hex()).collect::<Vec<_>>() }))
        .collect();
    Ok(json!({ "folders": folders, "nextFolderId": d.next_folder_id }))
}
