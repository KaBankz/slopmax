//! Codex, wired through a custom model provider in `~/.codex/config.toml`
//! (or `-c` overrides for a single run).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, anyhow, bail};
use http::HeaderMap;
use serde::Deserialize;
use serde_json::{Value, json};
use toml_edit::{Item, Table, value};

use super::{Agent, read_toml, shell_quote};
use crate::account::{Account, Tokens};
use crate::auth::jwt;
use crate::config::Config;
use crate::fsx;
use crate::import::Found;
use crate::net::Client;
use crate::paths::Home;
use crate::provider::codex::{oauth, wire};
use crate::provider::{BoxFuture, ProviderId};
use crate::time::Timestamp;
use crate::wire::rawjson::{self, Seg};

pub struct Codex;

/// Model provider id slopmax adds to Codex's config.
const PROVIDER: &str = "slopmax";
/// Env var Codex reads the slopmax key from in `run` mode.
const KEY_ENV: &str = "SLOPMAX_API_KEY";

/// Codex subcommands that run a model session. Each parses its own `-c`
/// flags, and those replace (rather than merge with) root-level ones.
const SESSION_COMMANDS: [&str; 5] = ["exec", "e", "review", "resume", "fork"];

/// `-c` overrides that point Codex at the proxy through a custom provider.
/// Named "OpenAI" so Codex keeps first-party behavior such as remote
/// compaction; `env_key` sends the slopmax key as a bearer token, and
/// `supports_websockets` lets Codex use the faster WebSocket transport.
/// With [`live_catalog`], `model_catalog_url` points Codex at the live
/// model list.
fn overrides(config: &Config, catalog: bool) -> Vec<String> {
    let base = format!("{}/codex", config.agent_base());
    let set = |key: &str, val: &str| ["-c".to_owned(), format!("{key}={}", toml_string(val))];
    let mut args = Vec::new();
    args.extend(set("model_provider", PROVIDER));
    for (key, val) in [
        ("name", "OpenAI"),
        ("base_url", base.as_str()),
        ("wire_api", "responses"),
        ("env_key", KEY_ENV),
    ] {
        args.extend(set(&format!("model_providers.{PROVIDER}.{key}"), val));
    }
    if catalog {
        args.extend(set(
            &format!("model_providers.{PROVIDER}.model_catalog_url"),
            &format!("{base}/models"),
        ));
    }
    if config.websockets {
        args.push("-c".into());
        args.push(format!(
            "model_providers.{PROVIDER}.supports_websockets=true"
        ));
    }
    args
}

/// Whether Codex should fetch its model list through the proxy. An "OpenAI"
/// provider with its own base URL and no ChatGPT login otherwise keeps the
/// list built into Codex, so new models never appear. But with a catalog
/// URL, Codex drops that built-in list, so the proxy must be able to serve
/// the live one: from a ChatGPT account in use, or an OpenAI API key in use
/// where keys serve Codex's models (no ChatGPT account, or paid overflow).
/// A hub serves from its own pool.
fn live_catalog(config: &Config, home: &Home) -> bool {
    config.hub_url().is_some()
        || crate::account::Store::of(home)
            .list()
            .is_ok_and(|accounts| {
                let keys = config.paid_overflow
                    || !accounts.iter().any(|a| a.provider == ProviderId::Codex);
                accounts.iter().any(|a| {
                    (a.provider == ProviderId::Codex || (keys && a.provider == ProviderId::OpenAI))
                        && !a.disabled
                        && a.auth_error.is_none()
                })
            })
}

fn toml_string(s: &str) -> String {
    value(s).to_string().trim().to_owned()
}

/// The full Codex argument list: slopmax's overrides at the same level as
/// any the user passes, so neither set drops the other.
fn argv(config: &Config, home: &Home, args: &[String]) -> Vec<String> {
    let overrides = overrides(config, live_catalog(config, home));
    match args.split_first() {
        Some((command, rest)) if SESSION_COMMANDS.contains(&command.as_str()) => {
            std::iter::once(command.clone())
                .chain(overrides)
                .chain(rest.iter().cloned())
                .collect()
        }
        _ => overrides.into_iter().chain(args.iter().cloned()).collect(),
    }
}

