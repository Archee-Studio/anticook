use std::{env, ffi::OsString, path::Path, process, thread};

use jiff::Timestamp;
use serde::Deserialize;
use serde_json::json;

use super::manual::{App, Manual};
use super::{Home, Trouble, blame, window};
use crate::{
    quota::{Account, Pool, Quota, WEEK},
    shell::{Said, Shell},
};

pub const FORCED: &str = "AGY_CLI_FORCE_FILE_TOKEN_STORAGE";
pub const INSIDE: &str = "COOK_INSIDE_AGY";

pub const MANUAL: Manual = Manual {
    name: "agy",
    title: "antigravity",
    main: ".gemini",
    folder: ".gemini-",
    place: None,
    fresh: "",
    signs: &["antigravity-cli"],
    used: &["antigravity-cli/installation_id"],
    login: &["login"],
    auto: &["--mode", "auto"],
    yolo: &["--dangerously-skip-permissions"],
    logins: &[
        "antigravity-cli/antigravity-oauth-token",
        "antigravity-cli/antigravity-oauth-token-unified",
        "antigravity-cli/antigravity-oauth-token-unified-session",
    ],
    private: &[],
    chats: None,
    local: &["GEMINI.md"],
    over: &[
        ("GEMINI_API_KEY", "Antigravity may use this key, not your plan"),
        ("GOOGLE_API_KEY", "Antigravity may use this key, not your plan"),
        ("GEMINI_HOME", "Antigravity looks for its folder elsewhere"),
        (FORCED, "your main agy account can't find its login in the keychain"),
    ],
    app: App {
        mac: &["Antigravity.app"],
        windows: &["Programs/Antigravity/Antigravity.exe"],
        program: Some("antigravity"),
        open: &["--hub", "--hub-port", "0"],
        takes: &[],
    },
    words: &["antigravity-oauth-token", "installation_id", "gemini_dir", "remaining_fraction", "session/new"],
};

#[derive(Deserialize)]
struct Answer {
    command: Command,
}

#[derive(Deserialize)]
struct Command {
    data: Data,
}

#[derive(Deserialize)]
struct Data {
    groups: Vec<Group>,
}

#[derive(Deserialize)]
struct Group {
    name: String,
    buckets: Vec<Bucket>,
}

#[derive(Deserialize)]
struct Bucket {
    window: String,
    remaining_fraction: f64,
    reset_time: Option<Timestamp>,
    #[serde(default)]
    disabled: bool,
}

fn short(name: &str) -> String {
    match name {
        "Claude and GPT models" => "others".into(),
        _ => name.to_lowercase().replace(" models", ""),
    }
}

pub fn parse(answer: &str, now: Timestamp) -> Result<Quota, Trouble> {
    let answer: Answer = serde_json::from_str(answer)?;
    let pools = answer.command.data.groups.into_iter().map(|group| {
        let mut windows = Vec::new();
        for bucket in group.buckets.into_iter().filter(|bucket| !bucket.disabled) {
            let minutes = match bucket.window.as_str() {
                "weekly" => WEEK,
                "5h" => 5 * 60,
                other => return Err(Trouble(format!("a window we don't know: {other}"))),
            };
            let used = (1000.0 * (1.0 - bucket.remaining_fraction)).round() / 10.0;
            windows.extend(window(minutes, used, bucket.reset_time, now)?);
        }
        Ok(Pool { name: short(&group.name), part_of: None, windows })
    });
    Ok(Quota { pools: pools.collect::<Result<_, Trouble>>()?, banked: Vec::new() })
}

#[derive(Deserialize)]
struct Opened {
    result: Session,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Session {
    session_id: String,
    #[serde(rename = "_meta")]
    meta: Meta,
}

#[derive(Deserialize)]
struct Meta {
    antigravity: About,
}

#[derive(Deserialize)]
struct About {
    tier: Tier,
}

#[derive(Deserialize)]
struct Tier {
    id: String,
    name: String,
}

pub fn email(answer: &str) -> Option<String> {
    let word = answer.split_whitespace().find(|word| word.contains('@'))?;
    Some(word.trim_matches(['(', ')', ',', '.']).into())
}

pub fn tier(answer: &str) -> Option<(String, String)> {
    let opened = answer.lines().find_map(|line| serde_json::from_str::<Opened>(line).ok())?.result;
    let tier = opened.meta.antigravity.tier;
    let word = tier.id.trim_start_matches("g1-").trim_end_matches("-tier");
    let word = if word.is_empty() { &tier.name } else { word };
    Some((super::title(word), opened.session_id))
}

fn status(home: &Home, shell: &Shell) -> Option<Said> {
    shell.ask(home.command().ok()?.args(["login", "--status"]), "", 0).ok()
}

pub fn place(command: &mut process::Command, path: Option<&Path>) {
    if let Some(path) = path {
        let mut folder = OsString::from("--gemini_dir=");
        folder.push(path);
        command.arg(folder).env(FORCED, "1");
        if env::var_os(FORCED).is_none() {
            command.env(INSIDE, "1");
        }
    } else if env::var_os(INSIDE).is_some() {
        command.env_remove(FORCED).env_remove(INSIDE);
    }
}

pub fn who(home: &Home, shell: &Shell) -> Option<String> {
    email(&status(home, shell)?.out)
}

pub fn still(home: &Home, shell: &Shell, before: &str) -> Option<bool> {
    let said = status(home, shell)?;
    let words = format!("{} {}", said.out, said.err).to_lowercase();
    let out = ["not signed in", "not logged in", "not authenticated"].iter().any(|word| words.contains(word));
    email(&said.out).map(|now| now == before).or(out.then_some(false))
}

fn plan(home: &Home, shell: &Shell) -> Option<String> {
    let hello = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": 1, "clientCapabilities": {}}});
    let open = json!({"jsonrpc": "2.0", "id": 1, "method": "session/new", "params": {"cwd": env::temp_dir(), "mcpServers": []}});
    let said = shell.ask(home.command().ok()?.arg("acp"), &format!("{hello}\n{open}\n"), 2).ok()?;
    let (plan, session) = tier(&said.out)?;
    if session.len() == 36 && session.chars().all(|letter| letter.is_ascii_hexdigit() || letter == '-') {
        let _ = Shell::default().ask(home.command().ok()?.args(["conversations", "clean", "--yes", &session]), "", 1);
    }
    Some(plan)
}

const OUT: [&str; 5] = ["sign in", "log in", "login", "logged in", "not authenticated"];

pub fn read(home: &Home, shell: &Shell, account: &mut Account) -> Result<Quota, Trouble> {
    let mut usage = home.command()?;
    let said = thread::scope(|scope| {
        scope.spawn(|| {
            account.email = who(home, shell);
            let known = home.known.as_ref().filter(|(email, _)| Some(email) == account.email.as_ref());
            account.plan = match known {
                Some((_, plan)) => plan.clone(),
                None => account.email.as_ref().and_then(|_| plan(home, shell)),
            };
        });
        shell.ask(usage.args(["usage", "--json"]), "", 1)
    })?;
    let words = format!("{} {}", said.out, said.err).to_lowercase();
    let quota = parse(&said.out, Timestamp::now());
    if quota.is_err() && OUT.iter().any(|word| words.contains(word)) {
        account.signed_in = false;
        return Ok(Quota::default());
    }
    quota.map_err(|trouble| blame(&said, trouble))
}
