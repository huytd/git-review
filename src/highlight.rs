//! Syntax highlighting (syntect + bat's syntax/theme set via two-face) and colour helpers.

use std::path::Path;
use std::sync::OnceLock;

use ratatui::style::{Color, Modifier, Style};
use syntect::easy::HighlightLines;
use syntect::highlighting::{FontStyle, Theme};
use syntect::parsing::{SyntaxReference, SyntaxSet};
use two_face::theme::LazyThemeSet;

/// Styled byte-length runs for one line.
pub type LineStyles = Vec<(u32, Style)>;

pub const DEFAULT_DARK_THEME: &str = "Monokai Extended";
pub const DEFAULT_LIGHT_THEME: &str = "GitHub";

pub fn theme_names() -> Vec<String> {
    let set = LazyThemeSet::from(two_face::theme::extra());
    set.theme_names().map(str::to_string).collect()
}

pub fn load_theme(name: &str) -> Option<Theme> {
    let set = LazyThemeSet::from(two_face::theme::extra());
    set.get(name).cloned()
}

static TRUECOLOR: OnceLock<bool> = OnceLock::new();

/// Terminals without 24-bit colour (e.g. older Apple Terminal) get the nearest xterm-256 colour.
pub fn truecolor() -> bool {
    *TRUECOLOR.get_or_init(|| {
        let ct = std::env::var("COLORTERM").unwrap_or_default().to_lowercase();
        if ct.contains("truecolor") || ct.contains("24bit") {
            return true;
        }
        std::env::var("TERM_PROGRAM").map(|t| t != "Apple_Terminal").unwrap_or(true)
            && std::env::var("TERM").map(|t| t.contains("direct") || t.contains("kitty") || t.contains("256")).unwrap_or(false)
    })
}

pub fn rgb(r: u8, g: u8, b: u8) -> Color {
    if truecolor() {
        return Color::Rgb(r, g, b);
    }
    let q = |v: u8| -> u8 { if v < 48 { 0 } else if v < 115 { 1 } else { (v - 35) / 40 } };
    let (qr, qg, qb) = (q(r), q(g), q(b));
    let lv = [0u8, 95, 135, 175, 215, 255];
    let cube = (lv[qr as usize], lv[qg as usize], lv[qb as usize]);
    let avg = (r as u32 + g as u32 + b as u32) / 3;
    let gi = if avg > 238 { 23 } else { (avg.saturating_sub(3)) / 10 } as u8;
    let gv = 8 + 10 * gi as u32;
    let d = |a: (u32, u32, u32)| {
        let (x, y, z) = (a.0 as i32 - r as i32, a.1 as i32 - g as i32, a.2 as i32 - b as i32);
        x * x + y * y + z * z
    };
    if d((gv, gv, gv)) < d((cube.0 as u32, cube.1 as u32, cube.2 as u32)) {
        Color::Indexed(232 + gi)
    } else {
        Color::Indexed(16 + 36 * qr + 6 * qg + qb)
    }
}

pub fn hex(s: &str) -> Color {
    let v = u32::from_str_radix(s.trim_start_matches('#'), 16).unwrap_or(0);
    rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

pub struct Highlighter {
    syntaxes: OnceLock<SyntaxSet>,
    theme: Theme,
}

impl Highlighter {
    pub fn new(theme: Theme) -> Self {
        Highlighter { syntaxes: OnceLock::new(), theme }
    }

    fn ss(&self) -> &SyntaxSet {
        self.syntaxes.get_or_init(two_face::syntax::extra_newlines)
    }

    fn syntax_for(&self, path: &str, first_line: &str) -> Option<&SyntaxReference> {
        let ss = self.ss();
        let p = Path::new(path);
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
        ss.find_syntax_by_extension(name)
            .or_else(|| ss.find_syntax_by_extension(ext))
            .or_else(|| ss.find_syntax_by_first_line(first_line))
            .filter(|s| s.name != "Plain Text")
    }

    /// Highlight a sequence of lines (one side of a diff) as one continuous document.
    pub fn highlight(&self, path: &str, lines: &[&str]) -> Option<Vec<LineStyles>> {
        let syntax = self.syntax_for(path, lines.first().copied().unwrap_or(""))?;
        let ss = self.ss();
        let mut h = HighlightLines::new(syntax, &self.theme);
        let mut out = Vec::with_capacity(lines.len());
        let mut buf = String::new();
        for line in lines {
            buf.clear();
            buf.push_str(line);
            buf.push('\n');
            let ranges = h.highlight_line(&buf, ss).ok()?;
            let mut styles: LineStyles = Vec::with_capacity(ranges.len());
            let mut left = line.len();
            for (st, piece) in ranges {
                let n = piece.len().min(left);
                if n == 0 {
                    continue;
                }
                left -= n;
                styles.push((n as u32, convert(st)));
            }
            out.push(styles);
        }
        Some(out)
    }
}

/// Foreground-only conversion so the diff backgrounds show through.
fn convert(st: syntect::highlighting::Style) -> Style {
    let c = st.foreground;
    // bat's "ansi"/"base16" themes encode terminal palette colours in the alpha channel.
    let fg = match c.a {
        0 => Color::Indexed(c.r),
        1 => Color::Reset,
        _ => rgb(c.r, c.g, c.b),
    };
    let mut s = Style::default().fg(fg);
    if st.font_style.contains(FontStyle::BOLD) {
        s = s.add_modifier(Modifier::BOLD);
    }
    if st.font_style.contains(FontStyle::ITALIC) {
        s = s.add_modifier(Modifier::ITALIC);
    }
    if st.font_style.contains(FontStyle::UNDERLINE) {
        s = s.add_modifier(Modifier::UNDERLINED);
    }
    s
}
