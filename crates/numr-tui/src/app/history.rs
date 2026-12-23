//! Undo history: the document before each edit, with the cursor on both sides of it.

/// Column and line.
pub(super) type Cursor = (usize, usize);

/// Oldest edits are forgotten beyond this many.
const MAX_EDITS: usize = 500;

/// Everything about the text that an undo has to restore.
#[derive(Clone, Default)]
pub(super) struct Text {
    pub lines: Vec<String>,
    pub transient_line: bool,
}

/// Edits of one kind that continue at the same place are undone together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditGroup {
    Typing,
    Erasing,
}

struct Edit {
    /// The text on the other side of the edit: before it in `undo`, after it in `redo`.
    other: Text,
    before: Cursor,
    after: Cursor,
}

#[derive(Default)]
pub(super) struct History {
    /// The text as of the last recorded edit
    current: Text,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    /// The group that is still open and the cursor where it can be continued
    open_group: Option<(EditGroup, Cursor)>,
}

impl History {
    pub fn new(text: Text) -> Self {
        Self {
            current: text,
            ..Self::default()
        }
    }

    /// Record what changed since the last call, if anything.
    pub fn record(
        &mut self,
        lines: &[String],
        transient_line: bool,
        (before, after): (Cursor, Cursor),
        group: Option<EditGroup>,
    ) {
        if self.current.lines == lines {
            self.current.transient_line = transient_line;
            return;
        }
        let text = Text {
            lines: lines.to_vec(),
            transient_line,
        };
        let other = std::mem::replace(&mut self.current, text);
        self.redo.clear();
        let continues = group.is_some_and(|group| self.open_group == Some((group, before)));
        match self.undo.last_mut().filter(|_| continues) {
            Some(edit) => edit.after = after,
            None => {
                if self.undo.len() == MAX_EDITS {
                    self.undo.remove(0);
                }
                self.undo.push(Edit {
                    other,
                    before,
                    after,
                });
            }
        }
        self.open_group = group.map(|group| (group, after));
    }

    /// The next edit starts a new undo step.
    pub fn close_group(&mut self) {
        self.open_group = None;
    }

    pub fn undo(&mut self) -> Option<(Text, Cursor)> {
        let mut edit = self.undo.pop()?;
        std::mem::swap(&mut self.current, &mut edit.other);
        let cursor = edit.before;
        self.redo.push(edit);
        self.close_group();
        Some((self.current.clone(), cursor))
    }

    pub fn redo(&mut self) -> Option<(Text, Cursor)> {
        let mut edit = self.redo.pop()?;
        std::mem::swap(&mut self.current, &mut edit.other);
        let cursor = edit.after;
        self.undo.push(edit);
        self.close_group();
        Some((self.current.clone(), cursor))
    }
}
