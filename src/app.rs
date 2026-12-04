//! Application state: file tree, current diff, scrolling, change navigation and actions.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::layout::Rect;

use crate::diff::FileDiff;
use crate::git::Repo;
use crate::highlight::Highlighter;
use crate::loader::{Loaded, Loader, Req};
use crate::ui::Palette;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum At {
    First,
    Last,
}

pub enum ItemKind {
    Dir { key: String, name: String },
    File(usize),
}

pub struct Item {
    pub depth: usize,
    pub parent: Option<usize>,
    pub kind: ItemKind,
}

pub struct App {
    pub repo: Repo,
    pub palette: Palette,
    cache: HashMap<String, Arc<FileDiff>>,
    viewed: HashMap<String, String>,

    // tree
    pub items: Vec<Item>,
    pub rows: Vec<usize>,
    collapsed: HashSet<String>,
    pub order: Vec<usize>,
    file_item: HashMap<usize, usize>,
    pub tree_cursor: usize,
    pub tree_offset: usize,
    pub show_tree: bool,

    // diff
    pub current: Option<usize>,
    pub fd: Arc<FileDiff>,
    pending: Option<(usize, At, Option<usize>)>,
    pub scroll_y: usize,
    pub scroll_x: usize,
    pub active: Option<usize>,

    // filled in by the renderer
    pub view_h: usize,
    pub code_w: usize,
    pub tree_h: usize,
    pub diff_area: Rect,
    pub tree_area: Rect,

    // search
    pub searching: bool,
    pub search_input: String,
    pub query: String,
    pub matches: Vec<usize>,
    /// Line index of the match we last jumped to, if any.
    pub match_line: Option<usize>,

    pub status: Option<(String, Instant)>,
    pub show_help: bool,
    pub quit: bool,
    pub edit_request: Option<(PathBuf, u32)>,
    pub loader: Loader,
}

impl App {
    pub fn new(repo: Repo, hl: Arc<Highlighter>, palette: Palette) -> Self {
        let viewed = repo.load_viewed();
        let mut app = App {
            repo,
            palette,
            cache: HashMap::new(),
            viewed,
            items: vec![],
            rows: vec![],
            collapsed: HashSet::new(),
            order: vec![],
            file_item: HashMap::new(),
            tree_cursor: 0,
            tree_offset: 0,
            show_tree: true,
            current: None,
            fd: Arc::new(FileDiff::with_message("Loading…")),
            pending: None,
            scroll_y: 0,
            scroll_x: 0,
            active: None,
            view_h: 20,
            code_w: 80,
            tree_h: 20,
            diff_area: Rect::default(),
            tree_area: Rect::default(),
            searching: false,
            search_input: String::new(),
            query: String::new(),
            matches: vec![],
            match_line: None,
            status: None,
            show_help: false,
            quit: false,
            edit_request: None,
            loader: Loader::new(hl),
        };
        app.build_tree(None, None);
        app
    }

    // ── viewed ────────────────────────────────────────────────────────────────
    pub fn is_viewed(&self, idx: usize) -> bool {
        let e = &self.repo.entries[idx];
        self.viewed.get(&e.path).is_some_and(|s| *s == self.repo.stamp(e))
    }

    pub fn viewed_count(&self) -> usize {
        (0..self.repo.entries.len()).filter(|&i| self.is_viewed(i)).count()
    }

    pub fn loading(&self) -> bool {
        self.pending.is_some()
    }

    pub fn notify(&mut self, msg: impl Into<String>) {
        self.status = Some((msg.into(), Instant::now()));
    }

    pub fn status_text(&self) -> Option<&str> {
        self.status.as_ref().filter(|(_, t)| t.elapsed() < Duration::from_millis(2500)).map(|(s, _)| s.as_str())
    }

