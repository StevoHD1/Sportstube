//! Undo / redo of show edits. Each edit records the show as it was
//! before, with a name ("Edit Pad"). Undo and redo swap whole show
//! documents. Copied from Sportsball Jukebox's undo and adapted.

use crate::Show;

/// Most undo steps kept.
const UNDO_DEPTH: usize = 50;

#[derive(Debug, Default)]
pub(crate) struct UndoHistory {
    undo: Vec<(String, Show)>,
    redo: Vec<(String, Show)>,
}

impl UndoHistory {
    /// Records `before` (the show before an edit named `label`).
    pub(crate) fn record(&mut self, label: &str, before: Show) {
        self.undo.push((label.to_string(), before));
        if self.undo.len() > UNDO_DEPTH {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub(crate) fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|(l, _)| l.as_str())
    }

    pub(crate) fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|(l, _)| l.as_str())
    }

    /// The show to go back to, given the current one.
    pub(crate) fn undo(&mut self, current: Show) -> Option<(String, Show)> {
        let (label, before) = self.undo.pop()?;
        self.redo.push((label.clone(), current));
        Some((label, before))
    }

    pub(crate) fn redo(&mut self, current: Show) -> Option<(String, Show)> {
        let (label, after) = self.redo.pop()?;
        self.undo.push((label.clone(), current));
        Some((label, after))
    }
}
