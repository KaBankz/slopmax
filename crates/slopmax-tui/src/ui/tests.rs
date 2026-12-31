//! Every page drawn from the contract's fixtures (the daemon's real
//! answers) at a roomy 120×36 and a classic 80×24, held as snapshots.

use crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use slopmax_client::api::ledger::{History, HistoryRange, RequestPage};
use slopmax_client::api::report::{AgentWiring, Finding, Level, Report, Section};
use slopmax_client::api::{AgentId, Provider, Tone};
use slopmax_common::clock::Clock;
use slopmax_common::time::SignedDuration;

use super::draw;
use crate::app::RANGES;
use crate::app::{App, Hit, Input, Modal, Page};
use crate::data::{LATEST, Link, range_index};
use crate::format::Now;
use crate::fx::Effects;
use crate::theme::Theme;

/// A fixture's body, as the daemon answered.
pub fn fixture<T: serde::de::DeserializeOwned>(name: &str) -> T {
    let path = format!(
        "{}/../../contract/fixtures/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    serde_json::from_value(value["body"].clone()).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// Two and a half hours before the fixtures' resets.
pub fn now() -> Now {
    Now {
        at: "2026-11-01T09:30:00Z".parse().unwrap(),
        offset: SignedDuration::ZERO,
        clock: Clock::H24,
        local: false,
    }
}

/// The screen with every answer in, as from a daemon of the fixtures.
pub fn app(page: Page) -> App {
    let mut app = App::new(None);
    let data = &mut app.data;
    data.link = Link::Live("0.14.0".into());
    data.report = Some(fixture("system.status.ok"));
    let at = std::time::Instant::now();
    for range in RANGES {
        let mut history: History = fixture("usage.history.ok");
        history.range = range;
        data.history[range_index(range)].finish(Ok(history), at);
        data.machines[range_index(range)].finish(Ok(fixture("usage.summary.machine.ok")), at);
    }
    data.pools
        .entry(Provider::Claude)
        .or_default()
        .finish(Ok(fixture("usage.pool.ok")), at);
    data.requests.finish(Ok(fixture("usage.requests.ok")), at);
    let mut latest: RequestPage = fixture("usage.requests.ok");
    latest.rows.truncate(LATEST as usize);
    data.latest.finish(Ok(latest), at);
    data.settings.finish(Ok(fixture("config.settings.ok")), at);
    data.keys.finish(Ok(fixture("config.keys.ok")), at);
    data.tailnet.finish(Ok(fixture("tailnet.view.ok")), at);
    data.agents.finish(Ok(agents()), at);
    data.doctor.finish(Ok(doctor()), at);
    app.page = page;
    app.entered = false;
    app.frozen = Some(now().at);
    app
}

fn agents() -> Vec<AgentWiring> {
    vec![
        AgentWiring {
            id: AgentId::ClaudeCode,
            title: "Claude Code".into(),
            installed: true,
            config_path: "~/.claude/settings.json".into(),
            wired_to: Some("http://127.0.0.1:7567".into()),
            wired: true,
            backed_up: true,
        },
        AgentWiring {
            id: AgentId::Codex,
            title: "Codex".into(),
            installed: true,
            config_path: "~/.codex/config.toml".into(),
            wired_to: None,
            wired: false,
            backed_up: false,
        },
        AgentWiring {
            id: AgentId::GrokBuild,
            title: "Grok Build".into(),
            installed: false,
            config_path: "~/.grok/settings.json".into(),
            wired_to: None,
            wired: false,
            backed_up: false,
        },
    ]
}

fn doctor() -> Vec<Section> {
    let finding = |level, text: &str, fix: Option<&str>| Finding {
        level,
        text: text.into(),
        fix: fix.map(Into::into),
    };
    vec![
        Section {
            title: "Proxy".into(),
            findings: vec![
                finding(Level::Ok, "slopmax 0.14.0 serves on 127.0.0.1:7567", None),
                finding(Level::Ok, "it starts at login (systemd)", None),
            ],
        },
        Section {
            title: "Accounts".into(),
            findings: vec![
                finding(Level::Ok, "Spare: signed in, token fresh", None),
                finding(
                    Level::Warn,
                    "codex@example.com is limited until 12:00 and holds a limit reset that expires first",
                    Some("slopmax account redeem codex@example.com"),
                ),
            ],
        },
        Section {
            title: "Agents".into(),
            findings: vec![
                finding(
                    Level::Info,
                    "Codex isn't connected; it talks to OpenAI directly",
                    Some("slopmax agent connect codex"),
                ),
                finding(Level::Fail, "Grok Build isn't installed", None),
            ],
        },
    ]
}

/// The screen as text, a line per row.
pub fn render(app: &mut App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let now = now();
    terminal
        .draw(|frame| draw(frame, app, &Theme::plain(), &now, None))
        .unwrap();
    terminal.backend().to_string()
}

/// The screen as text, drawn with effects as the terminal draws it.
fn render_fx(app: &mut App, fx: &mut Effects, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let now = now();
    terminal
        .draw(|frame| draw(frame, app, &Theme::plain(), &now, Some(fx)))
        .unwrap();
    terminal.backend().to_string()
}

fn pages() -> Vec<(&'static str, Page)> {
    vec![
        ("overview", Page::Overview),
        ("claude", Page::Provider(Provider::Claude)),
        ("chatgpt", Page::Provider(Provider::Codex)),
        ("anthropic", Page::Provider(Provider::Anthropic)),
        ("usage", Page::Usage),
        ("performance", Page::Performance),
        ("requests", Page::Requests),
        ("connections", Page::Connections),
        ("settings", Page::Settings),
    ]
}

/// Checks every snapshot before failing, so one run shows every change.
fn snapshots(shots: Vec<(String, String)>) {
    let failed: Vec<String> = shots
        .into_iter()
        .filter_map(|(name, screen)| {
            let checked =
                std::panic::catch_unwind(|| insta::assert_snapshot!(name.clone(), screen));
            checked.is_err().then_some(name)
        })
        .collect();
    assert!(failed.is_empty(), "snapshots that changed: {failed:?}");
}

#[test]
fn every_page_at_120_by_36() {
    let shots = pages()
        .into_iter()
        .map(|(name, page)| (format!("{name}_120x36"), render(&mut app(page), 120, 36)))
        .collect();
    snapshots(shots);
}

#[test]
fn paid_usage_is_visible_on_the_next_route_and_the_account() {
    for page in [Page::Overview, Page::Provider(Provider::Claude)] {
        let mut app = app(page);
        let report = app.data.report.as_mut().unwrap();
        report.accounts.retain(|a| a.provider == Provider::Claude);
        report.nudges.clear();
        let account = &mut report.accounts[0];
        account.windows[0].used = 100.0;
        account.usage_credits = Some(slopmax_client::api::report::UsageCredits {
            available: true,
            balance: Some(84.50),
            granted: Some(100.0),
            used: Some(3.25),
            limit: Some(300.0),
            currency: Some("USD".into()),
            ..Default::default()
        });
        for (width, height) in [(80, 24), (120, 36)] {
            let text = render(&mut app, width, height);
            assert!(text.contains("Using paid credits"), "{text}");
            if page == Page::Overview {
                let (routes, credits) = text.split_once("Usage credits").unwrap();
                assert!(!routes.contains("$3.25"), "{text}");
                assert!(
                    credits.contains("$84.50 / $100") && !credits.contains("$296.75"),
                    "{text}"
                );
                assert!(
                    text.lines()
                        .any(|l| l.contains("Spare") && l.contains("→ Next")),
                    "{text}"
                );
            } else {
                assert!(
                    text.contains("This month") && text.contains("$3.25 / $300.00"),
                    "{text}"
                );
            }
        }
        // An included route puts the full-window account on standby.
        let report = app.data.report.as_mut().unwrap();
        report.pools[0].next.as_mut().unwrap().account = report.accounts[1].id.clone();
        let text = render(&mut app, 80, 24);
        assert!(!text.contains("Using paid credits"), "{text}");
        if page == Page::Overview {
            assert!(!text.contains("Paid credits on standby"), "{text}");
        } else {
            assert!(text.contains("Paid credits on standby · $84.50"), "{text}");
            let report = app.data.report.as_mut().unwrap();
            report.accounts[0].windows[0].resets_at = Some(now().at);
            let text = render(&mut app, 80, 24);
            assert!(text.contains("usage credits available"), "{text}");
            assert!(!text.contains("on standby"), "{text}");
        }
    }
}

#[test]
fn credit_details_distinguish_zero_caps_from_spending() {
    let mut app = app(Page::Provider(Provider::Claude));
    let account = &mut app.data.report.as_mut().unwrap().accounts[0];
    account.windows[0].used = 100.0;
    account.usage_credits = Some(slopmax_client::api::report::UsageCredits {
        available: true,
        balance: Some(12.75),
        used: Some(1.25),
        limit: Some(50.0),
        currency: Some("USD".into()),
        ..Default::default()
    });
    let text = render(&mut app, 80, 24);
    assert!(text.contains("Using paid credits · $12.75"), "{text}");
    assert!(
        text.contains("This month") && text.contains("$1.25 / $50.00"),
        "{text}"
    );

    let account = &mut app.data.report.as_mut().unwrap().accounts[0];
    account.usage_credits = Some(slopmax_client::api::report::UsageCredits {
        used: Some(0.0),
        limit: Some(0.0),
        currency: Some("USD".into()),
        ..Default::default()
    });
    let text = render(&mut app, 80, 24);
    assert!(text.contains("usage credits unavailable"), "{text}");
    assert!(
        text.contains("$0.00 cap") && !text.contains("$0.00 spent"),
        "{text}"
    );
}

#[test]
fn paid_labels_respect_provider_units_and_disabled_accounts() {
    let mut report = app(Page::Overview).data.report.unwrap();
    let account = &mut report.accounts[0];
    account.windows[0].used = 100.0;
    account.usage_credits = Some(slopmax_client::api::report::UsageCredits {
        available: true,
        balance: Some(9.97),
        granted: Some(10.0),
        currency: Some("EUR".into()),
        ..Default::default()
    });
    let at = now().at;
    assert_eq!(
        account.usage_credit_status(at).unwrap(),
        "Using paid credits · 9.97 EUR left of 10 EUR · 0.03 EUR spent"
    );
    account.disabled = true;
    assert!(!account.credit_summary(at, None).unwrap().paid);
    account.disabled = false;
    account.provider = Provider::Codex;
    account.usage_credits = Some(slopmax_client::api::report::UsageCredits {
        available: true,
        balance: Some(40.0),
        ..Default::default()
    });
    assert_eq!(
        account.usage_credit_status(at).unwrap(),
        "on usage credits · balance 40"
    );
}

#[test]
fn every_page_at_80_by_24() {
    let shots = pages()
        .into_iter()
        .map(|(name, page)| (format!("{name}_80x24"), render(&mut app(page), 80, 24)))
        .collect();
    snapshots(shots);
}

fn press(app: &mut App, code: KeyCode) {
    app.key(KeyEvent::from(code));
}

#[test]
fn help_and_dialogs_sit_over_the_page() {
    let mut shots = Vec::new();
    let mut app = app(Page::Overview);
    press(&mut app, KeyCode::Char('?'));
    // Help lists ctrl-z only where a shell can resume slopmax.
    if cfg!(unix) {
        shots.push(("help_80x24".into(), render(&mut app, 80, 24)));
    }
    // The redeem dialog as `R` brings it up.
    let mut app = self::app(Page::Provider(Provider::Codex));
    press(&mut app, KeyCode::Char('R'));
    assert!(matches!(app.modal, Some(Modal::Confirm { .. })));
    shots.push(("confirm_80x24".into(), render(&mut app, 80, 24)));
    let mut app = self::app(Page::Settings);
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Down);
    shots.push(("strategy_120x36".into(), render(&mut app, 120, 36)));
    // Too short for each strategy's summary: they go one a line, inside
    // the border.
    shots.push(("strategy_80x13".into(), render(&mut app, 80, 13)));
    // A new key: shown whole, however long.
    let mut app = self::app(Page::Connections);
    app.modal = Some(Modal::Secret {
        title: "The key \"ci\"".into(),
        text: format!("sk-slopmax-{}", "0123456789abcdef".repeat(6)),
        note: "Shown this once. Clients present it as a bearer token or x-api-key.".into(),
    });
    shots.push(("secret_80x24".into(), render(&mut app, 80, 24)));
    // A long name keeps its end, where the cursor is, in view.
    let mut app = self::app(Page::Connections);
    press(&mut app, KeyCode::Char('a'));
    for c in "a-key-name-long-enough-to-run-past-the-edge-of-the-dialog-box".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    shots.push(("input_80x24".into(), render(&mut app, 80, 24)));
    snapshots(shots);
}

#[test]
fn a_long_confirmation_stays_inside_its_dialog() {
    let mut app = app(Page::Overview);
    app.modal = Some(Modal::Confirm {
        title: "Turn it off?".into(),
        body: "word ".repeat(400),
        yes: "Turn off".into(),
        action: crate::data::Action::Refresh,
    });
    // Drawing past the screen would panic; the keys stay on the last line.
    let screen = render(&mut app, 60, 14);
    assert!(screen.contains("y Turn off"), "{screen}");
}

#[test]
fn a_long_value_keeps_the_cursor_in_view() {
    let mut app = app(Page::Connections);
    app.modal = Some(Modal::Input {
        title: "New client key".into(),
        hint: "A name".into(),
        value: "x".repeat(200) + "END",
        input: Input::KeyName,
    });
    let screen = render(&mut app, 80, 24);
    assert!(screen.contains("END▏"), "{screen}");
}

#[test]
fn work_patterns_have_aligned_labels_values_and_notes_at_each_width() {
    let mut app = app(Page::Usage);
    let history = app.data.history[range_index(app.range)]
        .value
        .as_mut()
        .unwrap();
    history.utc_offset = Some(0);
    history.activity = vec![vec![0; 24]; 7];
    history.activity[4][14] = 9;
    history.activity[6][23] = 1;
    for (width, columns) in [(148, 4), (80, 4), (68, 2), (48, 2)] {
        let screen = render(&mut app, width, 110);
        let lines: Vec<_> = screen.lines().collect();
        let first = lines
            .iter()
            .position(|l| l.contains("Busiest hour"))
            .unwrap();
        let insights = [
            ("Busiest hour", "Fri 14:00", "9 requests"),
            ("Busiest day", "Friday", "90% of requests"),
            ("Most active", "Afternoons", "90% of requests"),
            ("Weekend share", "10%", "1 request"),
        ];
        for (i, (label, value, note)) in insights.into_iter().enumerate() {
            let row = first + (i / columns) * 4;
            let start = lines[row].find(label).unwrap();
            assert!(lines[row + 1][start..].starts_with(value), "{screen}");
            assert!(lines[row + 2][start..].starts_with(note), "{screen}");
        }
        let sunday = lines.iter().find(|line| line.contains("  Sun ")).unwrap();
        assert!(sunday.contains('▒'), "the 23:00 cell is missing at {width}");
    }
}

#[test]
fn stat_cards_keep_their_words_inside_at_80_and_120() {
    for (page, width, height) in [(Page::Usage, 80, 24), (Page::Usage, 120, 36)] {
        let mut app = app(page);
        let screen = render(&mut app, width, height);
        // Each card's right border follows its text.
        assert!(screen.contains("1 conversation"), "{screen}");
        assert!(!screen.contains("in 1 conversation"), "{screen}");
    }
    let mut app = app(Page::Performance);
    let screen = render(&mut app, 80, 24);
    assert!(screen.contains("Saved by failover"), "{screen}");
}

#[test]
fn a_cramped_terminal_says_so() {
    let mut app = app(Page::Overview);
    let screen = render(&mut app, 40, 10);
    assert!(screen.contains("Make the terminal larger"), "{screen}");
}

#[test]
fn before_the_daemon_answers_the_overview_says_it_is_looking() {
    let mut app = App::new(None);
    let screen = render(&mut app, 80, 24);
    assert!(screen.contains("Looking for slopmax"), "{screen}");
    assert!(screen.contains("connecting"), "{screen}");
}

#[test]
fn diagnostics_follow_settings_and_are_reachable_even_if_settings_fail() {
    let mut app = app(Page::Settings);
    let screen = render(&mut app, 148, 60);
    assert!(screen.find("Listens on").unwrap() < screen.find("Diagnostics").unwrap());
    assert!(screen.contains("slopmax account redeem codex@example.com"));
    press(&mut app, KeyCode::Char('d'));
    let screen = render(&mut app, 80, 14);
    assert!(
        app.on_diagnostics()
            && screen.contains("Diagnostics")
            && screen.contains("F5  Check again"),
        "{screen}"
    );
    assert!(footer(&screen).contains("F5 check again"));
    assert!(
        app.key(KeyEvent::from(KeyCode::F(5)))
            .contains(&crate::app::Cmd::Fetch(crate::data::What::Doctor))
    );
    press(&mut app, KeyCode::Char('g'));
    assert!(!app.on_diagnostics());
    assert!(render(&mut app, 80, 14).contains("Strategy"));
    app.data.settings.value = None;
    app.data.settings.error = Some("offline".into());
    let screen = render(&mut app, 80, 32);
    assert!(
        screen.contains("offline") && screen.contains("Grok Build"),
        "{screen}"
    );
}

#[test]
fn alerts_lead_the_overview_and_bang_returns_to_the_top() {
    let mut app = app(Page::Overview);
    let screen = render(&mut app, 80, 24);
    assert!(
        screen.find("Needs attention").unwrap() < screen.find("Claude   2 of 2 ready").unwrap(),
        "{screen}"
    );
    assert!(app.selected_attention().is_some());
    press(&mut app, KeyCode::End);
    render(&mut app, 80, 24);
    assert!(app.scroll > 0);
    press(&mut app, KeyCode::Char('!'));
    assert_eq!(render(&mut app, 80, 24), screen);
    assert_eq!((app.cursor, app.scroll), (0, 0));
}

#[test]
fn the_selected_row_scrolls_into_view() {
    let mut app = app(Page::Settings);
    render(&mut app, 80, 24);
    for _ in 0..9 {
        press(&mut app, KeyCode::Down);
    }
    let screen = render(&mut app, 80, 24);
    assert!(screen.contains("Codex WebSockets"), "{screen}");
}

#[test]
fn a_key_on_a_selection_out_of_view_scrolls_to_it_before_acting() {
    let mut app = app(Page::Provider(Provider::Claude));
    // The accounts come before the forecast: the first is in view as the
    // page opens.
    let screen = render(&mut app, 80, 24);
    assert!(screen.contains("Spare"), "{screen}");
    assert!(app.visible.as_ref().is_some_and(|rows| rows.contains(&0)));
    // Scrolled to the bottom, with the first account selected again.
    press(&mut app, KeyCode::End);
    render(&mut app, 80, 24);
    app.cursor = 0;
    assert!(
        app.visible.as_ref().is_some_and(|rows| !rows.contains(&0)),
        "{:?} at {}",
        app.visible,
        app.scroll
    );
    let id = app.selected_account().map(|a| a.id.clone()).unwrap();
    // The first `p` brings it into view; the next acts on it.
    assert_eq!(app.key(KeyEvent::from(KeyCode::Char('p'))), []);
    let screen = render(&mut app, 80, 24);
    assert!(screen.contains("Spare"), "{screen}");
    assert_eq!(
        app.key(KeyEvent::from(KeyCode::Char('p'))),
        [crate::app::Cmd::Act(crate::data::Action::Pin(id))]
    );
}

#[test]
fn overview_always_has_activity_even_before_the_first_request() {
    let mut app = app(Page::Overview);
    let today = range_index(HistoryRange::Today);
    let history = app.data.history[today].value.as_mut().unwrap();
    history.total.requests = 0;
    history.total.failed = 0;
    history.buckets.clear();
    app.data.latest.value.as_mut().unwrap().rows.clear();
    let screen = render(&mut app, 160, 60);
    assert!(screen.contains("Nothing yet today") && screen.contains("None yet"));
    assert!(screen.contains("Tokens by hour") && screen.contains("Latest requests"));
}

#[test]
fn overview_activity_cannot_be_collapsed_by_keyboard_or_mouse() {
    let mut app = app(Page::Overview);
    let screen = render(&mut app, 160, 60);
    assert!(screen.contains("Tokens by hour") && screen.contains("Latest requests"));
    assert!(!screen.to_lowercase().contains("hide activity"));
    assert!(
        !app.hits
            .iter()
            .any(|(_, hit)| *hit == Hit::Key(KeyCode::Char('t')))
    );
    for key in [KeyCode::Char('t'), KeyCode::Esc] {
        press(&mut app, key);
        assert_eq!(render(&mut app, 160, 60), screen);
    }
    app.data.history[range_index(HistoryRange::Today)].value = None;
    let loading = render(&mut app, 160, 60);
    assert!(loading.contains("Reading today's ledger") && loading.contains("Latest requests"));
    assert!(app.hits.iter().any(|(_, hit)| *hit == Hit::Latest(0)));
}

#[test]
fn what_lies_below_the_last_row_can_be_scrolled_to() {
    // The diagnostic report follows the proxy details.
    let mut app = app(Page::Settings);
    render(&mut app, 80, 24);
    press(&mut app, KeyCode::End);
    let screen = render(&mut app, 80, 24);
    assert!(
        screen.contains("Diagnostics") && screen.contains("Grok Build"),
        "{screen}"
    );
    assert_eq!(app.cursor, app.rows() - 1);
    // Back up a row keeps the view where it is until the row leaves it.
    let scroll = app.scroll;
    assert!(scroll > 0);
    // Activity remains reachable below the accounts on small screens.
    let mut app = self::app(Page::Overview);
    press(&mut app, KeyCode::Char('G'));
    let screen = render(&mut app, 80, 24);
    assert!(screen.contains("Latest requests"), "{screen}");
    // Down past the last row scrolls on, and the wheel scrolls without
    // moving the selection.
    let mut app = self::app(Page::Connections);
    render(&mut app, 80, 24);
    let rows = app.rows();
    for _ in 0..rows + 30 {
        press(&mut app, KeyCode::Down);
    }
    let screen = render(&mut app, 80, 24);
    assert!(screen.contains("Tailscale"), "{screen}");
    let mut app = self::app(Page::Overview);
    render(&mut app, 80, 24);
    let wheel = MouseEvent {
        kind: MouseEventKind::ScrollDown,
        column: 40,
        row: 10,
        modifiers: crossterm::event::KeyModifiers::NONE,
    };
    app.mouse(wheel);
    render(&mut app, 80, 24);
    assert_eq!((app.cursor, app.scroll), (0, 3));
}

#[test]
fn a_page_taller_than_the_first_canvas_is_drawn_whole() {
    let mut app = app(Page::Requests);
    if let Some(page) = &mut app.data.requests.value {
        let row = page.rows[0].clone();
        page.rows = vec![row; 600];
        page.matched = 600;
    }
    render(&mut app, 80, 24);
    press(&mut app, KeyCode::End);
    let screen = render(&mut app, 80, 24);
    assert_eq!(app.cursor, 599);
    assert!(screen.contains('▌'), "the last row is drawn: {screen}");
}

#[test]
fn wide_provider_opens_with_both_forecasts_and_the_selected_accounts_activity() {
    let mut app = app(Page::Provider(Provider::Claude));
    for selection in [0, 1] {
        app.cursor = selection;
        let screen = render(&mut app, 148, 50);
        assert!(
            screen.contains("Forecast") && screen.contains("Upcoming resets"),
            "{screen}"
        );
        assert!(
            screen.lines().any(|line| line.contains("5-hour")
                && line.contains("Weekly")
                && line.matches("left").count() == 2),
            "{screen}"
        );
        let name = &app.selected_account().unwrap().name;
        assert!(
            screen
                .lines()
                .any(|line| line.contains("Activity") && line.contains(name)),
            "{screen}"
        );
        assert!(screen.contains("Last day"), "{screen}");
        assert!(
            !screen.contains("% used") && !screen.contains("Left   Used"),
            "{screen}"
        );
        assert_eq!(app.scroll, 0);
    }
}

#[test]
fn shortcuts_keep_the_terminal_background_even_on_a_shaded_theme() {
    use ratatui::style::Color;
    let mut theme = Theme::plain();
    let shade = Color::Rgb(26, 29, 35);
    theme.surface = Some(shade);
    for (width, height, footer) in [(148, 50, 48), (80, 24, 23)] {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let mut app = app(Page::Overview);
        terminal
            .draw(|frame| draw(frame, &mut app, &theme, &now(), None))
            .unwrap();
        let buf = terminal.backend().buffer();
        assert!(
            app.hits
                .iter()
                .any(|(area, hit)| area.y == footer && matches!(hit, Hit::Key(KeyCode::Char('q'))))
        );
        let first = if app.sidebar_shown(width) {
            assert_eq!(buf[(0, footer)].bg, shade);
            super::SIDEBAR
        } else {
            0
        };
        for x in first..width {
            for y in footer..height {
                assert_eq!(buf[(x, y)].bg, Color::Reset, "{x}, {y}");
            }
        }
    }
}

#[test]
fn activity_changes_are_neutral_and_failures_stay_red() {
    use ratatui::style::{Color, Modifier};
    use slopmax_client::api::ledger::{PreviousTotals, Totals};
    let mut app = app(Page::Overview);
    app.range = HistoryRange::Today;
    let today = app.data.history[range_index(app.range)]
        .value
        .as_mut()
        .unwrap();
    today.total = Totals {
        requests: 10,
        failed: 2,
        input: 20,
        cost: 1.,
        ..Totals::default()
    };
    today.previous = Some(PreviousTotals {
        total: Totals {
            requests: 20,
            input: 10,
            cost: 1.,
            ..Totals::default()
        },
        rescued: 0,
        sessions: 0,
    });
    let mut terminal = Terminal::new(TestBackend::new(148, 60)).unwrap();
    for page in [Page::Overview, Page::Usage] {
        app.page = page;
        terminal
            .draw(|frame| draw(frame, &mut app, &Theme::plain(), &now(), None))
            .unwrap();
        let buf = terminal.backend().buffer();
        let has_label = |label: &str, color, modifier| {
            buf.content.windows(label.chars().count()).any(|cells| {
                cells.iter().zip(label.chars()).all(|(cell, ch)| {
                    cell.fg == color
                        && cell.modifier.contains(modifier)
                        && cell.symbol().starts_with(ch)
                })
            })
        };
        for label in ["▲ 100%", "▼ 50%", "±0%"] {
            assert!(
                has_label(label, Color::Reset, Modifier::DIM),
                "{label} should be neutral on {page:?}"
            );
        }
        if page == Page::Overview {
            assert!(has_label("2 failed", Color::Red, Modifier::empty()));
        }
    }
}

#[test]
fn tall_pages_align_the_title_and_shortcuts_with_the_sidebar() {
    let mut app = app(Page::Overview);
    let screen = render(&mut app, 148, 50);
    let lines: Vec<_> = screen.lines().collect();
    assert!(lines[1].contains("slopmax") && lines[1].contains("Overview"));
    assert!(lines[48].contains("live") && lines[48].contains("q quit"));
    assert!(
        [lines[0], lines[49]]
            .iter()
            .all(|l| l.trim_matches('"').trim().is_empty())
    );
}

#[test]
fn latest_requests_open_in_place_and_dragging_the_scrollbar_keeps_selection() {
    let mut app = app(Page::Overview);
    render(&mut app, 148, 60);
    let (rect, _) = app
        .hits
        .iter()
        .find(|(_, h)| *h == Hit::Latest(0))
        .copied()
        .unwrap();
    let mut click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.x,
        row: rect.y,
        modifiers: crossterm::event::KeyModifiers::NONE,
    };
    app.mouse(click);
    let Some(Modal::Request { row, .. }) = &app.modal else {
        panic!("missing request dialog")
    };
    assert_eq!(**row, app.data.latest.value.as_ref().unwrap().rows[0]);
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.page, Page::Overview);
    render(&mut app, 80, 16);
    let (track, max) = app
        .hits
        .iter()
        .find_map(|(r, h)| match h {
            Hit::Scroll(max) => Some((*r, *max)),
            _ => None,
        })
        .unwrap();
    click.column = track.x;
    click.row = track.y;
    app.mouse(click);
    click.kind = MouseEventKind::Drag(MouseButton::Left);
    click.row = track.bottom() - 1;
    app.mouse(click);
    assert_eq!((app.cursor, app.scroll), (0, max));
    click.kind = MouseEventKind::Up(MouseButton::Left);
    app.mouse(click);
    click.kind = MouseEventKind::Down(MouseButton::Left);
    click.row = track.y;
    app.mouse(click);
    assert_eq!(app.scroll, 0);
}

