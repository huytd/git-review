# Git Review — VS Code extension

Review everything a branch changes, inside VS Code. Same idea as the `git-review` TUI: compare `merge-base(base, HEAD)` against your working tree — every commit on the branch, plus staged, unstaged and untracked changes.

## What you get

- **Git Review** icon in the activity bar with two tree views:
  - **Branch Changes** — every file that differs between the merge base and your working tree, with status icon (modified / added / deleted / renamed / untracked), `+added −deleted` counts, and a `✓` once viewed.
  - **Branch Commits** — the commits on the branch (`base..HEAD`); expand one to see its changed files.
- **Click a file** → opens VS Code's native diff editor side by side:
  - left: the merge-base version, served by a built-in `gitreview:` virtual filesystem (read-only)
  - right: your working-tree file (editable, saves normally)
  - Deleted files diff against an empty left pane; word/char-level highlighting comes from VS Code itself.
- **Status bar**: `branch → base · N changed · M viewed`; click it to change the base.
- Auto-refresh: the tree follows commits, staging and file edits (1.5 s poll + on-save).

## Viewed marks

Same store as the TUI: `.git/git-review/viewed.json`, keyed per branch, stamped with the file's status + size + mtime, so a mark lapses when the file changes again. The terminal tool and the extension agree on what you've reviewed.

## Commands

| Command | What it does |
| --- | --- |
| `Git Review: Set Base Branch…` | Pick the base ref (empty = auto-detect master/main/origin/…) |
| `Git Review: Refresh` | Re-run the comparison now |
| `Git Review: Next/Previous Unviewed File` | Walk the changeset, marking each file viewed as you go |
| `Git Review: Mark as Viewed` / `Mark as Unviewed` | On a tree item (context menu) |
| `Git Review: Open File` / `Copy Path` | On a tree item (context menu) |

## Settings

- `gitReview.base` — base ref; empty auto-detects like the TUI (master, main, origin/master, origin/main, origin/HEAD).
- `gitReview.autoRefresh` — polling on/off.

## Develop

```sh
cd vscode
npm install
npm run check     # type-check
npm run build     # bundle to dist/extension.js
```

Then open the `vscode/` folder in VS Code and press `F5` to launch an Extension Development Host with your git repo as the workspace… actually open any git repo folder in the dev host to see the views.

Package a `.vsix`:

```sh
npm run package   # produces git-review-0.1.0.vsix
code --install-extension git-review-0.1.0.vsix
```