use jiff::Timestamp;
use serde::Deserialize;

use super::{Home, Trouble, window};
use crate::{
    quota::{Account, Banked, Pool, Quota},
    shell::Shell,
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