#[test]
fn a_missing_forecast_distinguishes_waiting_loading_and_failure() {
    let mut app = app(Page::Provider(Provider::Codex));
    assert!(render(&mut app, 80, 24).contains("Waiting for quota readings"));
    app.load();
    assert!(render(&mut app, 80, 24).contains("Loading forecast"));
    let slot = app.data.pools.get_mut(&Provider::Codex).unwrap();
    slot.finish(Err("offline".to_owned()), std::time::Instant::now());
    let screen = render(&mut app, 80, 24);
    assert!(
        screen.contains("Could not load forecast · offline")
            && screen.contains("codex@example.com")
    );
}

#[test]
fn connections_separates_account_access_from_limits_and_agent_configuration() {
    use slopmax_client::api::report::Condition;
    let mut app = app(Page::Connections);
    let report = app.data.report.as_mut().unwrap();
    report.accounts[0].condition = Condition::SignInNeeded {
        error: "expired".into(),
    };
    for width in [148, 80, 48] {
        let screen = render(&mut app, width, 80);
        for label in [
            "Provider accounts",
            "5 configured",
            "Spare",
            "spare@example.com",
            "Sign in again",
            "codex@example.com",
            "Signed in",
            "Limited",
            "Anthropic API",
            "Endpoint",
            "1 of 3 connected",
            "Claude Code",
            "not connected",
            "not installed",
        ] {
            assert!(
                screen.contains(label),
                "{label} missing at {width} columns\n{screen}"
            );
        }
    }
}

