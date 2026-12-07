import * as vscode from "vscode";
import { GitError, Repo } from "./git";
import { GitReviewFileSystem, SCHEME, openChangeDiff, openCommitDiff } from "./review";
import { ChangesProvider, CommitsProvider } from "./tree";

const POLL_MS = 1500;

function configBase(): string {
  return vscode.workspace.getConfiguration("gitReview").get<string>("base") ?? "";
}

function configAutoRefresh(): boolean {
  return vscode.workspace.getConfiguration("gitReview").get<boolean>("autoRefresh") ?? true;
}

export function activate(context: vscode.ExtensionContext): void {
  const log = vscode.window.createOutputChannel("Git Review", { log: true });
  context.subscriptions.push(log);
  log.info("activating");

  const changes = new ChangesProvider();
  const commits = new CommitsProvider();
  const fsProvider = new GitReviewFileSystem();
  const status = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Left, 50);
  status.command = "git-review.setBase";

  let repo: Repo | null = null;
  let fingerprint = "";
  let pollTimer: NodeJS.Timeout | undefined;

  const treeChange = vscode.window.createTreeView("gitReview.changes", {
    treeDataProvider: changes,
  });
  const treeCommits = vscode.window.createTreeView("gitReview.commits", {
    treeDataProvider: commits,
  });

  context.subscriptions.push(
    treeChange, treeCommits, status,
    vscode.workspace.registerFileSystemProvider(SCHEME, fsProvider, { isCaseSensitive: true }),
  );

  async function doRefresh(): Promise<void> {
    const folder = vscode.workspace.workspaceFolders?.[0];
    try {
      if (!repo) {
        if (!folder) throw new GitError("open a folder to review");
        repo = await Repo.open(folder.uri.fsPath);
        fsProvider.setRepo(repo);
      }
      await repo.refresh(configBase());
      log.info(`repo ${repo.top} · branch ${repo.branch} · base ${repo.base} · mb ${repo.mb.slice(0, 8)} · ${repo.entries.length} changed files`);
      changes.repo = repo;
      commits.repo = repo;
      changes.viewed = repo.loadViewed();
      await changes.syncViewed();
      changes.error = "";
      changes.loading = false;
      changes.refresh();
      commits.loading = false;
      await commits.refresh();
      fingerprint = await repo.fingerprint(configBase());
      updateStatus();
    } catch (e: any) {
      const msg = e instanceof GitError ? e.message : String(e?.message ?? e);
      log.error(`refresh failed: ${msg}`);
      repo = null;
      fsProvider.setRepo(null);
      changes.repo = null;
      changes.error = msg;
      changes.refresh();
      commits.repo = null;
      void commits.refresh();
      status.text = "$(git-compare) Git Review: no repository";
      status.tooltip = msg;
      status.show();
    }
  }

  function updateStatus(): void {
    if (!repo) return;
    const total = repo.entries.length;
    const viewed = [...changes.viewed.keys()].length;
    status.text = `$(git-compare) ${repo.branch} → ${repo.base} · ${total} changed · ${viewed} viewed`;
    status.tooltip = new vscode.MarkdownString(
      `**Git Review**\n\nmerge-base \`${repo.mb.slice(0, 8)}\` ⇄ working tree\n\n` +
        `${total} changed files, ${viewed} viewed\n\nClick to change the base ref.`,
    );
    status.show();
  }

  async function refreshAll(): Promise<void> {
    await doRefresh();
  }

  // Initial load + polling freshness probe.
  void doRefresh();
  pollTimer = setInterval(async () => {
    if (!repo || !configAutoRefresh()) return;
    try {
      const fp = await repo.fingerprint(configBase());
      if (fp !== fingerprint) {
        fingerprint = fp;
        await refreshAll();
      }
    } catch {
      // repo may have vanished; next manual refresh reports it
    }
  }, POLL_MS);

  context.subscriptions.push(
    vscode.workspace.onDidSaveTextDocument(() => {
      if (configAutoRefresh()) void refreshAll();
    }),
    vscode.workspace.onDidChangeConfiguration((e) => {
      if (e.affectsConfiguration("gitReview")) {
        repo = null; // base may have changed; reopen cleanly
        void doRefresh();
      }
    }),
  );

  // ── commands ──

  // Every command runs through this wrapper: a failure inside one shows a
  // message instead of crashing the extension host.
  function cmd(name: string, fn: (...args: any[]) => Promise<void> | void): vscode.Disposable {
    return vscode.commands.registerCommand(name, async (...args: any[]) => {
      try {
        await fn(...args);
      } catch (e: any) {
        vscode.window.showErrorMessage(`Git Review: ${e?.message ?? e}`);
      }
    });
  }

  context.subscriptions.push(
    cmd("git-review.refresh", refreshAll),

    cmd("git-review.setBase", async () => {
      const folder = vscode.workspace.workspaceFolders?.[0];
      if (!folder) return;
      const refs = await listBranches(folder.uri.fsPath).catch(() => [] as string[]);
      const current = configBase();
      const picked = await vscode.window.showInputBox({
        prompt: "Base ref to review against (empty = auto-detect master/main)",
        value: current,
        placeHolder: "master, main, origin/develop, …",
      });
      if (picked === undefined) return;
      if (picked && refs.length && !refs.includes(picked)) {
        const ok = await vscode.window.showWarningMessage(
          `'${picked}' is not a known branch — use it anyway?`,
          { modal: false },
          "Use it", "Cancel",
        );
        if (ok !== "Use it") return;
      }
      await vscode.workspace
        .getConfiguration("gitReview")
        .update("base", picked.trim(), vscode.ConfigurationTarget.Workspace);
      repo = null;
      await doRefresh();
    }),

    cmd("git-review.openDiff", async (relPath?: string) => {
      if (!repo || !relPath) return;
      await openChangeDiff(repo, relPath);
    }),

    cmd("git-review.openCommitDiff", async (sha: string, short: string, relPath: string, oldPath?: string) => {
      if (!repo) return;
      await openCommitDiff(repo, sha, short, relPath, oldPath);
    }),

    cmd("git-review.openFile", async (relPath?: string) => {
      if (!repo || !relPath) return;
      const doc = await vscode.workspace.openTextDocument(vscode.Uri.file(repo.fileUri(relPath)));
      await vscode.window.showTextDocument(doc, { viewColumn: vscode.ViewColumn.Active, preview: true });
    }),

    cmd("git-review.markViewed", async (relPath?: string) => {
      const p = relPath ?? selectedPath();
      if (!p || !repo) return;
      await changes.setViewed(p, true);
      updateStatus();
    }),

    cmd("git-review.markUnviewed", async (relPath?: string) => {
      const p = relPath ?? selectedPath();
      if (!p || !repo) return;
      await changes.setViewed(p, false);
      updateStatus();
    }),

    cmd("git-review.nextUnviewed", () => stepUnviewed(1)),
    cmd("git-review.prevUnviewed", () => stepUnviewed(-1)),

    cmd("git-review.copyPath", async (relPath?: string) => {
      const p = relPath ?? selectedPath();
      if (p && repo) await vscode.env.clipboard.writeText(repo.fileUri(p));
    }),
  );

  context.subscriptions.push({ dispose: () => pollTimer && clearInterval(pollTimer) });

  // Context-menu commands receive no arguments, so fall back to the tree
  // selection (tree items carry the relPath in their click-command arguments).
  function selectedPath(): string | undefined {
    const sel = treeChange.selection?.[0] as vscode.TreeItem | undefined;
    const args = sel?.command?.arguments as string[] | undefined;
    return args?.[0];
  }

  async function stepUnviewed(dir: 1 | -1): Promise<void> {
    if (!repo) return;
    const active = vscode.window.activeTextEditor?.document;
    const activePath =
      active && active.uri.scheme === "file"
        ? vscode.workspace.asRelativePath(active.uri, false)
        : undefined;
    const entries = repo.entries;
    let idx = activePath ? entries.findIndex((e) => e.path === activePath) : -1;
    for (let n = 0; n < entries.length; n++) {
      idx += dir;
      if (idx < 0 || idx >= entries.length) {
        idx = dir === 1 ? 0 : entries.length - 1;
      }
      const e = entries[idx];
      if (!changes.isViewed(e)) {
        await openChangeDiff(repo, e.path);
        await changes.setViewed(e.path, true).catch(() => {});
        updateStatus();
        return;
      }
    }
    vscode.window.showInformationMessage(dir === 1 ? "No more unviewed files. 🎉" : "No previous unviewed file.");
  }
}

async function listBranches(cwd: string): Promise<string[]> {
  const { execFile } = await import("node:child_process");
  const { promisify } = await import("node:util");
  const run = promisify(execFile);
  try {
    const { stdout } = await run("git", ["for-each-ref", "--format=%(refname:short)", "refs/heads", "refs/remotes"], { cwd });
    return stdout
      .split("\n")
      .map((s) => s.trim())
      .filter((s) => s && !s.endsWith("/HEAD"));
  } catch {
    return [];
  }
}

export function deactivate(): void {}