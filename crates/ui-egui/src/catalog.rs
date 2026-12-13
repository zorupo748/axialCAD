//! Virtual folder catalog for Start page drawings.
//!
//! Organizes known drawing paths into user-named, color-coded virtual folders without moving,
//! copying, or modifying files on disk. Each drawing has a stable internal ID independent of its
//! folder name or current file path, and belongs to at most one folder.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Curated palette of folder colors (never modifies drawing entity colors).
pub const FOLDER_COLORS: &[(&str, &str, [u8; 3])] = &[
    ("slate", "Slate", [120, 130, 145]),
    ("blue", "Blue", [66, 133, 244]),
    ("teal", "Teal", [38, 166, 154]),
    ("green", "Green", [76, 175, 80]),
    ("amber", "Amber", [255, 179, 0]),
    ("orange", "Orange", [245, 124, 0]),
    ("red", "Red", [229, 57, 53]),
    ("purple", "Purple", [156, 39, 176]),
];

/// Default color key for newly created folders.
pub const DEFAULT_FOLDER_COLOR: &str = "blue";

/// Active filter view on the Start page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CatalogView {
    #[default]
    All,
    Favorites,
    Unfiled,
}

/// A user-defined virtual folder on the Start page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogFolder {
    pub id: String,
    pub name: String,
    pub color: String,
    #[serde(default)]
    pub collapsed: bool,
}

/// A drawing registered in the Start page catalog.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogEntry {
    pub id: String,
    pub path: String,
    #[serde(default)]
    pub folder_id: Option<String>,
}

/// Persistent virtual folder catalog for Start page drawings.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelCatalog {
    #[serde(default)]
    pub folders: Vec<CatalogFolder>,
    #[serde(default)]
    pub entries: Vec<CatalogEntry>,
    #[serde(default)]
    next_folder_seq: u64,
    #[serde(default)]
    next_entry_seq: u64,
}

/// UI state for creating or editing a folder from the Start page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderDialogState {
    /// `None` when creating a new folder; `Some(folder_id)` when editing an existing one.
    pub editing_id: Option<String>,
    pub name: String,
    pub color: String,
    pub error: Option<String>,
}

/// Normalize a folder color key to a known palette entry.
pub fn normalize_color(color: &str) -> &'static str {
    let trimmed = color.trim();
    FOLDER_COLORS.iter().find(|(key, _, _)| key.eq_ignore_ascii_case(trimmed)).map_or(DEFAULT_FOLDER_COLOR, |(key, _, _)| *key)
}

/// Return the RGB color for a folder color key.
pub fn folder_color_rgb(color: &str) -> [u8; 3] {
    let key = normalize_color(color);
    FOLDER_COLORS.iter().find(|(k, _, _)| *k == key).map_or([66, 133, 244], |(_, _, rgb)| *rgb)
}

/// Return an egui `Color32` for a folder color key.
pub fn folder_color32(color: &str) -> egui::Color32 {
    let [r, g, b] = folder_color_rgb(color);
    egui::Color32::from_rgb(r, g, b)
}

impl ModelCatalog {
    /// Returns `true` when there are no folders and no cataloged drawings.
    pub fn is_empty(&self) -> bool {
        self.folders.is_empty() && self.entries.is_empty()
    }

    fn alloc_folder_id(&mut self) -> String {
        loop {
            self.next_folder_seq = self.next_folder_seq.saturating_add(1);
            let candidate = format!("fld_{}", self.next_folder_seq);
            if !self.folders.iter().any(|f| f.id == candidate) {
                return candidate;
            }
        }
    }

    fn alloc_entry_id(&mut self) -> String {
        loop {
            self.next_entry_seq = self.next_entry_seq.saturating_add(1);
            let candidate = format!("mdl_{}", self.next_entry_seq);
            if !self.entries.iter().any(|e| e.id == candidate) {
                return candidate;
            }
        }
    }

