//! Incremental operation history log for a drawing session.
//!
//! Records compact metadata for each user/command operation without cloning the
//! [`Drawing`] per entry, and stays synchronized with [`DocState::undo`] /
//! [`DocState::redo`].

use cadcraft_doc::{Drawing, Handle, HistoryRecord, OpDetails};

/// A single recorded operation or UI marker in [`OperationHistory`].
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryEntry {
    /// Monotonically increasing 1-based sequence number.
    pub seq: u64,
    /// Command identifier (e.g. `"line"`, `"extrude"`, `"workspace.switch"`).
    pub cmd: String,
    /// Human-readable summary of the operation.
    pub summary: String,
    /// Entity handles created, modified, or deleted by this operation.
    pub affected: Vec<Handle>,
    /// Whether this operation has been undone.
    pub undone: bool,
    /// Whether this entry is a UI-only marker (e.g. workspace switch) rather than a drawing edit.
    pub is_ui_only: bool,
    /// Whether the operation failed or was cancelled after changing the drawing. It stays in the
    /// log (the undo stack has a step for it, so undo/redo marking stays 1:1), but it is never
    /// presented as a successful operation.
    pub failed: bool,
    /// Structured, execution-backed details, when captured (absent for old/file-loaded entries).
    pub details: Option<OpDetails>,
}

/// Incremental, append-only (with undo/redo state) operation history log.
#[derive(Clone, Debug, Default)]
pub struct OperationHistory {
    entries: Vec<HistoryEntry>,
    next_seq: u64,
}

impl OperationHistory {
    /// Create an empty operation history.
    pub fn new() -> Self {
        Self { entries: Vec::new(), next_seq: 1 }
    }

    /// Append a new operation or UI marker in O(1) amortized time.
    ///
    /// When `is_ui_only` is `false`, any trailing undone entries are truncated
    /// because a new edit invalidates the redo branch. Returns the assigned `seq`.
    pub fn push(
        &mut self,
        cmd: impl Into<String>,
        summary: impl Into<String>,
        affected: Vec<Handle>,
        is_ui_only: bool,
        failed: bool,
        details: Option<OpDetails>,
    ) -> u64 {
        if !is_ui_only {
            while self.entries.last().is_some_and(|e| e.undone) {
                self.entries.pop();
            }
        }
        if self.next_seq == 0 {
            self.next_seq = 1;
        }
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        self.entries.push(HistoryEntry { seq, cmd: cmd.into(), summary: summary.into(), affected, undone: false, is_ui_only, failed, details });
        seq
    }

    /// Mark the most recent active (non-undone, non-UI-only) entry as undone.
    ///
    /// Returns its `seq` if one was found.
    pub fn mark_last_undone(&mut self) -> Option<u64> {
        let entry = self.entries.iter_mut().rev().find(|e| !e.undone && !e.is_ui_only)?;
        entry.undone = true;
        Some(entry.seq)
    }

    /// Mark the next undone non-UI-only entry as active again (redo).
    ///
    /// Returns its `seq` if one was found.
    pub fn mark_next_redone(&mut self) -> Option<u64> {
        let start = self.entries.iter().rposition(|e| !e.undone && !e.is_ui_only).map_or(0, |i| i + 1);
        let entry = self.entries[start..].iter_mut().find(|e| e.undone && !e.is_ui_only)?;
        entry.undone = false;
        Some(entry.seq)
    }