#[test]
fn empty_client_key_row_can_be_clicked() {
    let mut app = app(Page::Connections);
    app.data.keys.value = Some(vec![]);
    render(&mut app, 148, 50);
    let (rect, _) = app
        .hits
        .iter()
        .find(|(_, hit)| *hit == Hit::Row(app.first_key()))
        .copied()
        .unwrap();
    app.mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.x,
        row: rect.y,
        modifiers: crossterm::event::KeyModifiers::NONE,
    });
    assert_eq!((app.page, app.key_index()), (Page::Connections, Some(0)));
    let screen = render(&mut app, 80, 13);
    assert!(
        screen.contains("▌No keys yet") && footer(&screen).contains("add key"),
        "{screen}"
    );
    assert!(!footer(&screen).contains("revoke"));
    press(&mut app, KeyCode::Home);
    let screen = render(&mut app, 148, 50);
    for text in [
        "Claude Code",
        "Client keys",
        "Other machines",
        "Add an account",
        "slopmax login anthropic --key",
        "ChatGPT subscription",
    ] {
        assert!(screen.contains(text), "{screen}");
    }
}

#[test]
fn usage_ranks_the_same_models_by_volume_or_value_and_inspects_each_day() {
    let mut app = app(Page::Usage);
    let history = app.data.history[range_index(app.range)]
        .value
        .as_mut()
        .unwrap();
    history.models[2].totals.input += 100_000;
    history.total.input += 100_000;
    let days = history.buckets.len();
    let text = render(&mut app, 148, 62);
    assert!(text.find("gpt-6-sol").unwrap() < text.find("claude-fable-5-1").unwrap());
    let columns: Vec<_> = text
        .lines()
        .filter(|l| l.contains("Share") && l.contains("API value"))
        .map(|l| l.split("API value").next().unwrap().chars().count())
        .collect();
    assert_eq!(columns.len(), 4, "{text}");
    assert!(columns.iter().all(|col| *col == columns[0]));
    press(&mut app, KeyCode::Char('m'));
    let text = render(&mut app, 148, 62);
    assert!(text.contains("API value by day"));
    assert!(text.find("gpt-6-sol").unwrap() > text.find("claude-fable-5-1").unwrap());
    let (rect, _) = app
        .hits
        .iter()
        .find(|(_, hit)| *hit == Hit::Bucket(0))
        .copied()
        .unwrap();
    app.mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.x,
        row: rect.y,
        modifiers: crossterm::event::KeyModifiers::NONE,
    });
    assert_eq!(app.usage_bucket, Some(0));
    press(&mut app, KeyCode::Char('['));
    assert_eq!(app.usage_bucket, Some(days - 1));
    press(&mut app, KeyCode::Char('r'));
    assert_eq!(app.usage_bucket, None);
    assert_eq!(app.range, HistoryRange::Month);
}

