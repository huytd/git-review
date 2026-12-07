// Virtual filesystem + diff-editor plumbing. The "gitreview" scheme serves the
// base-side (and commit-side) content of files to VS Code's native diff editor,
// which does word/char-level diffing for free.

import * as vscode from "vscode";
import { Repo } from "./git";

export const SCHEME = "gitreview";

/**
 * gitreview:base/<relPath>       → merge-base content (empty when the path is new)
 * gitreview:gone/<relPath>       → empty content (for files deleted in the working tree)
 * gitreview:rev/<sha>/<relPath>  → content of relPath at sha
 */
export function reviewUri(kind: "base" | "gone", relPath: string): vscode.Uri;
export function reviewUri(kind: "rev", sha: string, relPath: string): vscode.Uri;
export function reviewUri(kind: "base" | "gone" | "rev", ...rest: string[]): vscode.Uri {
  const enc = (s: string) => s.split("/").map(encodeURIComponent).join("/");
  const p = kind === "rev" ? `/${rest[0]}/${enc(rest[1])}` : `/${enc(rest[0])}`;
  return vscode.Uri.from({ scheme: SCHEME, authority: kind, path: p });
}

function decodeRelPath(uri: vscode.Uri): string {
  const segs = uri.path.split("/").filter((s) => s !== "");
  return segs.map(decodeURIComponent).join("/");
}

export class GitReviewFileSystem implements vscode.FileSystemProvider {
  private _onDidChange = new vscode.EventEmitter<vscode.FileChangeEvent[]>();
  readonly onDidChangeFile = this._onDidChange.event;
  private repo: Repo | null = null;

  setRepo(repo: Repo | null): void {
    this.repo = repo;
    this._onDidChange.fire([]); // invalidate cached virtual documents
  }

  private async content(uri: vscode.Uri): Promise<Uint8Array> {
    if (!this.repo) throw vscode.FileSystemError.FileNotFound(uri);
    const kind = uri.authority;
    const rel = decodeRelPath(uri);
    switch (kind) {
      case "base":
        return this.repo.revContent("base", rel);
      case "gone":
        return new Uint8Array(0);
      case "rev": {
        const segs = uri.path.split("/").filter((s) => s !== "");
        const sha = segs[0];
        const p = segs.slice(1).map(decodeURIComponent).join("/");
        return this.repo.revContent(sha, p);
      }
      default:
        throw vscode.FileSystemError.FileNotFound(uri);
    }
  }

  watch(): vscode.Disposable {
    return new vscode.Disposable(() => {});
  }

  stat(uri: vscode.Uri): vscode.FileStat {
    // Size only feeds display; exact numbers don't matter for read-only diffs.
    return { type: vscode.FileType.File, ctime: 0, mtime: 0, size: 0 };
  }

  readDirectory(): [string, vscode.FileType][] {
    return [];
  }

  createDirectory(): void {
    throw vscode.FileSystemError.NoPermissions();
  }

  async readFile(uri: vscode.Uri): Promise<Uint8Array> {
    return this.content(uri);
  }

  writeFile(): void {
    throw vscode.FileSystemError.NoPermissions();
  }

  delete(): void {
    throw vscode.FileSystemError.NoPermissions();
  }

  rename(): void {
    throw vscode.FileSystemError.NoPermissions();
  }
}

/**
 * Reuse the editor the user is already in: open in the active editor's column
 * as a preview tab, so reviewing the next file replaces this diff instead of
 * stacking new tabs or creating split views.
 */
async function openDiffUnified(left: vscode.Uri, right: vscode.Uri, title: string): Promise<void> {
  // Find a diff tab we opened earlier (either side on the gitreview scheme),
  // close it, and reuse its column — so reviewing the next file replaces the
  // current diff instead of opening a new split.
  let column: vscode.ViewColumn | undefined;
  outer: for (const group of vscode.window.tabGroups.all) {
    for (const tab of group.tabs) {
      const input = tab.input;
      if (input instanceof vscode.TabInputTextDiff) {
        if (input.original.scheme === SCHEME || input.modified.scheme === SCHEME) {
          column = group.viewColumn;
          await vscode.window.tabGroups.close(tab);
          break outer;
        }
      }
    }
  }
  if (column === undefined) {
    column = vscode.window.activeTextEditor?.viewColumn ?? vscode.ViewColumn.Active;
  }
  await vscode.commands.executeCommand("vscode.diff", left, right, title, {
    viewColumn: column,
    preview: true,
  });
}

/** Diff a branch-changeset file: merge-base content ⇄ working tree file. */
export async function openChangeDiff(repo: Repo, relPath: string): Promise<void> {
  const left = reviewUri("base", relPath);
  const fsPath = repo.fileUri(relPath);
  const exists = await repo.fileExists(relPath);
  const right = exists ? vscode.Uri.file(fsPath) : reviewUri("gone", relPath);
  const name = relPath.split("/").pop() ?? relPath;
  await openDiffUnified(left, right, `${name} (${repo.branch} ⇄ ${repo.base})`);
}

/** Diff a file within one commit: parent ⇄ commit. */
export async function openCommitDiff(repo: Repo, sha: string, short: string, relPath: string, oldPath?: string): Promise<void> {
  const leftPath = oldPath ?? relPath;
  const parent = await repo.parentOf(sha);
  const left = parent ? reviewUri("rev", parent, leftPath) : reviewUri("gone", leftPath);
  const right = reviewUri("rev", sha, relPath);
  const name = relPath.split("/").pop() ?? relPath;
  await openDiffUnified(left, right, `${name} (${short}^ ⇄ ${short})`);
}