//! `slopmax setup`: from nothing to a running proxy, step by step. It
//! connects accounts (importing logins, signing in, or taking API keys),
//! chooses how requests are routed, points the agents at the proxy, and
//! starts it at login.
//!
//! Every question has a flag, so the same setup runs unattended
//! (`--yes`): an agent asked to set slopmax up can do it without a
//! terminal, and a server can be set up from a script.

use std::io::IsTerminal;

use anyhow::{Context, Result, bail};

use super::accounts::{Login, login};
use super::remote;
use super::signin;
use crate::term;
use crate::ui;
use slopmax_core::account::{Endpoint, Store};
use slopmax_core::agent::{self, AGENTS, Agent, Wiring};
use slopmax_core::auth;
use slopmax_core::auth::LoginOptions;
use slopmax_core::background::{self, Daemon};
use slopmax_core::config::{Config, Strategy};
use slopmax_core::import::{self, Source};
use slopmax_core::net::Origins;
use slopmax_core::provider::ProviderId;
use slopmax_core::service::Manager;
use slopmax_core::wire::Dialect;

/// How the setup answers its questions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answers {
    /// Ask on the terminal, except what the flags already answer.
    Ask,
    /// Never ask: the flags, else the recommended defaults (`--yes`).
    Defaults,
}

impl Answers {
    /// Asks a yes/no question; the recommended answer is `default`.
    fn confirm(self, question: &str, default: bool) -> Result<bool> {
        if self == Self::Defaults {
            return Ok(default);
        }
        Ok(term::confirm(&format!("  {question}"), default)?)
    }
}

/// What the flags decided before the setup starts; what they leave open is
/// asked, or, with `--yes`, takes its default.
#[derive(Default)]
pub struct Plan {
    /// `--import`: where to take logins from.
    pub import: Option<Vec<Source>>,
    /// `--adopt`: refresh CLIProxyAPI's logins here rather than follow them.
    pub own: bool,
    /// `--login`: subscriptions to sign in to.
    pub login: Option<Vec<ProviderId>>,
    /// `--keys-from-env`: add the API keys set in ANTHROPIC_API_KEY,
    /// OPENAI_API_KEY, and XAI_API_KEY.
    pub keys_from_env: bool,
    pub strategy: Option<Strategy>,
    pub affinity: Option<bool>,
    /// `--agents`: the agents to point at the proxy; none for an empty list.
    pub agents: Option<Vec<&'static dyn Agent>>,
    /// `--no-service`: don't start slopmax at login.
    pub no_service: bool,
    /// `--hub`: use the slopmax on another machine instead, and set up
    /// nothing else; empty to look for one (`--find-hub`).
    pub hub: Option<String>,
    /// `--hub-key`: with `--hub`, the key the hub takes.
    pub key: Option<String>,
    /// `--key-name`: with `--hub`, the name of a key the hub's owner key makes.
    pub name: Option<String>,
    /// A first run: look for a hub on the tailnet before anything else.
    pub discover: bool,
}

/// How long a first run looks for hubs on the tailnet.
const DISCOVERY: std::time::Duration = std::time::Duration::from_secs(3);

/// The environment variable each key provider's key is read from.
const KEY_ENV: &[(ProviderId, &str)] = &[
    (ProviderId::Anthropic, "ANTHROPIC_API_KEY"),
    (ProviderId::OpenAI, "OPENAI_API_KEY"),
    (ProviderId::Xai, "XAI_API_KEY"),
];

/// `claude-code,codex` → sources; `none` → none.
pub fn sources(list: &str) -> Result<Vec<Source>> {
    names(list)
        .map(|name| {
            name.parse().map_err(|_| {
                anyhow::anyhow!(
                    "--import takes claude-code, codex, cliproxyapi, all, or none (comma-separated), got {name:?}"
                )
            })
        })
        .collect()
}

/// `claude,codex` → subscriptions to sign in to.
pub fn subscriptions(list: &str) -> Result<Vec<ProviderId>> {
    names(list)
        .map(|name| {
            let Ok(provider) = name.parse::<ProviderId>() else {
                bail!("--login takes claude, codex, grok, or none (comma-separated), got {name:?}");
            };
            if !provider.spec().is_subscription() {
                bail!(
                    "--login signs in to subscriptions (claude, codex, grok); add {name} keys with --keys-from-env or `slopmax login {name}`"
                );
            }
            Ok(provider)
        })
        .collect()
}