/// All time over `days` days since November 15th, busier on weekdays.
fn all_time(app: &mut App, days: usize) {
    use slopmax_client::api::ledger::{Daily, DailyRate, DayTotals, Grain, YearToDate};
    app.range = HistoryRange::All;
    let slot = &mut app.data.history[range_index(HistoryRange::All)];
    let history = slot.value.as_mut().unwrap();
    let day = |i: usize| DayTotals {
        tokens: if i % 7 < 2 { 40_000_000 } else { 900_000_000 },
        requests: 100,
        cost: if i % 7 < 2 { 20. } else { 400. },
        covered: if i % 7 < 2 { 20. } else { 400. },
        fees: 17.5,
        unpriced: 0,
    };
    let of_day = history.buckets.last().unwrap().clone();
    let split = history.providers.len();
    history.range = HistoryRange::All;
    history.grain = Some(Grain::Day);
    history.buckets = (0..days)
        .map(|i| {
            let mut bucket = of_day.clone();
            let part = |whole: f64| {
                (0..split)
                    .map(|k| if k == 0 { whole } else { 0. })
                    .collect()
            };
            bucket.label = format!("D{i}");
            bucket.requests = 100;
            bucket.tokens = part(day(i).tokens as f64);
            bucket.costs = Some(part(day(i).cost));
            bucket.cost = day(i).cost;
            bucket
        })
        .collect();
    history.total.input = 0;
    history.total.output = 0;
    history.total.cache_write = 0;
    history.total.cache_read = (0..days).map(|i| day(i).tokens).sum();
    history.total.requests = 100 * days as u64;
    history.total.cost = (0..days).map(|i| day(i).cost).sum();
    let rate = |days| DailyRate {
        days,
        tokens: 650e6,
        requests: 100.,
        cost: 291.43,
        unpriced: 0,
    };
    history.daily = Some(Box::new(Daily {
        since: "2026-11-15".into(),
        days: (0..days).map(day).collect(),
        active_days: days as u64,
        streak: 12,
        longest_streak: 18,
        average: Some(rate(days as u64 - 1)),
        pace: Some(rate(30)),
        year: Some(YearToDate {
            year: 2026,
            tokens: 30_000_000_000,
            cost: 13_698.,
            projected_tokens: 30_650_000_000.,
            projected_cost: 13_989.,
            unpriced: 3,
        }),
    }));
}

