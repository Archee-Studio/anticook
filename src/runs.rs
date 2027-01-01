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

const KEPT: usize = 400;
const QUARTER: SignedDuration = SignedDuration::from_hours(90 * 24);
const START: SignedDuration = SignedDuration::from_mins(10);

fn events(name: &str, lines: impl Iterator<Item = Vec<u8>>) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    for event in lines.filter_map(|line| serde_json::from_slice::<Event>(&line).ok()) {
        let at = event.timestamp;
        if event.event_type == "session_created" {
            let gpu = event.accelerator.filter(|kind| kind != "NONE").unwrap_or("CPU".into());
            let name = name.to_owned();
            if let Some(last) = runs.last_mut().filter(|run| run.end.is_none()) {
                last.end = Some(last.seen);
            }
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
    let old = Timestamp::now() - QUARTER;
    let mut runs = Vec::new();
    for file in fs::read_dir(base.join(".config/colab-cli/history")).into_iter().flatten().flatten() {
        let path = file.path();
        if path.extension().is_none_or(|end| end != "jsonl") {
            continue;
        }
        let (Some(name), Ok(file)) = (path.file_stem().and_then(|name| name.to_str()), fs::File::open(&path)) else {
            continue;
        };
        runs.extend(events(name, BufReader::new(file).split(b'\n').map_while(Result::ok)));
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
        events("work", include_str!("../answers/colab-0.8.1-history.jsonl").lines().map(Into::into))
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
    fn a_run_without_an_end_ends_when_the_next_one_starts() {
        let line = |hour: u8, kind: &str| {
            format!(r#"{{"timestamp":"2027-01-01T{hour:02}:00:00Z","event_type":"{kind}","accelerator":"A100"}}"#)
        };
        let lines = [line(1, "session_created"), line(2, "execution"), line(9, "session_created")];
        let ends: Vec<_> =
            events("work", lines.into_iter().map(Into::into)).into_iter().map(|run| (run.end, run.seen)).collect();
        assert_eq!(ends[0].0, Some(ends[0].1));
        assert_eq!((ends[0].1.to_string().as_str(), ends[1].0), ("2027-01-01T02:00:00Z", None));
    }

    #[cfg(unix)]
    #[test]
    fn a_line_that_is_not_text_hides_no_later_run() -> std::io::Result<()> {
        let test = "runs::tests::a_line_that_is_not_text_hides_no_later_run";
        let Some(base) = crate::shell::tests::den(test, &[])? else { return Ok(()) };
        let folder = base.join(".config/colab-cli/history");
        fs::create_dir_all(&folder)?;
        let start = format!(r#"{{"timestamp":"{}","event_type":"session_created"}}"#, Timestamp::now());
        fs::write(folder.join("work.jsonl"), [b"\xff\xfe\n", start.as_bytes()].concat())?;
        assert_eq!(read(&[]).len(), 1);
        Ok(())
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
