//! Drawing: header, file title, full-file diff (left), file tree (right), footer, help.

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::{App, ItemKind};
use crate::diff::Kind;
use crate::highlight::hex;

#[derive(Clone)]
pub struct Palette {
    pub add_bg: Color,
    pub add_word: Color,
    pub add_gut: Color,
    pub add_fg: Color,
    pub del_bg: Color,
    pub del_word: Color,
    pub del_gut: Color,
    pub del_fg: Color,
    pub num: Color,
    pub accent: Color,
    pub sel: Color,
    pub panel: Color,
    pub title: Color,
    pub dim: Color,
    pub dir: Color,
    pub text: Color,
    pub green: Color,
    pub red: Color,
    pub yellow: Color,
    pub cyan: Color,
    pub magenta: Color,
}

impl Palette {
    pub fn dark() -> Self {
        Palette {
            add_bg: hex("#17331f"),
            add_word: hex("#2c6b3d"),
            add_gut: hex("#1f4a2b"),
            add_fg: hex("#7ee787"),
            del_bg: hex("#3b1a1f"),
            del_word: hex("#7d2b35"),
            del_gut: hex("#552229"),
            del_fg: hex("#ff7b72"),
            num: hex("#5c6370"),
            accent: hex("#e3b341"),
            sel: hex("#264f78"),
            panel: hex("#21262d"),
            title: hex("#161b22"),
            dim: hex("#8b949e"),
            dir: hex("#79c0ff"),
            text: hex("#e6edf3"),
            green: hex("#3fb950"),
            red: hex("#f85149"),
            yellow: hex("#d29922"),
            cyan: hex("#39c5cf"),
            magenta: hex("#bc8cff"),
        }
    }

    pub fn light() -> Self {
        Palette {
            add_bg: hex("#e6ffec"),
            add_word: hex("#abf2bc"),
            add_gut: hex("#ccffd8"),
            add_fg: hex("#1a7f37"),
            del_bg: hex("#ffebe9"),
            del_word: hex("#ffc1c0"),
            del_gut: hex("#ffd7d5"),
            del_fg: hex("#cf222e"),
            num: hex("#8c959f"),
            accent: hex("#bf8700"),
            sel: hex("#b6e3ff"),
            panel: hex("#eaeef2"),
            title: hex("#f6f8fa"),
            dim: hex("#6e7781"),
            dir: hex("#0969da"),
            text: hex("#1f2328"),
            green: hex("#1a7f37"),
            red: hex("#cf222e"),
            yellow: hex("#9a6700"),
            cyan: hex("#1b7c83"),
            magenta: hex("#8250df"),
        }
    }

    fn status(&self, s: char) -> Style {
        let c = match s {
            'A' | 'U' => self.green,
            'D' => self.red,
            'M' => self.yellow,
            'R' | 'C' => self.cyan,
            _ => self.magenta,
        };
        Style::default().fg(c).add_modifier(Modifier::BOLD)
    }
}

pub fn render(f: &mut Frame, app: &mut App) {
    let area = f.area();
    // Repo-search panel: a bottom strip, a quarter of the screen, 5–12 rows.
    let rg_h = if app.rg_open { ((area.height.saturating_sub(2)) / 4).clamp(5, 12).min(area.height.saturating_sub(6)) } else { 0 };
    let [top, main, rg, foot] =
        Layout::vertical([Constraint::Length(1), Constraint::Fill(1), Constraint::Length(rg_h), Constraint::Length(1)]).areas(area);
    app.rg_area = rg;
    app.rg_h = rg.height as usize;
    let tree_w = if app.show_tree { (main.width * 35 / 100).clamp(30, 60).min(main.width / 2) } else { 0 };
    let [left, right] = Layout::horizontal([Constraint::Fill(1), Constraint::Length(tree_w)]).areas(main);
    let [title, body] = Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(left);

    let buf = f.buffer_mut();
    header(buf, top, app);
    diff_body(buf, body, app);
    file_title(buf, title, app);
    tree(buf, right, app);
    rg_panel(buf, rg, app);
    footer(buf, foot, app);
    if app.show_help {
        help(f, area, app);
    }
}

fn fill(buf: &mut Buffer, r: Rect, bg: Color) {
    buf.set_style(r, Style::default().bg(bg));
}