#[test]
fn all_time_adds_averages_records_and_value_against_fees() {
    let mut shots = Vec::new();
    for (width, height) in [(120, 70), (64, 90)] {
        let mut app = app(Page::Usage);
        all_time(&mut app, 47);
        let screen = render(&mut app, width, height);
        for said in [
            "Averages and estimates",
            "365 days",
            "2026 by Dec 31",
            "Biggest day",
        ] {
            assert!(screen.contains(said), "{width}: no {said}\n{screen}");
        }
        shots.push((format!("usage_all_time_{width}x{height}"), screen));
    }
    snapshots(shots);
}

#[test]
fn a_long_chart_in_a_narrow_terminal_keeps_its_last_days() {
    let mut app = app(Page::Usage);
    all_time(&mut app, 90);
    render(&mut app, 60, 60);
    let buckets: Vec<usize> = app
        .hits
        .iter()
        .filter_map(|(_, hit)| match hit {
            Hit::Bucket(i) => Some(*i),
            _ => None,
        })
        .collect();
    assert_eq!(buckets.len(), 45, "two days to a column");
    assert!(*buckets.last().unwrap() >= 88);
}

#[test]
fn each_account_has_its_own_selectable_row_below_the_limits() {
    let mut app = app(Page::Overview);
    let first = app.attention().len();
    let second = app.roster()[1].id.clone();
    for width in [80, 120, 148, 200] {
        let screen = render(&mut app, width, 50);
        let group = screen.split_once("Claude   2 of 2 ready").unwrap().1;
        assert_eq!(group.matches("Spare").count(), 1, "{screen}");
        assert!(
            !group.contains("% used") && !group.contains("Larger plans"),
            "{screen}"
        );
        let header = screen
            .lines()
            .find(|l| l.contains("Claude   2 of 2 ready"))
            .unwrap();
        let column = |line: &str, tag: &str| line.split_once(tag).unwrap().0.chars().count();
        let reset = column(header, "Next reset");
        let weekly = group.lines().find(|l| l.contains("Weekly ")).unwrap();
        assert!(
            weekly.contains("59% left") && weekly.contains("2h30m") && !weekly.contains("70%"),
            "{screen}"
        );
        assert_eq!(reset, column(weekly, "↻"), "{screen}");
        let row = group.lines().find(|l| l.contains("Spare")).unwrap();
        assert!(
            row.contains("88%")
                && row.contains("70%")
                && row.contains("→ Next")
                && row.contains('—'),
            "{screen}"
        );
        assert!(
            group
                .lines()
                .any(|l| l.contains("Account") && l.contains("Status") && l.contains("Fable left")),
            "{screen}"
        );
        let bounds = |index| {
            app.hits
                .iter()
                .find(|(_, h)| *h == Hit::Row(index))
                .unwrap()
                .0
        };
        let (left, right) = (bounds(first), bounds(first + 1));
        assert_eq!(left.x, right.x);
        assert_eq!(left.bottom(), right.y);
    }
    let rect = app
        .hits
        .iter()
        .find(|(_, h)| *h == Hit::Row(first + 1))
        .unwrap()
        .0;
    app.mouse(left_click(rect.x + 3, rect.y));
    assert_eq!(app.cursor, first + 1);
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.selected_account().unwrap().id, second);
}

