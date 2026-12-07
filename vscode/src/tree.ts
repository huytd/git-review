// Tree views: "Branch Changes" (merge-base ⇄ working tree) and "Branch Commits"
// (commits on the branch, each expandable to its changed files). Files are
// grouped into a collapsible folder tree, like the TUI's file tree.

import * as vscode from "vscode";
import { CommitInfo, FileEntry, Repo, statusLabel } from "./git";

export type ChangeNode =
  | { kind: "error"; message: string }
  | { kind: "info"; message: string }
  | { kind: "dir"; path: string; info: DirInfo }
  | { kind: "file"; entry: FileEntry }
  | { kind: "commit"; commit: CommitInfo }
  | { kind: "commitDir"; commit: CommitInfo; path: string; info: DirInfo }
  | { kind: "commitFile"; commit: CommitInfo; entry: FileEntry };

/** A folder in the tree, with entries of every descendant folded into its counts. */
export interface DirInfo {
  children: Map<string, DirInfo>;
  files: FileEntry[];
  added: number;
  deleted: number;
  count: number;
}

export function buildTree(entries: FileEntry[]): DirInfo {
  interface Raw {
    sub: Map<string, Raw>;
    files: FileEntry[];
  }
  const root: Raw = { sub: new Map(), files: [] };
  for (const e of entries) {
    const segs = e.path.split("/");
    let cur = root;
    for (const s of segs.slice(0, -1)) {
      let next = cur.sub.get(s);
      if (!next) {
        next = { sub: new Map(), files: [] };
        cur.sub.set(s, next);
      }
      cur = next;
    }
    cur.files.push(e);
  }
  const finalize = (raw: Raw): DirInfo => {
    const children = new Map<string, DirInfo>();
    for (const [name, r] of raw.sub) children.set(name, finalize(r));
    let added = 0;
    let deleted = 0;
    let count = 0;
    for (const f of raw.files) {
      added += f.added;
      deleted += f.deleted;
      count++;
    }
    for (const info of children.values()) {
      added += info.added;
      deleted += info.deleted;
      count += info.count;
    }
    return { children, files: raw.files, added, deleted, count };
  };
  return finalize(root);
}

const STATUS_COLORS: Record<string, string> = {
  M: "gitDecoration.modifiedResourceForeground",
  A: "gitDecoration.addedResourceForeground",
  D: "gitDecoration.deletedResourceForeground",
  R: "gitDecoration.renamedResourceForeground",
  C: "gitDecoration.renamedResourceForeground",
  U: "gitDecoration.untrackedResourceForeground",
};

// Bare codicon ids — ThemeIcon takes the id, not the $(...) label form.
const STATUS_ICONS: Record<string, string> = {
  M: "file",
  A: "diff-added",
  D: "diff-removed",
  R: "git-pull",
  C: "copy",
  U: "new-file",
};

function fileTreeItem(e: FileEntry, viewed: boolean, extraDesc?: string): vscode.TreeItem {
  const isDir = e.path.includes("/");
  const name = isDir ? (e.path.split("/").pop() ?? e.path) : e.path;
  const dir = isDir ? e.path.split("/").slice(0, -1).join("/") : "";
  let desc = dir;
  if (extraDesc) desc = desc ? `${desc} · ${extraDesc}` : extraDesc;
  if (!e.binary && (e.added > 0 || e.deleted > 0)) {
    desc = desc ? `${desc} · +${e.added} −${e.deleted}` : `+${e.added} −${e.deleted}`;
  } else if (e.binary) {
    desc = desc ? `${desc} · binary` : "binary";
  }
  const item = new vscode.TreeItem(name, vscode.TreeItemCollapsibleState.None);
  item.description = desc + (viewed ? " ✓" : "");
  item.tooltip = new vscode.MarkdownString(
    `\`${e.path}\`\n\n${statusLabel(e.status)}${e.oldPath ? ` (from \`${e.oldPath}\`)` : ""}` +
      (e.binary ? " · binary" : ` · +${e.added} −${e.deleted}`) +
      (viewed ? "\n\n✓ viewed" : ""),
  );
  item.iconPath = new vscode.ThemeIcon(STATUS_ICONS[e.status] ?? "file", new vscode.ThemeColor(STATUS_COLORS[e.status] ?? ""));
  item.contextValue = viewed ? "gitReview.file.viewed" : "gitReview.file";
  item.command = { command: "git-review.openDiff", title: "Open Diff vs Base", arguments: [e.path] };
  return item;
}

function dirTreeItem(path: string, info: DirInfo, state = vscode.TreeItemCollapsibleState.Collapsed): vscode.TreeItem {
  const name = path === "" ? "root" : (path.split("/").pop() ?? path);
  const item = new vscode.TreeItem(name, state);
  item.description = `${info.count} ${info.count === 1 ? "file" : "files"} · +${info.added} −${info.deleted}`;
  item.tooltip = new vscode.MarkdownString(
    `\`${path === "" ? "" : path + "/"}\`\n\n${info.count} changed ${info.count === 1 ? "file" : "files"} · +${info.added} −${info.deleted}`,
  );
  item.iconPath = new vscode.ThemeIcon("folder");
  item.contextValue = "gitReview.dir";
  return item;
}

