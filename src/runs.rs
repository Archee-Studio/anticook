use std::{
    env, fs,
    io::{BufRead, BufReader},
    path::PathBuf,
};

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

use crate::{quota::Tool, store::Store, tools::Home};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub account: String,
    pub name: String,
    pub gpu: String,
    pub start: Timestamp,
    pub seen: Timestamp,
    pub end: Option<Timestamp>,
    pub failed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Start {
    pub at: Timestamp,
    pub name: String,
    pub home: Option<PathBuf>,
}

#[derive(Deserialize)]
struct Event {
    timestamp: Timestamp,
    event_type: String,
    accelerator: Option<String>,
    reason: Option<String>,
}

const KEPT: usize = 50;
const MONTH: SignedDuration = SignedDuration::from_hours(30 * 24);
const START: SignedDuration = SignedDuration::from_mins(10);

fn events(name: &str, lines: impl Iterator<Item = String>) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    for event in lines.filter_map(|line| serde_json::from_str::<Event>(&line).ok()) {
        let at = event.timestamp;
        if event.event_type == "session_created" {
            let gpu = event.accelerator.filter(|kind| kind != "NONE").unwrap_or("CPU".into());
            let name = name.to_owned();
            runs.push(Run { account: String::new(), name, gpu, start: at, seen: at, end: None, failed: false });
            continue;
        }
        let Some(run) = runs.last_mut().filter(|run| run.end.is_none()) else { continue };
        if event.event_type == "session_terminated" {
            let gone = event.reason.as_deref() == Some("pruned");
            run.end = Some(if gone { run.seen } else { at });
            run.failed = event.reason.as_deref() == Some("run_failed");
        } else {
            run.seen = at;
        }
    }
    runs
}

fn whose(run: &Run, starts: &[Start], homes: &[Home]) -> String {
    let near = |start: &&Start| start.at <= run.start && run.start <= start.at + START;
    let start = starts.iter().filter(|start| start.name == run.name).filter(near);
    let path = start.max_by_key(|start| start.at).and_then(|start| start.home.clone());
    let home = homes.iter().find(|home| home.tool == Tool::Colab && home.path == path);
    home.map(|home| home.name.clone()).unwrap_or_default()
}

pub fn read(homes: &[Home]) -> Vec<Run> {
    let Some(base) = env::home_dir() else { return Vec::new() };
    let old = Timestamp::now() - MONTH;
    let mut runs = Vec::new();
    for file in fs::read_dir(base.join(".config/colab-cli/history")).into_iter().flatten().flatten() {
        let path = file.path();
        if path.extension().is_none_or(|end| end != "jsonl") {
            continue;
        }
        let (Some(name), Ok(file)) = (path.file_stem().and_then(|name| name.to_str()), fs::File::open(&path)) else {
            continue;
        };
        runs.extend(events(name, BufReader::new(file).lines().map_while(Result::ok)));
    }
    let starts = Store::here().starts();
    runs.retain(|run| run.seen >= old);
    runs.sort_by_key(|run| std::cmp::Reverse(run.start));
    runs.truncate(KEPT);
    for run in &mut runs {
        run.account = whose(run, &starts, homes);
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runs() -> Vec<Run> {
        events("work", include_str!("../answers/colab-0.8.1-history.jsonl").lines().map(str::to_owned))
    }

    #[test]
    fn a_history_becomes_runs() {
        let runs = runs();
        let said: Vec<_> = runs.iter().map(|run| (run.gpu.as_str(), run.failed, run.end.is_some())).collect();
        assert_eq!(said, [("L4", false, true), ("T4", true, true), ("CPU", false, true), ("A100", false, false)]);
        assert_eq!(runs[2].end, Some(runs[2].seen));
        assert!(runs[3].seen > runs[3].start);
    }

    #[test]
    fn a_run_belongs_to_the_account_cook_started_it_on() {
        let home = |name: &str, path: Option<&str>| Home {
            tool: Tool::Colab,
            name: name.into(),
            path: path.map(Into::into),
            known: None,
        };
        let homes = [home("main", None), home("work", Some("/w"))];
        let run = &runs()[0];
        let start = |mins: i64, path: Option<&str>| Start {
            at: run.start - SignedDuration::from_mins(mins),
            name: "work".into(),
            home: path.map(Into::into),
        };
        assert_eq!(whose(run, &[], &homes), "main");
        assert_eq!(whose(run, &[start(1, Some("/w"))], &homes), "work");
        assert_eq!(whose(run, &[start(3, Some("/w")), start(1, None)], &homes), "main");
        assert_eq!(whose(run, &[start(30, Some("/w"))], &homes), "main");
        assert_eq!(whose(run, &[start(1, Some("/gone"))], &homes), "");
        let other = Start { name: "other".into(), ..start(0, None) };
        assert_eq!(whose(run, &[start(1, Some("/w")), other], &homes), "work");
    }
}