/// `claude,codex` → agents; `none` → none.
pub fn agents(list: &str) -> Result<Vec<&'static dyn Agent>> {
    names(list)
        .map(|name| {
            agent::find(name).with_context(|| {
                let ids: Vec<&str> = agent::AGENTS.iter().map(|a| a.id()).collect();
                format!(
                    "--agents takes {}, or none (comma-separated), got {name:?}",
                    ids.join(", ")
                )
            })
        })
        .collect()
}

fn names(list: &str) -> impl Iterator<Item = &str> {
    list.split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty() && *n != "none")
}

/// Whether `slopmax` alone should start the setup: nothing set up yet, not
/// even a hub, and someone at a terminal to answer.
pub fn wanted(config: &Config, store: &Store) -> bool {
    config.hub.is_none()
        && std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
        && store.list().is_ok_and(|accounts| accounts.is_empty())
}

pub async fn run(config: &Config, store: &Store, answers: Answers, plan: Plan) -> Result<()> {
    if let Some(target) = &plan.hub {
        let args = remote::HubArgs {
            target: target.clone(),
            key: plan.key.clone(),
            name: plan.name.clone(),
            yes: answers == Answers::Defaults,
        };
        return remote::setup(config, args).await;
    }
    if let Some(refusal) = config.hub_refusal() {
        bail!(refusal);
    }
    if plan.discover
        && answers == Answers::Ask
        && let Some(hub) = offer_hub().await?
    {
        let args = remote::HubArgs {
            target: hub,
            ..remote::HubArgs::default()
        };
        return remote::setup(config, args).await;
    }
    println!(
        "\n{}\n{}",
        ui::bold("slopmax setup"),
        ui::dim("One local endpoint that spreads your agents across your accounts.")
    );

    step("Accounts");
    let Accounts { mut missed, last } = accounts(config, store, answers, &plan).await?;
    let connected = store.list()?;
    if connected.is_empty() {
        // Unattended, finding nothing to pool is a failure the caller must
        // see; at a terminal, the person chose to add nothing yet.
        if answers == Answers::Defaults {
            // Sign-ins started with no one at the terminal, which the
            // person has yet to do.
            let mut waiting = plan.login.clone().unwrap_or_default();
            waiting.retain(|p| !missed.contains(&not_signed_in(*p)));
            bail!(nothing_connected(&plan, &waiting));
        }
        println!(
            "\n  No accounts yet. Run `slopmax setup` again, or add one with `slopmax login claude`,\n  `slopmax login codex`, or `slopmax login grok`."
        );
        return Ok(());
    }

    step("Routing");
    let config = routing(config, answers, &plan)?;

    step("Agents");
    for agent in AGENTS {
        let named = plan
            .agents
            .as_ref()
            .map(|list| list.iter().any(|a| a.id() == agent.id()));
        if named == Some(false) {
            continue;
        }
        // An agent pointed at slopmax with nothing to serve its own models
        // stops working; unless asked for by name, it is left as it is.
        if !agent::servable(agent, &connected) {
            let title = agent.provider().spec().title;
            // Not installed and nothing to serve it: nothing to say.
            if named.is_none() && agent::installed(agent, &config, super::home()).is_err() {
                continue;
            }
            if named.is_none() {
                println!(
                    "  {} left as it is: no {title} account to serve it. `slopmax agent connect {}` wires it once there is one.",
                    agent.title(),
                    agent.id()
                );
                continue;
            }
            println!(
                "  {} {} has no {title} account to serve it yet.",
                ui::yellow("note:"),
                agent.title()
            );
        }
        wire(&config, agent, answers)?;
    }

    step("Background");
    background(&config, answers, &plan).await?;

    println!(
        "\n{} {} behind {}.\n  Restart Claude Code, Codex, Grok Build, and the apps that run them. `slopmax` shows each\n  account's usage, `slopmax dashboard` opens the dashboard, and `slopmax doctor`\n  checks the setup.",
        ui::green("Done."),
        match connected.len() {
            1 => "1 account".to_owned(),
            n => format!("{n} accounts"),
        },
        ui::bold(config.base_url()),
    );
    for provider in last {
        if !add(&config, store, provider, answers).await? {
            missed.push(not_signed_in(provider));
        }
    }
    // Unattended, a part of the setup that was asked for and did nothing is
    // a failure the caller must see, though the rest went through.
    if answers == Answers::Defaults && !missed.is_empty() {
        bail!("set up, but not all that was asked: {}", missed.join("; "));
    }
    Ok(())
}

