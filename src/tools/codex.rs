use std::{fs, path::Path};

use jiff::Timestamp;
use serde::Deserialize;

use super::manual::{App, Manual};
use super::{Home, Trouble, window};
use crate::{
    quota::{Account, Banked, Pool, Quota},
    shell::Shell,
};

pub const MANUAL: Manual = Manual {
    name: "codex",
    title: "codex",
    main: ".codex",
    folder: ".codex-",
    place: Some("CODEX_HOME"),
    fresh: "cli_auth_credentials_store = \"file\"\n",
    signs: &["config.toml", "auth.json"],
    used: &["auth.json"],
    login: &["login"],
    auto: &["--approve-for-me"],
    yolo: &["--dangerously-bypass-approvals-and-sandbox"],
    logins: &["auth.json"],
    private: &["state_5.sqlite"],
    chats: Some("sessions"),
    local: &[
        "sessions",
        "archived_sessions",
        "thread-writer-locks",
        "session_index.jsonl",
        "history.jsonl",
        "AGENTS.md",
        "agents",
        "themes",
        "prompts",
        "rules",
    ],
    over: &[
        ("CODEX_API_KEY", "codex exec may bill this key, not your plan"),
        ("CODEX_ACCESS_TOKEN", "every Codex account becomes this one"),
        ("CODEX_SQLITE_HOME", "every Codex account keeps its chat list in one place"),
        ("CODEX_HOME", "typing codex may open another account than cook shows"),
    ],
    app: App {
        mac: &["Codex.app", "ChatGPT.app"],
        windows: &["Microsoft/WindowsApps/ChatGPT.exe", "Microsoft/WindowsApps/Codex.exe"],
        program: None,
        open: &["app"],
        takes: &[],
    },
    words: &[
        "account/rateLimits/read",
        "account/read",
        "app-server",
        "cli_auth_credentials_store",
        "forced_login_method",
        "model_provider",
        "openai_base_url",
        "rateLimitResetCredits",
        "usedPercent",
    ],
};

#[derive(Deserialize)]
struct Answer {
    result: Limits,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Limits {
    rate_limits: Snapshot,
    rate_limit_reset_credits: Option<Credits>,
}

#[derive(Deserialize)]
struct Snapshot {
    primary: Option<Limit>,
    secondary: Option<Limit>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Limit {
    used_percent: f64,
    window_duration_mins: i64,
    resets_at: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Credits {
    available_count: usize,
    credits: Option<Vec<Credit>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Credit {
    expires_at: Option<i64>,
}

fn moment(second: i64) -> Result<Timestamp, Trouble> {
    Timestamp::from_second(second).map_err(|err| Trouble(format!("a date that cannot be: {err}")))
}

pub fn parse(answer: &str, now: Timestamp) -> Result<Quota, Trouble> {
    let limits = serde_json::from_str::<Answer>(answer)?.result;
    let windows = [limits.rate_limits.primary, limits.rate_limits.secondary]
        .into_iter()
        .flatten()
        .map(|limit| {
            window(limit.window_duration_mins, limit.used_percent, limit.resets_at.map(moment).transpose()?, now)
        })
        .filter_map(Result::transpose)
        .collect::<Result<_, Trouble>>()?;
    let mut banked = Vec::new();
    if let Some(held) = limits.rate_limit_reset_credits {
        for credit in held.credits.unwrap_or_default() {
            banked.push(Banked { expires_at: credit.expires_at.map(moment).transpose()? });
        }
        banked.resize(held.available_count.max(banked.len()), Banked { expires_at: None });
    }
    Ok(Quota { pools: vec![Pool { name: "all".into(), part_of: None, windows }], banked })
}

fn plan(name: &str) -> Option<String> {
    Some(match name {
        "unknown" => return None,
        "prolite" | "promax" => "Pro".into(),
        "team" => "Business".into(),
        name if name.starts_with("self_serve_business") => "Business".into(),
        name if name.starts_with("enterprise") => "Enterprise".into(),
        name => super::title(name),
    })
}

#[derive(Deserialize)]
struct Who {
    result: Holder,
}

#[derive(Deserialize)]
struct Holder {
    account: Option<Person>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Person {
    email: Option<String>,
    plan_type: Option<String>,
}

pub fn login(answer: &str, account: &mut Account) -> Result<(), Trouble> {
    let person = serde_json::from_str::<Who>(answer)?.result.account;
    account.signed_in = person.is_some();
    if let Some(person) = person {
        account.email = person.email;
        account.plan = person.plan_type.as_deref().and_then(plan);
    }
    Ok(())
}

pub struct Config {
    pub elsewhere: bool,
    pub forced: bool,
    pub filed: bool,
    pub keyring: bool,
}

fn plain(value: &str) -> &str {
    let value = value.trim();
    match value.chars().next() {
        Some(mark @ ('"' | '\'')) => value[1..].split(mark).next().unwrap_or_default(),
        _ => value.split('#').next().unwrap_or_default().trim(),
    }
}

pub fn config(folder: &Path) -> Config {
    let text = fs::read_to_string(folder.join("config.toml")).unwrap_or_default();
    let top = |key: &str| {
        let lines = text.lines().take_while(|line| !line.trim_start().starts_with('['));
        lines
            .filter_map(|line| line.split_once('='))
            .find(|(name, _)| name.trim() == key)
            .map(|(_, value)| plain(value))
    };
    let store = top("cli_auth_credentials_store");
    Config {
        elsewhere: top("model_provider").is_some_and(|name| name != "openai") || top("openai_base_url").is_some(),
        forced: top("forced_login_method").is_some(),
        filed: store == Some("file"),
        keyring: store == Some("keyring"),
    }
}

const ASK: &str = concat!(
    r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"clientInfo":{"name":"anticook","version":""#,
    env!("CARGO_PKG_VERSION"),
    r#""}}}"#,
    "\n",
    r#"{"jsonrpc":"2.0","method":"initialized"}"#,
    "\n",
    r#"{"jsonrpc":"2.0","id":1,"method":"account/read","params":{"refreshToken":false}}"#,
    "\n",
    r#"{"jsonrpc":"2.0","id":2,"method":"account/rateLimits/read"}"#,
    "\n"
);

pub fn read(home: &Home, shell: &Shell, account: &mut Account) -> Result<Quota, Trouble> {
    let said = shell.ask(home.command()?.arg("app-server"), ASK, 3)?;
    let line = |id: i64| {
        let answers = |line: &&str| {
            serde_json::from_str::<serde_json::Value>(line).is_ok_and(|line| line.get("id") == Some(&id.into()))
        };
        said.out.lines().find(answers).ok_or_else(|| Trouble("codex did not answer".into()))
    };
    login(line(1)?, account)?;
    if account.signed_in { parse(line(2)?, Timestamp::now()) } else { Ok(Quota::default()) }
}
