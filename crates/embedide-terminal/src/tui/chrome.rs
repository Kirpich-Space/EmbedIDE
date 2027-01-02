//! Small helpers for the IDE's chrome (everything that is not your text): the
//! ASCII fallback, clipping and path shortening.
use super::layout::Row;
use std::path::Path;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Whether to draw chrome with ASCII only: `[ui] glyphs`, `EMBEDIDE_ASCII=1`,
/// a console with a small font (`TERM=linux`, `vt*`, …) or a non-UTF-8 locale.
pub(crate) fn ascii_only(setting: Option<&str>, var: impl Fn(&str) -> Option<String>) -> bool {
    match setting {
        Some("ascii") => return true,
        Some("unicode") => return false,
        _ => {}
    }
    let var = |name: &str| var(name).filter(|v| !v.is_empty());
    if var("EMBEDIDE_ASCII").is_some_and(|v| v != "0") {
        return true;
    }
    let term = var("TERM").unwrap_or_default();
    if ["linux", "ansi", "cons25", "sun"].contains(&term.as_str()) || term.starts_with("vt") {
        return true;
    }
    let locale = var("LC_ALL")
        .or_else(|| var("LC_CTYPE"))
        .or_else(|| var("LANG"));
    !locale.is_some_and(|l| {
        let l = l.to_ascii_lowercase();
        l.contains("utf-8") || l.contains("utf8")
    })
}

/// The ASCII stand-in of a decoration glyph (one cell for one cell).
fn ascii_char(c: char) -> char {
    match c {
        '│' | '┃' | '▍' => '|',
        '─' | '━' | '·' | '–' | '—' => '-',
        '┌' | '┐' | '└' | '┘' | '╭' | '╮' | '╰' | '╯' | '├' | '┤' => '+',
        '▸' | '›' | '»' | '→' => '>',
        '«' | '←' => '<',
        '▾' | '↓' => 'v',
        '↑' => '^',
        '●' | '✎' | '•' => '*',
        '○' => 'o',
        '…' => '~',
        '×' => 'x',
        '✓' => '+',
        '✗' => 'x',
        '⊘' | '⚠' => '!',
        '■' => '#',
        // Braille spinner frames keep moving.
        '\u{2800}'..='\u{28ff}' => ['-', '\\', '|', '/'][c as usize % 4],
        other => other,
    }
}

/// `text` with decoration glyphs replaced when `ascii`.
pub(crate) fn plain(text: &str, ascii: bool) -> String {
    if ascii {
        text.chars().map(ascii_char).collect()
    } else {
        text.into()
    }
}

/// Replace the decoration glyphs of a chrome row (never of editor text).
pub(crate) fn asciify(row: &mut Row, ascii: bool) {
    if ascii {
        for run in &mut row.runs {
            if !run.text.is_ascii() {
                run.text = run.text.chars().map(ascii_char).collect();
            }
        }
    }
}

/// Display cells of `text`.
pub(crate) fn cells(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

/// `text` cut to `max` cells, ending in `…` when something was cut. Control
/// characters are dropped.
pub(crate) fn clip(text: &str, max: usize) -> String {
    let clean: String = text.chars().filter(|c| !c.is_control()).collect();
    if cells(&clean) <= max {
        return clean;
    }
    if max == 0 {
        return String::new();
    }
    let mut out = head(&clean, max - 1);
    out.push('…');
    out
}

/// The longest prefix of `text` that fits in `max` cells.
fn head(text: &str, max: usize) -> String {
    let mut used = 0;
    text.chars()
        .take_while(|c| {
            used += c.width().unwrap_or(0);
            used <= max
        })
        .collect()
}

/// A file name cut in the middle so its extension stays visible.
pub(crate) fn clip_name(name: &str, max: usize) -> String {
    let clean: String = name.chars().filter(|c| !c.is_control()).collect();
    if cells(&clean) <= max {
        return clean;
    }
    match clean.rfind('.') {
        // A short extension of a long name.
        Some(dot) if dot > 0 && cells(&clean[dot..]) + 2 <= max => {
            let ext = &clean[dot..];
            format!("{}…{ext}", head(&clean, max - 1 - cells(ext)))
        }
        _ => clip(&clean, max),
    }
}

/// The workspace folder for a header of `max` cells: `~/…/parent/name`.
pub(crate) fn short_path(path: &Path, home: Option<&Path>, max: usize) -> String {
    let shown = match home.and_then(|h| path.strip_prefix(h).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    };
    let shown: String = shown.chars().filter(|c| !c.is_control()).collect();
    if cells(&shown) <= max {
        return shown;
    }
    // Keep as many trailing components as fit behind `…/`.
    let parts: Vec<&str> = shown.split('/').filter(|p| !p.is_empty()).collect();
    let mut tail = String::new();
    for part in parts.iter().rev() {
        let next = if tail.is_empty() {
            (*part).to_string()
        } else {
            format!("{part}/{tail}")
        };
        if cells(&next) + 2 > max {
            break;
        }
        tail = next;
    }
    if tail.is_empty() {
        clip(parts.last().copied().unwrap_or(""), max)
    } else {
        format!("…/{tail}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        |name| {
            pairs
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| (*v).to_string())
        }
    }

    #[test]
    fn ascii_follows_the_setting_the_console_and_the_locale() {
        let utf8 = [("TERM", "xterm-kitty"), ("LANG", "C.UTF-8")];
        assert!(!ascii_only(None, env(&utf8)));
        assert!(ascii_only(Some("ascii"), env(&utf8)));
        assert!(ascii_only(None, env(&[("TERM", "xterm"), ("LANG", "C")])));
        assert!(ascii_only(
            None,
            env(&[("TERM", "linux"), ("LANG", "en_US.UTF-8")])
        ));
        assert!(!ascii_only(Some("unicode"), env(&[("TERM", "linux")])));
        assert!(ascii_only(
            None,
            env(&[("LANG", "C.UTF-8"), ("EMBEDIDE_ASCII", "1")])
        ));
        assert_eq!(plain("▸ a… │ ● ⠋", true), "> a~ | * /");
    }

    #[test]
    fn names_keep_their_extension_and_paths_their_tail() {
        assert_eq!(
            clip_name("a_very_long_module_name.rs", 14),
            "a_very_lon….rs"
        );
        assert_eq!(clip("abcdef", 4), "abc…");
        assert_eq!(cells(&clip("漢字漢字", 5)), 5);
        let home = Path::new("/home/u");
        assert_eq!(short_path(Path::new("/home/u/p"), Some(home), 20), "~/p");
        assert_eq!(
            short_path(
                Path::new("/home/u/Documents/Space/EmbedIDE"),
                Some(home),
                18
            ),
            "…/Space/EmbedIDE"
        );
    }
}
