//! slopmax's terminal UI: the dashboard's pages in a terminal. Like the
//! dashboard, it is a client of the daemon's API and nothing else, so it
//! shows this machine's proxy and a hub on another machine alike.
//!
//! The report comes from the event stream, which pushes it whenever it
//! changes and each request as it is answered; a page's other answers
//! (history, a pool's forecast, the request feed, the doctor's findings,
//! settings, keys, the tailnet) are fetched when the page opens, and again
//! a few seconds after what they show has changed. Nothing polls: the only
//! timer is the clock's, once a second, for countdowns.

mod app;
mod attention;
mod caps;
mod chrome;
mod data;
mod format;
mod fx;
mod logo;
mod notify;
mod resume;
mod status;
mod terminal;
mod theme;
mod ui;

use std::future::poll_fn;
use std::pin::Pin;
use std::time::{Duration, Instant as Clock};

use crossterm::event::{Event as Input, EventStream, MouseEventKind};
use futures_core::Stream;
use ratatui::layout::Position;
use slopmax_client::Client;
use tokio::sync::mpsc;

use crate::app::{App, Cmd, Modal};
use crate::caps::Caps;
use crate::chrome::Chrome;
use crate::data::{Msg, act, fetch, follow};
use crate::format::Now;
use crate::fx::Effects;
use crate::notify::Notifier;
use crate::resume::Resume;
use crate::terminal::Screen;
use crate::theme::Theme;

/// Where the screen's data comes from, as the header and sidebar name it.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// The hub this machine uses, by name, when it uses one.
    pub hub: Option<String>,
}

/// Runs the terminal UI until it is quit, reading `client`'s daemon. The
/// terminal is given back however it ends.
pub async fn run(client: Client, options: Options) -> anyhow::Result<()> {
    // Asked before raw mode, as the questions and answers pass through the
    // terminal.
    let theme = Theme::detect();
    let caps = Caps::probe();
    // The logo's placeholders are told apart by their color.
    let logo = caps.placeholders() && theme.color;
    let mut screen = Screen::take(logo)?;
    let result = event_loop(&mut screen, client, options, theme, &caps, logo).await;
    drop(screen);
    result
}

/// How long after the theme was read it may be read again: focus can come
/// and go quickly, as with focus following the mouse.
const REREAD: Duration = Duration::from_secs(2);
/// How long input must be quiet before the theme is read: the answers and
/// input share the terminal, and reading one would swallow the other.
const QUIET: Duration = Duration::from_millis(300);