    /// Fast slice access to all recorded entries in chronological order.
    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }

    /// Iterator over all currently active (non-undone) entries.
    pub fn active_entries(&self) -> impl Iterator<Item = &HistoryEntry> {
        self.entries.iter().filter(|e| !e.undone)
    }

    /// Total number of recorded entries (including undone and UI-only entries).
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no entries have been recorded.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Number of active non-UI-only entries that can be undone.
    pub fn undoable_count(&self) -> usize {
        self.entries.iter().filter(|e| !e.undone && !e.is_ui_only).count()
    }

    /// Number of undone non-UI-only entries that can be redone.
    pub fn redoable_count(&self) -> usize {
        self.entries.iter().filter(|e| e.undone && !e.is_ui_only).count()
    }

    /// Clear all recorded entries.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Seed a history from the records persisted with a drawing (the CADCRAFT_HISTORY XRECORD
    /// read when the file opened). Sequence numbers continue after the largest imported one, so
    /// entries keep stable identifiers across save and reopen. A drawing from another program
    /// carries no records and gets an empty history — none is invented for it.
    ///
    /// A record with `seq == u64::MAX` is rejected: it would saturate `next_seq` and cause
    /// subsequent entries to share sequence numbers.
    pub fn from_records(records: &[HistoryRecord]) -> Self {
        let mut h = OperationHistory::new();
        for r in records {
            if r.seq == u64::MAX {
                continue;
            }
            h.entries.push(HistoryEntry {
                seq: r.seq,
                cmd: r.cmd.clone(),
                summary: r.summary.clone(),
                affected: r.affected.clone(),
                undone: r.undone,
                is_ui_only: r.ui_only,
                failed: r.failed,
                details: r.details.clone(),
            });
            h.next_seq = h.next_seq.max(r.seq.saturating_add(1));
        }
        h
    }

    /// The file representation of this history, for persisting with the drawing on save.
    pub fn records(&self) -> Vec<HistoryRecord> {
        self.entries
            .iter()
            .map(|e| HistoryRecord {
                seq: e.seq,
                cmd: e.cmd.clone(),
                summary: e.summary.clone(),
                affected: e.affected.clone(),
                undone: e.undone,
                ui_only: e.is_ui_only,
                failed: e.failed,
                details: e.details.clone(),
            })
            .collect()
    }
}

/// Compute entity handles created, modified, or deleted between `before` and `after`.
///
/// Covers the model space, all layouts (by name), and all block definitions (by name).
pub fn diff_affected_handles(before: &Drawing, after: &Drawing) -> Vec<Handle> {
    let mut affected = Vec::new();
    // Model space entities.
    for ent_after in after.model.iter() {
        let h = ent_after.handle;
        match before.model.get(h) {
            None => affected.push(h),
            Some(ent_before) if ent_before != ent_after => affected.push(h),
            Some(_) => {}
        }
    }
    for ent_before in before.model.iter() {
        let h = ent_before.handle;
        if after.model.get(h).is_none() {
            affected.push(h);
        }
    }
    // Layouts, matched by name.
    for layout_after in &after.layouts {
        match before.layouts.iter().find(|l| l.name == layout_after.name) {
            None => {
                // A new layout: all its entity handles are new.
                for ent in layout_after.entities.iter() {
                    affected.push(ent.handle);
                }
            }
            Some(layout_before) if layout_before != layout_after => {
                // Layout changed: diff its entities.
                for ent_after in layout_after.entities.iter() {
                    let h = ent_after.handle;
                    match layout_before.entities.get(h) {
                        None => affected.push(h),
                        Some(ent_before) if ent_before != ent_after => affected.push(h),
                        Some(_) => {}
                    }
                }
                for ent_before in layout_before.entities.iter() {
                    let h = ent_before.handle;
                    if layout_after.entities.get(h).is_none() {
                        affected.push(h);
                    }
                }
            }
            Some(_) => {}
        }
    }
    for layout_before in &before.layouts {
        if !after.layouts.iter().any(|l| l.name == layout_before.name) {
            // A removed layout: all its entity handles are gone.
            for ent in layout_before.entities.iter() {
                affected.push(ent.handle);
            }
        }
    }
    // Block definitions, matched by name.
    for (name, block_after) in &after.blocks {
        match before.blocks.get(name) {
            None => {
                // A new block: all its entity handles are new.
                for ent in block_after.entities.iter() {
                    affected.push(ent.handle);
                }
            }
            Some(block_before) if block_before != block_after => {
                // Block changed: diff its entities.
                for ent_after in block_after.entities.iter() {
                    let h = ent_after.handle;
                    match block_before.entities.get(h) {
                        None => affected.push(h),
                        Some(ent_before) if ent_before != ent_after => affected.push(h),
                        Some(_) => {}
                    }
                }
                for ent_before in block_before.entities.iter() {
                    let h = ent_before.handle;
                    if block_after.entities.get(h).is_none() {
                        affected.push(h);
                    }
                }
            }
            Some(_) => {}
        }
    }
    for (name, block_before) in &before.blocks {
        if !after.blocks.contains_key(name) {
            // A removed block: all its entity handles are gone.
            for ent in block_before.entities.iter() {
                affected.push(ent.handle);
            }
        }
    }
    affected
}

#[cfg(test)]
mod tests {
    use super::*;
    use cadcraft_doc::{Block, Drawing, Entity, EntityKind, Layout, Line};
    use cadcraft_geom::Vec3;

