//! Git plumbing: base/merge-base detection, the changed-file list, raw per-file diffs,
//! and the persisted "viewed" marks.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::UNIX_EPOCH;

pub const MAX_UNTRACKED_BYTES: u64 = 5_000_000;

#[derive(Debug)]
pub struct GitError(pub String);

impl fmt::Display for GitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

pub type Result<T> = std::result::Result<T, GitError>;

pub fn git<I, S>(cwd: &Path, args: I) -> Result<Vec<u8>>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let out = Command::new("git")
        .args(["-c", "core.quotepath=false"])
        .args(args)
        .current_dir(cwd)
        .output()
        .map_err(|e| GitError(format!("couldn't run git: {e}")))?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(GitError(if msg.is_empty() { format!("git exited with {}", out.status) } else { msg }));
    }
    Ok(out.stdout)
}

fn git_str(cwd: &Path, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8_lossy(&git(cwd, args)?).trim().to_string())
}

fn ref_exists(cwd: &Path, r: &str) -> bool {
    Command::new("git")
        .args(["rev-parse", "--verify", "--quiet", &format!("{r}^{{commit}}")])
        .current_dir(cwd)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(unix)]
fn os(b: &[u8]) -> OsString {
    use std::os::unix::ffi::OsStrExt;
    OsStr::from_bytes(b).to_os_string()
}

#[cfg(not(unix))]
fn os(b: &[u8]) -> OsString {
    String::from_utf8_lossy(b).into_owned().into()
}

#[derive(Clone, Debug)]
pub struct FileEntry {
    /// Display path (lossy UTF-8).
    pub path: String,
    /// Exact path for passing back to git / the filesystem.
    pub raw: OsString,
    pub old_path: Option<String>,
    pub old_raw: Option<OsString>,
    /// A M D R C T, or U for untracked.
    pub status: char,
    pub added: usize,
    pub deleted: usize,
    pub binary: bool,
    /// True for files opened outside the changeset (repo search hits on unchanged files).
    pub plain: bool,
}

impl FileEntry {
    fn new(raw: &[u8], status: char) -> Self {
        FileEntry {
            path: String::from_utf8_lossy(raw).into_owned(),
            raw: os(raw),
            old_path: None,
            old_raw: None,
            status,
            added: 0,
            deleted: 0,
            binary: false,
            plain: false,
        }
    }

    pub fn untracked(&self) -> bool {
        self.status == 'U'
    }

    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
}

pub struct Repo {
    pub top: PathBuf,
    git_dir: PathBuf,
    base_arg: Option<String>,
    pub base: String,
    pub branch: String,
    pub mb: String,
    pub dirty: bool,
    pub entries: Vec<FileEntry>,
    /// Bumped on every refresh so in-flight background loads can be discarded.
    pub generation: u64,
}

pub const DIFF_ARGS: [&str; 5] = ["diff", "--no-ext-diff", "--no-color", "--no-relative", "-M"];

impl Repo {
    pub fn open(base: Option<String>) -> Result<Repo> {
        let cwd = std::env::current_dir().map_err(|e| GitError(e.to_string()))?;
        let top = git_str(&cwd, &["rev-parse", "--show-toplevel"])
            .map_err(|_| GitError("not inside a git repository".into()))?;
        let top = PathBuf::from(top);
        let git_dir = PathBuf::from(git_str(&top, &["rev-parse", "--absolute-git-dir"])?);
        let mut repo = Repo {
            top,
            git_dir,
            base_arg: base,
            base: String::new(),
            branch: String::new(),
            mb: String::new(),
            dirty: false,
            entries: vec![],
            generation: 0,
        };
        repo.refresh()?;
        Ok(repo)
    }

    pub fn refresh(&mut self) -> Result<()> {
        self.generation += 1;
        self.base = match &self.base_arg {
            Some(b) => b.clone(),
            None => self.detect_base()?,
        };
        if !ref_exists(&self.top, &self.base) {
            return Err(GitError(format!("base ref '{}' not found", self.base)));
        }
        self.branch = git_str(&self.top, &["rev-parse", "--abbrev-ref", "HEAD"])?;
        self.mb = git_str(&self.top, &["merge-base", &self.base, "HEAD"])?;
        self.dirty = !git(&self.top, ["status", "--porcelain", "-uall"])?.is_empty();
        self.entries = self.load_entries()?;
        Ok(())
    }

    fn detect_base(&self) -> Result<String> {
        for r in ["master", "main", "origin/master", "origin/main", "origin/HEAD"] {
            if ref_exists(&self.top, r) {
                return Ok(r.to_string());
            }
        }
        Err(GitError("couldn't find master/main — pass the base ref explicitly".into()))
    }