fn header(buf: &mut Buffer, r: Rect, app: &App) {
    let p = &app.palette;
    fill(buf, r, p.panel);
    let repo = &app.repo;
    let ents = &repo.entries;
    let adds: usize = ents.iter().map(|e| e.added).sum();
    let dels: usize = ents.iter().map(|e| e.deleted).sum();
    let dim = Style::default().fg(p.dim);
    let bold = Style::default().fg(p.text).add_modifier(Modifier::BOLD);
    let mut spans = vec![
        Span::styled(" ⎇ ", Style::default().fg(p.magenta).add_modifier(Modifier::BOLD)),
        Span::styled(repo.branch.clone(), bold),
        Span::styled("  vs  ", dim),
        Span::styled(repo.base.clone(), bold),
        Span::styled(format!("  @ {}", &repo.mb[..repo.mb.len().min(8)]), dim),
        Span::styled(format!("    {} files  ", ents.len()), Style::default().fg(p.text)),
        Span::styled(format!("+{adds}"), Style::default().fg(p.green)),
        Span::raw(" "),
        Span::styled(format!("-{dels}"), Style::default().fg(p.red)),
        Span::styled("    viewed ", dim),
        Span::styled(format!("{}/{}", app.viewed_count(), ents.len()), Style::default().fg(p.text)),
    ];
    if repo.dirty {
        spans.push(Span::styled("    ● includes uncommitted changes", Style::default().fg(p.yellow)));
    }
    buf.set_line(r.x, r.y, &Line::from(spans), r.width);
}

fn file_title(buf: &mut Buffer, r: Rect, app: &App) {
    let p = &app.palette;
    fill(buf, r, p.title);
    if let Some(path) = &app.plain_cur {
        let spans = vec![
            Span::styled("   ", Style::default()),
            Span::styled(path.clone(), Style::default().fg(p.text).add_modifier(Modifier::BOLD)),
            Span::styled("   unchanged — not part of the diff", Style::default().fg(p.dim).add_modifier(Modifier::ITALIC)),
        ];
        buf.set_line(r.x, r.y, &Line::from(spans), r.width);
        return;
    }
    let Some(cur) = app.current else { return };
    let e = &app.repo.entries[cur];
    let dim = Style::default().fg(p.dim);
    let mut spans = vec![
        Span::styled(format!(" {} ", e.status), p.status(e.status)),
        Span::styled(e.path.clone(), Style::default().fg(p.text).add_modifier(Modifier::BOLD)),
    ];
    if let Some(old) = &e.old_path {
        spans.push(Span::styled(format!("  (from {old})"), dim));
    }
    spans.push(Span::styled(format!("   +{}", e.added), Style::default().fg(p.green)));
    spans.push(Span::styled(format!(" -{}", e.deleted), Style::default().fg(p.red)));
    let hunks = app.fd.hunks.len();
    if hunks > 0 {
        spans.push(Span::styled(format!("   change {}/{}", app.visible_hunk().max(0) + 1, hunks), dim));
    }
    if let Some(pos) = app.order.iter().position(|&i| i == cur) {
        spans.push(Span::styled(format!("   file {}/{}", pos + 1, app.order.len()), dim));
    }
    if app.is_viewed(cur) {
        spans.push(Span::styled("   ✓ viewed", Style::default().fg(p.green)));
    }
    buf.set_line(r.x, r.y, &Line::from(spans), r.width);
}

fn put(buf: &mut Buffer, x: u16, y: u16, s: &str, style: Style) -> u16 {
    buf.set_stringn(x, y, s, usize::MAX, style).0
}

/// Byte offsets where `q` occurs in `text`, case-insensitively.
fn match_ranges(text: &str, q: &str) -> Vec<(usize, usize)> {
    let (t, q) = (text.to_lowercase(), q.to_lowercase());
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(p) = t[from..].find(&q) {
        let (s, e) = (from + p, from + p + q.len());
        out.push((s, e));
        from = e.max(s + 1);
    }
    out
}

