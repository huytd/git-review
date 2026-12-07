# git-review

A terminal UI for reviewing everything a branch changes. It compares `merge-base(BASE, HEAD)` against your working tree: every commit on the branch, plus staged, unstaged and untracked changes.

The file tree is on the right. The left pane shows one full file at a time with syntax highlighting, tinted added and removed lines, and word-level highlights for edited lines.

## Install

```sh
cargo install --path .          # puts git-review in ~/.cargo/bin
git review                      # git picks it up as a subcommand
```

Building needs a C compiler for the Oniguruma regex engine that syntect uses. Xcode command-line tools or build-essential are enough.

## Usage

```sh
git review                     # base: master, then main, origin/master, origin/main, origin/HEAD
git review origin/develop      # any ref works as the base
git review --light             # palette for light terminals
git review --theme Dracula     # any of: git review --list-themes
```

## Keys

| Key | Action |
| --- | --- |
| `↑` `↓` | Move in the file tree; the file under the cursor previews |
| `←` `→` `Enter` | Collapse or expand folders |
| `]` `[` | Next or previous file |
| `n` `p` | Next or previous change; past the last change, continues into the next file |
| `j` `k`, `d` `u`, `f` `b` / `Space` | Scroll by a line, half a page, or a page |
| `g` `G` | Jump to the top or bottom of the file |
| `h` `l` `0` | Scroll sideways, or back to column 0 |
| `v` | Toggle viewed, then jump to the next unviewed file |
| `e` | Open `$VISUAL` or `$EDITOR` at the line on screen; reloads on return |
| `r` | Reload from git |
| `t` | Hide or show the tree |
| `?` | Show the help overlay |
| `q` | Quit |

The mouse wheel scrolls whichever pane the pointer is over. Clicking a tree row opens the file, or toggles the folder.

## Viewed marks

Viewed marks are stored per branch in `.git/git-review/viewed.json`. Each mark is tied to the file's size and modification time, so it clears itself when the file changes again.

## VS Code extension

There is also a native VS Code extension in [`vscode/`](vscode/README.md) that brings the same review to the editor:

- **Branch Changes** tree view: everything `merge-base(base, HEAD)` differs from your working tree — commits + staged + unstaged + untracked.
- **Branch Commits** tree view: the branch's commits, each expandable to its changed files.
- Clicking a file opens VS Code's native diff editor (merge-base version ⇄ working tree, with word-level highlighting); deleted files diff against an empty pane.
- Viewed marks live in the same `.git/git-review/viewed.json` as the TUI, so the two tools share state.

To try it: open the `vscode/` folder in VS Code and press `F5` (or `npm run package` to build a `.vsix`).

## Layout

```
vscode/         VS Code extension (TypeScript, zero runtime deps)
src/
  main.rs       CLI parsing, terminal setup, event loop, editor hand-off
  git.rs        base and merge-base detection, changed-file list, viewed-mark persistence
  diff.rs       full-context diff parsing, change blocks, word-level diff
  highlight.rs  syntect with bat's syntaxes and themes (via two-face), 256-colour fallback
  loader.rs     background worker: latest request wins, idle time prefetches neighbouring files
  app.rs        state, file tree, navigation, input handling
  ui.rs         rendering
```

