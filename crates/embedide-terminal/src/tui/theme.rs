//! The EmbedIDE colour theme, in one place.
//!
//! The default dark theme is `obsidian-amber` (warm obsidian with sand and
//! amber, deliberately free of greens and teals); `Bone` is the light theme.
//! Frontend code never names a colour: it marks text with a syntax category
//! ([`Highlight`]) or a semantic UI [`Role`] and the screen writer asks this
//! module for the colour. Truecolor terminals get the exact tokens, 256-colour
//! terminals the nearest xterm colour, and `Mono` or 16-colour terminals use
//! the terminal's own palette. `config.toml` `[ui.colors]` overrides tokens.
use crossterm::style::Color;
use embedide_editor::syntax::Highlight;

/// Which palette the screen uses (`theme = "dark" | "light" | "mono"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Theme {
    /// Terminal default colors; bars and selections in inverse video.
    Mono,
    /// `obsidian-amber`: warm near-black background, sand and amber (default).
    #[default]
    Dark,
    /// Bone: Carbon text on a Bone background; Bone bars and selections.
    Light,
}

/// A semantic UI colour, independent of syntax categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Rust brand text: prompts, focus markers, changed files. Used sparingly.
    Accent,
    /// Secondary text: hints, notes, tool output.
    Muted,
    /// A build, check or step that succeeded; added diff lines.
    Success,
    /// Compiler warnings, approvals waiting for the user, refusals.
    Warning,
    /// Errors and failures; removed diff lines. Never the brand colour.
    Error,
    /// Anything the AI proposed or is doing (cool, so it never looks like your code).
    Ai,
    /// Thin separators of inactive panels.
    Border,
    /// Line numbers other than the current one.
    LineNumber,
    /// The current line's number.
    LineNumberActive,
    /// Directory names in the explorer.
    Folder,
    /// Hidden (dot) files and directories when shown.
    Dotfile,
    /// An added line of a diff (with its own background).
    DiffAdd,
    /// A removed line of a diff (with its own background).
    DiffRemove,
}

/// What a run of text is coloured as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Paint {
    /// Source code category.
    Syntax(Highlight),
    /// UI meaning.
    Role(Role),
}
impl From<Highlight> for Paint {
    fn from(h: Highlight) -> Self {
        Self::Syntax(h)
    }
}
impl From<Role> for Paint {
    fn from(r: Role) -> Self {
        Self::Role(r)
    }
}

type Rgb = (u8, u8, u8);

/// Surface background role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Surface {
    /// Editor canvas (`surface-0`).
    #[default]
    Default,
    /// Status bar and the bottom drawer's tab strip (`surface-1`).
    Panel,
    /// Popups and dialogs (`surface-2`).
    Raised,
    /// Selected text / highlighted rows (`selection`).
    Selection,
    /// Accent fill; only the mode badge of the status bar uses it.
    Brand,
    /// Subtle active cursor line tint.
    ActiveLine,
}

/// Colour tokens of one theme.
#[derive(Debug, Clone, Copy)]
pub struct Tokens {
    /// `surface-0`: editor and window background.
    pub surface: Rgb,
    /// `surface-1`: status bar and drawer strip.
    pub surface_panel: Rgb,
    /// `surface-2`: popups and dialogs.
    pub raised: Rgb,
    /// `line`: thin separators of inactive panels.
    pub line: Rgb,
    /// `ink`: primary text.
    pub ink: Rgb,
    /// `ink-muted`: secondary text.
    pub muted: Rgb,
    /// Fill of the mode badge.
    pub brand: Rgb,
    /// `on-brand`: text drawn on `brand`.
    pub on_brand: Rgb,
    /// `selection`: tinted selection background.
    pub selection: Rgb,
    /// Subtle active cursor line tint.
    pub active_line: Rgb,
    /// Focus: the active panel's title and separator.
    pub accent: Rgb,
    /// `signal-ok`.
    pub success: Rgb,
    /// `signal-warn`.
    pub warning: Rgb,
    /// `signal-error`.
    pub error: Rgb,
    /// `signal-ai`.
    pub ai: Rgb,
    /// Line numbers.
    pub line_number: Rgb,
    /// Current line number.
    pub line_number_active: Rgb,
    /// Directory names.
    pub folder: Rgb,
    /// Dot files.
    pub dotfile: Rgb,
    /// Added diff lines: text.
    pub add: Rgb,
    /// Added diff lines: background.
    pub add_bg: Rgb,
    /// Removed diff lines: text.
    pub del: Rgb,
    /// Removed diff lines: background.
    pub del_bg: Rgb,
    /// Syntax colours in [`Highlight`] order (see [`syntax_index`]).
    pub syntax: [Rgb; 11],
}