    // ── tree ──────────────────────────────────────────────────────────────────
    fn build_tree(&mut self, keep: Option<String>, keep_y: Option<usize>) {
        #[derive(Default)]
        struct Node {
            dirs: BTreeMap<String, Node>,
            files: Vec<usize>,
        }
        let mut root = Node::default();
        for (idx, e) in self.repo.entries.iter().enumerate() {
            let parts: Vec<&str> = e.path.split('/').collect();
            let mut node = &mut root;
            for p in &parts[..parts.len() - 1] {
                node = node.dirs.entry(p.to_string()).or_default();
            }
            node.files.push(idx);
        }

        fn flatten(app: &mut App, node: Node, depth: usize, prefix: &str, parent: Option<usize>) {
            let mut dirs: Vec<(String, Node)> = node.dirs.into_iter().collect();
            dirs.sort_by_key(|(k, _)| k.to_lowercase());
            for (name, mut child) in dirs {
                let mut name = format!("{name}/");
                // Collapse single-child directory chains: src/core/ instead of src/ → core/
                while child.files.is_empty() && child.dirs.len() == 1 {
                    let (n2, c2) = child.dirs.pop_first().unwrap();
                    name.push_str(&n2);
                    name.push('/');
                    child = c2;
                }
                let key = format!("{prefix}{name}");
                app.items.push(Item { depth, parent, kind: ItemKind::Dir { key: key.clone(), name } });
                let me = app.items.len() - 1;
                flatten(app, child, depth + 1, &key, Some(me));
            }
            let mut files = node.files;
            files.sort_by_key(|&i| app.repo.entries[i].name().to_lowercase());
            for idx in files {
                app.items.push(Item { depth, parent, kind: ItemKind::File(idx) });
                app.file_item.insert(idx, app.items.len() - 1);
                app.order.push(idx);
            }
        }

        self.items.clear();
        self.order.clear();
        self.file_item.clear();
        flatten(self, root, 0, "", None);
        self.rebuild_rows();
        self.current = None;
        self.pending = None;

        if self.order.is_empty() {
            self.fd = Arc::new(FileDiff::with_message(format!(
                "No changes between {} and your working tree.",
                self.repo.base
            )));
            return;
        }
        let found = keep.and_then(|p| self.order.iter().copied().find(|&i| self.repo.entries[i].path == p));
        let (target, y) = match found {
            Some(i) => (i, keep_y),
            None => (self.order[0], None),
        };
        self.select(target, At::First, y);
    }

    pub fn is_collapsed(&self, key: &str) -> bool {
        self.collapsed.contains(key)
    }

    fn rebuild_rows(&mut self) {
        self.rows.clear();
        let mut skip: Option<usize> = None;
        for (i, it) in self.items.iter().enumerate() {
            if let Some(d) = skip {
                if it.depth > d {
                    continue;
                }
                skip = None;
            }
            self.rows.push(i);
            if let ItemKind::Dir { key, .. } = &it.kind
                && self.collapsed.contains(key) {
                    skip = Some(it.depth);
                }
        }
        self.tree_cursor = self.tree_cursor.min(self.rows.len().saturating_sub(1));
    }

    fn reveal(&mut self, idx: usize) {
        let Some(&item) = self.file_item.get(&idx) else { return };
        let mut p = self.items[item].parent;
        let mut changed = false;
        while let Some(d) = p {
            if let ItemKind::Dir { key, .. } = &self.items[d].kind {
                changed |= self.collapsed.remove(key);
            }
            p = self.items[d].parent;
        }
        if changed {
            self.rebuild_rows();
        }
        if let Some(r) = self.rows.iter().position(|&i| i == item) {
            self.tree_cursor = r;
            self.ensure_tree_visible();
        }
    }

    fn ensure_tree_visible(&mut self) {
        let h = self.tree_h.max(1);
        if self.tree_cursor < self.tree_offset {
            self.tree_offset = self.tree_cursor;
        } else if self.tree_cursor >= self.tree_offset + h {
            self.tree_offset = self.tree_cursor + 1 - h;
        }
    }

    fn move_tree_cursor(&mut self, to: isize) {
        if self.rows.is_empty() {
            return;
        }
        self.tree_cursor = to.clamp(0, self.rows.len() as isize - 1) as usize;
        self.ensure_tree_visible();
        if let ItemKind::File(idx) = self.items[self.rows[self.tree_cursor]].kind
            && self.current != Some(idx) {
                self.open(idx, At::First, None);
            }
    }

    fn toggle_dir(&mut self, row: usize, expand: Option<bool>) {
        let item = self.rows[row];
        if let ItemKind::Dir { key, .. } = &self.items[item].kind {
            let is_collapsed = self.collapsed.contains(key);
            let want_collapsed = match expand {
                Some(e) => !e,
                None => !is_collapsed,
            };
            if want_collapsed {
                self.collapsed.insert(key.clone());
            } else {
                self.collapsed.remove(key);
            }
            self.rebuild_rows();
            self.tree_cursor = self.rows.iter().position(|&i| i == item).unwrap_or(0);
            self.ensure_tree_visible();
        }
    }

    // ── opening files ─────────────────────────────────────────────────────────
    fn select(&mut self, idx: usize, at: At, y: Option<usize>) {
        self.open(idx, at, y);
        self.reveal(idx);
    }