fn diff_body(buf: &mut Buffer, r: Rect, app: &mut App) {
    let p = app.palette.clone();
    app.diff_area = r;
    app.view_h = r.height as usize;
    let fd = app.fd.clone();
    let numw = fd.numw;
    let gutter_w = (2 * numw + 5) as u16;
    app.code_w = r.width.saturating_sub(gutter_w) as usize;
    app.clamp_scroll();

    if let Some(msg) = &fd.message {
        if r.height > 1 {
            let st = Style::default().fg(p.dim).add_modifier(Modifier::ITALIC);
            buf.set_stringn(r.x + 3, r.y + 1, msg, r.width.saturating_sub(3) as usize, st);
        }
        return;
    }

    let active = app.active.and_then(|a| Some((*fd.hunks.get(a)?, *fd.hunk_ends.get(a)?)));
    let (sx, code_w) = (app.scroll_x, app.code_w);
    let (searching, ql) = (!app.query.is_empty(), app.query.to_lowercase());
    for row in 0..r.height {
        let i = app.scroll_y + row as usize;
        let Some(l) = fd.lines.get(i) else { break };
        let y = r.y + row;
        let (bg, word, gut_bg, gut_fg, mark_fg) = match l.kind {
            Kind::Ctx => (None, None, None, p.num, p.num),
            Kind::Add => (Some(p.add_bg), Some(p.add_word), Some(p.add_gut), p.add_fg, p.add_fg),
            Kind::Del => (Some(p.del_bg), Some(p.del_word), Some(p.del_gut), p.del_fg, p.del_fg),
        };
        let base = bg.map(|c| Style::default().bg(c)).unwrap_or_default();
        if let Some(c) = bg {
            fill(buf, Rect { x: r.x, y, width: r.width, height: 1 }, c);
        }

        // gutter: old no, new no, +/- marker, active-change bar
        let num = |n: u32| if n > 0 { format!("{n:>numw$}") } else { " ".repeat(numw) };
        let mut gst = Style::default().fg(gut_fg);
        if let Some(c) = gut_bg {
            gst = gst.bg(c);
        }
        let mut x = r.x;
        x = put(buf, x, y, &format!("{} {} ", num(l.old), num(l.new)), gst);
        let mark = match l.kind {
            Kind::Ctx => "  ",
            Kind::Add => "+ ",
            Kind::Del => "- ",
        };
        x = put(buf, x, y, mark, gst.fg(mark_fg).add_modifier(Modifier::BOLD));
        let is_active = active.is_some_and(|(s, e)| i >= s && i <= e);
        let is_hit = searching && app.is_match(i);
        let is_cur = app.match_line == Some(i);
        let (bar, bar_fg) = match (is_active, is_cur, is_hit) {
            (true, _, _) => ("▌", p.accent),
            (false, true, _) => ("▌", p.magenta),
            (false, _, true) => ("▌", p.yellow),
            _ => (" ", p.accent),
        };
        put(buf, x, y, bar, base.fg(bar_fg));
        let x0 = r.x + gutter_w;

        // code: merge syntax runs with word-diff ranges into styled segments
        let text = l.text.as_str();
        let mut cuts: Vec<usize> = vec![0, text.len()];
        let mut runs: Vec<(usize, usize, Style)> = vec![];
        if let Some(st) = fd.styles.get(i).and_then(|s| s.as_ref()) {
            let mut off = 0usize;
            for &(len, style) in st {
                let end = (off + len as usize).min(text.len());
                runs.push((off, end, style));
                cuts.push(end);
                off = end;
            }
        }
        let words = fd.words.get(&i);
        if let Some(ws) = words {
            for &(a, b) in ws {
                cuts.push(a.min(text.len()));
                cuts.push(b.min(text.len()));
            }
        }
        let hits = if searching { match_ranges(text, &app.query) } else { vec![] };
        for &(a, b) in &hits {
            cuts.push(a.min(text.len()));
            cuts.push(b.min(text.len()));
        }
        cuts.sort_unstable();
        cuts.dedup();

        let mut col = 0usize; // display column within the line
        let mut ri = 0usize;
        let mut chbuf = [0u8; 4];
        'segs: for w in cuts.windows(2) {
            let (a, b) = (w[0], w[1]);
            if a >= b || !text.is_char_boundary(a) || !text.is_char_boundary(b) {
                continue;
            }
            while ri < runs.len() && runs[ri].1 <= a {
                ri += 1;
            }
            let mut st = runs.get(ri).filter(|r| r.0 <= a).map(|r| r.2).unwrap_or_else(|| Style::default().fg(p.text));
            let in_word = words.is_some_and(|ws| ws.iter().any(|&(s, e)| a >= s && a < e));
            st = match (in_word, word, bg) {
                (true, Some(wc), _) => st.bg(wc),
                (_, _, Some(c)) => st.bg(c),
                _ => st,
            };
            let in_hit = hits.iter().any(|&(s, e)| a >= s && a < e) && text[a..].to_lowercase().starts_with(&ql);
            if in_hit {
                st = st.bg(if is_cur { p.accent } else { p.sel });
            }
            for ch in text[a..b].chars() {
                let cw = ch.width().unwrap_or(0);
                if cw == 0 {
                    continue;
                }
                if col + cw <= sx {
                    col += cw;
                    continue;
                }
                let vis_col = col.saturating_sub(sx);
                if vis_col + cw > code_w {
                    break 'segs;
                }
                let s: &str = if col < sx { " " } else { ch.encode_utf8(&mut chbuf) };
                buf.set_stringn(x0 + vis_col as u16, y, s, cw, st);
                col += cw;
            }
        }
    }
}