/// `obsidian-amber`, the default dark theme: warm obsidian, sand, amber,
/// coral and steel. No greens or teals anywhere.
pub const OBSIDIAN_AMBER: Tokens = Tokens {
    surface: (0x0c, 0x0b, 0x0a),
    surface_panel: (0x12, 0x11, 0x0f),
    raised: (0x18, 0x16, 0x14),
    line: (0x2b, 0x29, 0x26),
    ink: (0xb8, 0xb2, 0xa8),
    muted: (0x8a, 0x84, 0x7a),
    brand: (0xc9, 0x9f, 0x62),
    on_brand: (0x0c, 0x0b, 0x0a),
    selection: (0x2b, 0x24, 0x18),
    active_line: (0x18, 0x16, 0x14),
    accent: (0xd8, 0xa6, 0x57),
    success: (0xc9, 0xc2, 0xb8),
    warning: (0xe0, 0xa4, 0x58),
    error: (0xd9, 0x6b, 0x63),
    ai: (0x8d, 0xa4, 0xbc),
    line_number: (0x57, 0x52, 0x4a),
    line_number_active: (0xc9, 0xb8, 0x9b),
    folder: (0xc9, 0xb8, 0x9b),
    dotfile: (0x52, 0x4d, 0x46),
    add: (0x8d, 0xa4, 0xbc),
    add_bg: (0x16, 0x1b, 0x21),
    del: (0xd9, 0x6b, 0x63),
    del_bg: (0x22, 0x15, 0x14),
    syntax: [
        (0xd8, 0xa6, 0x57), // keyword: amber
        (0xe6, 0xcf, 0xa8), // type: sand
        (0xec, 0xe0, 0xca), // function: ivory
        (0xd6, 0x95, 0x6c), // string: clay
        (0xb5, 0x9c, 0xc4), // number: dusty violet
        (0x6b, 0x65, 0x5c), // comment: warm grey
        (0xb5, 0x9c, 0xc4), // constant: dusty violet
        (0xa8, 0xa1, 0x96), // operator
        (0x8d, 0xa4, 0xbc), // preprocessor (#include, macros): steel
        (0xb8, 0xb2, 0xa8), // variable: ink
        (0xc9, 0x9f, 0x62), // branch: deep amber (distinct from keyword)
    ],
};

/// Bone, the light theme (max contrast).
pub const BONE: Tokens = Tokens {
    surface: (0xff, 0xff, 0xff),
    surface_panel: (0xf4, 0xf4, 0xf6),
    raised: (0xec, 0xec, 0xef),
    line: (0xc8, 0xc8, 0xd0),
    ink: (0x00, 0x00, 0x00),
    muted: (0x3f, 0x3f, 0x46),
    brand: (0x8a, 0x52, 0x12),
    on_brand: (0xff, 0xff, 0xff),
    selection: (0xf3, 0xdc, 0xcb),
    active_line: (0xef, 0xef, 0xf3),
    accent: (0x8a, 0x4b, 0x0a),
    success: (0x00, 0x6b, 0x37),
    warning: (0x7a, 0x4f, 0x00),
    error: (0xc8, 0x00, 0x1a),
    ai: (0x00, 0x60, 0x7a),
    line_number: (0x8a, 0x8a, 0x94),
    line_number_active: (0x27, 0x27, 0x2a),
    folder: (0x5a, 0x3a, 0x10),
    dotfile: (0x8a, 0x8a, 0x94),
    add: (0x00, 0x6b, 0x37),
    add_bg: (0xe3, 0xf3, 0xe8),
    del: (0xc8, 0x00, 0x1a),
    del_bg: (0xfb, 0xe6, 0xe8),
    syntax: [
        (0x00, 0x44, 0xcc), // keyword: vivid cobalt (never red)
        (0x00, 0x60, 0x7a), // type: deep cyan
        (0x7a, 0x47, 0x00), // function: deep bronze
        (0x00, 0x6b, 0x37), // string: deep emerald
        (0x7a, 0x4f, 0x00), // number: dark amber (matches Desige/embedide-palette.json)
        (0x4a, 0x4a, 0x54), // comment: high-contrast slate
        (0x6e, 0x00, 0xb8), // constant: vivid royal purple
        (0x27, 0x27, 0x2a), // operator: near-black slate
        (0x00, 0x5a, 0x70), // preprocessor: deep ocean cyan
        (0x00, 0x00, 0x00), // variable: pure black (21:1)
        (0x82, 0x43, 0x00), // branch: deep gold-brown
    ],
};

