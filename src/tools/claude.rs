use jiff::{
    Timestamp, ToSpan, civil,
    tz::{TimeZone, TimeZoneDatabase},
};
use serde::Deserialize;

use super::{Home, Trouble, window};
use crate::{
    quota::{Account, Pool, Quota, WEEK},
    shell::Shell,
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
        match quota.pools.iter_mut().find(|pool| pool.name == name) {
            Some(pool) => pool.windows.push(window),
            None => {
                quota.pools.push(Pool { part_of: (name != "all").then(|| "all".into()), name, windows: vec![window] })
            }
        }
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
            Some(moment(when, &zone, now)?)
        }
    };
    let name = if name == "all models" { "all".into() } else { name.to_lowercase() };
    Some((name, minutes, used, resets_at))
}

fn moment(when: &str, zone: &TimeZone, now: Timestamp) -> Option<Timestamp> {
    let here = now.to_zoned_datetime(zone.clone());
    let at = |time: civil::DateTime| time.to_zoned_datetime(zone.clone()).ok().map(|time| time.timestamp());
    for clock in ["%I%P", "%I:%M%P"] {
        if let Ok(time) = civil::DateTime::strptime(format!("%b %d, %Y at {clock}"), when) {
            return at(time);
        }
        let dated = format!("{}, {when}", here.year());
        if let Ok(time) = civil::DateTime::strptime(format!("%Y, %b %d at {clock}"), &dated) {
            return at(time).filter(|time| *time >= now).or_else(|| at(time.checked_add(1.year()).ok()?));
        }
        let today = format!("{} {when}", here.date());
        if let Ok(time) = civil::DateTime::strptime(format!("%Y-%m-%d {clock}"), &today) {
            return at(time).filter(|time| *time >= now).or_else(|| at(time.checked_add(1.day()).ok()?));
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
    login_expires_at: Option<serde_json::Value>,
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

pub fn read(home: &Home, shell: &Shell, account: &mut Account) -> Result<Quota, Trouble> {
    login(&shell.ask(home.command()?.args(["auth", "status", "--json"]), "", 0)?.out, account)?;
    if !account.signed_in {
        return Ok(Quota::default());
    }
    let flags = ["--output-format", "json", "--no-session-persistence", "--strict-mcp-config", "--setting-sources", ""];
    parse(&shell.ask(home.command()?.args(["-p", "/usage"]).args(flags), "", 0)?.out, Timestamp::now())
}