fn step(title: &str) {
    println!("\n{}", ui::bold(title));
}

/// Why an unattended setup stopped with no account: what to ask the person,
/// and the command for each answer.
fn nothing_connected(plan: &Plan, waiting: &[ProviderId]) -> String {
    let wiring = match &plan.agents {
        Some(list) if !list.is_empty() => {
            let ids: Vec<&str> = list.iter().map(|a| a.id()).collect();
            format!(" --agents {}", ids.join(","))
        }
        Some(_) => " --agents none".to_owned(),
        None => String::new(),
    };
    if !waiting.is_empty() {
        let finish: Vec<String> = waiting
            .iter()
            .map(|p| format!("`slopmax login {p}`"))
            .collect();
        return format!(
            "setup isn't finished: the sign-in above needs the person first ({} prints it again). \
             Once it is done, finish with:\n  slopmax setup --yes{wiring}",
            finish.join(", ")
        );
    }
    // Logins that are here for the taking, of the agents asked for, unless
    // `--import none` declined them.
    let declined = plan.import.as_ref().is_some_and(Vec::is_empty);
    let here: Vec<(&'static str, &dyn Agent)> = AGENTS
        .iter()
        .copied()
        .filter(|agent| {
            plan.agents
                .as_ref()
                .is_none_or(|asked| asked.is_empty() || asked.iter().any(|a| a.id() == agent.id()))
        })
        .filter_map(|agent| {
            // By the name `--import` has for the tool.
            let source = match agent.provider() {
                ProviderId::Claude => "claude-code",
                ProviderId::Codex => "codex",
                _ => return None,
            };
            (!declined && agent.has_login(super::home())).then_some((source, agent))
        })
        .collect();
    let mut text = "no account is connected yet. Which to use is up to the person whose accounts they are: ask \
                    them, unless they have said. Any number of Claude, ChatGPT, and Grok accounts can \
                    be added.\n\n"
        .to_owned();
    if !here.is_empty() {
        let titles: Vec<&str> = here.iter().map(|(_, a)| a.title()).collect();
        let sources: Vec<&str> = here.iter().map(|(source, _)| *source).collect();
        text += &format!(
            "{} {} signed in here. To use {}, with nothing to sign in to:\n  \
             slopmax setup --yes --import {}{wiring}\n\n",
            titles.join(" and "),
            if here.len() == 1 { "is" } else { "are" },
            if here.len() == 1 {
                "that login"
            } else {
                "those logins"
            },
            sources.join(","),
        );
    }
    text += &format!(
        "To sign in to an account (claude, codex, or grok), which prints a link for them:\n  \
         slopmax setup --yes --login claude{wiring}\n\n\
         --import cliproxyapi uses CLIProxyAPI's logins, and --keys-from-env adds \
         ANTHROPIC_API_KEY, OPENAI_API_KEY, and XAI_API_KEY."
    );
    text
}

/// On a first run with Tailscale here, looks for slopmax on the user's
/// other machines, briefly, and offers to use the first found. Returns its
/// address when taken.
async fn offer_hub() -> Result<Option<String>> {
    if slopmax_core::tailscale::locate().is_none() {
        return Ok(None);
    }
    let found = match tokio::time::timeout(DISCOVERY, remote::discover()).await {
        Ok(Ok(found)) => found,
        _ => return Ok(None),
    };
    for hub in found {
        let question = format!(
            "slopmax is already running on your tailnet: {} {} {}. Use it for this machine \
             instead of signing in to accounts here?",
            hub.name, hub.url, hub.version
        );
        if term::confirm(&question, true)? {
            return Ok(Some(hub.url));
        }
    }
    Ok(None)
}

/// How a `--login` that failed is told.
fn not_signed_in(provider: ProviderId) -> String {
    format!("--login {provider} did not sign in")
}

/// What each provider is, for choosing which to add.
fn offer(provider: ProviderId) -> &'static str {
    match provider {
        ProviderId::Claude => "Claude Pro, Max, Ultra, or Team, for Claude Code",
        ProviderId::Codex => "ChatGPT Plus, Pro, or Team, for Codex",
        ProviderId::Grok => "a SuperGrok plan, for Grok Build",
        ProviderId::Anthropic => "an Anthropic API key, billed per token",
        ProviderId::OpenAI => "an OpenAI API key, billed per token",
        ProviderId::Xai => "an xAI API key, for Grok models",
        ProviderId::Compat => "any OpenAI- or Anthropic-compatible endpoint",
    }
}