/// Names accepted by `[ui.colors]`.
pub const COLOR_NAMES: &[&str] = &[
    "background",
    "panel",
    "raised",
    "border",
    "text",
    "muted",
    "badge",
    "badge_text",
    "selection",
    "active_line",
    "accent",
    "ready",
    "warn",
    "error",
    "ai",
    "line_number",
    "line_number_active",
    "folder",
    "dotfile",
    "diff_add",
    "diff_add_bg",
    "diff_del",
    "diff_del_bg",
    "keyword",
    "type",
    "function",
    "string",
    "number",
    "comment",
    "constant",
    "operator",
    "preprocessor",
    "variable",
    "branch",
];

impl Tokens {
    /// Replace one token by its `[ui.colors]` name. Returns whether the name is known.
    pub fn set(&mut self, name: &str, colour: Rgb) -> bool {
        let slot = match name {
            "background" => &mut self.surface,
            "panel" => &mut self.surface_panel,
            "raised" => &mut self.raised,
            "border" => &mut self.line,
            "text" => &mut self.ink,
            "muted" => &mut self.muted,
            "badge" => &mut self.brand,
            "badge_text" => &mut self.on_brand,
            "selection" => &mut self.selection,
            "active_line" => &mut self.active_line,
            "accent" => &mut self.accent,
            "ready" => &mut self.success,
            "warn" => &mut self.warning,
            "error" => &mut self.error,
            "ai" => &mut self.ai,
            "line_number" => &mut self.line_number,
            "line_number_active" => &mut self.line_number_active,
            "folder" => &mut self.folder,
            "dotfile" => &mut self.dotfile,
            "diff_add" => &mut self.add,
            "diff_add_bg" => &mut self.add_bg,
            "diff_del" => &mut self.del,
            "diff_del_bg" => &mut self.del_bg,
            "keyword" => &mut self.syntax[0],
            "type" => &mut self.syntax[1],
            "function" => &mut self.syntax[2],
            "string" => &mut self.syntax[3],
            "number" => &mut self.syntax[4],
            "comment" => &mut self.syntax[5],
            "constant" => &mut self.syntax[6],
            "operator" => &mut self.syntax[7],
            "preprocessor" => &mut self.syntax[8],
            "variable" => &mut self.syntax[9],
            "branch" => &mut self.syntax[10],
            _ => return false,
        };
        *slot = colour;
        true
    }
}

/// Parse `#rrggbb`.
pub fn parse_hex(text: &str) -> Option<Rgb> {
    let hex = text.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    Some((byte(0)?, byte(2)?, byte(4)?))
}

/// A theme with its colour overrides, as the screen writer draws it.
#[derive(Debug, Clone, Copy)]
pub struct Look {
    /// Dark, light or mono.
    pub theme: Theme,
    /// Colours (the theme's, possibly overridden).
    pub tokens: Tokens,
    /// Keep the terminal's own background (wallpapers stay visible).
    pub transparent: bool,
}

impl Default for Look {
    fn default() -> Self {
        Self::new(Theme::default())
    }
}

