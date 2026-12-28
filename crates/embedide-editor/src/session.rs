//! Public parser/state integration. No frontend-specific event loop is needed.
use crate::{
    executor,
    file::{FileBinding, SaveReport},
    vim::{Dispatch, IdeAction, Key, Keymap, Mode, VimInput},
    EditorError, EditorState,
};
use std::{ops::Range, path::Path};

/// Observable session result; IDE requests are handled by the owning frontend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Input was consumed and/or document state changed.
    Applied,
    /// The frontend may route this system shortcut elsewhere.
    Unhandled,
    /// File save committed; inspect the platform synchronization report.
    Saved(SaveReport),
    /// A quit request passed dirty-state checks.
    Closed,
    /// Focus/task request; the editor itself has not started a process.
    Ide(IdeAction),
    /// A `:` command for the host (only with `Keymap::set_host_commands`).
    Command(String),
}

/// One editable document and its modal input state. Mode is owned only by input.
#[derive(Debug)]
pub struct Editor {
    input: VimInput,
    state: EditorState,
}

impl Editor {
    /// Create an untitled UTF-8 document. Nonempty initial text is unsaved.
    pub fn new(text: String) -> Self {
        Self {
            input: VimInput::default(),
            state: EditorState::new(text, None, false),
        }
    }
    /// Open an existing UTF-8 file without changing its bytes.
    pub fn open(path: &Path) -> Result<Self, EditorError> {
        let (binding, text) = FileBinding::open(path)?;
        Ok(Self {
            input: VimInput::default(),
            state: EditorState::new(text, Some(binding), true),
        })
    }
    /// Bind a new empty file; disk creation happens on successful save only.
    pub fn create(path: &Path) -> Result<Self, EditorError> {
        let binding = FileBinding::create(path)?;
        Ok(Self {
            input: VimInput::default(),
            state: EditorState::new(String::new(), Some(binding), false),
        })
    }
    /// Read-only document, register, selection and cursor state.
    pub fn state(&self) -> &EditorState {
        &self.state
    }
    /// Clear the closed flag when the host intercepts `:q` (for example, to confirm other unsaved tabs).
    pub fn clear_closed(&mut self) {
        self.state.clear_closed();
    }
    /// Current mode, command prompt and unfinished parser state.
    pub fn input(&self) -> &VimInput {
        &self.input
    }
    /// Set the indentation style (see [`crate::indent::IndentStyle::detect`]).
    pub fn set_indent(&mut self, style: crate::indent::IndentStyle) {
        self.state.indent = style;
    }
    /// Change bindings without exposing mutable modal state.
    pub fn set_keymap(&mut self, keymap: Keymap) {
        self.input.set_keymap(keymap);
    }
    /// Move the caret from a mouse/API byte coordinate, validating UTF-8 first.
    pub fn set_cursor(&mut self, offset: usize) -> Result<(), EditorError> {
        if self.state.closed {
            return Err(EditorError::Closed);
        }
        let cursor = self.state.lines.clamp(
            offset,
            self.input.mode() == Mode::Insert,
            &self.state.buffer,
        )?;
        self.state.finish_group();
        self.input.cancel_prefix();
        self.state.cursor = cursor;
        self.state.preferred = None;
        if let Some(selection) = &mut self.state.selection {
            selection.head = cursor;
        }
        Ok(())
    }
    /// Save through the file binding, including a Save shortcut during Insert.
    /// The current undo group ends, while the parser's editing mode is retained.
    pub fn save(&mut self) -> Result<SaveReport, EditorError> {
        if self.state.closed {
            return Err(EditorError::Closed);
        }
        self.state.save()
    }
    /// Save to a new file (it must not exist; nothing is overwritten) and
    /// continue editing it there. Untitled buffers are saved this way.
    pub fn save_as(&mut self, path: &Path) -> Result<SaveReport, EditorError> {
        if self.state.closed {
            return Err(EditorError::Closed);
        }
        self.state.save_as(path)
    }
    /// Begin grouping subsequent edits into a single undo transaction.
    pub fn begin_group(&mut self) {
        self.state.begin_group();
    }
    /// Close the active undo transaction group.
    pub fn finish_group(&mut self) {
        self.state.finish_group();
    }
    /// Substitute `pattern` with `replacement` in the whole buffer or current line.
    pub fn substitute(
        &mut self,
        pattern: &str,
        replacement: &str,
        global: bool,
        all_lines: bool,
    ) -> Result<usize, EditorError> {
        if self.state.closed {
            return Err(EditorError::Closed);
        }
        self.state
            .substitute(pattern, replacement, global, all_lines)
    }
    /// Replace a validated range and place the cursor at `cursor_offset` without
    /// breaking the active Insert undo group (used for snippet completion).
    pub fn replace_keep_group(
        &mut self,
        range: Range<usize>,
        text: &str,
        cursor_offset: usize,
    ) -> Result<(), EditorError> {
        if self.state.closed {
            return Err(EditorError::Closed);
        }
        let cursor = cursor_offset.clamp(range.start, range.start.saturating_add(text.len()));
        self.state
            .replace(range, text, cursor, self.input.mode() == Mode::Insert)
    }
    /// Replace a validated range through the same history portal used by Vim.
    pub fn replace(&mut self, range: Range<usize>, text: &str) -> Result<(), EditorError> {
        if self.state.closed {
            return Err(EditorError::Closed);
        }
        let cursor = range
            .start
            .checked_add(text.len())
            .ok_or(EditorError::EditTooLarge)?;
        let insert = self.input.mode() == Mode::Insert;
        let _ = self.state.buffer.chunks_in(range.clone())?;
        if insert {
            self.state.begin_group();
        }
        if let Err(error) = self.state.replace(range, text, cursor, insert) {
            self.state.discard_empty_group();
            return Err(error);
        }
        if !insert {
            self.input.reset();
            self.state.selection = None;
        }
        Ok(())
    }
    /// Parse and execute a single logical key. No shell or GUI is involved.
    /// A failed action restores mode/prompt, cancelling its pending repeat/operator.
    pub fn feed(&mut self, key: Key) -> Result<Effect, EditorError> {
        if self.state.closed {
            return Err(EditorError::Closed);
        }
        let previous = self.input.clone();
        let was_insert = previous.mode() == Mode::Insert;
        match self.input.feed(key)? {
            Dispatch::Consumed => Ok(Effect::Applied),
            Dispatch::Unhandled => Ok(Effect::Unhandled),
            Dispatch::Action(action) => {
                match executor::execute(&mut self.state, action, was_insert) {
                    Ok(effect) => Ok(effect),
                    Err(error) => {
                        self.state.discard_empty_group();
                        self.input = previous;
                        self.input.cancel_prefix();
                        Err(error)
                    }
                }
            }
        }
    }
}
