use std::{env, thread};

use jiff::Timestamp;
use serde::Deserialize;
use serde_json::json;

use super::{Home, Trouble, window};
use crate::{
    quota::{Account, Pool, Quota, WEEK},
    shell::Shell,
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
}

fn short(name: &str) -> String {
    match name {
        "Gemini Models" => "gemini".into(),
        "Claude and GPT models" => "others".into(),
        _ => name.to_lowercase().replace(" models", ""),
    }
}

pub fn parse(answer: &str, now: Timestamp) -> Result<Quota, Trouble> {
    let answer: Answer = serde_json::from_str(answer)?;
    let pools = answer.command.data.groups.into_iter().map(|group| {
        let mut windows = Vec::new();
        for bucket in group.buckets {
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

pub fn who(home: &Home, shell: &Shell) -> Option<String> {
    email(&shell.ask(home.command().ok()?.args(["login", "--status"]), "", 1).ok()?.out)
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
                Some((_, plan)) => Some(plan.clone()),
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
    quota.map_err(|trouble| match said.err.lines().find(|line| !line.trim().is_empty()) {
        Some(line) if said.out.trim().is_empty() => Trouble(line.trim().into()),
        _ => trouble,
    })
}