/** Children of a folder: subfolders first (alphabetical), then files. */
function dirChildren(info: DirInfo): string[] {
  const dirs = [...info.children.keys()].sort((a, b) => a.localeCompare(b));
  const files = info.files.map((e) => e.path.split("/").pop() ?? e.path).sort((a, b) => a.localeCompare(b));
  return [...dirs, ...files];
}

export class ChangesProvider implements vscode.TreeDataProvider<ChangeNode> {
  private _onDidChangeTreeData = new vscode.EventEmitter<ChangeNode | void>();
  readonly onDidChangeTreeData = this._onDidChangeTreeData.event;

  repo: Repo | null = null;
  viewed = new Map<string, string>();
  error = "";
  loading = true;
  private root: DirInfo = { children: new Map(), files: [], added: 0, deleted: 0, count: 0 };

  refresh(): void {
    this.root = this.repo ? buildTree(this.repo.entries) : { children: new Map(), files: [], added: 0, deleted: 0, count: 0 };
    this._onDidChangeTreeData.fire();
  }

  isViewed(e: FileEntry): boolean {
    const v = this.viewed.get(e.path);
    return v !== undefined && v === this.viewedStamp.get(e.path);
  }

  /** path → expected stamp for the current working-tree state. */
  viewedStamp = new Map<string, string>();

  async setViewed(relPath: string, viewed: boolean): Promise<void> {
    if (!this.repo) return;
    const e = this.repo.entries.find((x) => x.path === relPath);
    if (!e) return;
    const stamp = await this.repo.stamp(e);
    if (viewed) this.viewed.set(relPath, stamp);
    else this.viewed.delete(relPath);
    this.repo.saveViewed(this.viewed);
    this.refresh();
  }

  /** Rebuild the path→stamp table and drop lapsed marks (file changed since). */
  async syncViewed(): Promise<void> {
    if (!this.repo) return;
    this.viewedStamp.clear();
    for (const e of this.repo.entries) {
      this.viewedStamp.set(e.path, await this.repo.stamp(e));
    }
    for (const [p, stamp] of this.viewed) {
      if (this.viewedStamp.get(p) !== stamp) this.viewed.delete(p);
    }
  }

  getTreeItem(node: ChangeNode): vscode.TreeItem {
    switch (node.kind) {
      case "file":
        return fileTreeItem(node.entry, this.isViewed(node.entry));
      case "dir":
        // The changes view starts fully expanded, like the TUI's file tree.
        return dirTreeItem(node.path, node.info, vscode.TreeItemCollapsibleState.Expanded);
      case "error": {
        const item = new vscode.TreeItem(node.message);
        item.iconPath = new vscode.ThemeIcon("warning", new vscode.ThemeColor("gitDecoration.deletedResourceForeground"));
        return item;
      }
      case "info": {
        const item = new vscode.TreeItem(node.message);
        item.iconPath = new vscode.ThemeIcon("check", new vscode.ThemeColor("gitDecoration.ignoredResourceForeground"));
        return item;
      }
      default:
        throw new Error(`unreachable node in changes view: ${node.kind}`);
    }
  }

  getChildren(node?: ChangeNode): ChangeNode[] {
    if (node?.kind === "dir") return this.folderKids(node.path, node.info);
    if (this.error) return [{ kind: "error", message: this.error }];
    if (this.loading) return [{ kind: "info", message: "Loading…" }];
    if (!this.repo) return [];
    if (this.repo.entries.length === 0) {
      return [{ kind: "info", message: `No changes against ${this.repo.base} 🎉` }];
    }
    return this.folderKids("", this.root);
  }

