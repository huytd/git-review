//! Repo-wide search: one background worker runs ripgrep so the UI never blocks.
//! Like the loader, the latest query always wins — stale results are dropped by generation.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

/// Hard cap so a query like "e" can't flood memory.
pub const MAX_HITS: usize = 5000;

#[derive(Clone, Debug)]
pub struct SearchHit {
    /// Path relative to the repo top, like the tree's entries.
    pub path: String,
    /// 1-based line number in the working tree.
    pub line: u32,
    pub text: String,
}

pub struct Hits {
    pub generation: u64,
    pub err: Option<String>,
    pub hits: Vec<SearchHit>,
}

struct Req {
    generation: u64,
    query: String,
    top: PathBuf,
}

pub struct Searcher {
    shared: Arc<(Mutex<Option<Req>>, Condvar)>,
    pub rx: Receiver<Hits>,
}

impl Searcher {
    pub fn new() -> Self {
        let shared = Arc::new((Mutex::new(None), Condvar::new()));
        let (tx, rx): (Sender<Hits>, Receiver<Hits>) = channel();
        let s = shared.clone();
        thread::spawn(move || {
            loop {
                let req: Req = {
                    let (lock, cv) = &*s;
                    let mut slot = lock.lock().unwrap();
                    loop {
                        if let Some(r) = slot.take() {
                            break r;
                        }
                        slot = cv.wait(slot).unwrap();
                    }
                };
                let (err, hits) = run(&req.top, &req.query);
                if tx.send(Hits { generation: req.generation, err, hits }).is_err() {
                    return;
                }
            }
        });
        Searcher { shared, rx }
    }

    /// Queue a query. A newer request replaces a pending one; an empty query cancels it.
    pub fn request(&self, generation: u64, query: String, top: PathBuf) {
        let (lock, cv) = &*self.shared;
        let mut slot = lock.lock().unwrap();
        if query.is_empty() {
            *slot = None;
            return;
        }
        *slot = Some(Req { generation, query, top });
        cv.notify_one();
    }
}

fn run(top: &PathBuf, query: &str) -> (Option<String>, Vec<SearchHit>) {
    let child = Command::new("rg")
        .args([
            "--vimgrep",
            "--no-heading",
            "--color=never",
            "-i",
            "-F",
            "--max-columns=400",
            "--max-columns-preview",
            "-e",
            query,
            ".",
        ])
        .current_dir(top)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let Ok(mut child) = child else {
        return (Some("ripgrep (rg) not found — install it for repo search".into()), vec![]);
    };
    let mut col = HitCollector::default();
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines().map_while(|l| l.ok()) {
            col.push(&line);
            if col.full() {
                let _ = child.kill();
                break;
            }
        }
    }
    let mut stderr = child.stderr.take();
    // rg's stderr is tiny; reading it after wait can't realistically deadlock.
    let err_msg = match stderr.as_mut() {
        Some(s) => {
            let mut b = Vec::new();
            let _ = std::io::Read::read_to_end(s, &mut b);
            Some(String::from_utf8_lossy(&b).trim().to_string())
        }
        None => None,
    };
    // rg exits 1 for "no matches", which is not an error.
    let err = match child.wait() {
        Ok(st) if !st.success() && st.code() != Some(1) && col.hits.is_empty() => {
            Some(format!("rg: {}", err_msg.unwrap_or_default()))
        }
        Err(e) => Some(format!("rg: {e}")),
        _ => None,
    };
    (err, col.hits)
}

/// vimgrep repeats a line once per match; keep one hit per (path, line).
#[derive(Default)]
struct HitCollector {
    seen: std::collections::HashSet<(String, u32)>,
    hits: Vec<SearchHit>,
}

impl HitCollector {
    fn push(&mut self, line: &str) {
        if let Some(h) = parse_vimgrep(line)
            && self.seen.insert((h.path.clone(), h.line))
        {
            self.hits.push(h);
        }
    }
    fn full(&self) -> bool {
        self.hits.len() >= MAX_HITS
    }
}

/// Parse one `--vimgrep` line: `path:line:col:text`. Colons can appear in the path
/// and the matched text, so try each colon triple from the left and take the first
/// whose line/column fields are numbers.
fn parse_vimgrep(line: &str) -> Option<SearchHit> {
    let colons: Vec<usize> = line.char_indices().filter(|(_, c)| *c == ':').map(|(i, _)| i).collect();
    for w in colons.windows(3) {
        let (i, j, k) = (w[0], w[1], w[2]);
        let (Ok(l), Ok(_c)) = (line[i + 1..j].parse::<u32>(), line[j + 1..k].parse::<u32>()) else { continue };
        // searching "." makes rg prefix paths with "./"; tree entries don't have it
        let path = line[..i].strip_prefix("./").unwrap_or(&line[..i]);
        return Some(SearchHit { path: path.to_string(), line: l, text: line[k + 1..].to_string() });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_vimgrep_lines() {
        let h = parse_vimgrep("src/main.rs:42:17:fn main() {").unwrap();
        assert_eq!((h.path.as_str(), h.line, h.text.as_str()), ("src/main.rs", 42, "fn main() {"));
        // colons inside the matched text stay put
        let h = parse_vimgrep("a:b/c.rs:7:3:let x = 1:2;").unwrap();
        assert_eq!((h.path.as_str(), h.line, h.text.as_str()), ("a:b/c.rs", 7, "let x = 1:2;"));
        assert!(parse_vimgrep("garbage").is_none());
    }

    #[test]
    fn collector_dedups_per_path_line_and_caps() {
        let mut c = HitCollector::default();
        // three matches on the same line → one hit
        c.push("a.rs:1:5:foo foo foo");
        c.push("a.rs:1:20:foo");
        c.push("a.rs:1:30:foo");
        // same line in another file, and another line in the first file
        c.push("b.rs:1:1:foo");
        c.push("a.rs:2:1:foo");
        assert_eq!(c.hits.len(), 3);
        assert!(!c.full());

        let mut c = HitCollector::default();
        for i in 0..MAX_HITS {
            c.push(&format!("f.rs:{i}:1:foo"));
        }
        assert!(c.full());
        assert_eq!(c.hits.len(), MAX_HITS);
        // duplicates must not count towards the cap
        c.push("f.rs:0:1:foo");
        assert_eq!(c.hits.len(), MAX_HITS);
    }

    #[test]
    fn run_finds_hits_and_treats_no_match_as_success() {
        // skip when ripgrep isn't installed
        if Command::new("rg").arg("--version").output().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("git-review-search-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "one\nTWO\nthree\n").unwrap();
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub").join("b.txt"), "nothing two here\n").unwrap();

        // case-insensitive fixed-string match, including a hit in a subdirectory
        let (err, hits) = run(&dir, "two");
        assert_eq!(err, None);
        let mut got: Vec<(&str, u32)> = hits.iter().map(|h| (h.path.as_str(), h.line)).collect();
        got.sort();
        assert_eq!(got, vec![("a.txt", 2), ("sub/b.txt", 1)]);

        // no matches: not an error, just empty
        let (err, hits) = run(&dir, "zzz-no-such-string");
        assert_eq!(err, None);
        assert!(hits.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}