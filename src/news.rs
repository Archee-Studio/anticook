use std::{process::Command, thread};

use jiff::Timestamp;
use serde::Deserialize;

use crate::{
    quota::{News, Odds, Reset, Tool},
    shell::{Shell, find},
};

const PLANNED: &str = "https://codex-resets.com/api/v1/status";
const FORECAST: &str = "https://codex.lunarwerx.com/api/v1/forecast";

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

fn planned(answer: &str, now: Timestamp) -> Option<Vec<Reset>> {
    let plan = serde_json::from_str::<Planned>(answer).ok()?.data.scheduled_reset;
    let at = plan.and_then(|plan| plan.scheduled_for).filter(|at| *at > now);
    Some(at.map(|at| Reset { tool: Tool::Codex, at }).into_iter().collect())
}

fn forecast(answer: &str) -> Option<Odds> {
    let day = serde_json::from_str::<Forecast>(answer).ok()?.next24_hours.probability;
    (0.0..=1.0).contains(&day).then_some(Odds { tool: Tool::Codex, day })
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
    shell.brisk().ask(curl.arg(url), "", 0).ok().map(|said| said.out).filter(|out| !out.is_empty())
}

fn told(plan: Option<&str>, odds: Option<&str>, before: &News, now: Timestamp) -> News {
    let (plan, odds) = (plan.and_then(|answer| planned(answer, now)), odds.and_then(forecast));
    News {
        read_at: Some(now),
        offline: plan.is_none() && odds.is_none(),
        resets: plan.unwrap_or_else(|| before.resets.clone()),
        odds: odds.into_iter().collect(),
    }
}

pub fn read(shell: &Shell, before: &News) -> News {
    let [plan, odds] = thread::scope(|scope| {
        [PLANNED, FORECAST].map(|url| scope.spawn(move || fetch(shell, url))).map(|asked| asked.join().ok().flatten())
    });
    told(plan.as_deref(), odds.as_deref(), before, Timestamp::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: Timestamp = Timestamp::constant(1_798_722_000, 0);

    #[test]
    fn only_a_reset_still_ahead_counts() {
        let answer = |at: &str| format!(r#"{{"data":{{"scheduled_reset":{{"scheduled_for":"{at}"}}}}}}"#);
        let count = |answer: &str| planned(answer, NOW).map(|resets| resets.len());
        assert_eq!(count(&answer("2027-01-01T08:00:00.000Z")), Some(1));
        assert_eq!(count(&answer(&NOW.to_string())), Some(0));
        assert_eq!(count(&answer("2026-12-30T08:00:00.000Z")), Some(0));
        assert_eq!(count(r#"{"data":{"scheduled_reset":null}}"#), Some(0));
        assert_eq!(count("<html>"), None);
    }

    #[test]
    fn an_announced_reset_stays_until_the_page_takes_it_back() {
        let before = News { resets: vec![Reset { tool: Tool::Codex, at: Timestamp::MAX }], ..News::default() };
        let odds = r#"{"next24Hours":{"probability":0.5}}"#;
        let said = |plan: Option<&str>, odds: Option<&str>| {
            let news = told(plan, odds, &before, NOW);
            (news.resets.len(), news.odds.len(), news.offline)
        };
        assert_eq!(said(None, Some(odds)), (1, 1, false));
        assert_eq!(said(Some("<html>"), Some(odds)), (1, 1, false));
        assert_eq!(said(Some("<html>"), Some("<html>")), (1, 0, true));
        assert_eq!(said(Some(r#"{"data":{"scheduled_reset":null}}"#), None), (0, 0, false));
    }

    #[test]
    fn a_forecast_outside_zero_to_one_is_dropped() {
        assert!(forecast(r#"{"next24Hours":{"probability":0.89}}"#).is_some_and(|odds| odds.day == 0.89));
        assert!(forecast(r#"{"next24Hours":{"probability":89}}"#).is_none());
    }
}