    /// Create a new virtual folder with `name` and `color`, returning its stable ID.
    pub fn create_folder(&mut self, name: &str, color: &str) -> Option<String> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return None;
        }
        let id = self.alloc_folder_id();
        self.folders.push(CatalogFolder { id: id.clone(), name: trimmed.to_string(), color: normalize_color(color).to_string(), collapsed: false });
        Some(id)
    }

    /// Rename an existing folder without changing its ID or its entries' assignments.
    pub fn rename_folder(&mut self, folder_id: &str, new_name: &str) -> bool {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            return false;
        }
        if let Some(folder) = self.folders.iter_mut().find(|f| f.id == folder_id) {
            folder.name = trimmed.to_string();
            true
        } else {
            false
        }
    }

    /// Change an existing folder's color.
    pub fn set_folder_color(&mut self, folder_id: &str, color: &str) -> bool {
        if let Some(folder) = self.folders.iter_mut().find(|f| f.id == folder_id) {
            folder.color = normalize_color(color).to_string();
            true
        } else {
            false
        }
    }

    /// Toggle whether a folder is collapsed in the Start page.
    pub fn toggle_folder_collapsed(&mut self, folder_id: &str) -> bool {
        if let Some(folder) = self.folders.iter_mut().find(|f| f.id == folder_id) {
            folder.collapsed = !folder.collapsed;
            true
        } else {
            false
        }
    }

    /// Delete a folder, moving all of its drawings to "Unfiled" (`folder_id = None`).
    pub fn delete_folder(&mut self, folder_id: &str) -> bool {
        let before = self.folders.len();
        self.folders.retain(|f| f.id != folder_id);
        if self.folders.len() == before {
            return false;
        }
        for entry in &mut self.entries {
            if entry.folder_id.as_deref() == Some(folder_id) {
                entry.folder_id = None;
            }
        }
        true
    }

    /// Find an entry by path (using `is_same_file` when available).
    pub fn entry_by_path(&self, path: &str) -> Option<&CatalogEntry> {
        self.entries.iter().find(|e| e.path == path || crate::thumbnails::is_same_file(&e.path, path))
    }

    /// Find an entry index by path.
    fn entry_index_by_path(&self, path: &str) -> Option<usize> {
        self.entries.iter().position(|e| e.path == path || crate::thumbnails::is_same_file(&e.path, path))
    }

    /// Find an entry by its stable ID.
    pub fn entry_by_id(&self, id: &str) -> Option<&CatalogEntry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// Find a folder by its stable ID.
    pub fn folder_by_id(&self, id: &str) -> Option<&CatalogFolder> {
        self.folders.iter().find(|f| f.id == id)
    }

    /// Ensure `path` is present in the catalog, returning its stable ID.
    ///
    /// If `path` is already cataloged, its existing ID and folder assignment are preserved.
    pub fn ensure_entry(&mut self, path: &str) -> String {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return String::new();
        }
        if let Some(idx) = self.entry_index_by_path(trimmed)
            && let Some(existing) = self.entries.get(idx)
        {
            return existing.id.clone();
        }
        let id = self.alloc_entry_id();
        self.entries.push(CatalogEntry { id: id.clone(), path: trimmed.to_string(), folder_id: None });
        id
    }

    /// Add `path` to the catalog and assign it to `folder_id` (or Unfiled if `None` or unknown).
    pub fn add_to_folder(&mut self, path: &str, folder_id: Option<&str>) -> String {
        let id = self.ensure_entry(path);
        if id.is_empty() {
            return id;
        }
        let valid_folder = folder_id.filter(|fid| self.folders.iter().any(|f| f.id == *fid)).map(str::to_string);
        if let Some(entry) = self.entries.iter_mut().find(|e| e.id == id) {
            entry.folder_id = valid_folder;
        }
        id
    }

    /// Move the given entry IDs into `folder_id` (`None` moves them to Unfiled).
    pub fn move_entries_to_folder(&mut self, entry_ids: &[String], folder_id: Option<&str>) {
        if let Some(fid) = folder_id
            && !self.folders.iter().any(|f| f.id == fid)
        {
            return;
        }
        let targets: HashSet<&str> = entry_ids.iter().map(String::as_str).collect();
        for entry in &mut self.entries {
            if targets.contains(entry.id.as_str()) {
                entry.folder_id = folder_id.map(str::to_string);
            }
        }
    }

    /// Remove the given entry IDs from their folder (moving them to Unfiled without removing them
    /// from the catalog or touching files on disk).
    pub fn remove_from_folder(&mut self, entry_ids: &[String]) {
        self.move_entries_to_folder(entry_ids, None);
    }

    /// Remove the given entry IDs from the catalog without touching files on disk.
    /// Returns the removed paths.
    pub fn remove_entries(&mut self, entry_ids: &[String]) -> Vec<String> {
        let targets: HashSet<&str> = entry_ids.iter().map(String::as_str).collect();
        let mut removed = Vec::new();
        self.entries.retain(|e| {
            if targets.contains(e.id.as_str()) {
                removed.push(e.path.clone());
                false
            } else {
                true
            }
        });
        removed
    }

    /// Remove all entries matching `path` from the catalog (used when forgetting/trashing).
    pub fn remove_by_path(&mut self, path: &str) {
        self.entries.retain(|e| e.path != path && !crate::thumbnails::is_same_file(&e.path, path));
    }

    /// Relocate a missing/moved entry to `new_path`, preserving its stable ID and folder.
    ///
    /// Returns `Some(old_path)` on success so callers can update pinned/recent lists.
    pub fn relocate_entry(&mut self, entry_id: &str, new_path: &str) -> Option<String> {
        let trimmed = new_path.trim();
        if trimmed.is_empty() {
            return None;
        }
        let idx = self.entries.iter().position(|e| e.id == entry_id)?;
        let old_path = self.entries.get(idx)?.path.clone();

        // If another catalog entry already points to `trimmed`, remove that duplicate unfiled/stale
        // entry so the relocated entry retains its stable ID and folder assignment.
        let dup_idx = self.entries.iter().position(|e| e.id != entry_id && (e.path == trimmed || crate::thumbnails::is_same_file(&e.path, trimmed)));

        if let Some(entry) = self.entries.get_mut(idx) {
            entry.path = trimmed.to_string();
        }
        if let Some(d_idx) = dup_idx {
            self.entries.remove(d_idx);
        }
        Some(old_path)
    }

    /// Seed catalog entries from legacy `pinned_files` and `recent_files` lists without altering
    /// any already-cataloged entries.
    pub fn seed_from_legacy(&mut self, pinned: &[String], recent: &[String]) {
        for p in pinned {
            self.ensure_entry(p);
        }
        for p in recent {
            self.ensure_entry(p);
        }
    }

    /// Serialize to JSON for persistence in `CadApp::prefs_json`.
    pub fn to_json_value(&self) -> Value {
        json!({
            "version": 1,
            "nextFolderSeq": self.next_folder_seq,
            "nextEntrySeq": self.next_entry_seq,
            "folders": self.folders.iter().map(|f| json!({
                "id": f.id,
                "name": f.name,
                "color": f.color,
                "collapsed": f.collapsed,
            })).collect::<Vec<_>>(),
            "entries": self.entries.iter().map(|e| json!({
                "id": e.id,
                "path": e.path,
                "folderId": e.folder_id,
            })).collect::<Vec<_>>(),
        })
    }

    /// Restore from JSON saved by [`Self::to_json_value`], ignoring malformed entries.
    pub fn from_json_value(v: &Value) -> Self {
        let mut out = Self::default();
        let Some(obj) = v.as_object() else { return out };

        out.next_folder_seq = obj.get("nextFolderSeq").and_then(Value::as_u64).unwrap_or(0);
        out.next_entry_seq = obj.get("nextEntrySeq").and_then(Value::as_u64).unwrap_or(0);

        let mut seen_folder_ids = HashSet::new();
        if let Some(folders) = obj.get("folders").and_then(Value::as_array) {
            for item in folders {
                let Some(f) = item.as_object() else { continue };
                let Some(id) = f.get("id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else { continue };
                let Some(name) = f.get("name").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else { continue };
                if !seen_folder_ids.insert(id.to_string()) {
                    continue;
                }
                let color = f.get("color").and_then(Value::as_str).map(normalize_color).unwrap_or(DEFAULT_FOLDER_COLOR).to_string();
                let collapsed = f.get("collapsed").and_then(Value::as_bool).unwrap_or(false);
                out.folders.push(CatalogFolder { id: id.to_string(), name: name.to_string(), color, collapsed });
            }
        }

        let mut seen_entry_ids = HashSet::new();
        let mut seen_paths = HashSet::new();
        if let Some(entries) = obj.get("entries").and_then(Value::as_array) {
            for item in entries {
                let Some(e) = item.as_object() else { continue };
                let Some(id) = e.get("id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else { continue };
                let Some(path) = e.get("path").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else { continue };
                if !seen_entry_ids.insert(id.to_string()) || !seen_paths.insert(path.to_string()) {
                    continue;
                }
                let folder_id = e
                    .get("folderId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|fid| !fid.is_empty() && seen_folder_ids.contains(*fid))
                    .map(str::to_string);
                out.entries.push(CatalogEntry { id: id.to_string(), path: path.to_string(), folder_id });
            }
        }

        // Ensure sequence counters are at least as high as existing counts.
        out.next_folder_seq = out.next_folder_seq.max(out.folders.len() as u64);
        out.next_entry_seq = out.next_entry_seq.max(out.entries.len() as u64);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_lifecycle_preserves_models_in_unfiled() {
        let mut cat = ModelCatalog::default();
        let fid = cat.create_folder("Structural", "teal").expect("folder created");
        let e1 = cat.add_to_folder("/drawings/beam.dwg", Some(&fid));
        let e2 = cat.add_to_folder("/drawings/column.dwg", Some(&fid));

        assert!(cat.rename_folder(&fid, "Steel Framing"));
        assert!(cat.set_folder_color(&fid, "amber"));
        assert!(cat.toggle_folder_collapsed(&fid));

        let folder = cat.folder_by_id(&fid).expect("folder exists");
        assert_eq!(folder.name, "Steel Framing");
        assert_eq!(folder.color, "amber");
        assert!(folder.collapsed);
        assert_eq!(cat.entry_by_id(&e1).and_then(|e| e.folder_id.as_deref()), Some(fid.as_str()));
        assert_eq!(cat.entry_by_id(&e2).and_then(|e| e.folder_id.as_deref()), Some(fid.as_str()));

        // Deleting folder keeps models in Unfiled (folder_id == None)
        assert!(cat.delete_folder(&fid));
        assert!(cat.folder_by_id(&fid).is_none());
        assert_eq!(cat.entries.len(), 2);
        assert_eq!(cat.entry_by_id(&e1).and_then(|e| e.folder_id.as_deref()), None);
        assert_eq!(cat.entry_by_id(&e2).and_then(|e| e.folder_id.as_deref()), None);
    }

    #[test]
    fn relocate_preserves_stable_id_and_folder() {
        let mut cat = ModelCatalog::default();
        let fid = cat.create_folder("MEP", "green").expect("folder created");
        let eid = cat.add_to_folder("/old/hvac.dwg", Some(&fid));

        let old = cat.relocate_entry(&eid, "/new/hvac_renamed.dwg").expect("relocated");
        assert_eq!(old, "/old/hvac.dwg");

        let entry = cat.entry_by_id(&eid).expect("same stable id");
        assert_eq!(entry.path, "/new/hvac_renamed.dwg");
        assert_eq!(entry.folder_id.as_deref(), Some(fid.as_str()));
    }

    #[test]
    fn json_roundtrip_and_resilience_against_malformed_data() {
        let mut cat = ModelCatalog::default();
        let fid = cat.create_folder("Site", "purple").expect("folder created");
        cat.add_to_folder("/site/plan.dwg", Some(&fid));
        cat.add_to_folder("/site/detail.dwg", None);

        let v = cat.to_json_value();
        let restored = ModelCatalog::from_json_value(&v);
        assert_eq!(restored, cat);

        // Orphaned folderId falls back to Unfiled; unknown color falls back to default
        let hostile = json!({
            "folders": [
                { "id": "f1", "name": "Valid", "color": "neon_invalid", "collapsed": true },
                { "id": "", "name": "BadId" },
                { "id": "f2", "name": "   " }
            ],
            "entries": [
                { "id": "m1", "path": "/a.dwg", "folderId": "f1" },
                { "id": "m2", "path": "/b.dwg", "folderId": "missing_folder" },
                { "id": "m3", "path": "" }
            ]
        });
        let parsed = ModelCatalog::from_json_value(&hostile);
        assert_eq!(parsed.folders.len(), 1);
        assert_eq!(parsed.folders[0].color, DEFAULT_FOLDER_COLOR);
        assert_eq!(parsed.entries.len(), 2);
        assert_eq!(parsed.entries[0].folder_id.as_deref(), Some("f1"));
        assert_eq!(parsed.entries[1].folder_id, None);
    }
}