impl PartialEq for Look {
    fn eq(&self, other: &Self) -> bool {
        let key = |l: &Self| {
            let t = l.tokens;
            (
                l.theme,
                l.transparent,
                [
                    t.surface,
                    t.surface_panel,
                    t.raised,
                    t.line,
                    t.ink,
                    t.muted,
                    t.brand,
                    t.on_brand,
                    t.selection,
                    t.active_line,
                    t.accent,
                    t.success,
                    t.warning,
                    t.error,
                    t.ai,
                    t.line_number,
                    t.line_number_active,
                    t.folder,
                    t.dotfile,
                    t.add,
                    t.add_bg,
                    t.del,
                    t.del_bg,
                ],
                t.syntax,
            )
        };
        key(self) == key(other)
    }
}

impl Look {
    /// The built-in colours of `theme`.
    pub fn new(theme: Theme) -> Self {
        Self {
            theme,
            tokens: *tokens(theme),
            transparent: false,
        }
    }

    /// Token behind a paint.
    pub fn rgb_of(&self, paint: Paint) -> Rgb {
        let t = &self.tokens;
        match paint {
            Paint::Syntax(kind) => t.syntax[syntax_index(kind)],
            Paint::Role(role) => match role {
                Role::Accent => t.accent,
                Role::Muted => t.muted,
                Role::Success => t.success,
                Role::Warning => t.warning,
                Role::Error => t.error,
                Role::Ai => t.ai,
                Role::Border => t.line,
                Role::LineNumber => t.line_number,
                Role::LineNumberActive => t.line_number_active,
                Role::Folder => t.folder,
                Role::Dotfile => t.dotfile,
                Role::DiffAdd => t.add,
                Role::DiffRemove => t.del,
            },
        }
    }

    /// Foreground of a paint on a terminal with these colour capabilities.
    pub fn paint_color(&self, paint: Paint, has_truecolor: bool, has_256: bool) -> Color {
        if !has_truecolor && !has_256 {
            return ansi16_paint(self.theme, paint);
        }
        let (r, g, b) = self.rgb_of(paint);
        if has_truecolor {
            Color::Rgb { r, g, b }
        } else {
            Color::AnsiValue(ansi256(r, g, b))
        }
    }

    /// The background every row is cleared with.
    pub fn base_background(&self, has_256: bool) -> Color {
        if self.theme == Theme::Mono || !has_256 || self.transparent {
            Color::Reset
        } else {
            let (r, g, b) = self.tokens.surface;
            rgb(r, g, b)
        }
    }

    /// Foreground/background of a run on `surface`: `((fg, bg), used_chrome_bg)`.
    /// Diff paints bring their own background.
    pub fn colors(
        &self,
        surface: Surface,
        paint: Option<Paint>,
        selected: bool,
        has_256: bool,
    ) -> ((Color, Color), bool) {
        if self.theme == Theme::Mono || !has_256 {
            let reverse = selected
                || matches!(
                    surface,
                    Surface::Raised | Surface::Brand | Surface::Selection
                );
            return ((Color::Reset, Color::Reset), !reverse);
        }
        let t = &self.tokens;
        let c = |(r, g, b): Rgb| rgb(r, g, b);
        let base = self.base_background(has_256);
        let (fg, mut bg) = match surface {
            Surface::Default if selected => (c(t.ink), c(t.selection)),
            Surface::Default => (c(t.ink), base),
            Surface::Panel => (
                c(t.ink),
                if self.transparent {
                    Color::Reset
                } else {
                    c(t.surface_panel)
                },
            ),
            Surface::Raised => (c(t.ink), c(t.raised)),
            Surface::Selection => (c(t.ink), c(t.selection)),
            Surface::Brand => (c(t.on_brand), c(t.brand)),
            Surface::ActiveLine => (c(t.ink), c(t.active_line)),
        };
        match paint {
            Some(Paint::Role(Role::DiffAdd)) => bg = c(t.add_bg),
            Some(Paint::Role(Role::DiffRemove)) => bg = c(t.del_bg),
            _ => {}
        }
        ((fg, bg), true)
    }
}

