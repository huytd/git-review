// Git plumbing: base/merge-base detection, the changed-file list, per-commit file
// lists, raw content lookups, and the persisted "viewed" marks. Mirrors src/git.rs
// of the TUI so both tools share .git/git-review/viewed.json.

import { execFile } from "node:child_process";
import * as fs from "node:fs";
import * as fsp from "node:fs/promises";
import * as path from "node:path";
import { promisify } from "node:util";

const execFileAsync = promisify(execFile);
const MAX_BUFFER = 64 * 1024 * 1024;
export const MAX_UNTRACKED_BYTES = 5_000_000;

export type FileStatus = "M" | "A" | "D" | "R" | "C" | "U";

export interface FileEntry {
  /** Repo-relative display path. */
  path: string;
  /** Pre-rename path for renames/copies. */
  oldPath?: string;
  status: FileStatus;
  added: number;
  deleted: number;
  binary: boolean;
}

export interface CommitInfo {
  sha: string;
  short: string;
  subject: string;
  author: string;
  isMerge: boolean;
}

export class GitError extends Error {}

/** The empty tree — used as merge base when HEAD is unborn (repo with no commits). */
const EMPTY_TREE = "4b825dc642cb6eb9a060e54d8bf64effa6e9c164a";

export async function git(cwd: string, args: string[]): Promise<Buffer> {
  try {
    const { stdout } = await execFileAsync(
      "git",
      ["-c", "core.quotepath=false", ...args],
      { cwd, maxBuffer: MAX_BUFFER },
    );
    return Buffer.isBuffer(stdout) ? stdout : Buffer.from(stdout);
  } catch (e: any) {
    const msg = (e.stderr?.toString() || e.message || "").trim();
    throw new GitError(msg || `git ${args[0]} failed`);
  }
}

async function gitStr(cwd: string, args: string[]): Promise<string> {
  return (await git(cwd, args)).toString("utf8").trim();
}

async function refExists(cwd: string, ref: string): Promise<boolean> {
  try {
    await execFileAsync(
      "git",
      ["rev-parse", "--verify", "--quiet", `${ref}^{commit}`],
      { cwd },
    );
    return true;
  } catch {
    return false;
  }
}

function splitZ(buf: Buffer): string[] {
  return buf.toString("utf8").split("\0");
}

export class Repo {
  readonly top: string;
  readonly gitDir: string;
  base = "";
  branch = "";
  mb = "";
  dirty = false;
  headUnborn = false;
  entries: FileEntry[] = [];
  /** Cached blob contents keyed by "<sha>:<path>" or "base:<path>". */
  private contentCache = new Map<string, Uint8Array>();
  private commitCache = new Map<string, CommitInfo[]>();

  private constructor(top: string, gitDir: string) {
    this.top = top;
    this.gitDir = gitDir;
  }

  static async open(startDir: string): Promise<Repo> {
    let top: string;
    try {
      top = (await gitStr(startDir, ["rev-parse", "--show-toplevel"])).trim();
    } catch {
      throw new GitError("not inside a git repository");
    }
    const gitDir = (await gitStr(top, ["rev-parse", "--absolute-git-dir"])).trim();
    return new Repo(top, gitDir);
  }

  /** Cheap freshness probe for the polling loop. Never throws on unborn HEAD. */
  async fingerprint(baseArg: string): Promise<string> {
    const head = await gitStr(this.top, ["rev-parse", "--verify", "--quiet", "HEAD"]).catch(() => "");
    const base = await gitStr(this.top, ["rev-parse", "--verify", "--quiet", baseArg]).catch(() => "");
    const status = await git(this.top, ["status", "--porcelain", "-uall"]);
    return `${head}\n${base}\n${status.length}:${status.toString("utf8").slice(0, 512)}`;
  }

  async refresh(baseArg: string): Promise<void> {
    this.contentCache.clear();
    this.commitCache.clear();
    this.base = baseArg.trim() ? baseArg.trim() : await this.detectBase();
    if (!(await refExists(this.top, this.base))) {
      throw new GitError(`base ref '${this.base}' not found`);
    }
    // symbolic-ref works on unborn HEAD, rev-parse --abbrev-ref does not.
    this.branch = (await gitStr(this.top, ["symbolic-ref", "--short", "HEAD"])).trim();
    this.headUnborn = !(await refExists(this.top, "HEAD"));
    this.mb = this.headUnborn
      ? EMPTY_TREE
      : (await gitStr(this.top, ["merge-base", this.base, "HEAD"])).trim();
    const status = await git(this.top, ["status", "--porcelain", "-uall"]);
    this.dirty = status.length > 0;
    this.entries = await this.loadEntries();
  }

  private async detectBase(): Promise<string> {
    for (const r of ["master", "main", "origin/master", "origin/main", "origin/HEAD"]) {
      if (await refExists(this.top, r)) return r;
    }
    throw new GitError("couldn't find master/main — set gitReview.base explicitly");
  }