    fn req(&self, idx: usize) -> Req {
        Req {
            generation: self.repo.generation,
            idx,
            entry: self.repo.entries[idx].clone(),
            top: self.repo.top.clone(),
            mb: self.repo.mb.clone(),
        }
    }

    fn open(&mut self, idx: usize, at: At, y: Option<usize>) {
        self.current = Some(idx);
        let path = &self.repo.entries[idx].path;
        if let Some(fd) = self.cache.get(path).cloned() {
            self.pending = None;
            self.show(fd, at, y);
            return;
        }
        self.pending = Some((idx, at, y));
        self.fd = Arc::new(FileDiff::with_message("Loading…"));
        self.active = None;
        self.loader.request(self.req(idx));
    }

    fn show(&mut self, fd: Arc<FileDiff>, at: At, y: Option<usize>) {
        self.active = match (fd.hunks.len(), at) {
            (0, _) => None,
            (_, At::First) => Some(0),
            (n, At::Last) => Some(n - 1),
        };
        self.scroll_y = y.unwrap_or_else(|| self.active.map(|a| fd.hunks[a].saturating_sub(3)).unwrap_or(0));
        self.scroll_x = 0;
        self.fd = fd;
        self.clamp_scroll();
        self.refresh_matches();
        self.prefetch_neighbours();
    }

    fn prefetch_neighbours(&mut self) {
        let Some(cur) = self.current else { return };
        let Some(pos) = self.order.iter().position(|&i| i == cur) else { return };
        let reqs = [pos + 1, pos.wrapping_sub(1), pos + 2]
            .into_iter()
            .filter_map(|p| self.order.get(p).copied())
            .filter(|&i| !self.cache.contains_key(&self.repo.entries[i].path))
            .map(|i| self.req(i))
            .collect();
        self.loader.prefetch(reqs);
    }

    pub fn on_loaded(&mut self, m: Loaded) {
        if m.generation != self.repo.generation {
            return;
        }
        self.cache.insert(m.path, m.fd.clone());
        if let Some((idx, at, y)) = self.pending
            && idx == m.idx && self.current == Some(idx) {
                self.pending = None;
                self.show(m.fd, at, y);
            }
    }

    // ── scrolling & change navigation ─────────────────────────────────────────
    pub fn clamp_scroll(&mut self) {
        let max_y = self.fd.lines.len().saturating_sub(self.view_h);
        self.scroll_y = self.scroll_y.min(max_y);
        let max_x = self.fd.width.saturating_sub(self.code_w.saturating_sub(1));
        self.scroll_x = self.scroll_x.min(max_x);
    }

    fn scroll_by(&mut self, dy: isize) {
        self.scroll_y = (self.scroll_y as isize + dy).max(0) as usize;
        self.clamp_scroll();
    }

    fn hscroll_by(&mut self, dx: isize) {
        self.scroll_x = (self.scroll_x as isize + dx).max(0) as usize;
        self.clamp_scroll();
    }

    /// The selected change if it's on screen, else the one nearest the viewport top (-1 = none above).
    pub fn visible_hunk(&self) -> isize {
        let (top, h) = (self.scroll_y, self.view_h);
        let hs = &self.fd.hunks;
        if let Some(a) = self.active
            && a < hs.len() && hs[a] >= top && hs[a] < top + h {
                return a as isize;
            }
        hs.iter().filter(|&&s| s <= top + 3).count() as isize - 1
    }

    fn hunk(&mut self, step: isize) {
        if self.loading() {
            return;
        }
        let vis = self.visible_hunk();
        let k = if step < 0 && vis < 0 { -1 } else { vis + step };
        if k < 0 || k >= self.fd.hunks.len() as isize {
            // Past the first/last change: carry on into the neighbouring file.
            self.goto_file(step, if step > 0 { At::First } else { At::Last });
            return;
        }
        let k = k as usize;
        self.active = Some(k);
        let (start, end) = (self.fd.hunks[k], self.fd.hunk_ends[k]);
        if start < self.scroll_y || end >= self.scroll_y + self.view_h {
            self.scroll_y = start.saturating_sub(3);
            self.clamp_scroll();
        }
    }

    fn goto_file(&mut self, step: isize, at: At) -> bool {
        if self.order.is_empty() {
            return false;
        }
        let pos = self.current.and_then(|c| self.order.iter().position(|&i| i == c)).map(|p| p as isize).unwrap_or(-1);
        let nxt = pos + step;
        if nxt < 0 || nxt >= self.order.len() as isize {
            self.notify(if step > 0 { "Last file" } else { "First file" });
            return false;
        }
        self.select(self.order[nxt as usize], at, None);
        true
    }

