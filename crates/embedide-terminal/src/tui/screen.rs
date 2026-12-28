//! Row-diff writer. No source bytes are interpreted as terminal commands.
use super::layout::Frame;
pub use super::theme::Theme;
use super::theme::{ansi256, colors256, paint_color, surface_colors, truecolor};
use crossterm::{
    cursor::{Hide, MoveTo, SetCursorStyle, Show},
    queue,
    style::{
        Attribute, Color, Print, ResetColor, SetAttribute, SetBackgroundColor, SetForegroundColor,
    },
    terminal::{Clear, ClearType},
};
use std::io::{self, Write};

/// Cached terminal frame and reusable output buffer.
#[derive(Default)]
pub struct Screen {
    previous: Option<Frame>,
    output: Vec<u8>,
    theme: Theme,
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
            queue!(self.output, Clear(ClearType::All))?;
        }
        let has_256 = colors256();
        let has_truecolor = truecolor();
        for (index, row) in frame.rows.iter().enumerate() {
            if !resized && self.previous.as_ref().and_then(|old| old.rows.get(index)) == Some(row) {
                continue;
            }
            queue!(
                self.output,
                MoveTo(0, index as u16),
                SetAttribute(Attribute::Reset),
                Clear(ClearType::CurrentLine)
            )?;
            let mut last_state: Option<(Color, Color, u8)> = None;
            for run in &row.runs {
                let (mut colors, chrome) =
                    surface_colors(self.theme, run.surface, run.selected, has_256);
                if let Some(paint) = run.style {
                    let keep_paint =
                        run.surface != super::theme::Surface::Brand && (chrome || !run.selected);
                    if keep_paint {
                        colors.0 = paint_color(self.theme, paint);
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
                queue!(self.output, Print(&run.text))?;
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
        if self.theme != theme {
            self.theme = theme;
            self.previous = None;
        }
    }
}