  private async loadEntries(): Promise<FileEntry[]> {
    if (this.headUnborn) return this.loadUnbornEntries();
    const entries: FileEntry[] = [];
    const index = new Map<string, number>();
    const diffArgs = ["diff", "--no-ext-diff", "--no-color", "--no-relative", "-M"];

    const out = await git(this.top, [...diffArgs, "--name-status", "-z", this.mb]);
    const toks = splitZ(out);
    let i = 0;
    while (i + 1 < toks.length && toks[i] !== "") {
      const st = toks[i][0] as FileStatus;
      if ((st === "R" || st === "C") && i + 2 < toks.length) {
        const e: FileEntry = { path: toks[i + 2], oldPath: toks[i + 1], status: st, added: 0, deleted: 0, binary: false };
        index.set(e.path, entries.length);
        entries.push(e);
        i += 3;
      } else {
        const e: FileEntry = { path: toks[i + 1], status: st, added: 0, deleted: 0, binary: false };
        index.set(e.path, entries.length);
        entries.push(e);
        i += 2;
      }
    }

    const numstat = await git(this.top, [...diffArgs, "--numstat", "-z", this.mb]);
    const ntoks = splitZ(numstat);
    i = 0;
    while (i < ntoks.length && ntoks[i] !== "") {
      const parts = ntoks[i].split("\t");
      const [a, d] = parts;
      let p = parts[2] ?? "";
      if (p === "") {
        // rename: "a\td\t" then old, new as separate NUL tokens
        p = ntoks[i + 2] ?? "";
        i += 3;
      } else {
        i += 1;
      }
      const k = index.get(p);
      if (k !== undefined) {
        const e = entries[k];
        e.binary = a === "-";
        e.added = Number.parseInt(a, 10) || 0;
        e.deleted = Number.parseInt(d, 10) || 0;
      }
    }

    const others = await git(this.top, ["ls-files", "--others", "--exclude-standard", "-z"]);
    for (const p of splitZ(others)) {
      if (p === "") continue;
      const fp = path.join(this.top, p);
      let st: fs.Stats;
      try {
        st = await fsp.stat(fp);
      } catch {
        continue;
      }
      if (!st.isFile()) continue;
      const e: FileEntry = { path: p, status: "U", added: 0, deleted: 0, binary: false };
      if (st.size > MAX_UNTRACKED_BYTES) {
        e.binary = true;
      } else {
        const data = await fsp.readFile(fp);
        const probe = data.subarray(0, Math.min(data.length, 8000));
        if (probe.includes(0)) {
          e.binary = true;
        } else {
          let nl = 0;
          for (const b of data) if (b === 10) nl++;
          e.added = nl + (data.length > 0 && data[data.length - 1] !== 10 ? 1 : 0);
        }
      }
      entries.push(e);
    }
    return entries;
  }

  /** Fresh repo with no commits yet: everything in the tree is an addition. */
  private async loadUnbornEntries(): Promise<FileEntry[]> {
    const seen = new Set<string>();
    const entries: FileEntry[] = [];
    const lists = [
      await git(this.top, ["ls-files", "-z"]),
      await git(this.top, ["ls-files", "--others", "--exclude-standard", "-z"]),
    ];
    for (const out of lists) {
      for (const p of splitZ(out)) {
        if (p === "" || seen.has(p)) continue;
        seen.add(p);
        const info = await this.scanFile(p);
        if (info) entries.push({ path: p, status: "A", ...info });
      }
    }
    return entries;
  }

  /** { added, binary } for a working-tree file, or null if unreadable. */
  private async scanFile(relPath: string): Promise<{ added: number; deleted: number; binary: boolean } | null> {
    let st: fs.Stats;
    try {
      st = await fsp.stat(path.join(this.top, relPath));
    } catch {
      return null;
    }
    if (!st.isFile()) return null;
    if (st.size > MAX_UNTRACKED_BYTES) return { added: 0, deleted: 0, binary: true };
    const data = await fsp.readFile(path.join(this.top, relPath));
    const probe = data.subarray(0, Math.min(data.length, 8000));
    if (probe.includes(0)) return { added: 0, deleted: 0, binary: true };
    let nl = 0;
    for (const b of data) if (b === 10) nl++;
    return { added: nl + (data.length > 0 && data[data.length - 1] !== 10 ? 1 : 0), deleted: 0, binary: false };
  }

  async commits(base?: string): Promise<CommitInfo[]> {
    if (this.headUnborn) return [];
    const mb = base ?? this.mb;
    const cached = this.commitCache.get(mb);
    if (cached) return cached;
    const out = await git(this.top, [
      "log", "--no-color", "--format=%x1e%H%x1f%h%x1f%P%x1f%s%x1f%an", `${mb}..HEAD`,
    ]);
    const commits: CommitInfo[] = [];
    for (const rec of out.toString("utf8").split("\x1e")) {
      if (!rec.trim()) continue;
      const [sha, short, parents, subject, author] = rec.split("\x1f");
      commits.push({
        sha,
        short,
        subject: subject ?? "",
        author: author ?? "",
        isMerge: (parents ?? "").split(" ").filter(Boolean).length > 1,
      });
    }
    this.commitCache.set(mb, commits);
    return commits;
  }