    pub fn top_new_line(&self) -> u32 {
        self.fd.lines.iter().skip(self.scroll_y).find(|l| l.new > 0).map(|l| l.new).unwrap_or(1)
    }

    // ── search ────────────────────────────────────────────────────────────────
    pub fn is_match(&self, line: usize) -> bool {
        self.matches.binary_search(&line).is_ok()
    }

    /// Recompute matching line indices for the current query in the current file.
    fn refresh_matches(&mut self) {
        let (q, fd) = (self.query.to_lowercase(), self.fd.clone());
        self.match_line = None;
        self.matches = if q.is_empty() {
            vec![]
        } else {
            fd.lines.iter().enumerate().filter(|(_, l)| l.text.to_lowercase().contains(&q)).map(|(i, _)| i).collect()
        };
    }

    fn search_live(&mut self) {
        self.query = self.search_input.clone();
        self.refresh_matches();
    }

    /// Jump to the next match after the current one, wrapping to the first at the end.
    fn search_next(&mut self) {
        if self.matches.is_empty() {
            self.notify(if self.query.is_empty() { "No query" } else { "No matches" });
            return;
        }
        // Cycle from the current match; on the first jump, start below the viewport.
        let k = match self.match_line {
            Some(ml) => self.matches.iter().position(|&m| m > ml).unwrap_or(0),
            None => self.matches.iter().position(|&m| m >= self.scroll_y.saturating_add(1)).unwrap_or(0),
        };
        let line = self.matches[k];
        self.match_line = Some(line);
        self.scroll_y = line.saturating_sub(self.view_h / 3);
        self.clamp_scroll();
        self.notify(format!("{}/{} matches for '{}'", k + 1, self.matches.len(), self.query));
    }

    // ── actions ───────────────────────────────────────────────────────────────
    fn toggle_viewed(&mut self) {
        let Some(cur) = self.current else { return };
        let path = self.repo.entries[cur].path.clone();
        if self.is_viewed(cur) {
            self.viewed.remove(&path);
        } else {
            let stamp = self.repo.stamp(&self.repo.entries[cur]);
            self.viewed.insert(path, stamp);
        }
        self.repo.save_viewed(&self.viewed);
        if self.is_viewed(cur) {
            // Marked → jump to the next unviewed file.
            let pos = self.order.iter().position(|&i| i == cur).unwrap_or(0);
            let next = self.order[pos + 1..].iter().chain(&self.order[..pos]).copied().find(|&i| !self.is_viewed(i));
            match next {
                Some(i) => self.select(i, At::First, None),
                None => self.notify("All files viewed ✓"),
            }
        }
    }

    pub fn reload(&mut self) {
        let keep = self.current.map(|c| self.repo.entries[c].path.clone());
        let y = self.scroll_y;
        if let Err(e) = self.repo.refresh() {
            self.notify(format!("Reload failed: {e}"));
            return;
        }
        self.cache.clear();
        self.build_tree(keep, Some(y));
        self.notify("Reloaded");
    }

    fn request_edit(&mut self) {
        let Some(cur) = self.current else { return };
        let path = self.repo.top.join(&self.repo.entries[cur].raw);
        if !path.exists() {
            self.notify("File was deleted — nothing to edit");
            return;
        }
        self.edit_request = Some((path, self.top_new_line()));
    }