    fn make_line_entity(handle: u64) -> Entity {
        Entity::new(Handle(handle), EntityKind::Line(Line { a: Vec3::new(0.0, 0.0, 0.0), b: Vec3::new(1.0, 1.0, 0.0) }))
    }

    fn make_block(name: &str, handle: u64) -> Block {
        let mut entities = cadcraft_doc::EntityStore::new();
        entities.push(make_line_entity(handle));
        Block {
            name: name.into(),
            annotative: false,
            base: Vec3::new(0.0, 0.0, 0.0),
            entities,
            description: String::new(),
            xref_overlay: false,
            xref_status: cadcraft_doc::XrefStatus::NotLoaded,
            anonymous: false,
            xref_path: None,
            explodable: true,
            units: 0,
            array: None,
        }
    }

    #[test]
    fn from_records_rejects_seq_u64_max() {
        let records = vec![
            HistoryRecord {
                seq: 1,
                cmd: "line".into(),
                summary: "Line".into(),
                affected: vec![],
                undone: false,
                ui_only: false,
                failed: false,
                details: None,
            },
            HistoryRecord {
                seq: u64::MAX,
                cmd: "evil".into(),
                summary: "Evil".into(),
                affected: vec![],
                undone: false,
                ui_only: false,
                failed: false,
                details: None,
            },
            HistoryRecord {
                seq: 2,
                cmd: "circle".into(),
                summary: "Circle".into(),
                affected: vec![],
                undone: false,
                ui_only: false,
                failed: false,
                details: None,
            },
        ];
        let h = OperationHistory::from_records(&records);
        // The u64::MAX record is rejected.
        assert_eq!(h.entries().len(), 2);
        assert_eq!(h.entries()[0].seq, 1);
        assert_eq!(h.entries()[1].seq, 2);
        // next_seq continues after the largest valid seq (2), so the next push gets seq 3.
        let mut h = h;
        let seq = h.push("test", "Test", vec![], false, false, None);
        assert_eq!(seq, 3);
    }

    #[test]
    fn diff_affected_handles_detects_layout_changes() {
        let mut before = Drawing::default();
        let mut after = Drawing::default();
        // Clear the default layouts so we start clean.
        before.layouts.clear();
        after.layouts.clear();

        // Add a layout with an entity to both.
        let mut layout_before = Layout::new("Layout1", 1);
        layout_before.entities.push(make_line_entity(100));
        before.layouts.push(layout_before);

        let mut layout_after = Layout::new("Layout1", 1);
        layout_after.entities.push(make_line_entity(101));
        after.layouts.push(layout_after);

        let affected = diff_affected_handles(&before, &after);
        // Handle 100 was removed from the layout, handle 101 was added.
        assert!(affected.contains(&Handle(100)));
        assert!(affected.contains(&Handle(101)));
    }

    #[test]
    fn diff_affected_handles_detects_block_changes() {
        let mut before = Drawing::default();
        let mut after = Drawing::default();

        // Add a block with an entity to both.
        before.blocks.insert("MyBlock".into(), std::sync::Arc::new(make_block("MyBlock", 200)));
        after.blocks.insert("MyBlock".into(), std::sync::Arc::new(make_block("MyBlock", 201)));

        let affected = diff_affected_handles(&before, &after);
        // Handle 200 was removed from the block, handle 201 was added.
        assert!(affected.contains(&Handle(200)));
        assert!(affected.contains(&Handle(201)));
    }

    #[test]
    fn diff_affected_handles_detects_new_and_removed_layouts() {
        let mut before = Drawing::default();
        let mut after = Drawing::default();
        // Clear the default layouts so we start clean.
        before.layouts.clear();
        after.layouts.clear();

        // Before has a layout that after doesn't.
        let mut layout_before = Layout::new("OldLayout", 1);
        layout_before.entities.push(make_line_entity(300));
        before.layouts.push(layout_before);

        // After has a new layout.
        let mut layout_after = Layout::new("NewLayout", 1);
        layout_after.entities.push(make_line_entity(301));
        after.layouts.push(layout_after);

        let affected = diff_affected_handles(&before, &after);
        // Handle 300 (from removed layout) and 301 (from new layout) are affected.
        assert!(affected.contains(&Handle(300)));
        assert!(affected.contains(&Handle(301)));
    }
}
