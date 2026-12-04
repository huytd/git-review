//! git-review — review everything a branch changes, in the terminal.
//!
//! Compares merge-base(BASE, HEAD) with your working tree: the sum of every commit on
//! the branch plus staged, unstaged and untracked changes. File tree on the right,
//! one full file at a time on the left with changes highlighted.

mod app;
mod diff;
mod git;
mod highlight;
mod loader;
mod search;
mod ui;

use std::io::stdout;
use std::path::Path;
use std::process::{Command, ExitCode};
use std::sync::Arc;
use std::time::Duration;

use crossterm::event::{self, DisableMouseCapture, EnableMouseCapture};
use crossterm::execute;
use crossterm::terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode};
use ratatui::DefaultTerminal;

use crate::app::App;
use crate::git::Repo;
use crate::highlight::{DEFAULT_DARK_THEME, DEFAULT_LIGHT_THEME, Highlighter, load_theme, theme_names};
use crate::ui::Palette;

const USAGE: &str = "\
git-review — review a branch's full change set (commits + staged + unstaged + untracked)

USAGE:
    git-review [BASE] [--theme NAME] [--light]
    git review [BASE] ...            (when git-review is on your PATH)

ARGS:
    BASE              base ref; default: master, then main, origin/master, origin/main, origin/HEAD

OPTIONS:
    --theme NAME      syntax theme (default: \"Monokai Extended\", or \"GitHub\" with --light)
    --light           colours for light terminal backgrounds
    --list-themes     print available syntax themes
    -h, --help        show this help
    -V, --version     show version

Press ? inside the app for keys.";

struct Args {
    base: Option<String>,
    theme: Option<String>,
    light: bool,
}

fn parse_args() -> Result<Args, ExitCode> {
    let mut args = Args { base: None, theme: None, light: false };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return Err(ExitCode::SUCCESS);
            }
            "-V" | "--version" => {
                println!("git-review {}", env!("CARGO_PKG_VERSION"));
                return Err(ExitCode::SUCCESS);
            }
            "--list-themes" => {
                for t in theme_names() {
                    println!("{t}");
                }
                return Err(ExitCode::SUCCESS);
            }
            "--light" => args.light = true,
            "--theme" => match it.next() {
                Some(t) => args.theme = Some(t),
                None => {
                    eprintln!("git-review: --theme needs a name (see --list-themes)");
                    return Err(ExitCode::from(2));
                }
            },
            s if s.starts_with("--theme=") => args.theme = Some(s["--theme=".len()..].to_string()),
            s if s.starts_with('-') && s.len() > 1 => {
                eprintln!("git-review: unknown option '{s}'\n\n{USAGE}");
                return Err(ExitCode::from(2));
            }
            s if args.base.is_none() => args.base = Some(s.to_string()),
            s => {
                eprintln!("git-review: unexpected argument '{s}'");
                return Err(ExitCode::from(2));
            }
        }
    }
    Ok(args)
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(code) => return code,
    };
    let theme_name = args.theme.clone().unwrap_or_else(|| {
        (if args.light { DEFAULT_LIGHT_THEME } else { DEFAULT_DARK_THEME }).to_string()
    });
    let Some(theme) = load_theme(&theme_name) else {
        eprintln!("git-review: unknown theme '{theme_name}' (see --list-themes)");
        return ExitCode::from(2);
    };
    let repo = match Repo::open(args.base) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("git-review: {e}");
            return ExitCode::FAILURE;
        }
    };
    let palette = if args.light { Palette::light() } else { Palette::dark() };
    let mut app = App::new(repo, Arc::new(Highlighter::new(theme)), palette);

    // Make sure a panic never leaves the terminal in mouse-reporting mode.
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(stdout(), DisableMouseCapture);
        prev(info);
    }));
    let mut terminal = ratatui::init();
    let _ = execute!(stdout(), EnableMouseCapture);
    let result = run(&mut terminal, &mut app);
    let _ = execute!(stdout(), DisableMouseCapture);
    ratatui::restore();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("git-review: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(terminal: &mut DefaultTerminal, app: &mut App) -> std::io::Result<()> {
    loop {
        terminal.draw(|f| ui::render(f, app))?;
        if app.quit {
            return Ok(());
        }
        if event::poll(Duration::from_millis(40))? {
            // Drain bursts (key repeat, wheel) before redrawing.
            loop {
                app.handle_event(event::read()?);
                if app.quit || !event::poll(Duration::ZERO)? {
                    break;
                }
            }
        }
        while let Ok(m) = app.loader.rx.try_recv() {
            app.on_loaded(m);
        }
        while let Ok(h) = app.searcher.rx.try_recv() {
            app.on_hits(h);
        }
        if let Some((path, line)) = app.edit_request.take() {
            if let Err(e) = run_editor(terminal, &path, line) {
                app.notify(format!("Couldn't open editor: {e}"));
            }
            app.reload();
        }
    }
}

fn run_editor(terminal: &mut DefaultTerminal, path: &Path, line: u32) -> std::io::Result<()> {
    let editor = std::env::var("VISUAL").or_else(|_| std::env::var("EDITOR")).unwrap_or_else(|_| "vi".into());
    let mut parts = editor.split_whitespace();
    let prog = parts.next().unwrap_or("vi").to_string();
    let extra: Vec<String> = parts.map(str::to_string).collect();

    disable_raw_mode()?;
    execute!(stdout(), DisableMouseCapture, LeaveAlternateScreen, crossterm::cursor::Show)?;
    let status = Command::new(&prog).args(&extra).arg(format!("+{line}")).arg(path).status();
    enable_raw_mode()?;
    execute!(stdout(), EnterAlternateScreen, EnableMouseCapture)?;
    terminal.clear()?;
    match status {
        Ok(_) => Ok(()),
        Err(e) => Err(std::io::Error::new(e.kind(), format!("{prog}: {e}"))),
    }
}
