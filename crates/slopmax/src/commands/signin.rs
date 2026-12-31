//! Subscription sign-ins with no one at the terminal: an agent, asked to
//! add an account, runs one command at a time and can't answer a prompt,
//! and what it leaves running dies with its turn. So the proxy keeps the
//! sign-in, and each command returns:
//!
//! - `slopmax login claude` starts it (or finds the one under way) and
//!   prints what the person has to do;
//! - `slopmax login claude --code CODE` finishes it with the code the page
//!   showed, or the address the browser ended on;
//! - `slopmax login claude --wait` waits for one the page itself finishes.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use slopmax_client::Client;
use slopmax_client::api::events::LoginEvent;
use slopmax_client::api::report::AccountView;
use slopmax_client::api::requests::{LoginView, StartLogin};

use super::{daemon, home};
use crate::ui;
use slopmax_core::agent::{self, AGENTS};
use slopmax_core::api;
use slopmax_core::auth::LoginOptions;
use slopmax_core::config::Config;
use slopmax_core::provider::ProviderId;

/// How often the sign-in is asked how it stands.
const EVERY: Duration = Duration::from_millis(250);
/// How long the provider has to say where to sign in.
const START: Duration = Duration::from_secs(30);
/// How long a code has to be taken or refused.
const EXCHANGE: Duration = Duration::from_secs(60);
/// How long `--wait` waits: agents stop a command at two minutes.
const WAIT: Duration = Duration::from_secs(100);

/// Starts a sign-in the proxy keeps, or finds the one under way, and prints
/// what the person has to do.
pub(super) async fn start(
    config: &Config,
    provider: ProviderId,
    label: Option<String>,
    options: &LoginOptions,
) -> Result<()> {
    if config.hub.is_none() {
        super::ensure_running(config).await?;
    }
    let client = daemon(config)
        .await?
        .context("slopmax started, but doesn't answer; `slopmax proxy logs` says why")?;
    // Run again, it shows the same link, which may be in the person's hands
    // already. Another label is another account's.
    let under_way = under_way(&client, provider).await?;
    let id = match under_way {
        Some(login) if login.label == label => login.id,
        other => {
            if let Some(login) = other {
                let _ = client.cancel_login(&login.id).await;
            }
            let asked = StartLogin {
                provider: api::provider(provider),
                device: options.device,
                label,
                no_browser: options.no_browser,
            };
            client.start_login(&asked).await?.id
        }
    };
    let login = poll(&client, &id, START, |l| l.step.is_some())
        .await?
        .context("the sign-in page's address didn't come; try again")?;
    match login.step {
        Some(LoginEvent::Failed { message }) => bail!("{message}"),
        Some(LoginEvent::Done { account, is_new }) => connected(config, provider, &account, is_new),
        Some(step) => print!("{}", steps(provider, &step)),
        None => {}
    }
    Ok(())
}

/// Finishes the sign-in under way: with `code`, or once the person has done
/// their part in the browser.
pub(super) async fn finish(
    config: &Config,
    provider: ProviderId,
    code: Option<&str>,
) -> Result<()> {
    let title = provider.spec().title;
    let nothing =
        format!("no {title} sign-in is under way; start one with `slopmax login {provider}`");
    let Some(client) = daemon(config).await? else {
        bail!(nothing);
    };
    // The latest, which may have ended since: in the browser, or refused.
    let Some(login) = of(&client, provider).await?.into_iter().next() else {
        bail!(nothing);
    };
    let limit = match code {
        Some(code) if !ended(&login) => {
            client.paste_login(&login.id, code.trim()).await?;
            EXCHANGE
        }
        _ => WAIT,
    };
    let told = |l: &LoginView| ended(l) || (code.is_some() && l.note.is_some());
    match poll(&client, &login.id, limit, told).await? {
        Some(LoginView {
            step: Some(LoginEvent::Done { account, is_new }),
            ..
        }) => {
            connected(config, provider, &account, is_new);
            Ok(())
        }
        Some(LoginView {
            step: Some(LoginEvent::Failed { message }),
            ..
        }) => {
            bail!("{message}\nStart again with `slopmax login {provider}`: it prints a new link.")
        }
        Some(LoginView {
            note: Some(note), ..
        }) => bail!("{note}\nThe link still works: `slopmax login {provider}` prints it again."),
        _ => bail!(
            "the person hasn't finished signing in yet. Once they have, run `slopmax login {provider} --wait` again; `slopmax login {provider}` prints the link again."
        ),
    }
}

/// `provider`'s sign-ins the proxy knows of, newest first.
async fn of(client: &Client, provider: ProviderId) -> Result<Vec<LoginView>> {
    let mut logins = client.logins().await?;
    logins.retain(|l| l.provider == api::provider(provider));
    Ok(logins)
}

async fn under_way(client: &Client, provider: ProviderId) -> Result<Option<LoginView>> {
    Ok(of(client, provider).await?.into_iter().find(|l| !ended(l)))
}

/// Whether the proxy here keeps a sign-in that restarting it would lose.
pub(super) async fn any_under_way(config: &Config) -> bool {
    let Ok(Some(client)) = daemon(config).await else {
        return false;
    };
    let logins = client.logins().await.unwrap_or_default();
    logins.iter().any(|l| !ended(l))
}

fn ended(login: &LoginView) -> bool {
    matches!(
        login.step,
        Some(LoginEvent::Done { .. } | LoginEvent::Failed { .. })
    )
}

