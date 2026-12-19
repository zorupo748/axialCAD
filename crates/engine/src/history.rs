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
    pub fn from_records(records: &[HistoryRecord]) -> Self {
        let mut h = OperationHistory::new();
        for r in records {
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
pub fn diff_affected_handles(before: &Drawing, after: &Drawing) -> Vec<Handle> {
    let mut affected = Vec::new();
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
    affected
}
