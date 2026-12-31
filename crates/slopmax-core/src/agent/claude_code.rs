//! Claude Code, and every app that runs it (the Agent SDK, IDE extensions,
//! GUI wrappers): they all read `~/.claude/settings.json`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, anyhow, bail};
use http::HeaderMap;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{Agent, shell_quote};
use crate::account::{Account, Tokens};
use crate::config::Config;
use crate::fsx;
use crate::import::Found;
use crate::net::Client;
use crate::paths::Home;
use crate::provider::claude::oauth;
use crate::provider::{BoxFuture, ProviderId};
use crate::time::Timestamp;
use crate::wire::rawjson::{self, Seg};

pub struct ClaudeCode;

/// Settings keys `setup` manages in the `env` block.
const MANAGED: [&str; 4] = [
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY",
    "ANTHROPIC_API_KEY",
];

/// Environment that points Claude Code at the proxy.
/// `CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST` makes it win over provider
/// variables in `~/.claude/settings.json`.
fn env(config: &Config) -> Vec<(&'static str, String)> {
    vec![
        ("ANTHROPIC_BASE_URL", config.agent_base()),
        ("ANTHROPIC_AUTH_TOKEN", config.agent_token()),
        ("CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST", "1".into()),
        ("CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY", "1".into()),
    ]
}

impl Agent for ClaudeCode {
    fn id(&self) -> &'static str {
        "claude"
    }

    fn api(&self) -> slopmax_api::AgentId {
        slopmax_api::AgentId::ClaudeCode
    }

    fn title(&self) -> &'static str {
        "Claude Code"
    }

    fn provider(&self) -> ProviderId {
        ProviderId::Claude
    }

    /// Every Claude Code entrypoint (CLI, Agent SDK, IDE, desktop) sends
    /// `claude-cli/<version> (external, <entrypoint>)` on API calls and
    /// `claude-code/<version>` on its others.
    fn detect(&self, headers: &HeaderMap) -> bool {
        headers
            .get(http::header::USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ua| ua.starts_with("claude-cli/") || ua.starts_with("claude-code/"))
    }

    fn session(&self, headers: &HeaderMap, body: &[u8]) -> Option<String> {
        if let Some(id) = headers
            .get("x-claude-code-session-id")
            .and_then(|v| v.to_str().ok())
        {
            return Some(id.to_owned());
        }
        let user_id = rawjson::find_str(body, &[Seg::Key("metadata"), Seg::Key("user_id")])?;
        let inner = user_id.as_bytes();
        rawjson::find_str(inner, &[Seg::Key("session_id")]).or_else(|| {
            // Legacy form: user_<hash>_account_<uuid>_session_<uuid>.
            user_id.rsplit_once("_session_").map(|(_, s)| s.to_owned())
        })
    }

    fn command(&self, config: &Config, _home: &Home, args: &[String]) -> Command {
        let mut command = super::program("claude");
        command
            .envs(env(config))
            .env_remove("ANTHROPIC_API_KEY")
            .args(args);
        command
    }

    fn env(&self, config: &Config, _home: &Home, _exe: &Path) -> String {
        let mut out: String = env(config)
            .into_iter()
            .map(|(k, v)| format!("export {k}={}\n", shell_quote(&v)))
            .collect();
        out.push_str("unset ANTHROPIC_API_KEY\n");
        out
    }

    fn skills(&self, home: &Home) -> PathBuf {
        home.claude().join("skills")
    }

    fn config_file(&self, home: &Home) -> PathBuf {
        home.claude().join("settings.json")
    }

    fn setup(
        &self,
        config: &Config,
        _home: &Home,
        file: &Path,
        saved: &mut Option<Value>,
    ) -> Result<()> {
        let mut settings = read_settings(file)?;
        let env = settings
            .entry("env")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .context("settings.json `env` is not an object")?;
        if saved.is_none() {
            let previous: Map<String, Value> = MANAGED
                .iter()
                .map(|k| (k.to_string(), env.get(*k).cloned().unwrap_or(Value::Null)))
                .collect();
            *saved = Some(Value::Object(previous));
        }
        env.insert("ANTHROPIC_BASE_URL".into(), config.agent_base().into());
        env.insert("ANTHROPIC_AUTH_TOKEN".into(), config.agent_token().into());
        env.insert(
            "CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY".into(),
            "1".into(),
        );
        // An API key alongside the token makes Claude Code warn about conflicts.
        env.remove("ANTHROPIC_API_KEY");
        // The file now holds the slopmax key, so it stays private.
        Ok(fsx::write_json(file, &settings)?)
    }

    fn undo(&self, file: &Path, saved: Value) -> Result<()> {
        let Value::Object(previous) = saved else {
            bail!("the saved Claude Code settings are unreadable");
        };
        let mut settings = read_settings(file)?;
        if let Some(env) = settings.get_mut("env").and_then(Value::as_object_mut) {
            for (key, value) in previous {
                match value {
                    Value::Null => env.remove(&key),
                    value => env.insert(key, value),
                };
            }
        }
        Ok(fsx::write_json(file, &settings)?)
    }

    fn setup_note(&self) -> &'static str {
        "Restart Claude Code and the apps that run it. The Claude desktop app's Code \
         tab and Cowork keep using the app's own login."
    }

    fn has_login(&self, home: &Home) -> bool {
        credentials(home).is_some_and(|(_, login)| login.is_ok())
    }

    fn wired_to(&self, home: &Home) -> Option<String> {
        let settings = read_settings(&self.config_file(home)).ok()?;
        let base = settings.get("env")?.get("ANTHROPIC_BASE_URL")?.as_str()?;
        Some(base.to_owned())
    }

    fn import<'a>(&'a self, http: &'a Client, home: &'a Home) -> BoxFuture<'a, Option<Found>> {
        Box::pin(async move {
            let (origin, login) = credentials(home)?;
            let account = match login {
                Ok(login) => account_from(http, login).await,
                Err(e) => Err(e),
            };
            Some(Found { origin, account })
        })
    }
}