/// Tokens of `theme`. `Mono` colours text like `Dark` (it assumes the common
/// dark terminal) but keeps the terminal's own bars.
pub fn tokens(theme: Theme) -> &'static Tokens {
    if theme == Theme::Light {
        &BONE
    } else {
        &OBSIDIAN_AMBER
    }
}

fn syntax_index(kind: Highlight) -> usize {
    match kind {
        Highlight::Keyword => 0,
        Highlight::Type => 1,
        Highlight::Function => 2,
        Highlight::String => 3,
        Highlight::Number => 4,
        Highlight::Comment => 5,
        Highlight::Constant => 6,
        Highlight::Operator => 7,
        Highlight::Preprocessor => 8,
        Highlight::Variable => 9,
        Highlight::Branch => 10,
    }
}

/// The token behind a paint.
pub fn paint_rgb(theme: Theme, paint: Paint) -> Rgb {
    Look::new(theme).rgb_of(paint)
}

/// Foreground colour of a paint on this terminal.
///
/// 16-colour TTY consoles (such as FreeBSD `vt` and the Linux console) receive
/// explicit ANSI-16 colours where red is strictly reserved for [`Role::Error`].
pub fn paint_color(theme: Theme, paint: Paint) -> Color {
    paint_color_for(theme, paint, truecolor(), colors256())
}

/// Foreground colour of a paint given explicit terminal colour capabilities.
pub fn paint_color_for(theme: Theme, paint: Paint, has_truecolor: bool, has_256: bool) -> Color {
    Look::new(theme).paint_color(paint, has_truecolor, has_256)
}

/// Crisp 16-colour TTY mapping: red is used ONLY for [`Role::Error`], and the
/// dark theme uses neither green nor cyan.
fn ansi16_paint(theme: Theme, paint: Paint) -> Color {
    if theme != Theme::Light {
        return match paint {
            Paint::Syntax(Highlight::Keyword | Highlight::Branch) => Color::Yellow,
            Paint::Syntax(Highlight::Type | Highlight::Function) => Color::White,
            Paint::Syntax(Highlight::String) => Color::DarkYellow,
            Paint::Syntax(Highlight::Number | Highlight::Constant) => Color::Magenta,
            Paint::Syntax(Highlight::Comment) => Color::DarkGrey,
            Paint::Syntax(Highlight::Operator) => Color::Grey,
            Paint::Syntax(Highlight::Preprocessor) => Color::Blue,
            Paint::Syntax(Highlight::Variable) => Color::Reset,
            Paint::Role(role) => match role {
                Role::Accent | Role::Warning => Color::Yellow,
                Role::Muted | Role::Border | Role::LineNumber | Role::Dotfile => Color::DarkGrey,
                Role::Success | Role::LineNumberActive | Role::Folder => Color::White,
                Role::Error | Role::DiffRemove => Color::Red,
                Role::Ai | Role::DiffAdd => Color::Blue,
            },
        };
    }
    match paint {
        Paint::Syntax(Highlight::Keyword) => Color::DarkBlue,
        Paint::Syntax(Highlight::Type | Highlight::Preprocessor) => Color::DarkCyan,
        Paint::Syntax(Highlight::Function | Highlight::Branch) => Color::DarkYellow,
        Paint::Syntax(Highlight::String) => Color::DarkGreen,
        Paint::Syntax(Highlight::Number | Highlight::Constant) => Color::DarkMagenta,
        Paint::Syntax(Highlight::Comment | Highlight::Operator) => Color::DarkGrey,
        Paint::Syntax(Highlight::Variable) => Color::Reset,
        Paint::Role(role) => match role {
            Role::Accent | Role::Warning | Role::Folder => Color::DarkYellow,
            Role::Muted
            | Role::Border
            | Role::LineNumber
            | Role::LineNumberActive
            | Role::Dotfile => Color::DarkGrey,
            Role::Success | Role::DiffAdd => Color::DarkGreen,
            Role::Error | Role::DiffRemove => Color::DarkRed,
            Role::Ai => Color::DarkCyan,
        },
    }
}