/// What connecting accounts left to say or do.
struct Accounts {
    /// What was asked for by flag and added nothing.
    missed: Vec<String>,
    /// Sign-ins to start once the rest is set up.
    last: Vec<ProviderId>,
}

/// Connects what the plan asks for, or what is chosen at the terminal.
async fn accounts(
    config: &Config,
    store: &Store,
    answers: Answers,
    plan: &Plan,
) -> Result<Accounts> {
    let http = auth::http_client(Origins::default());
    let mut missed = Vec::new();
    match &plan.import {
        Some(sources) => {
            for source in sources {
                let found = import::discover(&http, *source, super::home()).await;
                if report_saved(import::save(store, found, plan.own)) == 0 {
                    let name = match source {
                        Source::All => "all",
                        Source::ClaudeCode => "claude-code",
                        Source::Codex => "codex",
                        Source::Cliproxyapi => "cliproxyapi",
                    };
                    missed.push(format!("--import {name} found no login to take"));
                }
            }
        }
        None => offer_imports(store, answers, &http).await?,
    }

    if plan.keys_from_env {
        for (provider, var) in KEY_ENV {
            let Some(key) = std::env::var(var).ok().filter(|k| !k.trim().is_empty()) else {
                continue;
            };
            let options = LoginOptions {
                key: Some(key.trim().to_owned()),
                ..LoginOptions::default()
            };
            match auth::connect(store, *provider, None, options, term::sign_in()).await {
                Ok((account, _)) => {
                    println!(
                        "    {} {} {}",
                        ui::green("+"),
                        ui::bold(account.name()),
                        ui::dim(format!("from {var}"))
                    );
                }
                Err(e) => {
                    println!("    {} {var}: {e:#}", ui::yellow("skipped"));
                    missed.push(format!("{var} was not added"));
                }
            }
        }
    }

    let chosen: Vec<ProviderId> = match (&plan.login, answers) {
        (Some(list), _) => list.clone(),
        (None, Answers::Defaults) => Vec::new(),
        (None, Answers::Ask) => {
            let have = store.list()?;
            let options: Vec<(&str, &str)> = ProviderId::ALL
                .iter()
                .map(|p| (p.as_str(), offer(*p)))
                .collect();
            // Subscriptions without an account yet are the usual start;
            // one that serves a single agent, only once that is installed.
            let usable = |provider: ProviderId| {
                provider.spec().agent_only.is_none_or(|only| {
                    agent::find(only)
                        .is_some_and(|a| agent::installed(a, config, super::home()).is_ok())
                })
            };
            let defaults: Vec<usize> = ProviderId::ALL
                .iter()
                .enumerate()
                .filter(|(_, p)| p.spec().is_subscription() && usable(**p))
                .filter(|(_, p)| !have.iter().any(|a| a.provider == **p))
                .map(|(i, _)| i)
                .collect();
            println!();
            term::choose_many("  Which accounts will slopmax pool?", &options, &defaults)?
                .into_iter()
                .map(|i| ProviderId::ALL[i])
                .collect()
        }
    };
    let asked = plan.login.is_some();
    // With no one at the terminal, the proxy keeps a sign-in until the person
    // has done it. Starting the login service replaces that proxy, so with
    // accounts to set up already, sign-ins come after it.
    let later = asked && !std::io::stdin().is_terminal() && !store.list()?.is_empty();
    let (last, now) = if later {
        (chosen, Vec::new())
    } else {
        (Vec::new(), chosen)
    };
    for provider in now {
        if !add(config, store, provider, answers).await? && asked {
            missed.push(not_signed_in(provider));
        }
    }
    let connected = store.list()?;
    let mut counts: Vec<String> = Vec::new();
    for provider in ProviderId::ALL {
        let n = connected.iter().filter(|a| a.provider == provider).count();
        if n > 0 {
            counts.push(format!("{n} {}", provider.spec().title));
        }
    }
    if !counts.is_empty() {
        println!("  {} {}", ui::dim("connected:"), counts.join(", "));
    }
    Ok(Accounts { missed, last })
}