fn read_settings(path: &Path) -> Result<Map<String, Value>> {
    match fsx::read_json::<Value>(path)? {
        Some(Value::Object(map)) => Ok(map),
        Some(_) => bail!("{} is not a JSON object", path.display()),
        None => Ok(Map::new()),
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedLogin {
    access_token: String,
    refresh_token: Option<String>,
    /// Milliseconds since the epoch.
    expires_at: Option<i64>,
}

/// Claude Code's login, from `~/.claude/.credentials.json` or the keychain
/// on macOS: where it was found, and the login or why it can't be used.
/// None when there is none to find.
fn credentials(home: &Home) -> Option<(String, Result<SavedLogin>)> {
    let path = home.claude().join(".credentials.json");
    let (origin, text) = match fs::read_to_string(&path) {
        Ok(text) => (home.show(&path), text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            ("the macOS keychain".to_owned(), keychain_credentials()?)
        }
        Err(e) => return Some((home.show(&path), Err(anyhow!("can't be read ({e})")))),
    };
    let login = serde_json::from_slice::<Value>(text.as_bytes())
        .ok()
        .and_then(|value| serde_json::from_value(value.get("claudeAiOauth")?.clone()).ok())
        .context(
            "not a signed-in Claude Code login. Sign in to Claude Code (run `claude`, then /login), then import again.",
        );
    Some((origin, login))
}

fn keychain_credentials() -> Option<String> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let output = Command::new("security")
        .args([
            "find-generic-password",
            "-s",
            "Claude Code-credentials",
            "-w",
        ])
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

async fn account_from(http: &Client, login: SavedLogin) -> Result<Account> {
    let mut tokens = Tokens {
        access_token: login.access_token,
        refresh_token: login.refresh_token,
        expires_at: login.expires_at.and_then(Timestamp::from_millisecond),
        ..Tokens::default()
    };
    let now = Timestamp::now();
    if tokens.is_expired(now) {
        // The profile lookup needs a live token. Refreshing rotates Claude
        // Code's own copy, which is fine once Claude Code uses slopmax.
        let refresh = tokens
            .refresh_token
            .clone()
            .context("the login has expired and can't be renewed; sign in to Claude Code again (run `claude`, then /login), then import again")?;
        let grant = oauth::refresh(http, &refresh).await?;
        tokens = grant.into_tokens(now);
        tokens.refresh_token = tokens.refresh_token.or(Some(refresh));
    }
    let mut account = Account::new(ProviderId::Claude, tokens);
    let profile = oauth::profile(http, &account.tokens.access_token)
        .await
        .context("could not read the Claude profile")?;
    oauth::apply_profile(&mut account, &profile);
    account.assign_id();
    Ok(account)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A home with no accounts.
    fn nobody() -> Home {
        Home::sandbox("/home/me")
    }
    use http::HeaderValue;

    fn config() -> Config {
        Config {
            api_key: "sm-test".into(),
            ..Config::default()
        }
    }

    #[test]
    fn session_id_comes_from_header_then_metadata() {
        let mut headers = HeaderMap::new();
        let body = br#"{"metadata":{"user_id":"{\"session_id\":\"from-body\"}"}}"#;
        assert_eq!(
            ClaudeCode.session(&headers, body).as_deref(),
            Some("from-body")
        );
        headers.insert(
            "x-claude-code-session-id",
            HeaderValue::from_static("from-header"),
        );
        assert_eq!(
            ClaudeCode.session(&headers, body).as_deref(),
            Some("from-header")
        );
        let legacy = br#"{"metadata":{"user_id":"user_abc_account_def_session_s-1"}}"#;
        assert_eq!(
            ClaudeCode.session(&HeaderMap::new(), legacy).as_deref(),
            Some("s-1")
        );
    }

    #[test]
    fn detects_every_claude_code_entrypoint() {
        let ua = |value: &'static str| {
            let mut headers = HeaderMap::new();
            headers.insert("user-agent", HeaderValue::from_static(value));
            headers
        };
        assert!(ClaudeCode.detect(&ua("claude-cli/2.1.287 (external, cli)")));
        assert!(ClaudeCode.detect(&ua(
            "claude-cli/2.1.287 (external, sdk-ts, agent-sdk/0.3.1)"
        )));
        assert!(ClaudeCode.detect(&ua("claude-code/2.1.287")));
        assert!(!ClaudeCode.detect(&ua("OpenAI/Python 2.4.0")));
        assert!(!ClaudeCode.detect(&HeaderMap::new()));
    }

    fn hub(key: Option<&str>) -> Config {
        Config {
            hub: Some(crate::config::HubLink {
                url: "https://hub.example.ts.net:7567".into(),
                key: key.map(str::to_owned),
            }),
            ..config()
        }
    }

    #[test]
    fn with_a_hub_claude_code_uses_it() {
        let dir = crate::testkit::temp_dir("claude-code-hub");
        let file = dir.join("settings.json");
        ClaudeCode
            .setup(&hub(None), &nobody(), &file, &mut None)
            .unwrap();
        let wired: Value = fsx::read_json(&file).unwrap().unwrap();
        assert_eq!(
            wired["env"]["ANTHROPIC_BASE_URL"],
            "https://hub.example.ts.net:7567"
        );
        assert_eq!(wired["env"]["ANTHROPIC_AUTH_TOKEN"], "tailnet");

        ClaudeCode
            .setup(&hub(Some("sm-x")), &nobody(), &file, &mut None)
            .unwrap();
        let wired: Value = fsx::read_json(&file).unwrap().unwrap();
        assert_eq!(wired["env"]["ANTHROPIC_AUTH_TOKEN"], "sm-x");

        let script = ClaudeCode.env(&hub(None), &Home::sandbox("/home/me"), Path::new("slopmax"));
        assert!(script.contains("export ANTHROPIC_BASE_URL=https://hub.example.ts.net:7567"));
        assert!(script.contains("export ANTHROPIC_AUTH_TOKEN=tailnet"));
    }

    #[test]
    fn env_points_at_the_proxy() {
        let script = ClaudeCode.env(&config(), &Home::sandbox("/home/me"), Path::new("slopmax"));
        assert!(script.contains("export ANTHROPIC_BASE_URL=http://127.0.0.1:7567"));
        assert!(script.contains("export ANTHROPIC_AUTH_TOKEN=sm-test"));
        assert!(script.contains("CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST=1"));
        assert!(script.contains("unset ANTHROPIC_API_KEY"));
    }

    #[test]
    fn setup_round_trips_and_keeps_other_settings() {
        let dir = std::env::temp_dir().join(format!("slopmax-claude-code-{}", crate::ids::token()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.json");
        let original = json!({
            "theme": "auto",
            "env": { "ANTHROPIC_BASE_URL": "http://127.0.0.1:8317", "ANTHROPIC_API_KEY": "sk-x", "OTHER": "1" }
        });
        std::fs::write(&file, original.to_string()).unwrap();

        let mut saved = None;
        ClaudeCode
            .setup(&config(), &nobody(), &file, &mut saved)
            .unwrap();
        let wired: Value = fsx::read_json(&file).unwrap().unwrap();
        assert_eq!(wired["env"]["ANTHROPIC_BASE_URL"], "http://127.0.0.1:7567");
        assert_eq!(wired["env"]["ANTHROPIC_AUTH_TOKEN"], "sm-test");
        assert!(wired["env"].get("ANTHROPIC_API_KEY").is_none());
        assert_eq!(wired["env"]["OTHER"], "1");
        assert_eq!(wired["theme"], "auto");

        // A second setup keeps the original backup.
        ClaudeCode
            .setup(&config(), &nobody(), &file, &mut saved)
            .unwrap();
        ClaudeCode.undo(&file, saved.unwrap()).unwrap();
        let restored: Value = fsx::read_json(&file).unwrap().unwrap();
        assert_eq!(restored, original);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_command_runs_claude_through_the_proxy_without_an_api_key() {
        let command = ClaudeCode.command(
            &config(),
            &Home::sandbox("/home/me"),
            &["-p".into(), "hi".into()],
        );
        assert_eq!(command.get_program(), "claude");
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args, ["-p", "hi"]);
        let envs: Vec<(String, Option<String>)> = command
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        assert!(envs.contains(&("ANTHROPIC_API_KEY".into(), None)));
        assert!(envs.contains(&("ANTHROPIC_AUTH_TOKEN".into(), Some("sm-test".into()))));
        assert!(envs.contains(&(
            "ANTHROPIC_BASE_URL".into(),
            Some("http://127.0.0.1:7567".into())
        )));
    }

    #[test]
    fn settings_that_are_not_an_object_are_refused() {
        let dir = crate::testkit::temp_dir("claude-code-bad");
        let file = dir.join("settings.json");
        std::fs::write(&file, "[1, 2]").unwrap();
        let error = ClaudeCode
            .setup(&config(), &nobody(), &file, &mut None)
            .unwrap_err();
        assert!(error.to_string().ends_with("is not a JSON object"));

        std::fs::write(&file, r#"{"env": "nope"}"#).unwrap();
        let error = ClaudeCode
            .setup(&config(), &nobody(), &file, &mut None)
            .unwrap_err();
        assert_eq!(error.to_string(), "settings.json `env` is not an object");

        let error = ClaudeCode.undo(&file, json!("garbage")).unwrap_err();
        assert_eq!(
            error.to_string(),
            "the saved Claude Code settings are unreadable"
        );
    }

    #[test]
    fn setup_on_a_fresh_machine_creates_settings_and_undo_empties_them() {
        let dir = crate::testkit::temp_dir("claude-code-fresh");
        let file = dir.join("settings.json");
        let mut saved = None;
        ClaudeCode
            .setup(&config(), &nobody(), &file, &mut saved)
            .unwrap();
        let wired: Value = fsx::read_json(&file).unwrap().unwrap();
        assert_eq!(
            wired["env"]["CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY"],
            "1"
        );
        ClaudeCode.undo(&file, saved.unwrap()).unwrap();
        let restored: Value = fsx::read_json(&file).unwrap().unwrap();
        assert_eq!(restored, json!({ "env": {} }));

        // Undo after the user dropped `env` altogether leaves the file be.
        std::fs::write(&file, r#"{"theme":"dark"}"#).unwrap();
        ClaudeCode
            .undo(&file, json!({ "ANTHROPIC_BASE_URL": "x" }))
            .unwrap();
        let after: Value = fsx::read_json(&file).unwrap().unwrap();
        assert_eq!(after, json!({ "theme": "dark" }));
    }

    use crate::testkit::{self, Mock};

    const ORIGINS: [&str; 2] = ["https://platform.claude.com", "https://api.anthropic.com"];

    async fn anthropic() -> Mock {
        Mock::start(|seen| match seen.route() {
            "/v1/oauth/token" => testkit::json(
                200,
                json!({ "access_token": "fresh-access", "expires_in": 3600 }),
            ),
            "/api/oauth/profile"
                if seen.header("authorization") == Some("Bearer fresh-access")
                    || seen.header("authorization") == Some("Bearer live-access") =>
            {
                testkit::json(
                    200,
                    json!({
                        "account": { "uuid": "acct-1", "email": "me@x.com" },
                        "organization": { "uuid": "org-1", "organization_type": "claude_max",
                                          "rate_limit_tier": "default_claude_max_20x" }
                    }),
                )
            }
            _ => testkit::reply(401, ""),
        })
        .await
    }

    fn login(access: &str, refresh: Option<&str>, expires_in_secs: i64) -> SavedLogin {
        SavedLogin {
            access_token: access.into(),
            refresh_token: refresh.map(str::to_owned),
            expires_at: Some(
                (Timestamp::now() + crate::time::SignedDuration::from_secs(expires_in_secs))
                    .as_millisecond(),
            ),
        }
    }

    #[tokio::test]
    async fn a_live_login_is_imported_with_its_profile() {
        let mock = anthropic().await;
        let http = mock.client(&ORIGINS);
        let account = account_from(&http, login("live-access", Some("r-1"), 3600))
            .await
            .unwrap();
        assert_eq!(account.tokens.access_token, "live-access");
        assert_eq!(account.tokens.refresh_token.as_deref(), Some("r-1"));
        assert_eq!(account.email.as_deref(), Some("me@x.com"));
        assert_eq!(account.plan.as_deref(), Some("max 20x"));
        assert!(account.id.starts_with("claude-"));
        assert!(mock.seen_at("/v1/oauth/token").is_empty());
    }

    #[tokio::test]
    async fn an_expired_login_is_refreshed_first_and_keeps_its_refresh_token() {
        let mock = anthropic().await;
        let http = mock.client(&ORIGINS);
        let account = account_from(&http, login("old-access", Some("r-1"), -60))
            .await
            .unwrap();
        assert_eq!(account.tokens.access_token, "fresh-access");
        // The answer rotated no refresh token, so the one in hand stays.
        assert_eq!(account.tokens.refresh_token.as_deref(), Some("r-1"));
        let refreshed = mock.seen_at("/v1/oauth/token");
        assert_eq!(refreshed.len(), 1);
        assert_eq!(refreshed[0].json()["refresh_token"], "r-1");
    }

    #[tokio::test]
    async fn logins_that_cannot_be_read_are_errors() {
        let mock = anthropic().await;
        let http = mock.client(&ORIGINS);
        let error = account_from(&http, login("old", None, -60))
            .await
            .unwrap_err();
        assert!(
            error.to_string().starts_with("the login has expired"),
            "{error}"
        );
        let error = account_from(&http, login("rejected", None, 3600))
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "could not read the Claude profile");
    }
}