/// Foreground/background of a run on the default surface.
pub fn run_colors(theme: Theme, selected: bool, colors256: bool) -> ((Color, Color), bool) {
    Look::new(theme).colors(Surface::Default, None, selected, colors256)
}

/// Foreground/background of a run with an explicit [`Surface`].
/// Returns `((fg, bg), used_chrome_bg)`.
pub fn surface_colors(
    theme: Theme,
    surface: Surface,
    selected: bool,
    has_256: bool,
) -> ((Color, Color), bool) {
    Look::new(theme).colors(surface, None, selected, has_256)
}

/// A brand colour: truecolor where the terminal has it, the nearest
/// xterm-256 colour otherwise.
pub fn rgb(r: u8, g: u8, b: u8) -> Color {
    if truecolor() {
        Color::Rgb { r, g, b }
    } else {
        Color::AnsiValue(ansi256(r, g, b))
    }
}

/// The terminal shows the 256-colour palette (xterm-256color and friends,
/// or a truecolor COLORTERM); the Linux console and plain `xterm` do not.
pub fn colors256() -> bool {
    static COLORS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *COLORS.get_or_init(|| {
        truecolor()
            || std::env::var("TERM").is_ok_and(|t| {
                t.contains("256")
                    || t.contains("kitty")
                    || t.contains("direct")
                    || t == "foot"
                    || t.starts_with("wezterm")
                    || t == "alacritty"
            })
    })
}

/// `COLORTERM` announces 24-bit colour.
pub fn truecolor() -> bool {
    static TRUECOLOR: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TRUECOLOR
        .get_or_init(|| std::env::var("COLORTERM").is_ok_and(|v| v == "truecolor" || v == "24bit"))
}

/// Green, mint or teal: hues the dark theme never shows.
fn greenish((r, g, b): Rgb) -> bool {
    let (r, g, b) = (i32::from(r), i32::from(g), i32::from(b));
    (g > r + 8 && g >= b) || (g > r + 20 && b > r + 20 && g + 20 >= b)
}