impl Agent for Codex {
    fn id(&self) -> &'static str {
        "codex"
    }

    fn api(&self) -> slopmax_api::AgentId {
        slopmax_api::AgentId::Codex
    }

    fn title(&self) -> &'static str {
        "Codex"
    }

    fn provider(&self) -> ProviderId {
        ProviderId::Codex
    }

    /// Under its own name or the app's that drives it; see
    /// [`wire::from_codex`].
    fn detect(&self, headers: &HeaderMap) -> bool {
        wire::from_codex(headers)
    }

    /// Codex sends the same `session-id` for a whole tree of subagents,
    /// matching its `prompt_cache_key`, so the tree stays on one account.
    fn session(&self, headers: &HeaderMap, body: &[u8]) -> Option<String> {
        let header = |name: &str| {
            headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        header("session-id")
            .or_else(|| header("session_id"))
            .or_else(|| {
                let metadata = header("x-codex-turn-metadata")?;
                rawjson::find_str(metadata.as_bytes(), &[Seg::Key("session_id")])
            })
            .or_else(|| rawjson::find_str(body, &[Seg::Key("prompt_cache_key")]))
    }

    fn command(&self, config: &Config, home: &Home, args: &[String]) -> Command {
        let mut command = super::program("codex");
        command
            .env(KEY_ENV, config.agent_token())
            .args(argv(config, home, args));
        command
    }

    /// A shell function that goes through `slopmax run`, which places the
    /// overrides after any session subcommand (see [`argv`]).
    fn env(&self, _config: &Config, _home: &Home, exe: &Path) -> String {
        let exe = shell_quote(&exe.to_string_lossy());
        format!("codex() {{ {exe} run codex \"$@\"; }}\n")
    }

    fn skills(&self, home: &Home) -> PathBuf {
        home.codex().join("skills")
    }

    fn config_file(&self, home: &Home) -> PathBuf {
        home.codex().join("config.toml")
    }

    fn setup(
        &self,
        config: &Config,
        home: &Home,
        file: &Path,
        saved: &mut Option<Value>,
    ) -> Result<()> {
        let mut doc = read_toml(file)?;
        if saved.is_none() {
            let previous = doc
                .get("model_provider")
                .and_then(Item::as_str)
                .filter(|p| *p != PROVIDER);
            *saved = Some(json!({ "model_provider": previous }));
        }
        doc["model_provider"] = value(PROVIDER);

        let providers = doc
            .entry("model_providers")
            .or_insert_with(|| {
                let mut table = Table::new();
                table.set_implicit(true);
                Item::Table(table)
            })
            .as_table_mut()
            .context("`model_providers` in config.toml is not a table")?;
        let mut table = Table::new();
        table["name"] = value("OpenAI");
        let base = format!("{}/codex", config.agent_base());
        table["base_url"] = value(base.as_str());
        if live_catalog(config, home) {
            table["model_catalog_url"] = value(format!("{base}/models"));
        }
        table["wire_api"] = value("responses");
        table["experimental_bearer_token"] = value(config.agent_token());
        if config.websockets {
            table["supports_websockets"] = value(true);
        }
        // Keeps the desktop app's account screens when signed in to Codex;
        // requests still carry the slopmax key, which takes precedence.
        let signed_in = file
            .parent()
            .is_some_and(|dir| dir.join("auth.json").exists());
        if signed_in {
            table["requires_openai_auth"] = value(true);
        }
        providers.insert(PROVIDER, Item::Table(table));

        // The file now holds the slopmax key, so it stays private.
        Ok(fsx::write_private(file, doc.to_string().as_bytes())?)
    }

    fn undo(&self, file: &Path, saved: Value) -> Result<()> {
        let mut doc = read_toml(file)?;
        match saved.get("model_provider").and_then(Value::as_str) {
            Some(provider) => doc["model_provider"] = value(provider),
            None => {
                doc.remove("model_provider");
            }
        }
        if let Some(providers) = doc.get_mut("model_providers").and_then(Item::as_table_mut) {
            providers.remove(PROVIDER);
        }
        Ok(fsx::write_private(file, doc.to_string().as_bytes())?)
    }

    fn setup_note(&self) -> &'static str {
        "Restart Codex. Quit and reopen the Codex (ChatGPT) desktop app, which reads \
         the same config."
    }

    fn has_login(&self, home: &Home) -> bool {
        let file = home.codex().join("auth.json");
        fs::read_to_string(file)
            .ok()
            .and_then(|text| serde_json::from_slice::<AuthFile>(text.as_bytes()).ok())
            .is_some_and(|auth| auth.tokens.is_some())
    }

    fn wired_to(&self, home: &Home) -> Option<String> {
        let doc = read_toml(&self.config_file(home)).ok()?;
        let provider = doc.get("model_provider")?.as_str()?;
        let base = doc
            .get("model_providers")
            .and_then(|p| p.get(provider))
            .and_then(|t| t.get("base_url"))
            .and_then(Item::as_str);
        Some(match base {
            Some(base) => format!("{provider} ({base})"),
            None => provider.to_owned(),
        })
    }

    fn import<'a>(&'a self, _http: &'a Client, home: &'a Home) -> BoxFuture<'a, Option<Found>> {
        let file = home.codex().join("auth.json");
        let found = file.exists().then(|| Found {
            origin: home.show(&file),
            account: account_from(&file),
        });
        Box::pin(std::future::ready(found))
    }
}