async fn event_loop(
    screen: &mut Screen,
    client: Client,
    options: Options,
    mut theme: Theme,
    caps: &Caps,
    logo: bool,
) -> anyhow::Result<()> {
    let (tx, mut rx) = mpsc::unbounded_channel::<Msg>();
    let follower = tokio::spawn(follow(client.clone(), tx.clone()));
    let mut input = EventStream::new();
    let mut clock = tokio::time::interval(Duration::from_secs(1));
    clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut app = App::new(options.hub);
    app.logo = logo;
    let mut fx = Effects::default();
    let mut notifier = Notifier::detect(caps);
    let mut chrome = Chrome::detect(caps, notifier.takes_status());
    // Where the terminal can bring the terminal UI back after a restart,
    // it is told how.
    let resume = Resume::detect();
    let pid = std::process::id();
    if let Some(resume) = &resume {
        screen.send(&resume.report(pid, resume::now()));
    }
    let mut read_theme = Clock::now();
    // When the theme is to be read again, once input has been quiet.
    let mut reread_at: Option<tokio::time::Instant> = None;
    // Where the mouse last was, so the pointer follows what is drawn there.
    let mut pointer_at: Option<Position> = None;
    let run = |cmds: Vec<Cmd>, screen: &mut Screen, notifier: &mut Notifier| {
        for cmd in cmds {
            match cmd {
                Cmd::Fetch(what) => fetch(&client, what, &tx),
                Cmd::Act(action) => act(&client, action, &tx),
                Cmd::Copy(text) => screen.copy(&text),
                Cmd::Notify(n) => {
                    if let Some(sequence) = notifier.sequence(&n) {
                        screen.send(&sequence);
                    }
                }
            }
        }
    };
    run(app.load(), &mut *screen, &mut notifier);
    let mut terminated = terminated();
    // Whether anything may have changed on screen since the last frame.
    let mut changed = true;
    // When the next frame of an effect is due. Kept across turns of the
    // loop, so input that draws nothing (the mouse moving) doesn't put it
    // off.
    let mut next_frame: Option<tokio::time::Instant> = None;
    let result = loop {
        // A panic in a fetch has given the terminal back already.
        if terminal::panicked() {
            break Err(anyhow::anyhow!("slopmax tui stopped: a task panicked"));
        }
        // The mouse is the terminal's while a secret shows, so it can be
        // selected and copied.
        let secret = matches!(app.modal, Some(Modal::Secret { .. }));
        if let Err(e) = screen.mouse(!secret) {
            break Err(e.into());
        }
        if secret && let Some(sequence) = chrome.pointer(false) {
            screen.send(&sequence);
        }
        if changed {
            fx.frame();
            let now = Now::local();
            let drawn = screen.draw(|frame| ui::draw(frame, &mut app, &theme, &now, Some(&mut fx)));
            if let Err(e) = drawn {
                break Err(e.into());
            }
            next_frame = fx
                .running()
                .then(|| tokio::time::Instant::now() + Duration::from_millis(16));
            // What is under the mouse may have changed, as when a click
            // opened a dialog over it.
            if let Some(at) = pointer_at
                && let Some(sequence) = chrome.pointer(!secret && app.clickable(at))
            {
                screen.send(&sequence);
            }
        }
        changed = true;
        let frame = async {
            match next_frame {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending::<()>().await,
            }
        };
        let reread = async {
            match reread_at {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending::<()>().await,
            }
        };
        let mut due = false;
        let cmds = tokio::select! {
            event = poll_fn(|cx| Pin::new(&mut input).poll_next(cx)) => {
                // Input puts off reading the theme until it is quiet.
                if reread_at.is_some() {
                    reread_at = Some(tokio::time::Instant::now() + QUIET);
                }
                match event {
                Some(Ok(Input::Key(key))) => app.key(key),
                // Moving the mouse changes nothing on screen, only the
                // pointer: a hand over what can be clicked.
                Some(Ok(Input::Mouse(mouse))) if mouse.kind == MouseEventKind::Moved => {
                    let at = Position::new(mouse.column, mouse.row);
                    pointer_at = Some(at);
                    if let Some(sequence) = chrome.pointer(!secret && app.clickable(at)) {
                        screen.send(&sequence);
                    }
                    changed = false;
                    Vec::new()
                }
                Some(Ok(Input::Mouse(mouse))) => {
                    pointer_at = Some(Position::new(mouse.column, mouse.row));
                    app.mouse(mouse)
                }
                // Notifications are posted only while the terminal is
                // looked away from; the screen doesn't change. Its colors
                // may have changed meanwhile, as with the system's light
                // and dark appearance: they are read again soon.
                Some(Ok(Input::FocusGained)) => {
                    notifier.focus(true);
                    if read_theme.elapsed() >= REREAD {
                        reread_at = Some(tokio::time::Instant::now() + QUIET);
                    }
                    changed = false;
                    Vec::new()
                }
                Some(Ok(Input::FocusLost)) => {
                    notifier.focus(false);
                    changed = false;
                    Vec::new()
                }
                Some(Ok(Input::Paste(text))) => {
                    app.paste(&text);
                    Vec::new()
                }
                Some(Ok(_)) => Vec::new(),
                Some(Err(e)) => break Err(e.into()),
                None => break Ok(()),
                }
            },
            () = reread => {
                due = true;
                changed = false;
                Vec::new()
            }
            Some(msg) = rx.recv() => {
                let mut cmds = app.apply(msg);
                // Whatever else has arrived is taken in before the next frame.
                while let Ok(msg) = rx.try_recv() {
                    cmds.extend(app.apply(msg));
                }
                cmds
            }
            _ = clock.tick() => app.tick(Clock::now()),
            () = frame => Vec::new(),
            () = &mut terminated => break Ok(()),
        };
        run(cmds, &mut *screen, &mut notifier);
        // What holds slopmax up, for a terminal that keeps it on show, and
        // in the title and progress indicator; a limit that has run out
        // ends it without a new report.
        let records = status::records(app.data.report.as_ref(), &Now::local());
        let mut out = notifier.status(&records).unwrap_or_default();
        out.push_str(
            &chrome
                .update(&records, app.hub.as_deref())
                .unwrap_or_default(),
        );
        if !out.is_empty() {
            screen.send(&out);
        }
        // However the screen is given back, the terminal keeps an `error`
        // record past the program, so what was set is put back then.
        terminal::farewell(notifier.farewell() + &chrome.farewell());
        // The theme is read with input left alone, so the answers reach it.
        if due {
            reread_at = None;
            read_theme = Clock::now();
            drop(input);
            // Waits for the input task to let the terminal go: polling takes
            // the reader it holds, and keeps what it reads for the next.
            let _ = crossterm::event::poll(Duration::from_millis(50));
            let fresh = Theme::detect();
            input = EventStream::new();
            // An answer garbled by input arriving meanwhile reads as none:
            // the colors read before are kept then.
            if fresh.surface.is_some() && fresh != theme {
                theme = fresh;
                changed = true;
            }
        }
        if app.quit {
            // Quit by the user: the terminal no longer brings it back.
            if let Some(resume) = &resume {
                screen.send(&resume.clear(pid, resume::now()));
            }
            break Ok(());
        }
        if app.suspend {
            app.suspend = false;
            if let Err(e) = screen.suspend() {
                break Err(e.into());
            }
            // The suspend's farewell cleared everything, and the shell's
            // prompt dropped what wasn't: all of it is sent again.
            notifier.forget();
            chrome.forget();
            if let Some(resume) = &resume {
                screen.send(&resume.report(pid, resume::now()));
            }
        }
    };
    follower.abort();
    result
}

/// Ends when the process is asked to stop (SIGTERM, SIGHUP, or a SIGINT
/// sent from outside, as raw mode keeps Ctrl-C a key), so the terminal is
/// given back first.
fn terminated() -> Pin<Box<dyn std::future::Future<Output = ()>>> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let term = signal(SignalKind::terminate());
        let hup = signal(SignalKind::hangup());
        let int = signal(SignalKind::interrupt());
        if let (Ok(mut term), Ok(mut hup), Ok(mut int)) = (term, hup, int) {
            return Box::pin(async move {
                tokio::select! {
                    _ = term.recv() => {}
                    _ = hup.recv() => {}
                    _ = int.recv() => {}
                }
            });
        }
    }
    Box::pin(std::future::pending())
}