/// Truncate `s` to at most `width` terminal cells.
fn trunc(s: &str, width: usize) -> String {
    let mut out = String::new();
    let mut w = 0usize;
    for ch in s.chars() {
        let cw = ch.width().unwrap_or(0);
        if w + cw > width.saturating_sub(1) {
            break;
        }
        w += cw;
        out.push(ch);
    }
    out
}

fn tree(buf: &mut Buffer, r: Rect, app: &mut App) {
    app.tree_area = Rect { x: r.x + 1, width: r.width.saturating_sub(1), ..r };
    if r.width == 0 {
        app.tree_h = 0;
        return;
    }
    let p = app.palette.clone();
    for y in r.y..r.y + r.height {
        buf.set_string(r.x, y, "│", Style::default().fg(p.panel));
    }
    let inner = app.tree_area;
    app.tree_h = inner.height as usize;
    // keep the cursor visible after resizes
    if app.tree_cursor < app.tree_offset {
        app.tree_offset = app.tree_cursor;
    } else if app.tree_cursor >= app.tree_offset + app.tree_h.max(1) {
        app.tree_offset = app.tree_cursor + 1 - app.tree_h.max(1);
    }
    let dim = Style::default().fg(p.dim);
    for row in 0..inner.height as usize {
        let ri = app.tree_offset + row;
        let Some(&item_i) = app.rows.get(ri) else { break };
        let item = &app.items[item_i];
        let y = inner.y + row as u16;
        let indent = "  ".repeat(item.depth);
        let line = match &item.kind {
            ItemKind::Dir { name, key } => {
                let open = !app.is_collapsed(key);
                Line::from(vec![
                    Span::raw(format!(" {indent}")),
                    Span::styled(if open { "▾ " } else { "▸ " }, dim),
                    Span::styled(name.clone(), Style::default().fg(p.dir).add_modifier(Modifier::BOLD)),
                ])
            }
            ItemKind::File(idx) => {
                let e = &app.repo.entries[*idx];
                let seen = app.is_viewed(*idx);
                let mut name_st = Style::default().fg(p.text);
                if seen {
                    name_st = dim;
                }
                if e.status == 'D' {
                    name_st = name_st.fg(p.dim).add_modifier(Modifier::CROSSED_OUT);
                }
                let mut spans = vec![
                    Span::raw(format!(" {indent}")),
                    Span::styled(if seen { "✓ " } else { "  " }, Style::default().fg(p.green)),
                    Span::styled(format!("{} ", e.status), p.status(e.status)),
                    Span::styled(e.name().to_string(), name_st),
                ];
                if let Some(old) = &e.old_path {
                    let same_dir = old.rsplit_once('/').map(|x| x.0) == e.path.rsplit_once('/').map(|x| x.0);
                    let shown = if same_dir { old.rsplit('/').next().unwrap_or(old) } else { old };
                    spans.push(Span::styled(format!(" ← {shown}"), dim));
                }
                if e.binary {
                    spans.push(Span::styled("  bin", dim));
                } else {
                    if e.added > 0 {
                        spans.push(Span::styled(format!("  +{}", e.added), Style::default().fg(p.green)));
                    }
                    if e.deleted > 0 {
                        spans.push(Span::styled(format!(" -{}", e.deleted), Style::default().fg(p.red)));
                    }
                }
                if let Some((n, _)) = app.rg_info.get(&e.path) {
                    spans.push(Span::styled(format!("  ⌕{n}"), Style::default().fg(p.yellow)));
                }
                Line::from(spans)
            }
        };
        buf.set_line(inner.x, y, &line, inner.width);
        if ri == app.tree_cursor {
            buf.set_style(Rect { x: inner.x, y, width: inner.width, height: 1 }, Style::default().bg(p.sel));
        }
    }
}