#[test]
fn equal_plan_sizes_and_unknown_ratios_both_count_accounts_equally() {
    let mut app = app(Page::Overview);
    let pool = &mut app.data.report.as_mut().unwrap().pools[0];
    for share in pool.shares.values_mut() {
        *share = 0.5;
    }
    assert_eq!(
        super::provider::pool_basis(pool),
        "Each account counts equally"
    );
    pool.shares.clear();
    assert_eq!(
        super::provider::pool_basis(pool),
        "Each account counts equally"
    );
}

#[test]
fn overview_separates_balances_and_caps_and_opens_the_exact_account() {
    use slopmax_client::api::report::UsageCredits;
    let mut app = app(Page::Overview);
    let accounts = &mut app.data.report.as_mut().unwrap().accounts;
    accounts[0].usage_credits = Some(UsageCredits {
        currency: Some("USD".into()),
        used: Some(4.),
        limit: Some(100.),
        balance: Some(184.25),
        granted: Some(200.),
        available: true,
        ..Default::default()
    });
    accounts[1].usage_credits = Some(UsageCredits {
        currency: Some("USD".into()),
        used: Some(0.),
        limit: Some(0.),
        ..Default::default()
    });
    let codex = accounts
        .iter_mut()
        .find(|a| a.provider == Provider::Codex)
        .unwrap();
    codex.usage_credits = Some(UsageCredits {
        balance: Some(42.),
        available: true,
        ..Default::default()
    });
    for width in [48, 80, 120, 148] {
        let screen = render(&mut app, width, 100);
        let claude = screen.split_once("Claude   2 of 2 ready").unwrap().1;
        let (claude, codex) = claude.split_once("ChatGPT").unwrap();
        let codex = codex.split_once("Today").unwrap().0;
        assert!(
            claude.contains("5-hour session") && claude.contains("Weekly"),
            "{screen}"
        );
        assert!(
            claude.find("Weekly").unwrap() < claude.find("Usage credits").unwrap(),
            "{screen}"
        );
        assert!(
            codex.contains("Usage credits") && codex.contains("42 credits"),
            "{screen}"
        );
        assert_eq!(claude.matches("Usage credits").count(), 1, "{screen}");
        assert!(
            !claude.contains("Monthly cap") && !claude.contains("Balance by account"),
            "{screen}"
        );
        assert!(
            claude.lines().any(|l| l.contains("Usage credits")
                && l.contains("92% left")
                && !l.contains("4%")),
            "{screen}"
        );
        for detail in ["$184.25 / $200", "92%", "$0.00 cap", "$184.25"] {
            assert!(
                claude.contains(detail) && !codex.contains(detail),
                "{detail} at {width}: {screen}"
            );
        }
        assert!(
            !claude.contains("42 credits") && !screen.contains("$42.00"),
            "{screen}"
        );
    }
    let (rect, _) = app
        .hits
        .iter()
        .find(|(_, h)| *h == Hit::CreditAccount(app.attention().len() + 1))
        .copied()
        .unwrap();
    let id = app.roster()[1].id.clone();
    app.mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: rect.x,
        row: rect.y,
        modifiers: crossterm::event::KeyModifiers::NONE,
    });
    assert_eq!(app.page, Page::Provider(Provider::Claude));
    assert_eq!(app.selected_account().unwrap().id, id);
}

#[test]
fn single_subscription_gets_quota_and_provider_scoped_history_without_duplicate_balances() {
    use slopmax_client::api::report::{Condition, UsageCredits};
    let mut app = app(Page::Provider(Provider::Codex));
    let report = app.data.report.as_mut().unwrap();
    let account = report
        .accounts
        .iter_mut()
        .find(|a| a.provider == Provider::Codex)
        .unwrap();
    account.windows.remove(0);
    account.condition = Condition::Ready;
    account.usage_credits = Some(UsageCredits {
        available: true,
        balance: Some(12345.678901),
        approx_local_messages: Some([3100, 16000]),
        approx_cloud_messages: Some([500, 3100]),
        ..Default::default()
    });
    for w in [48, 80, 120, 178] {
        let text = render(&mut app, w, 90);
        for label in [
            "Quota",
            "Weekly",
            "Reset in",
            "Usage credits",
            "12,345.68 credits",
            "Forecast",
            "ChatGPT · Last 30 days",
            "Daily tokens",
            "Token share",
            "gpt-6-sol",
        ] {
            assert!(text.contains(label), "missing {label} at {w}: {text}");
        }
        assert_eq!(text.matches("12,345.68").count(), 1);
        assert!(
            !text.contains("5-hour")
                && !text.contains("claude-opus")
                && !text.contains("12345.678901"),
            "{text}"
        );
        assert!(
            text.contains("3,100–16,000") && text.contains("500–3,100"),
            "{text}"
        );
    }
}

#[test]
fn a_cap_or_an_inconsistent_grant_never_substitutes_for_the_wallet_total() {
    use slopmax_client::api::report::UsageCredits;
    let mut app = app(Page::Overview);
    for granted in [None, Some(0.), Some(40.)] {
        let account = app
            .data
            .report
            .as_mut()
            .unwrap()
            .accounts
            .iter_mut()
            .find(|a| a.provider == Provider::Codex)
            .unwrap();
        account.usage_credits = Some(UsageCredits {
            balance: Some(42.),
            available: true,
            granted,
            used: Some(8.),
            limit: Some(100.),
            ..Default::default()
        });
        let text = render(&mut app, 150, 75);
        let row = text.lines().find(|s| s.contains("Usage credits")).unwrap();
        assert!(row.contains("42 credits") && !row.contains('%'), "{row}");
    }
}

#[test]
fn live_credit_readings_stay_on_the_provider_outside_the_usage_range() {
    use slopmax_client::api::report::UsageCredits;
    let mut app = app(Page::Usage);
    let accounts = &mut app.data.report.as_mut().unwrap().accounts;
    accounts[0].usage_credits = Some(UsageCredits {
        currency: Some("USD".into()),
        used: Some(3.25),
        limit: Some(50.),
        balance: Some(67.5),
        granted: Some(100.),
        non_promo_used: Some(12.5),
        ..Default::default()
    });
    let codex = accounts
        .iter_mut()
        .find(|a| a.provider == Provider::Codex)
        .unwrap();
    codex.usage_credits = Some(UsageCredits {
        balance: Some(40.),
        ..Default::default()
    });
    for width in [48, 80, 120, 148] {
        let screen = render(&mut app, width, 75);
        assert!(screen.contains("Models"), "{screen}");
        for detail in [
            "Usage credits",
            "This month",
            "$3.25",
            "Prepaid used",
            "$12.50",
            "$67.50",
            "40 credits",
        ] {
            assert!(
                !screen.contains(detail),
                "{detail} on Usage at {width}: {screen}"
            );
        }
    }
    app.range = HistoryRange::Today;
    app.data.history[range_index(app.range)]
        .value
        .as_mut()
        .unwrap()
        .total = Default::default();
    let screen = render(&mut app, 120, 36);
    assert!(
        screen.contains("Nothing in this span") && !screen.contains("Usage credits"),
        "{screen}"
    );
    app.page = Page::Provider(Provider::Claude);
    for width in [48, 80, 120, 148] {
        let screen = render(&mut app, width, 85);
        for detail in [
            "This month",
            "$3.25",
            "$50.00",
            "Prepaid used",
            "$12.50",
            "$67.50",
        ] {
            assert!(
                screen.contains(detail),
                "{detail} missing at {width}: {screen}"
            );
        }
        assert!(!screen.contains("40 credits"), "{screen}");
    }
}

#[test]
fn missing_prices_do_not_become_a_zero_dollar_peak() {
    let mut app = app(Page::Usage);
    let history = app.data.history[range_index(app.range)]
        .value
        .as_mut()
        .unwrap();
    history.total.unpriced = history.total.requests;
    history.total.cost = 0.;
    history.token_costs = None;
    press(&mut app, KeyCode::Char('m'));
    let screen = render(&mut app, 120, 36);
    assert!(screen.contains("No prices for these models"), "{screen}");
    assert!(!screen.contains("Peak  "));
}