  /** Files changed in one commit (vs its first parent; root commits vs the empty tree). */
  async commitFiles(sha: string): Promise<FileEntry[]> {
    const showArgs = ["show", "--format=", "--no-color", "--no-ext-diff", "--first-parent", "-M"];
    const out = await git(this.top, [...showArgs, "--name-status", "-z", sha]);
    const entries: FileEntry[] = [];
    const toks = splitZ(out);
    let i = 0;
    while (i + 1 < toks.length && toks[i] !== "") {
      const st = toks[i][0] as FileStatus;
      if ((st === "R" || st === "C") && i + 2 < toks.length) {
        entries.push({ path: toks[i + 2], oldPath: toks[i + 1], status: st, added: 0, deleted: 0, binary: false });
        i += 3;
      } else {
        entries.push({ path: toks[i + 1], status: st, added: 0, deleted: 0, binary: false });
        i += 2;
      }
    }
    const numstat = await git(this.top, [...showArgs, "--numstat", "-z", sha]);
    const ntoks = splitZ(numstat);
    i = 0;
    while (i < ntoks.length && ntoks[i] !== "") {
      const parts = ntoks[i].split("\t");
      let p = parts[2] ?? "";
      if (p === "") {
        // rename: "a\td\t" then old, new as separate NUL tokens
        p = ntoks[i + 2] ?? "";
        i += 3;
      } else {
        i += 1;
      }
      const e = entries.find((x) => x.path === p);
      if (e) {
        e.binary = parts[0] === "-";
        e.added = Number.parseInt(parts[0], 10) || 0;
        e.deleted = Number.parseInt(parts[1], 10) || 0;
      }
    }
    return entries;
  }

  /**
   * Content of a path at a revision (or the merge base via key "base").
   * Missing paths (added / untracked files) resolve to empty content.
   */
  async revContent(rev: "base" | string, relPath: string): Promise<Uint8Array> {
    const key = `${rev === "base" ? this.mb : rev}:${relPath}`;
    const hit = this.contentCache.get(key);
    if (hit) return hit;
    const ref = rev === "base" ? this.mb : rev;
    try {
      const data = await git(this.top, ["show", `${ref}:${relPath}`]);
      this.contentCache.set(key, new Uint8Array(data));
      return new Uint8Array(data);
    } catch {
      const empty = new Uint8Array(0);
      this.contentCache.set(key, empty);
      return empty;
    }
  }

  /** First parent of a commit, or null for root commits. */
  async parentOf(sha: string): Promise<string | null> {
    try {
      const out = await gitStr(this.top, ["rev-list", "--parents", "-n", "1", sha]);
      const parts = out.split(" ");
      return parts.length > 1 ? parts[1] : null;
    } catch {
      return null;
    }
  }

  fileUri(relPath: string): string {
    return path.join(this.top, relPath);
  }

  async fileExists(relPath: string): Promise<boolean> {
    try {
      return (await fsp.stat(path.join(this.top, relPath))).isFile();
    } catch {
      return false;
    }
  }

  // ── viewed marks: .git/git-review/viewed.json → { branch: { path: stamp } } ──
  // Same format as the TUI: "<status>:<size>:<mtime-nanos>", stamped against the
  // working-tree file so marks lapse when the file changes again.

  private viewedFile(): string {
    return path.join(this.gitDir, "git-review", "viewed.json");
  }

  async stamp(e: FileEntry): Promise<string> {
    try {
      const st = await fsp.stat(path.join(this.top, e.path), { bigint: true });
      const mtimeNs = (st as any).mtimeNs as bigint | undefined;
      const ns = mtimeNs !== undefined ? mtimeNs.toString() : String(BigInt(Math.round(Number(st.mtimeMs))) * 1_000_000n);
      return `${e.status}:${st.size}:${ns}`;
    } catch {
      return `${e.status}:gone`;
    }
  }

  private readViewedFile(): Record<string, Record<string, string>> {
    try {
      const text = fs.readFileSync(this.viewedFile(), "utf8");
      const v = JSON.parse(text);
      return v && typeof v === "object" ? v : {};
    } catch {
      return {};
    }
  }

  loadViewed(): Map<string, string> {
    const all = this.readViewedFile();
    const b = all[this.branch];
    const m = new Map<string, string>();
    if (b && typeof b === "object") {
      for (const [k, v] of Object.entries(b)) if (typeof v === "string") m.set(k, v);
    }
    return m;
  }

  saveViewed(viewed: Map<string, string>): void {
    const all = this.readViewedFile();
    all[this.branch] = Object.fromEntries(viewed);
    const f = this.viewedFile();
    try {
      fs.mkdirSync(path.dirname(f), { recursive: true });
      fs.writeFileSync(f, JSON.stringify(all, null, 2));
    } catch {
      // best effort, same as the TUI
    }
  }
}

export function statusLabel(st: FileStatus): string {
  switch (st) {
    case "M": return "modified";
    case "A": return "added";
    case "D": return "deleted";
    case "R": return "renamed";
    case "C": return "copied";
    case "U": return "untracked";
  }
}