/// Offers the logins found on this machine: CLIProxyAPI's, followed while
/// it runs or taken over, and the agents' own.
async fn offer_imports(
    store: &Store,
    answers: Answers,
    http: &slopmax_core::net::Client,
) -> Result<()> {
    let cliproxy = import::discover(http, Source::Cliproxyapi, super::home()).await;
    let found = cliproxy.iter().filter(|f| f.account.is_ok()).count();
    if found > 0 {
        let them = if found == 1 { "it" } else { "them" };
        println!(
            "  CLIProxyAPI has {found} account{} here. Only one tool can renew a sign-in:\n  \
             renewing spends a token the other still holds, which signs that one out.",
            if found == 1 { "" } else { "s" }
        );
        let follow = format!("CLIProxyAPI keeps renewing {them}, and slopmax reads the result");
        let own = format!("slopmax renews {them} itself, and CLIProxyAPI's copy stops working");
        let options = [
            ("Follow", follow.as_str()),
            ("Take over", own.as_str()),
            ("Skip", "leave them to CLIProxyAPI alone"),
        ];
        let choice = match answers {
            Answers::Defaults => 0,
            Answers::Ask => term::choose(
                "  Keep using CLIProxyAPI too, or switch to slopmax?",
                &options,
                0,
            )?,
        };
        if choice < 2 {
            report_saved(import::save(store, cliproxy, choice == 1));
        }
        if choice == 0 {
            println!(
                "    {}",
                ui::dim("`slopmax account adopt all` takes them over once CLIProxyAPI is stopped")
            );
        }
    }
    for agent in AGENTS {
        let has_accounts = store.list()?.iter().any(|a| a.provider == agent.provider());
        if has_accounts || !agent.has_login(super::home()) {
            continue;
        }
        let question = format!(
            "Import {}'s own login? (Signing in fresh below avoids sharing its tokens.)",
            agent.title()
        );
        if answers.confirm(&question, false)?
            && let Some(item) = agent.import(http, super::home()).await
        {
            match item.account {
                Ok(account) => {
                    let (account, _) = store.upsert(account)?;
                    println!("    {} {}", ui::green("+"), ui::bold(account.name()));
                }
                Err(e) => println!("    {} {}: {e:#}", ui::dim("skipped"), item.origin),
            }
        }
    }
    Ok(())
}

/// Prints what was imported; returns how many accounts were.
fn report_saved(saved: Vec<import::Saved>) -> usize {
    let mut added = 0;
    for item in saved {
        match item.account {
            Ok((account, _)) => {
                added += 1;
                println!("    {} {}", ui::green("+"), ui::bold(account.name()));
            }
            Err(e) => println!("    {} {}: {e:#}", ui::dim("skipped"), item.origin),
        }
    }
    added
}

/// Signs in to `provider`, or takes its key or endpoint; at a terminal,
/// offers to add another of a subscription. Returns whether any was added.
async fn add(
    config: &Config,
    store: &Store,
    provider: ProviderId,
    answers: Answers,
) -> Result<bool> {
    let title = provider.spec().title;
    let mut added = false;
    loop {
        println!("\n  {}", ui::bold(title));
        let mut options = LoginOptions::default();
        if provider == ProviderId::Compat {
            if answers == Answers::Defaults {
                bail!("a compatible endpoint needs `slopmax login compat --url <base url>`");
            }
            let url = term::ask("  Base URL, e.g. http://localhost:11434/v1:", "")?;
            if url.is_empty() {
                return Ok(added);
            }
            let dialect = term::ask("  Its API: chat, responses, or messages", "chat")?;
            let dialect = match dialect.as_str() {
                "responses" => Dialect::Responses,
                "messages" => Dialect::Messages,
                _ => Dialect::Chat,
            };
            options.endpoint = Some(Endpoint {
                base_url: url.trim_end_matches('/').to_owned(),
                dialect,
                models: Vec::new(),
            });
        }
        match login(config, store, provider, None, options).await {
            Ok(Login::Connected) => added = true,
            // Under way in the proxy: nothing to ask for again here.
            Ok(Login::UnderWay) => return Ok(true),
            Err(e) => println!("    {} {e:#}", ui::yellow("not added:")),
        }
        let more = provider.spec().is_subscription()
            && answers == Answers::Ask
            && term::confirm(&format!("  Add another {title} account?"), false)?;
        if !more {
            return Ok(added);
        }
    }
}

