use std::{collections::BTreeSet, fs, path::Path};

use jiff::{
    Span, Timestamp, ToSpan, civil,
    tz::{TimeZone, TimeZoneDatabase},
};
use serde::Deserialize;
use serde_json::Value;

use super::{
    Home, Trouble,
    manual::{App, Manual},
    window,
};
use crate::{
    quota::{Account, Quota, WEEK},
    shell::Shell,
};

pub const MANUAL: Manual = Manual {
    name: "claude",
    title: "claude",
    main: ".claude",
    folder: ".claude-",
    place: Some("CLAUDE_CONFIG_DIR"),
    fresh: "{}\n",
    signs: &[".claude.json"],
    used: &[],
    login: &["auth", "login"],
    auto: &["--permission-mode", "auto"],
    yolo: &["--dangerously-skip-permissions"],
    logins: &[".credentials.json"],
    private: &[".claude.json", "backups"],
    chats: Some("projects"),
    local: &[
        "projects",
        "file-history",
        "plans",
        "tasks",
        "paste-cache",
        "history.jsonl",
        "CLAUDE.md",
        "agents",
        "commands",
        "rules",
        "output-styles",
        "workflows",
        "agent-memory",
        "themes",
        "keybindings.json",
    ],
    over: &[
        ("ANTHROPIC_API_KEY", "Claude Code bills this key, not your plan"),
        ("ANTHROPIC_AUTH_TOKEN", "Claude Code uses this token, not your account"),
        ("CLAUDE_CODE_OAUTH_TOKEN", "every Claude account becomes this one"),
        ("ANTHROPIC_BASE_URL", "Claude Code talks to another server"),
        ("ANTHROPIC_PROFILE", "Claude Code uses this profile, not your account"),
        ("CLAUDE_CODE_USE_BEDROCK", "Claude Code uses Bedrock, not your plan"),
        ("CLAUDE_CODE_USE_VERTEX", "Claude Code uses Vertex, not your plan"),
        ("CLAUDE_CODE_USE_FOUNDRY", "Claude Code uses Foundry, not your plan"),
        ("CLAUDE_CODE_USE_ANTHROPIC_AWS", "Claude Code uses Claude Platform on AWS, not your plan"),
        ("CLAUDE_CODE_USE_MANTLE", "Claude Code uses Bedrock Mantle, not your plan"),
        ("CLAUDE_CONFIG_DIR", "typing claude may open another account than cook shows"),
    ],
    app: App {
        mac: &["Claude.app"],
        windows: &["AnthropicClaude/claude.exe"],
        program: Some("claude-desktop"),
        open: &["--desktop"],
        takes: &["--continue", "--resume", "--verbose", "--debug"],
    },
    words: &[
        "--no-session-persistence",
        "--setting-sources",
        "--strict-mcp-config",
        ".credentials.json",
        "apiKeyHelper",
        "bypassPermissions",
        "cleanupPeriodDays",
        "defaultMode",
        "enabledPlugins",
        "forceLoginMethod",
        "forceLoginOrgUUID",
        "get_usage",
        "mcpServers",
        "oauthAccount",
        "rate_limits",
        "skip_behaviors",
        "statusLine",
    ],
};

#[derive(Deserialize)]
struct Answer {
    result: String,
}

pub fn parse(answer: &str, now: Timestamp) -> Result<Quota, Trouble> {
    let answer: Answer = serde_json::from_str(answer)?;
    let mut quota = Quota::default();
    for line in answer.result.lines().filter(|line| line.starts_with("Current ") && line.contains("% used")) {
        let (name, minutes, used, resets_at) =
            limit(line, now).ok_or_else(|| Trouble(format!("cannot read {line:?}")))?;
        let Some(window) = window(minutes, used, resets_at, now)? else { continue };
        quota.add(name, window);
    }
    Ok(quota)
}