#[test]
fn clicks_land_on_what_was_drawn() {
    let mut app = app(Page::Overview);
    render(&mut app, 120, 36);
    let usage = app
        .hits
        .iter()
        .find(|(_, hit)| *hit == Hit::Page(5))
        .map(|(rect, _)| *rect)
        .expect("the sidebar's sixth row");
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: usage.x + 3,
        row: usage.y,
        modifiers: crossterm::event::KeyModifiers::NONE,
    };
    // With help up, a click closes it and nothing underneath.
    app.help = true;
    app.mouse(click);
    assert!(!app.help);
    assert_eq!(app.page, Page::Overview);
    app.mouse(click);
    assert_eq!(app.page, Page::Usage);
}

/// Tall terminals leave a blank margin below the footer.
fn footer(screen: &str) -> &str {
    screen
        .lines()
        .rev()
        .find(|line| !line.trim_matches('"').trim().is_empty())
        .unwrap_or_default()
}

#[test]
fn hints_show_only_keys_that_work_on_the_selection() {
    let mut app = app(Page::Overview);
    press(&mut app, KeyCode::Char('!'));
    // The first item that wants a look is only to look at.
    let screen = render(&mut app, 120, 36);
    assert!(!footer(&screen).contains("redeem"), "{screen}");
    press(&mut app, KeyCode::Down);
    let screen = render(&mut app, 120, 36);
    assert!(footer(&screen).contains("R redeem"), "{screen}");
    // Spare holds no limit reset; claude@example.com doesn't either.
    let mut app = self::app(Page::Provider(Provider::Claude));
    let screen = render(&mut app, 120, 36);
    assert!(!footer(&screen).contains("redeem"), "{screen}");
    // Hints that don't fit are left out whole.
    let mut app = self::app(Page::Provider(Provider::Codex));
    let screen = render(&mut app, 80, 24);
    let last = footer(&screen).trim_matches('"').trim_end();
    assert!(last.ends_with("q quit"), "{last:?}");
}

#[test]
fn a_limit_that_has_passed_is_not_read_as_limited() {
    let report = app(Page::Overview).data.report.unwrap();
    let before = now();
    let after = Now {
        at: "2026-11-01T13:00:00Z".parse().unwrap(),
        ..before
    };
    // codex@example.com is limited until 12:00.
    let (headline, detail, _) = super::overview::standing(&report, &before);
    assert_eq!(headline, "4 of 5 accounts are ready");
    assert!(detail.is_some_and(|d| d.contains("1 limited")));
    let (headline, detail, _) = super::overview::standing(&report, &after);
    assert_eq!(headline, "All 5 accounts are ready");
    assert!(detail.is_none());
    let mut report = report;
    for pool in &mut report.pools {
        pool.next = None;
    }
    let (text, _, _) = super::provider::next_line(&report, Provider::Codex, &before);
    assert!(text.contains("until 12:00"), "{text}");
    let (text, _, _) = super::provider::next_line(&report, Provider::Codex, &after);
    assert!(!text.contains("until"), "{text}");
}

#[test]
fn a_dialog_closed_as_it_comes_in_leaves_nothing_moving() {
    let mut app = app(Page::Overview);
    let mut fx = Effects::default();
    press(&mut app, KeyCode::Char('?'));
    render_fx(&mut app, &mut fx, 80, 24);
    assert!(fx.running(), "help resolves out of the page");
    // Closed before it was all in: no frames keep coming for it.
    press(&mut app, KeyCode::Esc);
    render_fx(&mut app, &mut fx, 80, 24);
    assert!(!fx.running());
    // Nor when the terminal is made too small to draw it.
    press(&mut app, KeyCode::Char('?'));
    render_fx(&mut app, &mut fx, 80, 24);
    assert!(fx.running());
    render_fx(&mut app, &mut fx, 40, 10);
    assert!(!fx.running());
    // With room again, it comes in anew.
    render_fx(&mut app, &mut fx, 80, 24);
    assert!(fx.running());
}

fn left_click(column: u16, row: u16) -> MouseEvent {
    MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: crossterm::event::KeyModifiers::NONE,
    }
}

#[test]
fn mouse_closes_the_request_at_the_rendered_label_even_after_resizing() {
    use ratatui::layout::Position;
    let mut app = app(Page::Requests);
    for (width, height, offset) in [(148, 50, 0), (80, 13, 8), (48, 12, 3)] {
        press(&mut app, KeyCode::Enter);
        render(&mut app, 120, 36);
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| draw(frame, &mut app, &Theme::plain(), &now(), None))
            .unwrap();
        let areas = app.dialog_areas.unwrap();
        let close = areas.dismiss;
        let buf = terminal.backend().buffer();
        let label = (close.x..close.right())
            .map(|x| buf[(x, close.y)].symbol())
            .collect::<String>();
        assert_eq!(label, "esc close");
        for x in close.x..close.right() {
            assert!(app.clickable(Position::new(x, close.y)));
        }
        let inside = left_click(areas.outer.x + 2, areas.outer.y + 2);
        assert!(!app.clickable(Position::new(inside.column, inside.row)));
        app.mouse(inside);
        assert!(matches!(app.modal, Some(Modal::Request { .. })));
        if height < 20 {
            app.mouse(MouseEvent {
                kind: MouseEventKind::ScrollDown,
                ..inside
            });
            assert!(matches!(app.modal, Some(Modal::Request { scroll: 3, .. })));
        }
        assert!(app.mouse(left_click(close.x + offset, close.y)).is_empty());
        assert!(app.modal.is_none());
    }
}