    fn load_entries(&self) -> Result<Vec<FileEntry>> {
        let mut entries: Vec<FileEntry> = vec![];
        let mut index: HashMap<Vec<u8>, usize> = HashMap::new();

        let out = git(&self.top, DIFF_ARGS.iter().copied().chain(["--name-status", "-z", &self.mb]))?;
        let toks: Vec<&[u8]> = out.split(|&c| c == 0).collect();
        let mut i = 0;
        while i + 1 < toks.len() && !toks[i].is_empty() {
            let st = toks[i][0] as char;
            if (st == 'R' || st == 'C') && i + 2 < toks.len() {
                let mut e = FileEntry::new(toks[i + 2], st);
                e.old_path = Some(String::from_utf8_lossy(toks[i + 1]).into_owned());
                e.old_raw = Some(os(toks[i + 1]));
                index.insert(toks[i + 2].to_vec(), entries.len());
                entries.push(e);
                i += 3;
            } else {
                index.insert(toks[i + 1].to_vec(), entries.len());
                entries.push(FileEntry::new(toks[i + 1], st));
                i += 2;
            }
        }

        let out = git(&self.top, DIFF_ARGS.iter().copied().chain(["--numstat", "-z", &self.mb]))?;
        let toks: Vec<&[u8]> = out.split(|&c| c == 0).collect();
        let mut i = 0;
        while i < toks.len() && !toks[i].is_empty() {
            let mut parts = toks[i].splitn(3, |&c| c == b'\t');
            let (a, d, p) = (parts.next().unwrap_or(b"0"), parts.next().unwrap_or(b"0"), parts.next().unwrap_or(b""));
            let path = if p.is_empty() {
                // rename: "a\td\t" then old, new
                let p = toks.get(i + 2).copied().unwrap_or(b"");
                i += 3;
                p
            } else {
                i += 1;
                p
            };
            if let Some(&k) = index.get(path) {
                let e = &mut entries[k];
                e.binary = a == b"-";
                e.added = std::str::from_utf8(a).ok().and_then(|s| s.parse().ok()).unwrap_or(0);
                e.deleted = std::str::from_utf8(d).ok().and_then(|s| s.parse().ok()).unwrap_or(0);
            }
        }

        let out = git(&self.top, ["ls-files", "--others", "--exclude-standard", "-z"])?;
        for raw in out.split(|&c| c == 0).filter(|p| !p.is_empty()) {
            let mut e = FileEntry::new(raw, 'U');
            let fp = self.top.join(&e.raw);
            let Ok(meta) = fs::metadata(&fp) else { continue };
            if !meta.is_file() {
                continue;
            }
            if meta.len() > MAX_UNTRACKED_BYTES {
                e.binary = true;
            } else if let Ok(data) = fs::read(&fp) {
                e.binary = data[..data.len().min(8000)].contains(&0);
                if !e.binary {
                    let nl = data.iter().filter(|&&c| c == b'\n').count();
                    e.added = nl + usize::from(!data.is_empty() && !data.ends_with(b"\n"));
                }
            } else {
                continue;
            }
            entries.push(e);
        }
        Ok(entries)
    }

    // ── viewed marks: .git/git-review/viewed.json → { branch: { path: stamp } } ──
    fn viewed_file(&self) -> PathBuf {
        self.git_dir.join("git-review").join("viewed.json")
    }

    /// Changes whenever the file changes, so a viewed mark lapses after new edits.
    pub fn stamp(&self, e: &FileEntry) -> String {
        match fs::metadata(self.top.join(&e.raw)) {
            Ok(m) => {
                let mtime = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
                format!("{}:{}:{}", e.status, m.len(), mtime)
            }
            Err(_) => format!("{}:gone", e.status),
        }
    }

    pub fn load_viewed(&self) -> HashMap<String, String> {
        let Ok(text) = fs::read_to_string(self.viewed_file()) else { return HashMap::new() };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { return HashMap::new() };
        v.get(&self.branch)
            .and_then(|b| b.as_object())
            .map(|m| m.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect())
            .unwrap_or_default()
    }

    pub fn save_viewed(&self, viewed: &HashMap<String, String>) {
        let f = self.viewed_file();
        let mut all = fs::read_to_string(&f)
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .filter(|v| v.is_object())
            .unwrap_or_else(|| serde_json::json!({}));
        all[&self.branch] = serde_json::to_value(viewed).unwrap_or_default();
        if let Some(dir) = f.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let _ = fs::write(&f, serde_json::to_string_pretty(&all).unwrap_or_default());
    }
}
