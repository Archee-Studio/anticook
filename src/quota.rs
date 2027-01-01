use std::path::PathBuf;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::runs::Run;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gpu {
    pub name: &'static str,
    pub rate: f64,
}

pub const GPUS: [Gpu; 5] = [
    Gpu { name: "T4", rate: 1.2 },
    Gpu { name: "L4", rate: 1.9 },
    Gpu { name: "A100", rate: 7.0 },
    Gpu { name: "G4", rate: 12.0 },
    Gpu { name: "H100", rate: 18.0 },
];

pub const WEEK: i64 = 7 * 24 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tool {
    Claude,
    Codex,
    Agy,
    Colab,
}

impl Tool {
    pub const ALL: [Tool; 4] = [Tool::Claude, Tool::Codex, Tool::Agy, Tool::Colab];
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Window {
    pub minutes: i64,
    pub used: f64,
    pub resets_at: Timestamp,
}

impl Window {
    pub fn left(&self) -> f64 {
        (100.0 - self.used).clamp(0.0, 100.0)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pool {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part_of: Option<String>,
    pub windows: Vec<Window>,
}

impl Pool {
    pub fn long(&self) -> Option<&Window> {
        self.windows.iter().max_by_key(|window| window.minutes)
    }

    pub fn short(&self) -> Option<&Window> {
        self.windows.iter().min_by_key(|window| window.minutes).filter(|_| self.windows.len() > 1)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Banked {
    pub expires_at: Option<Timestamp>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Quota {
    pub pools: Vec<Pool>,
    pub banked: Vec<Banked>,
}

impl Quota {
    pub fn add(&mut self, name: String, window: Window) {
        match self.pools.iter_mut().find(|pool| pool.name == name) {
            Some(pool) => pool.windows.push(window),
            None => {
                self.pools.push(Pool { part_of: (name != "all").then(|| "all".into()), name, windows: vec![window] })
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Machine {
    pub name: Option<String>,
    pub id: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doing: Option<String>,
}

impl Machine {
    pub fn idle(&self) -> bool {
        self.doing.as_ref().is_some_and(String::is_empty)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Units {
    pub left: f64,
    pub rate: f64,
    pub on: usize,
    #[serde(default)]
    pub machines: Vec<Machine>,
}

impl Units {
    pub fn lasts(&self) -> Option<i64> {
        (self.rate > 0.0).then_some((self.left / self.rate * 60.0) as i64)
    }

    pub fn kinds(&self) -> String {
        match &self.machines[..] {
            [] => format!("{} machine{}", self.on, if self.on == 1 { "" } else { "s" }),
            machines => machines.iter().map(|machine| machine.kind.as_str()).collect::<Vec<_>>().join(", "),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    pub tool: Tool,
    pub name: String,
    pub email: Option<String>,
    pub plan: Option<String>,
    pub signed_in: bool,
    pub login_until: Option<Timestamp>,
    pub last: bool,
    pub read_at: Timestamp,
    pub trouble: Option<String>,
    #[serde(default)]
    pub home: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub units: Option<Units>,
    #[serde(skip)]
    pub hidden: bool,
    #[serde(skip)]
    pub reading: bool,
    #[serde(flatten)]
    pub quota: Quota,
}

impl Account {
    pub fn blank(tool: Tool, name: String, home: Option<PathBuf>) -> Self {
        Self {
            tool,
            name,
            email: None,
            plan: None,
            signed_in: true,
            login_until: None,
            last: false,
            read_at: Timestamp::UNIX_EPOCH,
            trouble: None,
            home,
            units: None,
            hidden: false,
            reading: true,
            quota: Quota::default(),
        }
    }

    pub fn title(&self) -> String {
        format!("{} {}", self.tool.name(), self.name)
    }

    pub fn same(&self, other: &Self) -> bool {
        self.tool == other.tool && self.name == other.name
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Reset {
    pub tool: Tool,
    pub at: Timestamp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Odds {
    pub tool: Tool,
    pub day: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct News {
    #[serde(default)]
    pub read_at: Option<Timestamp>,
    pub offline: bool,
    pub resets: Vec<Reset>,
    pub odds: Vec<Odds>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Status {
    pub version: u32,
    pub at: Timestamp,
    pub news: News,
    #[serde(default)]
    pub runs: Vec<Run>,
    pub accounts: Vec<Account>,
}

pub fn masked(email: &str, hide: char) -> String {
    let (name, place) = email.split_once('@').unwrap_or((email, ""));
    let (first, last) = (name.chars().next(), name.chars().skip(1).last());
    let place = place.chars().take(2);
    first.into_iter().chain([hide; 2]).chain(last).chain(['@']).chain(place).chain([hide; 2]).collect()
}

pub fn minutes(from: Timestamp, to: Timestamp) -> i64 {
    (to.as_second() - from.as_second()).max(0) / 60
}

pub fn span(minutes: i64) -> String {
    let (days, hours, rest) = (minutes / 1440, minutes % 1440 / 60, minutes % 60);
    match (days, hours) {
        (0, 0) => format!("{rest}m"),
        (0, _) if hours < 10 => format!("{hours}h {rest:02}m"),
        (0, _) => format!("{hours}h"),
        _ => format!("{days}d {hours}h"),
    }
}

pub fn local(at: Timestamp) -> String {
    date(at, "%a %H:%M")
}

pub fn date(at: Timestamp, shape: &str) -> String {
    at.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime(shape).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_masked_email_shows_its_ends_only() {
        assert_eq!(masked("chef@example.com", '•'), "c••f@ex••");
        assert_eq!(masked("c@example.com", '*'), "c**@ex**");
        assert_eq!(masked("chef", '•'), "c••f@••");
    }
}