#[test]
fn outside_click_dismisses_without_triggering_the_page_underneath() {
    let mut app = app(Page::Requests);
    press(&mut app, KeyCode::Enter);
    render(&mut app, 148, 50);
    let (link, _) = app
        .hits
        .iter()
        .find(|(_, h)| *h == Hit::Page(0))
        .copied()
        .unwrap();
    let click = left_click(link.x, link.y);
    for kind in [
        MouseEventKind::Down(MouseButton::Right),
        MouseEventKind::Drag(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        app.mouse(MouseEvent { kind, ..click });
        assert!(app.modal.is_some());
    }
    let cursor = app.cursor;
    assert!(app.mouse(click).is_empty());
    assert!(app.modal.is_none());
    assert_eq!(app.page, Page::Requests);
    assert_eq!(app.cursor, cursor);
    render(&mut app, 148, 50);
    app.mouse(click);
    assert_eq!(app.page, Page::Overview);
}

#[test]
fn modal_mouse_cancel_never_submits_or_loses_a_one_time_secret() {
    for (name, put) in overlays() {
        if !matches!(name, "confirm" | "strategy" | "input" | "secret") {
            continue;
        }
        let mut app = app(Page::Settings);
        put(&mut app);
        render(&mut app, 80, 24);
        if name == "secret" {
            assert!(app.dialog_areas.is_none());
            app.mouse(left_click(0, 0));
            assert!(matches!(app.modal, Some(Modal::Secret { .. })));
        } else {
            let close = app.dialog_areas.unwrap().dismiss;
            assert!(app.mouse(left_click(close.right() - 1, close.y)).is_empty());
            assert!(app.modal.is_none(), "{name}");
        }
    }
}

#[test]
fn a_request_too_long_for_the_screen_scrolls_and_says_how_to_close_it() {
    let mut app = app(Page::Requests);
    press(&mut app, KeyCode::Enter);
    let screen = render(&mut app, 80, 24);
    assert!(screen.contains("esc close"), "{screen}");
    assert!(!screen.contains("scroll   esc"), "{screen}");
    let screen = render(&mut app, 80, 13);
    assert!(screen.contains("↑↓ scroll   esc close"), "{screen}");
    // Scrolled past its end, it stops at its last field.
    press(&mut app, KeyCode::End);
    render(&mut app, 80, 13);
    let Some(Modal::Request { scroll, .. }) = &app.modal else {
        panic!("still open: {:?}", app.modal);
    };
    assert!(*scroll > 0 && *scroll < 20, "{scroll}");
    let screen = render(&mut app, 80, 13);
    assert!(screen.contains("Session"), "{screen}");
}

/// The screen with a report of no accounts, and nothing fetched.
fn empty(page: Page) -> App {
    let mut app = App::new(None);
    app.data.link = Link::Live("0.14.0".into());
    let mut report: Report = fixture("system.status.ok");
    report.accounts.clear();
    report.pools.clear();
    report.nudges.clear();
    report.update = None;
    app.data.report = Some(report);
    app.page = page;
    app.frozen = Some(now().at);
    app
}

/// The screen before the daemon has said anything.
fn bare(page: Page) -> App {
    let mut app = App::new(None);
    app.page = page;
    app.frozen = Some(now().at);
    app
}

/// Something put over a page, by name.
type Overlay = (&'static str, fn(&mut App));

fn overlay(name: &'static str, put: fn(&mut App)) -> Overlay {
    (name, put)
}

/// What can be over a page: nothing, help, each dialog, toasts too long
/// for their box, a view scrolled as far as it goes, and a filter.
fn overlays() -> Vec<Overlay> {
    vec![
        overlay("nothing", |_| {}),
        overlay("help", |app| app.help = true),
        overlay("confirm", |app| {
            app.modal = Some(Modal::Confirm {
                title: "Redeem a limit reset on someone@a-rather-long-domain.example?".into(),
                body: "word ".repeat(60),
                yes: "Redeem".into(),
                action: crate::data::Action::Refresh,
            });
        }),
        overlay("input", |app| {
            app.modal = Some(Modal::Input {
                title: "Session memory".into(),
                hint: "How long a session keeps going to the account it started on, \
                       in minutes; a session quiet for longer starts over"
                    .into(),
                value: "x".repeat(90),
                input: Input::Minutes("sessionMinutes"),
            });
        }),
        overlay("strategy", |app| {
            app.modal = Some(Modal::Strategy { selected: 2 });
        }),
        overlay("secret", |app| {
            app.modal = Some(Modal::Secret {
                title: "The key \"ci\"".into(),
                text: format!("sk-slopmax-{}", "0123456789abcdef".repeat(6)),
                note: "Shown this once. Clients present it as a bearer token or x-api-key.".into(),
            });
        }),
        overlay("request", |app| {
            let page: RequestPage = fixture("usage.requests.ok");
            app.modal = Some(Modal::Request {
                row: Box::new(page.rows[0].clone()),
                scroll: 0,
            });
        }),
        overlay("request scrolled", |app| {
            let page: RequestPage = fixture("usage.requests.ok");
            app.modal = Some(Modal::Request {
                row: Box::new(page.rows[1].clone()),
                scroll: u16::MAX,
            });
        }),
        overlay("toasts", |app| {
            app.toast("x".repeat(300), Tone::Bad);
            app.toast(format!("Wrote {}", "/a/b".repeat(40)), Tone::Good);
        }),
        overlay("bottom", |app| {
            app.key(KeyEvent::from(KeyCode::End));
            app.key(KeyEvent::from(KeyCode::Up));
        }),
        overlay("filtering", |app| {
            app.filtering = true;
            app.filter = "nothing matches this".into();
        }),
    ]
}

/// A screen made for a page, by what it holds.
type Maker = (&'static str, fn(Page) -> App);

#[test]
fn nothing_panics_at_the_smallest_sizes_with_or_without_data() {
    let makers: [Maker; 3] = [("full", app), ("empty", empty), ("bare", bare)];
    for (data, make) in makers {
        for (name, page) in pages() {
            for (overlay, put) in overlays() {
                for (width, height) in [(48, 12), (49, 13), (60, 16)] {
                    let what = format!("{name} {data} {overlay} {width}x{height}");
                    let drawn = std::panic::catch_unwind(|| {
                        let mut app = make(page);
                        put(&mut app);
                        render(&mut app, width, height);
                        // Again with effects, the page coming in.
                        let mut app = make(page);
                        app.entered = true;
                        put(&mut app);
                        let mut fx = Effects::default();
                        render_fx(&mut app, &mut fx, width, height);
                        render_fx(&mut app, &mut fx, width, height);
                    });
                    assert!(drawn.is_ok(), "panicked drawing {what}");
                }
            }
        }
    }
}

#[test]
fn the_sidebar_shows_the_mark_as_an_image_where_the_terminal_can() {
    let mut app = app(Page::Overview);
    app.logo = true;
    let mut terminal = Terminal::new(TestBackend::new(120, 36)).unwrap();
    terminal
        .draw(|frame| draw(frame, &mut app, &Theme::plain(), &now(), None))
        .unwrap();
    let buf = terminal.backend().buffer();
    // Four by two placeholder cells where the diamond was, the name and
    // place beside them.
    for (x, y) in [(2, 1), (5, 1), (2, 2), (5, 2)] {
        assert!(buf[(x, y)].symbol().starts_with('\u{10EEEE}'), "{x},{y}");
    }
    let row = |y: u16| (0..24).map(|x| buf[(x, y)].symbol()).collect::<String>();
    assert!(row(1).ends_with(" slopmax          "), "{:?}", row(1));
    assert!(row(2).contains("this machine"));
    assert!(!row(1).contains('◆'));
}

#[test]
fn only_what_can_be_clicked_gets_a_hand() {
    let mut app = app(Page::Overview);
    render(&mut app, 120, 36);
    let (page, _) = app
        .hits
        .iter()
        .find(|(_, hit)| matches!(hit, Hit::Page(_)))
        .copied()
        .unwrap();
    let on = ratatui::layout::Position::new(page.x + 1, page.y);
    assert!(app.clickable(on));
    assert!(!app.clickable(ratatui::layout::Position::new(119, 35)));
    app.help = true;
    assert!(!app.clickable(on));
}

#[test]
fn overview_tracks_the_report_without_resetting_a_stale_pool() {
    let mut app = app(Page::Overview);
    let report = app.data.report.as_mut().unwrap();
    report.pools[0].windows[0].resets_at = Some(now().at);
    report.pools[0].windows[1].used = 99.8;
    let screen = render(&mut app, 80, 24);
    assert!(screen.contains("Awaiting update"), "{screen}");
    assert!(
        screen.contains("<1% left") && !screen.contains("% used"),
        "{screen}"
    );
    assert!(screen.contains("88%"), "{screen}");
}

#[test]
fn long_rosters_keep_their_units_above_the_visible_accounts() {
    let mut app = app(Page::Overview);
    let report = app.data.report.as_mut().unwrap();
    report.accounts = vec![report.accounts[0].clone(); 30];
    app.scroll = 11;
    let screen = render(&mut app, 80, 16);
    let heading = screen.lines().nth(1).unwrap();
    assert!(
        heading.contains("Claude")
            && heading.contains("ready")
            && heading.contains("5h left")
            && heading.contains("7d left"),
        "{screen}"
    );
}

#[test]
fn monthly_quota_gets_its_own_slot_and_compact_rows_keep_reset_labels() {
    let mut app = app(Page::Overview);
    let account = &mut app.data.report.as_mut().unwrap().accounts[0];
    let mut window = account.windows[0].clone();
    window.span = slopmax_client::api::Span::Month;
    window.used = 62.5;
    account.windows.push(window);
    let screen = render(&mut app, 48, 36);
    assert!(
        screen.contains("30d  37% left") && !screen.contains("% used"),
        "{screen}"
    );
    assert!(screen.contains("reset in 2h30m"), "{screen}");
    let wide = render(&mut app, 160, 36);
    assert!(
        wide.contains("Monthly left")
            && wide
                .lines()
                .any(|row| row.contains("Spare") && row.contains("37%")),
        "{wide}"
    );
}