/// Nearest colour in the xterm 6×6×6 cube or the 24-step grey ramp. The
/// rounding never turns a non-green colour into a green or teal one.
pub fn ansi256(r: u8, g: u8, b: u8) -> u8 {
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let distance = |(x, y, z): Rgb| {
        let d = |a: u8, b: u8| (i32::from(a) - i32::from(b)).pow(2);
        d(x, r) + d(y, g) + d(z, b)
    };
    let source_green = greenish((r, g, b));
    // A warm colour (sand, khaki) must not round to a yellow-olive one.
    let warm = i32::from(r) > i32::from(g) + 10;
    let cube = (0..216u8)
        .map(|i| {
            let i = usize::from(i);
            (
                (LEVELS[i / 36], LEVELS[i / 6 % 6], LEVELS[i % 6]),
                16 + i as u8,
            )
        })
        .filter(|&(c, _)| source_green || (!greenish(c) && !(warm && c.0 == c.1 && c.1 > c.2)))
        .min_by_key(|&(c, _)| distance(c))
        .unwrap_or(((0, 0, 0), 16));
    let average = (u16::from(r) + u16::from(g) + u16::from(b)) / 3;
    let grey_index = ((average.saturating_sub(8)) / 10).min(23) as u8;
    let grey = 8 + 10 * grey_index;
    if distance((grey, grey, grey)) < distance(cube.0) {
        232 + grey_index
    } else {
        cube.1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG 2 contrast ratio.
    fn contrast(a: Rgb, b: Rgb) -> f64 {
        let lum = |(r, g, b): Rgb| {
            let ch = |v: u8| {
                let v = f64::from(v) / 255.0;
                if v <= 0.039_28 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * ch(r) + 0.7152 * ch(g) + 0.0722 * ch(b)
        };
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    /// The RGB an xterm-256 index shows.
    fn xterm(index: u8) -> Rgb {
        const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
        if index >= 232 {
            let v = 8 + 10 * (index - 232);
            return (v, v, v);
        }
        let i = usize::from(index - 16);
        (LEVELS[i / 36], LEVELS[i / 6 % 6], LEVELS[i % 6])
    }

    #[test]
    fn obsidian_amber_has_no_green_or_teal_at_any_colour_depth() {
        let t = OBSIDIAN_AMBER;
        let mut all = vec![
            t.surface,
            t.surface_panel,
            t.raised,
            t.line,
            t.ink,
            t.muted,
            t.brand,
            t.on_brand,
            t.selection,
            t.active_line,
            t.accent,
            t.success,
            t.warning,
            t.error,
            t.ai,
            t.line_number,
            t.line_number_active,
            t.folder,
            t.dotfile,
            t.add,
            t.add_bg,
            t.del,
            t.del_bg,
        ];
        all.extend(t.syntax);
        for colour in all {
            assert!(!greenish(colour), "{colour:02x?}");
            let (r, g, b) = colour;
            let low = xterm(ansi256(r, g, b));
            assert!(!greenish(low), "{colour:02x?} → {low:02x?} in 256 colours");
        }
        for paint in every_paint() {
            let c = paint_color_for(Theme::Dark, paint, false, false);
            assert!(
                !matches!(
                    c,
                    Color::Green | Color::DarkGreen | Color::Cyan | Color::DarkCyan
                ),
                "{paint:?} is {c:?} on a 16-colour terminal"
            );
        }
    }

    #[test]
    fn colour_overrides_and_transparency_apply() {
        let mut look = Look::new(Theme::Dark);
        assert!(look.tokens.set("keyword", parse_hex("#010203").unwrap()));
        assert!(!look.tokens.set("nonsense", (0, 0, 0)));
        assert_eq!(look.rgb_of(Highlight::Keyword.into()), (1, 2, 3));
        assert_ne!(look, Look::new(Theme::Dark));
        assert_eq!(parse_hex("#12345"), None);
        assert_eq!(parse_hex("123456"), None);
        assert_eq!(parse_hex("#+12345"), None);
        assert_eq!(look.base_background(true), rgb(0x0c, 0x0b, 0x0a));
        look.transparent = true;
        assert_eq!(look.base_background(true), Color::Reset);
        assert_eq!(
            look.colors(Surface::Default, None, false, true).0 .1,
            Color::Reset
        );
        // Diff lines keep their own background.
        let add = look
            .colors(Surface::Default, Some(Role::DiffAdd.into()), false, true)
            .0
             .1;
        assert_eq!(add, rgb(0x16, 0x1b, 0x21));
    }

    fn every_paint() -> Vec<Paint> {
        let mut paints: Vec<Paint> = [
            Role::Accent,
            Role::Muted,
            Role::Success,
            Role::Warning,
            Role::Error,
            Role::Ai,
            Role::Border,
            Role::LineNumber,
            Role::LineNumberActive,
            Role::Folder,
            Role::Dotfile,
            Role::DiffAdd,
            Role::DiffRemove,
        ]
        .map(Paint::from)
        .to_vec();
        paints.extend(
            [
                Highlight::Keyword,
                Highlight::Type,
                Highlight::Function,
                Highlight::String,
                Highlight::Number,
                Highlight::Comment,
                Highlight::Constant,
                Highlight::Operator,
                Highlight::Preprocessor,
                Highlight::Variable,
                Highlight::Branch,
            ]
            .map(Paint::from),
        );
        paints
    }

    #[test]
    fn every_text_colour_is_readable_on_its_surfaces() {
        for theme in [Theme::Dark, Theme::Light] {
            let t = tokens(theme);
            for paint in every_paint() {
                // Separators, line numbers and dot files are deliberately faint.
                let minimum = match paint {
                    Paint::Role(Role::Border | Role::LineNumber | Role::Dotfile) => continue,
                    Paint::Syntax(Highlight::Comment) => 3.0,
                    _ => 4.5,
                };
                for (surface, name) in [(t.surface, "surface"), (t.raised, "raised")] {
                    let ratio = contrast(paint_rgb(theme, paint), surface);
                    assert!(
                        ratio >= minimum,
                        "{theme:?} {paint:?} on {name}: {ratio:.2}:1 < {minimum}:1"
                    );
                }
            }
            for (fg, bg, name) in [
                (t.ink, t.raised, "popup text"),
                (t.ink, t.selection, "ink on selection"),
                (t.ink, t.active_line, "ink on active line"),
                (t.on_brand, t.brand, "mode badge"),
                (t.add, t.add_bg, "added diff line"),
                (t.del, t.del_bg, "removed diff line"),
            ] {
                let ratio = contrast(fg, bg);
                assert!(ratio >= 4.5, "{theme:?} {name}: {ratio:.2}:1");
            }
        }
    }

    #[test]
    fn errors_warnings_and_success_are_distinct_and_not_the_brand() {
        for theme in [Theme::Dark, Theme::Light] {
            let t = tokens(theme);
            assert_ne!(
                paint_rgb(theme, Highlight::Branch.into()),
                paint_rgb(theme, Highlight::Keyword.into()),
                "{theme:?}: jumps keep their own colour"
            );
            let set = [t.accent, t.success, t.warning, t.error, t.ai];
            for (i, a) in set.iter().enumerate() {
                assert!(!set[i + 1..].contains(a), "{theme:?}: duplicate {a:?}");
            }
        }
    }

    #[test]
    fn brand_tokens_degrade_to_the_nearest_256_colour() {
        // Dark and light ends of the xterm ramp.
        assert_eq!(ansi256(0x16, 0x16, 0x1a), 233);
        assert_eq!(ansi256(0xff, 0xff, 0xff), 231);
        // An orange accent lands in the orange part of the cube, not on grey.
        let rust = ansi256(0xe0, 0x70, 0x3f);
        assert!((16..232).contains(&rust), "{rust}");
        assert_eq!(rust, 16 + 36 * 4 + 6 + 1);
        // …and stays apart from the error red there.
        assert_ne!(rust, ansi256(0xff, 0x2a, 0x3c));
    }

    #[test]
    fn the_dark_theme_paints_its_own_background_where_the_terminal_allows() {
        assert_eq!(Theme::default(), Theme::Dark);
        let ((fg, bg), chrome) = run_colors(Theme::Dark, false, true);
        assert!(chrome && fg == rgb(0xb8, 0xb2, 0xa8) && bg == rgb(0x0c, 0x0b, 0x0a));
        let ((_, bg), _) = surface_colors(Theme::Dark, Surface::Brand, false, true);
        assert_eq!(bg, rgb(0xc9, 0x9f, 0x62));
        // Without 256 colours, and in mono, the terminal's colours are kept.
        assert_eq!(run_colors(Theme::Dark, false, false).0 .1, Color::Reset);
        assert!(!run_colors(Theme::Mono, true, true).1);
        assert!(run_colors(Theme::Light, true, true).1);
    }

    #[test]
    fn red_is_reserved_for_errors_in_tty_and_truecolor_syntax() {
        let kinds = [
            Highlight::Keyword,
            Highlight::Type,
            Highlight::Function,
            Highlight::String,
            Highlight::Number,
            Highlight::Comment,
            Highlight::Constant,
            Highlight::Operator,
            Highlight::Preprocessor,
            Highlight::Variable,
            Highlight::Branch,
        ];
        for theme in [Theme::Dark, Theme::Light] {
            for kind in kinds {
                let c16 = paint_color_for(theme, kind.into(), false, false);
                assert!(
                    !matches!(c16, Color::Red | Color::DarkRed),
                    "{theme:?} {kind:?} mapped to red in 16-color TTY: {c16:?}"
                );
                let (r, g, b) = paint_rgb(theme, kind.into());
                // Ensure no syntax token is red-dominant like an error colour.
                assert!(
                    !(r > 180 && r > g.saturating_add(70) && r > b.saturating_add(70)),
                    "{theme:?} {kind:?} looks red: ({r:#x}, {g:#x}, {b:#x})"
                );
            }
            assert!(matches!(
                paint_color_for(theme, Role::Error.into(), false, false),
                Color::Red | Color::DarkRed
            ));
            // Functions and variables are visually distinct in both themes.
            assert_ne!(
                paint_rgb(theme, Highlight::Function.into()),
                paint_rgb(theme, Highlight::Variable.into())
            );
        }
    }
}