/// Repo-search results in the bottom panel. The focus state has to read at a
/// glance: focused = accent frame, bright text, ▸ cursor marker; unfocused =
/// dim frame, muted text, and only a faint tint on the cursor row.
fn rg_panel(buf: &mut Buffer, r: Rect, app: &mut App) {
    if r.height == 0 || r.width < 4 {
        return;
    }
    let p = app.palette.clone();
    let focus = app.rg_focus;
    let w = r.width as usize;
    let dim = Style::default().fg(p.dim);
    let border = Style::default().fg(if focus { p.accent } else { p.dim });

    // Top border doubles as the query status line; bottom border closes the box.
    let title = if app.rg_input.is_empty() {
        " ⌕ repo search ".to_string()
    } else if app.rg_running {
        format!(" ⌕ {} — searching… ", app.rg_input)
    } else if app.rg_hits.is_empty() {
        format!(" ⌕ {} — no matches ", app.rg_input)
    } else {
        format!(" ⌕ {} — {} matches ", app.rg_input, app.rg_hits.len())
    };
    let hint = if focus { " ↑↓ move · Enter open · Esc close " } else { " Tab or \\ to focus " };
    let left = format!("┌─{title}");
    let right = format!("{hint}─┐");
    if left.width() + right.width() < w {
        let dashes = "─".repeat(w - left.width() - right.width());
        buf.set_stringn(r.x, r.y, format!("{left}{dashes}{right}"), w, border);
    } else {
        buf.set_stringn(r.x, r.y, format!("┌{}┐", "─".repeat(w - 2)), w, border);
    }
    if r.height > 2 {
        buf.set_stringn(r.x, r.y + r.height - 1, format!("└{}┘", "─".repeat(w - 2)), w, border);
        for y in r.y + 1..r.y + r.height - 1 {
            buf.set_string(r.x, y, "│", border);
            buf.set_string(r.x + r.width - 1, y, "│", border);
        }
    }

    // Result rows between the borders; keep the cursor visible.
    let inner_w = w.saturating_sub(2);
    let vis = r.height.saturating_sub(2).max(1) as usize;
    if app.rg_cursor < app.rg_offset {
        app.rg_offset = app.rg_cursor;
    } else if app.rg_cursor >= app.rg_offset + vis {
        app.rg_offset = app.rg_cursor + 1 - vis;
    }
    for row in 0..vis {
        let y = r.y + 1 + row as u16;
        if y >= r.y + r.height - 1 {
            break;
        }
        let hi = app.rg_offset + row;
        let Some(hit) = app.rg_hits.get(hi) else { break };
        let changed = app.rg_info.get(&hit.path).is_some_and(|(_, c)| *c);
        let is_cur = hi == app.rg_cursor;
        if is_cur {
            let bg = if focus { p.sel } else { p.panel };
            buf.set_style(Rect { x: r.x + 1, y, width: inner_w as u16, height: 1 }, Style::default().bg(bg));
        }
        let loc = format!("{}:{}", trunc(&hit.path, inner_w.saturating_sub(18).max(4)), hit.line);
        let line = Line::from(vec![
            Span::styled(if is_cur && focus { "▸ " } else { "   " }, if focus { Style::default().fg(p.accent) } else { dim }),
            Span::styled(
                format!("{loc:<16}"),
                if changed && focus {
                    Style::default().fg(p.dir).add_modifier(Modifier::BOLD)
                } else {
                    dim
                },
            ),
            Span::styled(trunc(hit.text.trim_start(), inner_w.saturating_sub(18).max(4)), if changed && focus {
                Style::default().fg(p.text)
            } else {
                dim
            }),
            if changed { Span::raw(" ") } else { Span::styled(" · unchanged", dim) },
        ]);
        buf.set_line(r.x + 1, y, &line, inner_w as u16);
    }
}

