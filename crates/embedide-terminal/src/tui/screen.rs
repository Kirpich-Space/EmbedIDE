//! Row-diff writer. No source bytes are interpreted as terminal commands.
use super::layout::{unsafe_char, Frame};
pub use super::theme::Theme;
use super::theme::{ansi256, colors256, truecolor, Look};
use crossterm::{
    cursor::{Hide, MoveTo, SetCursorStyle, Show},
    queue,
    style::{
        Attribute, Color, Print, ResetColor, SetAttribute, SetBackgroundColor, SetForegroundColor,
    },
    terminal::{Clear, ClearType},
};
use std::io::{self, Write};

/// Last line of defence: rows should already be clean, but nothing in them may reach the
/// terminal as a command or reorder the line.
fn inert(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.chars().any(unsafe_char) {
        return text.into();
    }
    text.chars()
        .map(|c| match c {
            '\t' => " ".into(),
            c if unsafe_char(c) => c.escape_default().to_string(),
            c => c.to_string(),
        })
        .collect::<String>()
        .into()
}

/// Cached terminal frame and reusable output buffer.
#[derive(Default)]
pub struct Screen {
    previous: Option<Frame>,
    output: Vec<u8>,
    look: Look,
}
impl Screen {
    /// Emit changed rows and cursor only. Identical frames produce no I/O.
    pub fn draw(&mut self, frame: &Frame, out: &mut impl Write) -> io::Result<bool> {
        if self.previous.as_ref() == Some(frame) {
            return Ok(false);
        }
        self.output.clear();
        // DEC Mode 2026 synchronized output eliminates tearing on modern terminals;
        // legacy consoles/TTYs safely ignore it.
        self.output.extend_from_slice(b"\x1b[?2026h");
        queue!(self.output, Hide)?;
        let resized = self
            .previous
            .as_ref()
            .is_none_or(|old| old.size != frame.size);
        if resized {
            queue!(
                self.output,
                SetBackgroundColor(self.look.base_background(colors256())),
                Clear(ClearType::All)
            )?;
        }
        let has_256 = colors256();
        let has_truecolor = truecolor();
        // Cleared cells (and the reserved last column) take the theme's background.
        let base = self.look.base_background(has_256);
        for (index, row) in frame.rows.iter().enumerate() {
            if !resized && self.previous.as_ref().and_then(|old| old.rows.get(index)) == Some(row) {
                continue;
            }
            queue!(
                self.output,
                MoveTo(0, index as u16),
                SetAttribute(Attribute::Reset),
                SetBackgroundColor(base),
                Clear(ClearType::CurrentLine)
            )?;
            let mut last_state: Option<(Color, Color, u8)> = None;
            for run in &row.runs {
                let (mut colors, chrome) =
                    self.look
                        .colors(run.surface, run.style, run.selected, has_256);
                if let Some(paint) = run.style {
                    let keep_paint =
                        run.surface != super::theme::Surface::Brand && (chrome || !run.selected);
                    if keep_paint {
                        colors.0 = self.look.paint_color(paint, has_truecolor, has_256);
                    }
                }
                let cell = run.cell.unwrap_or_default();
                let degrade = |color| match color {
                    Color::Rgb { r, g, b } if !has_truecolor => Color::AnsiValue(ansi256(r, g, b)),
                    color => color,
                };
                colors.0 = cell.fg.map_or(colors.0, degrade);
                colors.1 = cell.bg.map_or(colors.1, degrade);
                let reverse = (run.selected && !chrome) || cell.inverse;
                let bold = run.bold || cell.bold;
                let underline = run.underline || cell.underline;
                let flags = u8::from(reverse)
                    | (u8::from(bold) << 1)
                    | (u8::from(cell.dim) << 2)
                    | (u8::from(cell.italic) << 3)
                    | (u8::from(underline) << 4);
                let state = (colors.0, colors.1, flags);
                if last_state != Some(state) {
                    queue!(self.output, SetAttribute(Attribute::Reset))?;
                    for (on, attribute) in [
                        (reverse, Attribute::Reverse),
                        (bold, Attribute::Bold),
                        (cell.dim, Attribute::Dim),
                        (cell.italic, Attribute::Italic),
                        (underline, Attribute::Underlined),
                    ] {
                        if on {
                            queue!(self.output, SetAttribute(attribute))?;
                        }
                    }
                    queue!(
                        self.output,
                        SetForegroundColor(colors.0),
                        SetBackgroundColor(colors.1)
                    )?;
                    last_state = Some(state);
                }
                queue!(self.output, Print(inert(&run.text)))?;
            }
        }
        queue!(self.output, SetAttribute(Attribute::Reset), ResetColor)?;
        if let Some((x, y)) = frame.cursor {
            let shape = if frame.insert {
                SetCursorStyle::SteadyBar
            } else {
                SetCursorStyle::SteadyBlock
            };
            queue!(self.output, MoveTo(x, y), shape, Show)?;
        } else {
            queue!(self.output, SetCursorStyle::DefaultUserShape)?;
        }
        self.output.extend_from_slice(b"\x1b[?2026l");
        out.write_all(&self.output)?;
        out.flush()?;
        self.previous = Some(frame.clone());
        Ok(true)
    }
}

impl Screen {
    /// Change palette and force one full redraw.
    pub fn set_theme(&mut self, theme: Theme) {
        self.set_look(Look::new(theme));
    }
    /// Change colours (theme, overrides, transparency) and force one full redraw.
    pub fn set_look(&mut self, look: Look) {
        if self.look != look {
            self.look = look;
            self.previous = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_and_bidi_characters_in_a_row_are_printed_as_text() {
        let text = inert("a\x1b]52;c;x\x07\u{202e}\u{9b}\r\tb");
        assert_eq!(text, "a\\u{1b}]52;c;x\\u{7}\\u{202e}\\u{9b}\\r b");
        assert_eq!(inert("обычный текст"), "обычный текст");
    }
}
