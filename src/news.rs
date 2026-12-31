use std::{process::Command, thread};

use jiff::{Timestamp, civil::Date, tz::TimeZone};
use serde::Deserialize;

use crate::{
    quota::{News, Odds, Past, Reset, Tool},
    shell::{Shell, find},
};

const PLANNED: &str = "https://codex-resets.com/api/v1/status";
const FORECAST: &str = "https://codex.lunarwerx.com/api/v1/forecast";
const HISTORY: &str = "https://reset-tracker.com/api/v1/resets.json";

#[derive(Deserialize)]
struct Planned {
    data: Plans,
}

#[derive(Deserialize)]
struct Plans {
    scheduled_reset: Option<Plan>,
}

#[derive(Deserialize)]
struct Plan {
    scheduled_for: Option<Timestamp>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Forecast {
    next24_hours: Chance,
}

#[derive(Deserialize)]
struct Chance {
    probability: f64,
}

#[derive(Deserialize)]
struct History {
    events: Vec<Event>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Event {
    provider: String,
    #[serde(rename = "type")]
    kind: String,
    at: Date,
    announced_at: Option<Timestamp>,
}

fn planned(answer: &str, now: Timestamp) -> Option<Reset> {
    let at = serde_json::from_str::<Planned>(answer).ok()?.data.scheduled_reset?.scheduled_for?;
    (at > now).then_some(Reset { tool: Tool::Codex, at })
}

fn forecast(answer: &str) -> Option<Odds> {
    let day = serde_json::from_str::<Forecast>(answer).ok()?.next24_hours.probability;
    (0.0..=1.0).contains(&day).then_some(Odds { tool: Tool::Codex, day })
}

fn history(answer: &str, now: Timestamp) -> Vec<Past> {
    let Ok(history) = serde_json::from_str::<History>(answer) else { return Vec::new() };
    let past = |tool: Tool| {
        let provider = if tool == Tool::Agy { "antigravity" } else { tool.name() };
        let mut days: Vec<(Date, Timestamp)> = history
            .events
            .iter()
            .filter(|event| event.provider == provider && ["reset", "banked"].contains(&event.kind.as_str()))
            .filter_map(|event| {
                let day = event.at.to_zoned_datetime(TimeZone::UTC).ok()?.timestamp();
                Some((event.at, event.announced_at.unwrap_or(day)))
            })
            .filter(|(_, at)| *at <= now)
            .collect();
        days.sort();
        days.dedup_by_key(|(day, _)| *day);
        let last = days.last()?.1;
        let recent = days.len().checked_sub(6).map(|at| last.as_second() - days[at].1.as_second());
        let every_days = recent.map(|span| (span as f64 / 5.0 / 86400.0).round().max(1.0) as u32);
        Some(Past { tool, last, every_days })
    };
    Tool::ALL.into_iter().filter_map(past).collect()
}

fn fetch(shell: &Shell, url: &str) -> Option<String> {
    let mut curl = Command::new(find("curl")?);
    curl.args([
        "--silent",
        "--fail",
        "--location",
        "--proto",
        "=https",
        "--max-time",
        "8",
        "--max-filesize",
        "2000000",
    ]);
    shell.ask(curl.arg(url), "", 0).ok().map(|said| said.out).filter(|out| !out.is_empty())
}

pub fn read(shell: &Shell) -> News {
    let [plan, odds, past] = thread::scope(|scope| {
        [PLANNED, FORECAST, HISTORY]
            .map(|url| scope.spawn(move || fetch(shell, url)))
            .map(|asked| asked.join().ok().flatten())
    });
    let now = Timestamp::now();
    News {
        read_at: Some(now),
        offline: plan.is_none() && odds.is_none() && past.is_none(),
        resets: plan.and_then(|answer| planned(&answer, now)).into_iter().collect(),
        odds: odds.and_then(|answer| forecast(&answer)).into_iter().collect(),
        past: past.map_or_else(Vec::new, |answer| history(&answer, now)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: Timestamp = Timestamp::constant(1_798_722_000, 0);

    #[test]
    fn only_a_reset_still_ahead_counts() {
        let answer = |at: &str| format!(r#"{{"data":{{"scheduled_reset":{{"scheduled_for":"{at}"}}}}}}"#);
        assert!(planned(&answer("2027-01-01T08:00:00.000Z"), NOW).is_some());
        assert!(planned(&answer("2026-12-30T08:00:00.000Z"), NOW).is_none());
        assert!(planned(r#"{"data":{"scheduled_reset":null}}"#, NOW).is_none());
        assert!(planned("<html>", NOW).is_none());
    }

    #[test]
    fn a_forecast_outside_zero_to_one_is_dropped() {
        assert!(forecast(r#"{"next24Hours":{"probability":0.89}}"#).is_some_and(|odds| odds.day == 0.89));
        assert!(forecast(r#"{"next24Hours":{"probability":89}}"#).is_none());
    }

    #[test]
    fn a_rhythm_needs_six_resets() {
        let event = |day: u32| {
            format!(r#"{{"provider":"antigravity","type":"reset","at":"2026-12-{day:02}","announcedAt":null}}"#)
        };
        let days = |days: &[u32]| {
            let events = days.iter().map(|day| event(*day)).collect::<Vec<_>>().join(",");
            history(&format!(r#"{{"events":[{events}]}}"#), NOW)
        };
        assert_eq!(days(&[1, 2, 4, 7, 10, 13, 17])[0].every_days, Some(3));
        assert_eq!(days(&[1, 4, 7])[0].every_days, None);
        assert!(days(&[]).is_empty());
    }
}