    // ── input ─────────────────────────────────────────────────────────────────
    pub fn handle_event(&mut self, ev: Event) {
        match ev {
            Event::Key(k) if k.kind != KeyEventKind::Release => self.handle_key(k),
            Event::Mouse(m) => {
                let in_rect = |r: Rect| m.column >= r.x && m.column < r.x + r.width && m.row >= r.y && m.row < r.y + r.height;
                match m.kind {
                    MouseEventKind::ScrollDown if in_rect(self.tree_area) => {
                        let max = self.rows.len().saturating_sub(self.tree_h);
                        self.tree_offset = (self.tree_offset + 3).min(max);
                    }
                    MouseEventKind::ScrollUp if in_rect(self.tree_area) => {
                        self.tree_offset = self.tree_offset.saturating_sub(3);
                    }
                    MouseEventKind::ScrollDown => self.scroll_by(3),
                    MouseEventKind::ScrollUp => self.scroll_by(-3),
                    MouseEventKind::ScrollRight => self.hscroll_by(4),
                    MouseEventKind::ScrollLeft => self.hscroll_by(-4),
                    MouseEventKind::Down(MouseButton::Left) if in_rect(self.tree_area) => {
                        let row = self.tree_offset + (m.row - self.tree_area.y) as usize;
                        if row < self.rows.len() {
                            if matches!(self.items[self.rows[row]].kind, ItemKind::Dir { .. }) {
                                self.toggle_dir(row, None);
                            } else {
                                self.move_tree_cursor(row as isize);
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn handle_key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if self.show_help {
            self.show_help = false;
            if !matches!(k.code, KeyCode::Char('q')) {
                return;
            }
        }
        if self.searching {
            match k.code {
                KeyCode::Esc => self.searching = false,
                KeyCode::Enter => {
                    self.searching = false;
                    if !self.search_input.is_empty() {
                        self.search_next();
                    }
                }
                KeyCode::Backspace => {
                    self.search_input.pop();
                    self.search_live();
                }
                KeyCode::Char(c) => {
                    self.search_input.push(c);
                    self.search_live();
                }
                _ => {}
            }
            return;
        }
        let half = (self.view_h / 2).max(1) as isize;
        let page = self.view_h.saturating_sub(2).max(1) as isize;
        match k.code {
            KeyCode::Char('c') if ctrl => self.quit = true,
            KeyCode::Char('d') if ctrl => self.scroll_by(half),
            KeyCode::Char('u') if ctrl => self.scroll_by(-half),
            KeyCode::Char('f') if ctrl => self.scroll_by(page),
            KeyCode::Char('b') if ctrl => self.scroll_by(-page),
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('?') => self.show_help = true,
            KeyCode::Char(']') => {
                self.goto_file(1, At::First);
            }
            KeyCode::Char('[') => {
                self.goto_file(-1, At::First);
            }
            KeyCode::Char('n') => self.hunk(1),
            KeyCode::Char('p') | KeyCode::Char('N') => self.hunk(-1),
            KeyCode::Char('j') => self.scroll_by(1),
            KeyCode::Char('k') => self.scroll_by(-1),
            KeyCode::Char('d') => self.scroll_by(half),
            KeyCode::Char('u') => self.scroll_by(-half),
            KeyCode::Char('f') | KeyCode::Char(' ') | KeyCode::PageDown => self.scroll_by(page),
            KeyCode::Char('b') | KeyCode::PageUp => self.scroll_by(-page),
            KeyCode::Char('g') | KeyCode::Home => self.scroll_y = 0,
            KeyCode::Char('G') | KeyCode::End => {
                self.scroll_y = usize::MAX;
                self.clamp_scroll();
            }
            KeyCode::Char('h') => self.hscroll_by(-8),
            KeyCode::Char('l') => self.hscroll_by(8),
            KeyCode::Char('0') => self.scroll_x = 0,
            KeyCode::Char('/') => {
                self.searching = true;
                self.search_input.clear();
            }
            KeyCode::Char(',') => self.search_next(),
            KeyCode::Char('v') => self.toggle_viewed(),
            KeyCode::Char('e') => self.request_edit(),
            KeyCode::Char('r') => self.reload(),
            KeyCode::Char('t') => self.show_tree = !self.show_tree,
            KeyCode::Down if self.show_tree => self.move_tree_cursor(self.tree_cursor as isize + 1),
            KeyCode::Up if self.show_tree => self.move_tree_cursor(self.tree_cursor as isize - 1),
            KeyCode::Down => self.scroll_by(1),
            KeyCode::Up => self.scroll_by(-1),
            KeyCode::Right if !self.show_tree => self.hscroll_by(8),
            KeyCode::Left if !self.show_tree => self.hscroll_by(-8),
            KeyCode::Right | KeyCode::Left | KeyCode::Enter if !self.rows.is_empty() => {
                let row = self.tree_cursor;
                let item = &self.items[self.rows[row]];
                match (&item.kind, k.code) {
                    (ItemKind::Dir { .. }, KeyCode::Right) => self.toggle_dir(row, Some(true)),
                    (ItemKind::Dir { key, .. }, KeyCode::Left) if !self.collapsed.contains(key) => {
                        self.toggle_dir(row, Some(false))
                    }
                    (ItemKind::Dir { .. }, KeyCode::Enter) => self.toggle_dir(row, None),
                    (_, KeyCode::Left) => {
                        if let Some(p) = item.parent
                            && let Some(r) = self.rows.iter().position(|&i| i == p) {
                                self.tree_cursor = r;
                                self.ensure_tree_visible();
                            }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}