fn limit(line: &str, now: Timestamp) -> Option<(String, i64, f64, Option<Timestamp>)> {
    let (title, rest) = line.strip_prefix("Current ")?.split_once(": ")?;
    let (kind, name) = match title.split_once(" (") {
        Some((kind, name)) => (kind, name.strip_suffix(')')?),
        None => (title, "all models"),
    };
    let minutes = match kind {
        "week" => WEEK,
        "session" => 5 * 60,
        _ => return None,
    };
    let used = rest.split_once("% used")?.0.trim().parse().ok()?;
    let resets_at = match rest.split_once("resets ") {
        None => None,
        Some((_, reset)) => {
            let (when, zone) = reset.trim().strip_suffix(')')?.split_once(" (")?;
            let zone = TimeZone::get(zone).or_else(|_| TimeZoneDatabase::bundled().get(zone)).ok()?;
            Some(moment(when, &zone, now, minutes)?)
        }
    };
    let name = if name == "all models" { "all".into() } else { name.to_lowercase() };
    Some((name, minutes, used, resets_at))
}

fn moment(when: &str, zone: &TimeZone, now: Timestamp, minutes: i64) -> Option<Timestamp> {
    let here = now.to_zoned_datetime(zone.clone());
    let at = |time: civil::DateTime| time.to_zoned_datetime(zone.clone()).ok().map(|time| time.timestamp());
    let near = |time: civil::DateTime, turn: Span| {
        let last = now.as_second() + minutes * 60;
        let turns = [time.checked_sub(turn).ok(), Some(time), time.checked_add(turn).ok()];
        let turns: Vec<Timestamp> = turns.into_iter().flatten().filter_map(at).collect();
        let next = turns.iter().copied().find(|time| *time >= now)?;
        let passed = turns.into_iter().find(|time| *time < now && now.as_second() - time.as_second() < 3600);
        passed.filter(|_| next.as_second() > last).or(Some(next))
    };
    for clock in ["%I%P", "%I:%M%P"] {
        if let Ok(time) = civil::DateTime::strptime(format!("%b %d, %Y at {clock}"), when) {
            return at(time);
        }
        let dated = format!("{}, {when}", here.year());
        if let Ok(time) = civil::DateTime::strptime(format!("%Y, %b %d at {clock}"), &dated) {
            return near(time, 1.year());
        }
        let today = format!("{} {when}", here.date());
        if let Ok(time) = civil::DateTime::strptime(format!("%Y-%m-%d {clock}"), &today) {
            return near(time, 1.day());
        }
    }
    None
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Login {
    logged_in: bool,
    email: Option<String>,
    subscription_type: Option<String>,
    plan_tier: Option<String>,
    login_expires_at: Option<Value>,
}

pub fn login(answer: &str, account: &mut Account) -> Result<(), Trouble> {
    let login: Login = serde_json::from_str(answer)?;
    account.signed_in = login.logged_in;
    account.email = login.email;
    account.plan = login.plan_tier.or(login.subscription_type).map(|name| match name.as_str() {
        "max_20x" => "Ultra".into(),
        name => super::title(name),
    });
    account.login_until = login.login_expires_at.and_then(|at| match at.as_i64() {
        Some(at) => Timestamp::from_millisecond(at).ok(),
        None => at.as_str()?.parse().ok(),
    });
    Ok(())
}

#[derive(Deserialize)]
struct Told {
    response: Reply,
}

#[derive(Deserialize)]
struct Reply {
    response: Usage,
}

#[derive(Deserialize)]
struct Usage {
    rate_limits: Limits,
}

#[derive(Deserialize)]
struct Limits {
    limits: Vec<Limit>,
}

#[derive(Deserialize)]
struct Limit {
    group: String,
    percent: f64,
    resets_at: Option<Timestamp>,
    scope: Option<Scope>,
}

#[derive(Deserialize)]
struct Scope {
    model: Option<Model>,
}

#[derive(Deserialize)]
struct Model {
    display_name: String,
}

pub fn quick(answer: &str, now: Timestamp) -> Result<Quota, Trouble> {
    let told: Told = serde_json::from_str(answer.trim())?;
    let mut quota = Quota::default();
    for limit in told.response.response.rate_limits.limits {
        let minutes = match limit.group.as_str() {
            "weekly" => WEEK,
            "session" => 5 * 60,
            other => return Err(Trouble(format!("a window we don't know: {other}"))),
        };
        let name = match limit.scope {
            None => "all".into(),
            Some(scope) => {
                scope.model.ok_or_else(|| Trouble("a limit without a model".into()))?.display_name.to_lowercase()
            }
        };
        if let Some(window) = window(minutes, limit.percent, limit.resets_at, now)? {
            quota.add(name, window);
        }
    }
    Ok(quota)
}

pub struct Settings {
    pub env: Vec<(String, String)>,
    pub pays: Vec<&'static str>,
    pub yolo: bool,
    pub plugins_gone: bool,
    pub days: i64,
    pub runs: Vec<String>,
}

pub fn settings(folder: &Path) -> Result<Settings, Trouble> {
    let text = fs::read_to_string(folder.join("settings.json")).unwrap_or_default();
    let all: Value = if text.trim().is_empty() { Value::Null } else { serde_json::from_str(&text)? };
    let pairs = |key: &str| all[key].as_object().into_iter().flatten();
    let env = pairs("env").filter_map(|(name, value)| Some((name.clone(), value.as_str()?.to_owned())));
    let pays = ["apiKeyHelper", "forceLoginMethod", "forceLoginOrgUUID"];
    let (mut runs, mut todo) = (Vec::new(), vec![&all["hooks"], &all["statusLine"]]);
    while let Some(value) = todo.pop() {
        match value {
            Value::Array(all) => todo.extend(all),
            Value::Object(all) => {
                todo.extend(all.iter().filter(|(key, _)| *key != "command").map(|(_, value)| value));
                runs.extend(all.get("command").and_then(Value::as_str).map(str::to_owned));
            }
            _ => {}
        }
    }
    Ok(Settings {
        env: env.collect(),
        pays: pays.into_iter().filter(|key| !all[*key].is_null()).collect(),
        yolo: all["permissions"]["defaultMode"] == "bypassPermissions",
        plugins_gone: pairs("enabledPlugins").any(|(_, on)| *on != false) && !folder.join("plugins").exists(),
        days: all["cleanupPeriodDays"].as_i64().unwrap_or(30),
        runs,
    })
}

pub fn servers(home: &Home, base: &Path) -> Option<BTreeSet<String>> {
    let text = fs::read(home.path.as_deref().unwrap_or(base).join(".claude.json")).ok()?;
    let all: Value = serde_json::from_slice(&text).ok()?;
    Some(all["mcpServers"].as_object()?.keys().cloned().collect())
}

pub fn used(path: &Path) -> bool {
    fs::read_to_string(path.join(".claude.json")).is_ok_and(|text| text.contains("\"oauthAccount\""))
}

const ASK: &str = concat!(
    r#"{"type":"control_request","request_id":"1","request":{"subtype":"get_usage","skip_behaviors":true}}"#,
    "\n"
);
const QUIET: [&str; 4] = ["--no-session-persistence", "--strict-mcp-config", "--setting-sources", ""];

pub fn read(home: &Home, shell: &Shell, account: &mut Account) -> Result<Quota, Trouble> {
    login(&shell.ask(home.command()?.args(["auth", "status", "--json"]), "", 0)?.out, account)?;
    if !account.signed_in {
        return Ok(Quota::default());
    }
    let stream = ["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose"];
    let said = shell.ask(home.command()?.args(stream).args(QUIET), ASK, 1)?;
    let quota = quick(&said.out, Timestamp::now()).and_then(super::sound);
    if quota.is_ok() {
        return quota;
    }
    let slow = ["-p", "/usage", "--output-format", "json"];
    parse(&shell.ask(home.command()?.args(slow).args(QUIET), "", 0)?.out, Timestamp::now())
}