fn footer(buf: &mut Buffer, r: Rect, app: &App) {
    let p = &app.palette;
    fill(buf, r, p.panel);
    if app.rg_open && app.rg_focus {
        let key = Style::default().fg(p.accent).add_modifier(Modifier::BOLD);
        let spans = vec![
            Span::styled(" ", Style::default()),
            Span::styled("\\", key),
            Span::styled(app.rg_input.clone(), Style::default().fg(p.text)),
            Span::styled("▏", Style::default().fg(p.dim)),
            Span::styled("  ↑↓ move   Enter open   Tab focus diff   Esc close", Style::default().fg(p.dim)),
        ];
        buf.set_line(r.x, r.y, &Line::from(spans), r.width);
        return;
    }
    if app.searching {
        let key = Style::default().fg(p.accent).add_modifier(Modifier::BOLD);
        let mut spans = vec![
            Span::styled(" /", key),
            Span::styled(app.search_input.clone(), Style::default().fg(p.text)),
            Span::styled("▏", Style::default().fg(p.dim)),
        ];
        if app.query.is_empty() {
            spans.push(Span::styled(" type to search, Enter to jump, Esc to cancel", Style::default().fg(p.dim)));
        } else if app.matches.is_empty() {
            spans.push(Span::styled(" no matches", Style::default().fg(p.red)));
        } else {
            spans.push(Span::styled(format!(" {} matches", app.matches.len()), Style::default().fg(p.green)));
        }
        buf.set_line(r.x, r.y, &Line::from(spans), r.width);
        return;
    }
    if let Some(msg) = app.status_text() {
        buf.set_line(r.x, r.y, &Line::from(Span::styled(format!(" {msg}"), Style::default().fg(p.accent))), r.width);
        return;
    }
    let key = Style::default().fg(p.accent).add_modifier(Modifier::BOLD);
    let txt = Style::default().fg(p.text);
    let mut spans = vec![Span::raw(" ")];
    let mut binds: Vec<(&str, &str)> = vec![
        ("q", "quit"),
        ("]/[", "file"),
        ("n/p", "change"),
        ("/", "search"),
        ("\\", "search repo"),
        (",", "next match"),
        ("j/k", "scroll"),
        ("v", "viewed"),
        ("e", "edit"),
        ("r", "reload"),
        ("t", "tree"),
    ];
    if app.rg_open {
        binds.push(("Tab", "search panel"));
    }
    binds.push(("?", "help"));
    for (k, d) in binds {
        spans.push(Span::styled(k, key));
        spans.push(Span::styled(format!(" {d}   "), txt));
    }
    buf.set_line(r.x, r.y, &Line::from(spans), r.width);
}

fn help(f: &mut Frame, area: Rect, app: &App) {
    let p = &app.palette;
    let rows: &[(&str, &str)] = &[
        ("↑ ↓", "move in the file tree (previews the file)"),
        ("← →  Enter", "collapse / expand folders"),
        ("] [", "next / previous file"),
        ("n p", "next / previous change (continues across files)"),
        ("/", "search: matches highlight as you type, Enter jumps to the next one"),
        ("\\", "repo search panel (ripgrep): type to filter"),
        ("  in panel", "↑↓ move, Enter opens a hit (unchanged files read-only)"),
        ("Tab", "toggle focus: search panel ↔ diff pane"),
        (",", "jump to the next search match"),
        ("j k", "scroll one line"),
        ("d u  ^d ^u", "half page down / up"),
        ("f b  Space", "page down / up"),
        ("g G", "top / bottom of file"),
        ("h l  0", "scroll sideways / back to column 0"),
        ("v", "toggle viewed, then jump to next unviewed file"),
        ("e", "open $EDITOR at the line on screen"),
        ("r", "reload from git"),
        ("t", "hide / show the tree"),
        ("q", "quit"),
    ];
    let w = 64.min(area.width);
    let h = (rows.len() as u16 + 2).min(area.height);
    let r = Rect { x: area.x + (area.width - w) / 2, y: area.y + (area.height - h) / 2, width: w, height: h };
    let lines: Vec<Line> = rows
        .iter()
        .map(|(k, d)| {
            Line::from(vec![
                Span::styled(format!(" {k:<12}"), Style::default().fg(p.accent).add_modifier(Modifier::BOLD)),
                Span::styled(*d, Style::default().fg(p.text)),
            ])
        })
        .collect();
    f.render_widget(Clear, r);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .title(" keys ")
        .style(Style::default().bg(p.title).fg(p.dim));
    f.render_widget(Paragraph::new(lines).block(block), r);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_ranges_is_case_insensitive() {
        assert_eq!(match_ranges("foo Foo FOOo", "foo"), vec![(0, 3), (4, 7), (8, 11)]);
        assert_eq!(match_ranges("abc", "z"), vec![]);
        assert_eq!(match_ranges("", "a"), vec![]);
    }
}