  private folderKids(dirPath: string, info: DirInfo): ChangeNode[] {
    const kids: ChangeNode[] = [];
    for (const name of dirChildren(info)) {
      const sub = info.children.get(name);
      if (sub) {
        kids.push({ kind: "dir", path: dirPath === "" ? name : `${dirPath}/${name}`, info: sub });
      } else {
        const entry = info.files.find((e) => (e.path.split("/").pop() ?? e.path) === name);
        if (entry) kids.push({ kind: "file", entry });
      }
    }
    return kids;
  }
}

export class CommitsProvider implements vscode.TreeDataProvider<ChangeNode> {
  private _onDidChangeTreeData = new vscode.EventEmitter<ChangeNode | void>();
  readonly onDidChangeTreeData = this._onDidChangeTreeData.event;

  repo: Repo | null = null;
  error = "";
  loading = true;
  private commits: CommitInfo[] = [];
  private trees = new Map<string, DirInfo>();

  async refresh(): Promise<void> {
    this.trees.clear();
    this.commits = [];
    this.error = "";
    if (this.repo) {
      try {
        this.commits = await this.repo.commits();
      } catch (e: any) {
        this.error = e.message ?? String(e);
      }
    }
    this._onDidChangeTreeData.fire();
  }

  getTreeItem(node: ChangeNode): vscode.TreeItem {
    switch (node.kind) {
      case "commit": {
        const item = new vscode.TreeItem(node.commit.subject, vscode.TreeItemCollapsibleState.Collapsed);
        item.description = `${node.commit.short}${node.commit.isMerge ? " (merge)" : ""} · ${node.commit.author}`;
        item.tooltip = new vscode.MarkdownString(`\`${node.commit.sha}\`\n\n${node.commit.subject}\n\n— ${node.commit.author}`);
        item.iconPath = new vscode.ThemeIcon(
          node.commit.isMerge ? "git-merge" : "git-commit",
          new vscode.ThemeColor("gitDecoration.modifiedResourceForeground"),
        );
        item.contextValue = "gitReview.commit";
        return item;
      }
      case "commitDir":
        return dirTreeItem(node.path, node.info);
      case "info":
      case "error": {
        const item = new vscode.TreeItem(node.message);
        item.iconPath =
          node.kind === "error"
            ? new vscode.ThemeIcon("warning", new vscode.ThemeColor("gitDecoration.deletedResourceForeground"))
            : new vscode.ThemeIcon("info", new vscode.ThemeColor("gitDecoration.ignoredResourceForeground"));
        return item;
      }
      case "commitFile": {
        const item = fileTreeItem(node.entry, false, node.commit.short);
        item.contextValue = "gitReview.commitFile";
        item.command = {
          command: "git-review.openCommitDiff",
          title: "Open Diff",
          arguments: [node.commit.sha, node.commit.short, node.entry.path, node.entry.oldPath],
        };
        return item;
      }
      default:
        throw new Error(`unreachable node in commits view: ${node.kind}`);
    }
  }

  async getChildren(node?: ChangeNode): Promise<ChangeNode[]> {
    if (node) {
      if (node.kind === "commit") {
        let tree = this.trees.get(node.commit.sha);
        if (!tree) {
          const files = await this.repo!.commitFiles(node.commit.sha);
          tree = buildTree(files);
          this.trees.set(node.commit.sha, tree);
        }
        if (tree.count === 0) return [{ kind: "info", message: "No file changes" }];
        return this.folderKids(node.commit, "", tree);
      }
      if (node.kind === "commitDir") {
        return this.folderKids(node.commit, node.path, node.info);
      }
      return [];
    }
    if (this.error) return [{ kind: "error", message: this.error }];
    if (this.loading) return [{ kind: "info", message: "Loading…" }];
    if (!this.repo) return [];
    if (this.commits.length === 0) {
      return [{ kind: "info", message: `No commits ahead of ${this.repo.base}` }];
    }
    return this.commits.map((commit) => ({ kind: "commit", commit }) as ChangeNode);
  }

  private folderKids(commit: CommitInfo, dirPath: string, info: DirInfo): ChangeNode[] {
    const kids: ChangeNode[] = [];
    for (const name of dirChildren(info)) {
      const sub = info.children.get(name);
      if (sub) {
        kids.push({ kind: "commitDir", commit, path: dirPath === "" ? name : `${dirPath}/${name}`, info: sub });
      } else {
        const entry = info.files.find((e) => (e.path.split("/").pop() ?? e.path) === name);
        if (entry) kids.push({ kind: "commitFile", commit, entry });
      }
    }
    return kids;
  }
}