/// Chooses the strategy and session affinity, and writes them to the
/// config if they changed.
fn routing(config: &Config, answers: Answers, plan: &Plan) -> Result<Config> {
    let strategy = match (plan.strategy, answers) {
        (Some(strategy), _) => strategy,
        (None, Answers::Defaults) => config.strategy,
        (None, Answers::Ask) => {
            let options: Vec<(String, &str)> = Strategy::ALL
                .iter()
                .map(|s| (s.to_string(), s.summary()))
                .collect();
            let options: Vec<(&str, &str)> =
                options.iter().map(|(n, h)| (n.as_str(), *h)).collect();
            let current = Strategy::ALL
                .iter()
                .position(|s| *s == config.strategy)
                .unwrap_or(0);
            Strategy::ALL[term::choose(
                "  How should a new session pick its account?",
                &options,
                current,
            )?]
        }
    };
    let affinity = match plan.affinity {
        Some(affinity) => affinity,
        None => answers.confirm(
            "Keep each session on the account it started on, so its prompt cache stays warm?",
            config.session_affinity,
        )?,
    };
    println!(
        "  {} {strategy}, {}",
        ui::dim("routing:"),
        if affinity {
            "sessions keep their account"
        } else {
            "every request placed afresh"
        }
    );
    if strategy == config.strategy && affinity == config.session_affinity {
        return Ok(config.clone());
    }
    let mut changed = Config::set(
        &super::home().config(),
        &[
            ("strategy", strategy.to_string().into()),
            ("session_affinity", affinity.into()),
        ],
    )?;
    // The address may come from the environment, not the file.
    changed.listen = config.listen;
    Ok(changed)
}

fn wire(config: &Config, agent: &dyn Agent, answers: Answers) -> Result<()> {
    let replacing = match agent::wiring(agent, config, super::home()) {
        Wiring::Slopmax => {
            println!("  {} already uses slopmax.", agent.title());
            return Ok(());
        }
        Wiring::Elsewhere(target) => format!(
            " (it uses {target} now; `slopmax agent disconnect {}` restores that)",
            agent.id()
        ),
        Wiring::Direct => String::new(),
    };
    let question = format!("Point {} at slopmax?{replacing}", agent.title());
    if answers.confirm(&question, true)? {
        let file = agent::setup(agent, config, super::home())?;
        println!("    {} {}", ui::green("wired"), ui::dim(file.display()));
        println!("    {}", ui::dim(agent.setup_note()));
    }
    Ok(())
}

async fn background(config: &Config, answers: Answers, plan: &Plan) -> Result<()> {
    if Daemon::new(config).is_running().await {
        println!("  The proxy is running on {}.", config.base_url());
    }
    let manager = Manager::detect();
    let installed = manager.is_some_and(|m| m.status(super::home()).installed);
    let exe = background::current_exe()?;
    match manager {
        Some(_) if !installed && !plan.no_service && signin::any_under_way(config).await => {
            println!(
                "  A sign-in is under way, which starting slopmax at login now would end.\n  Once it is done, run `slopmax setup` again for that."
            );
        }
        Some(manager) if !installed && !plan.no_service => {
            if answers.confirm("Start slopmax at login?", true)? {
                let file =
                    background::install_service(config, super::home(), manager, &exe).await?;
                println!("    {} {}", ui::green("installed"), ui::dim(file.display()));
            }
        }
        Some(_) if installed => println!("  slopmax starts at login."),
        Some(_) => {}
        None => println!(
            "  {}",
            ui::dim(
                "No login service here: the proxy runs until it is stopped; `slopmax proxy start` brings it back."
            )
        ),
    }
    if background::ensure_running(config, super::home(), &exe).await? {
        println!(
            "  The proxy is running on {} {}",
            config.base_url(),
            ui::dim(format!("(log: {})", super::home().log().display()))
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_read_as_flags_give_them() {
        assert_eq!(
            sources("claude-code, codex").unwrap(),
            [Source::ClaudeCode, Source::Codex]
        );
        assert!(sources("none").unwrap().is_empty());
        assert!(sources("dropbox").is_err());
        assert_eq!(
            subscriptions("claude,codex").unwrap(),
            [ProviderId::Claude, ProviderId::Codex]
        );
        let refused = subscriptions("openai").unwrap_err().to_string();
        assert!(refused.contains("--keys-from-env"), "{refused}");
        let ids: Vec<&str> = agents("codex").unwrap().iter().map(|a| a.id()).collect();
        assert_eq!(ids, ["codex"]);
        assert!(agents("none").unwrap().is_empty());
        assert!(agents("cursor").is_err());
    }
}