#[derive(Debug, Deserialize)]
struct AuthFile {
    tokens: Option<AuthTokens>,
    last_refresh: Option<Timestamp>,
}

#[derive(Debug, Deserialize)]
struct AuthTokens {
    id_token: Option<String>,
    access_token: String,
    refresh_token: Option<String>,
}

/// The Codex CLI's login in `~/.codex/auth.json`.
fn account_from(path: &Path) -> Result<Account> {
    let text = fs::read_to_string(path).map_err(|e| anyhow!("can't be read ({e})"))?;
    let file: AuthFile = serde_json::from_slice(text.as_bytes()).map_err(|_| {
        anyhow!("not a signed-in Codex login. Run `codex login`, then import again.")
    })?;
    let Some(tokens) = file.tokens else {
        bail!(
            "Codex uses an API key here, not a ChatGPT sign-in; add the key with `slopmax login openai`, or run `codex login` with ChatGPT, then import again"
        );
    };
    let mut account = Account::new(
        ProviderId::Codex,
        Tokens {
            expires_at: jwt::expiry(&tokens.access_token),
            access_token: tokens.access_token,
            refresh_token: tokens.refresh_token,
            id_token: tokens.id_token,
            refreshed_at: file.last_refresh,
        },
    );
    oauth::apply_claims(&mut account);
    Ok(account)
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::HeaderValue;

    fn config() -> Config {
        Config {
            api_key: "sm-test".into(),
            ..Config::default()
        }
    }

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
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
    fn with_a_hub_codex_uses_it() {
        let args = overrides(&hub(None), true).join(" ");
        assert!(
            args.contains(
                r#"model_providers.slopmax.base_url="https://hub.example.ts.net:7567/codex""#
            ),
            "{args}"
        );
        let token = |config: &Config| {
            Codex
                .command(config, &Home::sandbox("/home/me"), &[])
                .get_envs()
                .find(|(k, _)| *k == KEY_ENV)
                .and_then(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
        };
        assert_eq!(token(&hub(None)).as_deref(), Some("tailnet"));
        assert_eq!(token(&hub(Some("sm-x"))).as_deref(), Some("sm-x"));
        assert_eq!(token(&config()).as_deref(), Some("sm-test"));

        let dir = crate::testkit::temp_dir("codex-hub");
        let file = dir.join("config.toml");
        let home = Home::sandbox(dir.join("home"));
        Codex.setup(&hub(None), &home, &file, &mut None).unwrap();
        let wired = std::fs::read_to_string(&file).unwrap();
        assert!(
            wired.contains(r#"base_url = "https://hub.example.ts.net:7567/codex""#),
            "{wired}"
        );
        assert!(
            wired.contains(r#"model_catalog_url = "https://hub.example.ts.net:7567/codex/models""#)
        );
        assert!(wired.contains(r#"experimental_bearer_token = "tailnet""#));
        Codex
            .setup(&hub(Some("sm-x")), &home, &file, &mut None)
            .unwrap();
        let wired = std::fs::read_to_string(&file).unwrap();
        assert!(wired.contains(r#"experimental_bearer_token = "sm-x""#));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn overrides_define_a_custom_provider() {
        let args = overrides(&config(), true).join(" ");
        assert!(args.contains(r#"-c model_provider="slopmax""#), "{args}");
        assert!(args.contains(r#"model_providers.slopmax.base_url="http://127.0.0.1:7567/codex""#));
        assert!(args.contains(r#"model_providers.slopmax.env_key="SLOPMAX_API_KEY""#));
        assert!(args.contains(r#"model_providers.slopmax.name="OpenAI""#));
        assert!(args.contains(
            r#"model_providers.slopmax.model_catalog_url="http://127.0.0.1:7567/codex/models""#
        ));
        let args = overrides(&config(), false).join(" ");
        assert!(!args.contains("model_catalog_url"), "{args}");
    }

    #[test]
    fn overrides_sit_at_the_users_level() {
        // Session subcommands take the overrides after the subcommand, next
        // to the user's own `-c` flags.
        let args = argv(
            &config(),
            &Home::sandbox("/home/me"),
            &strings(&["exec", "-c", "model=\"m\"", "hi"]),
        );
        assert_eq!(args[0], "exec");
        assert_eq!(args[1], "-c");
        assert!(args[2].starts_with("model_provider="));
        assert_eq!(&args[args.len() - 3..], ["-c", "model=\"m\"", "hi"]);
        // The interactive TUI (optionally with a prompt) takes them at the root.
        let args = argv(
            &config(),
            &Home::sandbox("/home/me"),
            &strings(&["fix the bug"]),
        );
        assert_eq!(args[0], "-c");
        assert_eq!(args.last().unwrap(), "fix the bug");
    }

    #[test]
    fn env_hands_off_to_run() {
        let home = Home::sandbox("/home/me");
        let script = Codex.env(&config(), &home, Path::new("/opt/my tools/slopmax"));
        assert_eq!(
            script,
            "codex() { '/opt/my tools/slopmax' run codex \"$@\"; }\n"
        );
    }

    #[test]
    fn session_prefers_header_then_metadata_then_cache_key() {
        let body = br#"{"prompt_cache_key":"pck"}"#;
        assert_eq!(
            Codex.session(&HeaderMap::new(), body).as_deref(),
            Some("pck")
        );
        let mut meta = HeaderMap::new();
        meta.insert(
            "x-codex-turn-metadata",
            HeaderValue::from_static(r#"{"session_id":"meta","thread_id":"t"}"#),
        );
        assert_eq!(Codex.session(&meta, body).as_deref(), Some("meta"));
        let mut hyphen = HeaderMap::new();
        hyphen.insert("session-id", HeaderValue::from_static("sid"));
        assert_eq!(Codex.session(&hyphen, body).as_deref(), Some("sid"));
    }

    #[test]
    fn imports_the_codex_login() {
        let dir = std::env::temp_dir().join(format!("slopmax-codex-auth-{}", crate::ids::token()));
        std::fs::create_dir_all(&dir).unwrap();
        let id_token = jwt::encode_unsigned(&json!({
            "email": "me@x.dev",
            "https://api.openai.com/auth": { "chatgpt_account_id": "ws-1", "chatgpt_plan_type": "plus" }
        }));
        let access = jwt::encode_unsigned(&json!({ "exp": 1_900_000_000 }));
        let path = dir.join("auth.json");
        let body = json!({
            "auth_mode": "chatgpt",
            "OPENAI_API_KEY": null,
            "tokens": { "id_token": id_token, "access_token": access, "refresh_token": "rt", "account_id": "ws-1" },
            "last_refresh": "2026-10-01T00:00:00Z"
        });
        std::fs::write(&path, body.to_string()).unwrap();

        let account = account_from(&path).unwrap();
        assert_eq!(account.email.as_deref(), Some("me@x.dev"));
        assert_eq!(account.plan.as_deref(), Some("plus"));
        assert_eq!(
            account.tokens.expires_at.unwrap().as_second(),
            1_900_000_000
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn api_key_logins_are_not_imported() {
        let dir = std::env::temp_dir().join(format!("slopmax-codex-key-{}", crate::ids::token()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("auth.json");
        std::fs::write(&path, r#"{"OPENAI_API_KEY":"sk-local"}"#).unwrap();
        let error = account_from(&path).unwrap_err().to_string();
        assert!(error.contains("slopmax login openai"), "{error}");
        // A file that is not a login says so once, without the parser's
        // words.
        std::fs::write(&path, r#"{"tokens":{"id_token":"x"}}"#).unwrap();
        assert_eq!(
            format!("{:#}", account_from(&path).unwrap_err()),
            "not a signed-in Codex login. Run `codex login`, then import again."
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn setup_round_trips_and_keeps_comments() {
        let dir = std::env::temp_dir().join(format!("slopmax-codex-{}", crate::ids::token()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("config.toml");
        let original = "# my config\nmodel_provider = \"cliproxyapi\"\nmodel = \"gpt-6-sol\"\n\n[model_providers.cliproxyapi]\nname = \"cliproxyapi\"\n";
        std::fs::write(&file, original).unwrap();

        // With nothing in use that can serve the live model list, Codex
        // keeps its own.
        let home = Home::sandbox(&dir);
        let store = crate::account::Store::of(&home);
        let mut key = Account::new(ProviderId::OpenAI, Tokens::default());
        key.disabled = true;
        store.save(&key).unwrap();
        let mut saved = None;
        Codex.setup(&config(), &home, &file, &mut saved).unwrap();
        let wired = std::fs::read_to_string(&file).unwrap();
        assert!(wired.starts_with("# my config"), "{wired}");
        assert!(wired.contains(r#"model_provider = "slopmax""#));
        assert!(wired.contains("[model_providers.slopmax]"));
        assert!(wired.contains(r#"base_url = "http://127.0.0.1:7567/codex""#));
        assert!(!wired.contains("model_catalog_url"), "{wired}");
        assert!(wired.contains(r#"experimental_bearer_token = "sm-test""#));
        assert!(wired.contains("[model_providers.cliproxyapi]"));
        assert!(
            !wired.contains("requires_openai_auth"),
            "not signed in to Codex"
        );

        // An OpenAI API key in use serves it, as a ChatGPT account does.
        key.disabled = false;
        store.save(&key).unwrap();
        Codex.setup(&config(), &home, &file, &mut saved).unwrap();
        let wired = std::fs::read_to_string(&file).unwrap();
        assert!(wired.contains(r#"model_catalog_url = "http://127.0.0.1:7567/codex/models""#));
        // But not beside a ChatGPT account, even one turned off: keys serve
        // Codex's models then only as paid overflow.
        let mut chatgpt = Account::new(ProviderId::Codex, Tokens::default());
        chatgpt.disabled = true;
        store.save(&chatgpt).unwrap();
        Codex.setup(&config(), &home, &file, &mut saved).unwrap();
        let wired = std::fs::read_to_string(&file).unwrap();
        assert!(!wired.contains("model_catalog_url"), "{wired}");
        chatgpt.disabled = false;
        store.save(&chatgpt).unwrap();
        // Signed in: the desktop app keeps its account screens.
        std::fs::write(dir.join("auth.json"), "{}").unwrap();
        Codex.setup(&config(), &home, &file, &mut saved).unwrap();
        let wired = std::fs::read_to_string(&file).unwrap();
        assert!(wired.contains("requires_openai_auth = true"));
        assert!(wired.contains(r#"model_catalog_url = "http://127.0.0.1:7567/codex/models""#));

        Codex.undo(&file, saved.unwrap()).unwrap();
        let restored = std::fs::read_to_string(&file).unwrap();
        assert!(
            restored.contains(r#"model_provider = "cliproxyapi""#),
            "{restored}"
        );
        assert!(!restored.contains("slopmax"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