/// The sign-in `id` once `ready` says so, or None after `limit`.
async fn poll(
    client: &Client,
    id: &str,
    limit: Duration,
    ready: impl Fn(&LoginView) -> bool,
) -> Result<Option<LoginView>> {
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        let login = client.logins().await?.into_iter().find(|l| l.id == id);
        let Some(login) = login else {
            bail!("the sign-in was cancelled");
        };
        if ready(&login) {
            return Ok(Some(login));
        }
        if tokio::time::Instant::now() >= deadline {
            return Ok(None);
        }
        tokio::time::sleep(EVERY).await;
    }
}

/// What the person has to do for `step`, and the command that finishes it:
/// written to the agent that will pass it on.
fn steps(provider: ProviderId, step: &LoginEvent) -> String {
    let title = provider.spec().title;
    let command = format!("slopmax login {provider}");
    match step {
        // Nothing listens here: the page shows a code.
        LoginEvent::Authorize { url, port: 0, .. } => format!(
            "\
{title} sign-in started. It needs the person whose account it is. They can't see this output:
put what they need in your reply.

1. Send them this link. Copy every character: cut short, or with \"...\" in it, it won't work.
   It opens in any browser, on any device:

{url}

2. They sign in and approve, and the page shows them a code. Ask them for it, and stop here
   until they answer.

3. Finish with the code they give you:

   {command} --code 'CODE'

The link works for 30 minutes. If their browser is already signed in to another account, a
private window lets them pick the one to add.
"
        ),
        LoginEvent::Authorize { url, opened, .. } => {
            let (first, link) = if *opened {
                (
                    "The sign-in page is open in the browser on this machine. Ask them to sign in and approve there.",
                    "If it didn't open, or shows the wrong account, they can use this link in a browser on this machine",
                )
            } else {
                (
                    "Ask them to sign in and approve, in a browser on this machine.",
                    "The link, to copy with every character",
                )
            };
            format!(
                "\
{title} sign-in started. It needs the person whose account it is. They can't see this output:
put what they need in your reply.

1. {first}
   {link}:

{url}

2. Then finish with:

   {command} --wait

   With the browser on another machine, the last page fails to load. Its address finishes
   the sign-in instead: {command} --code 'ADDRESS'

The link works for 30 minutes.
"
            )
        }
        LoginEvent::DeviceCode { url, code } => format!(
            "\
{title} sign-in started. It needs the person whose account it is. They can't see this output:
put what they need in your reply.

1. Ask them to open this address, in any browser on any device:

{url}

   and to enter this code there: {code}

2. Once they say it is done, finish with:

   {command} --wait
"
        ),
        LoginEvent::Note { .. } | LoginEvent::Done { .. } | LoginEvent::Failed { .. } => {
            String::new()
        }
    }
}

/// Tells of the account signed in, and what is left before an agent uses it.
fn connected(config: &Config, provider: ProviderId, account: &AccountView, is_new: bool) {
    let plan = account
        .plan
        .as_deref()
        .map(|p| format!(" ({p})"))
        .unwrap_or_default();
    println!(
        "{} {provider} account {}{plan} as {}",
        if is_new { "Connected" } else { "Updated" },
        ui::bold(&account.name),
        ui::dim(&account.id)
    );
    if !is_new {
        println!(
            "It was connected already. For another account, the person signs in to that one: they may have to sign out of {} in the browser first, or use a private window.",
            account.name
        );
    }
    let unwired = AGENTS.iter().find(|a| {
        a.provider() == provider
            && config.hub.is_none()
            && agent::wiring(**a, config, home()) != agent::Wiring::Slopmax
    });
    if let Some(agent) = unwired {
        println!(
            "{} doesn't use slopmax yet. `slopmax setup --yes --agents {}` points it here and starts slopmax at login.",
            agent.title(),
            agent.id()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn authorize(port: u16, opened: bool) -> LoginEvent {
        LoginEvent::Authorize {
            title: "Claude".into(),
            url: "https://claude.ai/oauth/authorize?a=1&b=2".into(),
            port,
            opened,
        }
    }

    #[test]
    fn each_way_in_names_the_command_that_finishes_it() {
        let code = steps(ProviderId::Claude, &authorize(0, false));
        assert!(
            code.contains("slopmax login claude --code 'CODE'"),
            "{code}"
        );
        assert!(!code.contains("--wait"), "{code}");
        assert!(code.contains("They can't see this output"), "{code}");
        // On a line of its own, so it is copied whole.
        assert!(
            code.contains("\nhttps://claude.ai/oauth/authorize?a=1&b=2\n"),
            "{code}"
        );

        let browser = steps(ProviderId::Claude, &authorize(54545, true));
        assert!(browser.contains("is open in the browser"), "{browser}");
        assert!(browser.contains("slopmax login claude --wait"), "{browser}");
        let unopened = steps(ProviderId::Claude, &authorize(54545, false));
        assert!(!unopened.contains("is open in the browser"), "{unopened}");

        let device = steps(
            ProviderId::Codex,
            &LoginEvent::DeviceCode {
                url: "https://auth.openai.com/device".into(),
                code: "ABCD-1234".into(),
            },
        );
        assert!(device.contains("ABCD-1234"), "{device}");
        assert!(device.contains("slopmax login codex --wait"), "{device}");
    }
}
