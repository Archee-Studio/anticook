use std::{
    collections::BTreeSet,
    env,
    fmt::{self, Write as _},
    path::{Path, PathBuf},
    thread,
    time::Instant,
};

use jiff::{Timestamp, tz::TimeZone};

use crate::{
    checks::{Cure, Facts, Finding, PathScan, check_with, scan_path_and_installed},
    quota::{Account, News, Status, Tool, minutes, span},
    screen::font::Font,
    share::{self, Drift, Mender},
    shell::Shell,
    store::{Picks, Store},
    tools::{DotEntry, Home, homes_from, scan_home_dots},
};

const COOK_HEAD: &str = concat!("cook ", env!("CARGO_PKG_VERSION"));

fn load(store: &Store, picks: Picks, with_status: bool) -> Option<(Facts, PathScan, [bool; 4], Vec<DotEntry>)> {
    let base = env::home_dir()?;
    let status = if with_status { store.status() } else { None };
    let path: Vec<PathBuf> = env::var_os("PATH").map(|raw| env::split_paths(&raw).collect()).unwrap_or_default();
    let (scan, installed) = scan_path_and_installed(&path);
    let dots = scan_home_dots(&base);
    let found_homes = homes_from(installed, &dots, &picks.names);
    let facts =
        Facts::from_parts(base, store.folder().map(Path::to_owned), path, found_homes, picks, status, Timestamp::now());
    Some((facts, scan, installed, dots))
}

fn is_hidden(hidden: &BTreeSet<String>, tool: Tool, name: &str) -> bool {
    if hidden.is_empty() {
        return false;
    }
    let prefix = tool.name();
    hidden.iter().any(|entry| entry.strip_prefix(prefix).and_then(|rest| rest.strip_prefix(' ')) == Some(name))
}

pub fn tend(store: &Store) {
    let Some((facts, scan, _, dots)) = load(store, store.picks(), true) else { return };
    let found = check_with(&facts, Some(scan), Some(&dots));
    drop(mend(store, &facts, &found, false));
}

fn mend(store: &Store, facts: &Facts, found: &[Finding], all: bool) -> (Vec<String>, bool) {
    let Some(state) = store.folder() else { return (Vec::new(), false) };
    let todo = |found: &Finding| {
        found.cure == Cure::Itself && found.part.as_ref().is_none_or(|part| all || part.drift == Drift::Missing)
    };
    if !found.iter().any(todo) {
        return (Vec::new(), false);
    }
    let before = share::print(&facts.homes, &facts.base);
    let mut mender = Mender::new(state);
    let (mut said, mut notes, mut mended) = (Vec::new(), false, false);
    for found in found.iter().filter(|found| todo(found)) {
        match &found.part {
            Some(part) => {
                let end = mender.mend(part);
                mended |= end.is_ok();
                let (Ok(end) | Err(end)) = end;
                said.push(format!("{} {end}", found.who));
            }
            None => notes = true,
        }
    }
    if notes {
        let (Ok(end) | Err(end)) = store.tidy(&facts.base).map_err(|err| err.to_string());
        said.push(end);
    }
    if share::print(&facts.homes, &facts.base) != before {
        said.push("a login file changed while cook worked; its tool may have renewed it".into());
    }
    (said, mended)
}

pub fn fix(store: &Store) -> String {
    let Some((facts, scan, _, dots)) = load(store, store.picks(), true) else {
        return "there is no home folder".into();
    };
    let found = check_with(&facts, Some(scan), Some(&dots));
    let (said, mended) = mend(store, &facts, &found, true);
    if said.is_empty() {
        return "nothing cook can fix alone; cook doctor lists the rest".into();
    }
    let back = if mended { "; cook doctor --undo takes the links back" } else { "" };
    format!("{}\n\nno login was touched{back}", said.join("\n"))
}

pub fn undo(store: &Store) -> Result<String, String> {
    let state = store.folder().ok_or("there is nothing to undo")?;
    share::undo(state).map(|count| format!("{count} link{} taken back", if count == 1 { "" } else { "s" }))
}

struct Report(String);

impl Report {
    fn new() -> Self {
        Self(String::with_capacity(1024))
    }

    fn say(&mut self, mark: &str, what: &str, text: &str) {
        self.say_fmt(mark, what, format_args!("{text}"));
    }

    fn say_fmt(&mut self, mark: &str, what: &str, text: fmt::Arguments<'_>) {
        if !self.0.is_empty() {
            self.0.push('\n');
        }
        let start = self.0.len();
        let _ = write!(self.0, "{mark:<6}{what:<21} {text}");
        let trimmed = self.0[start..].trim_end().len();
        self.0.truncate(start + trimmed);
    }

    fn say_title(&mut self, mark: &str, tool: &str, name: &str, text: fmt::Arguments<'_>) {
        if !self.0.is_empty() {
            self.0.push('\n');
        }
        let start = self.0.len();
        let what_len = tool.chars().count() + 1 + name.chars().count();
        let pad = 21usize.saturating_sub(what_len);
        let _ = write!(self.0, "{mark:<6}{tool} {name}");
        for _ in 0..pad {
            self.0.push(' ');
        }
        let _ = write!(self.0, " {text}");
        let trimmed = self.0[start..].trim_end().len();
        self.0.truncate(start + trimmed);
    }

    fn blank(&mut self) {
        self.0.push('\n');
    }
}

fn mark(cure: Cure) -> &'static str {
    match cure {
        Cure::Itself => "fix",
        Cure::Agent => "agent",
        Cure::You => "you",
        Cure::Know => "note",
    }
}

fn known(report: &mut Report, account: &Account, how: fmt::Arguments<'_>) {
    let tool = account.tool.name();
    let name = account.name.as_str();
    if !account.signed_in {
        let text = if account.hidden { "signed out, hidden" } else { "signed out" };
        report.say_title("out", tool, name, format_args!("{text}"));
    } else if account.trouble.is_none() {
        match (&account.units, &account.plan) {
            (Some(units), _) => report.say_title("ok", tool, name, format_args!("{:.0} units, {how}", units.left)),
            (None, Some(plan)) => report.say_title("ok", tool, name, format_args!("{plan}, {how}")),
            (None, None) => report.say_title("ok", tool, name, format_args!("plan unknown, {how}")),
        }
    }
}

fn version(tool: Tool, shell: &Shell) -> Result<String, String> {
    let home = Home { tool, name: "main".into(), path: None, known: None };
    let ask =
        || shell.ask(home.command().ok()?.arg(if tool == Tool::Colab { "version" } else { "--version" }), "", 0).ok();
    let said = ask().ok_or("does not start")?;
    let number = |word: &&str| word.starts_with(|first: char| first.is_ascii_digit()) && word.contains('.');
    said.out.split_whitespace().find(number).map(str::to_owned).ok_or_else(|| "does not say its version".into())
}

fn ask(report: &mut Report, found_homes: &[Home], picks: &Picks, installed: [bool; 4]) -> Vec<Account> {
    let (versions, read) = thread::scope(|scope| {
        let versions = Tool::ALL.map(|tool| {
            let slot = match tool {
                Tool::Claude => 0,
                Tool::Codex => 1,
                Tool::Agy => 2,
                Tool::Colab => 3,
            };
            let task = installed[slot].then(|| scope.spawn(move || version(tool, &Shell::default())));
            (tool, task)
        });
        let asked: Vec<_> = found_homes
            .iter()
            .map(|home| {
                scope.spawn(move || {
                    let start = Instant::now();
                    let hidden = is_hidden(&picks.hidden, home.tool, &home.name);
                    (Account { hidden, ..home.read(&Shell::default()) }, start.elapsed().as_secs_f64())
                })
            })
            .collect();
        let versions =
            versions.map(|(tool, task)| (tool, task.map(|said| said.join().unwrap_or_else(|_| Err("crashed".into())))));
        (versions, asked.into_iter().filter_map(|said| said.join().ok()).collect::<Vec<_>>())
    });
    for (tool, version) in versions {
        match version {
            None => report.say("-", tool.name(), "not installed"),
            Some(Ok(version)) => report.say("ok", tool.name(), &version),
            Some(Err(fault)) => report.say("you", tool.name(), &fault),
        }
    }
    for (account, took) in &read {
        known(report, account, format_args!("read in {took:.1}s"));
    }
    read.into_iter().map(|(account, _)| account).collect()
}

pub fn doctor(store: &Store, live: bool) -> (String, bool) {
    let start = Instant::now();
    let picks = store.picks();
    let mut report = Report::new();
    let sys_tz = TimeZone::system();
    let zone = sys_tz.iana_name().unwrap_or("unknown timezone");
    let font = if Font::here() == Font::Rich { "icons" } else { "plain text" };
    report.say_fmt("ok", COOK_HEAD, format_args!("{} {}, {zone}, {font}", env::consts::OS, env::consts::ARCH));
    let Some((mut facts, scan, installed, dots)) = load(store, picks, !live) else {
        return ("there is no home folder".into(), false);
    };
    if live {
        let accounts = ask(&mut report, &facts.homes, &facts.picks, installed);
        let (at, news) = (Timestamp::now(), News::default());
        facts.status = Some(Status { version: 1, at, news, runs: Vec::new(), accounts });
    } else {
        for (slot, tool) in Tool::ALL.into_iter().enumerate() {
            let there = installed[slot];
            report.say(if there { "ok" } else { "-" }, tool.name(), if there { "installed" } else { "not installed" });
        }
        let now = facts.now;
        for account in facts.status.iter().flat_map(|status| &status.accounts) {
            known(&mut report, account, format_args!("read {} ago", span(minutes(account.read_at, now))));
        }
    }
    let found = check_with(&facts, Some(scan), Some(&dots));
    if !found.is_empty() {
        report.blank();
    }
    let (mut own, mut rest) = (0, 0);
    for found in &found {
        report.say(mark(found.cure), &found.who, &found.says);
        match found.cure {
            Cure::Itself => own += 1,
            Cure::Agent | Cure::You => rest += 1,
            Cure::Know => {}
        }
    }
    let took = start.elapsed().as_millis();
    match (own, rest) {
        (0, 0) => _ = write!(report.0, "\n\nnothing to fix, {took} ms"),
        (0, rest) => _ = write!(report.0, "\n\n{rest} to look at, {took} ms"),
        (own, 0) => _ = write!(report.0, "\n\n{own} to fix; cook doctor --fix does it, {took} ms"),
        (own, rest) => {
            _ = write!(report.0, "\n\n{own} to fix, cook doctor --fix does it; {rest} more to look at, {took} ms");
        }
    }
    (report.0, own == 0 && rest == 0)
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn asking_every_tool_shows_trouble_on_a_new_computer_and_leaves_hidden_ones_out() -> std::io::Result<()> {
        let test = "doctor::tests::asking_every_tool_shows_trouble_on_a_new_computer_and_leaves_hidden_ones_out";
        let claude = r#"[ "$1" = auth ] && echo '{"loggedIn":true,"subscriptionType":"max"}' || echo '{"result":"?"}'"#;
        let Some(base) = crate::shell::tests::den(test, &[("claude", claude)])? else { return Ok(()) };
        for name in ["work", "spare"] {
            fs::create_dir(base.join(format!(".claude-{name}")))?;
            fs::write(base.join(format!(".claude-{name}/.claude.json")), "{}")?;
        }
        let store = Store::here();
        store.keep_picks(&Picks { hidden: ["claude spare".to_owned()].into(), ..Picks::default() })?;
        let (said, fine) = doctor(&store, true);
        assert!(said.contains("agent claude work           no quota in the answer"), "{said}");
        assert!(!said.contains("claude spare"), "{said}");
        assert!(!fine);
        let trouble = |name: &str| Account {
            trouble: Some("no answer in time".into()),
            ..Account::blank(Tool::Claude, name.into(), Some(base.join(format!(".claude-{name}"))))
        };
        let (at, news) = (Timestamp::now(), News::default());
        let accounts = vec![trouble("work"), trouble("spare")];
        store.keep_status(&Status { version: 1, at, news, runs: Vec::new(), accounts })?;
        let (said, _) = doctor(&store, false);
        assert!(said.contains("agent claude work") && !said.contains("claude spare"), "{said}");
        Ok(())
    }

    #[test]
    fn a_long_name_stays_apart_from_what_is_wrong_with_it() {
        let mut report = Report::new();
        report.say("you", "CLAUDE_CODE_USE_ANTHROPIC_AWS", "not your plan");
        assert_eq!(report.0, "you   CLAUDE_CODE_USE_ANTHROPIC_AWS not your plan");
    }

    #[test]
    fn it_works_with_a_path_it_cannot_spell_and_offers_an_undo_only_for_links() -> std::io::Result<()> {
        use std::os::unix::ffi::OsStrExt;
        let test = "doctor::tests::it_works_with_a_path_it_cannot_spell_and_offers_an_undo_only_for_links";
        let Some(base) = crate::shell::tests::den(test, &[("claude", "")])? else { return Ok(()) };
        if env::var_os("COOK_ODD").is_none() {
            let mut path = env::var_os("PATH").unwrap_or_default();
            path.push(std::ffi::OsStr::from_bytes(b":/caf\xe9"));
            let mut again = std::process::Command::new(env::current_exe()?);
            let said = again.args([test, "--exact", "--nocapture"]).env("PATH", path).env("COOK_ODD", "1").output()?;
            assert!(said.status.success(), "{}", String::from_utf8_lossy(&said.stderr));
            return Ok(());
        }
        let store = Store::here();
        fs::create_dir_all(base.join("state/anticook"))?;
        fs::write(base.join("state/anticook/picks.json"), "{")?;
        let said = fix(&store);
        assert!(said.contains("broken notes") && !said.contains("undo"), "{said}");
        Ok(())
    }

    #[test]
    fn cook_links_alone_and_joins_work_only_when_asked() -> std::io::Result<()> {
        let test = "doctor::tests::cook_links_alone_and_joins_work_only_when_asked";
        let Some(base) = crate::shell::tests::den(test, &[("claude", "")])? else { return Ok(()) };
        let work = base.join(".claude-work");
        for (name, text) in
            [(".claude/plans/a", "x"), (".claude/history.jsonl", "1\n"), (".claude-work/.claude.json", "{}")]
        {
            fs::create_dir_all(base.join(name).parent().unwrap_or(&base))?;
            fs::write(base.join(name), text)?;
        }
        fs::create_dir(base.join(".claude/projects"))?;
        std::os::unix::fs::symlink(base.join(".claude/projects"), work.join("projects"))?;
        fs::write(work.join("history.jsonl"), "2\n")?;
        fs::create_dir(base.join(".claude/tasks"))?;
        std::os::unix::fs::symlink(base.join("drive/tasks"), work.join("tasks"))?;
        let store = Store::here();
        tend(&store);
        assert!(work.join("plans").is_symlink() && !work.join("history.jsonl").is_symlink());
        assert_eq!(fs::read_link(work.join("tasks"))?, base.join("drive/tasks"));
        let said = fix(&store);
        assert!(said.contains("history.jsonl joined, 1 new") && said.contains("--undo"), "{said}");
        assert!(work.join("history.jsonl").is_symlink() && !work.join(".claude.json").is_symlink());
        assert_eq!(fs::read_to_string(work.join("history.jsonl"))?, "1\n2\n");
        assert_eq!(fs::read_link(work.join("tasks"))?, base.join(".claude/tasks"));
        assert_eq!(undo(&store), Ok("2 links taken back".into()));
        assert_eq!(fs::read_link(work.join("tasks"))?, base.join("drive/tasks"));
        assert_eq!(fs::read_to_string(work.join("history.jsonl"))?, "2\n");
        Ok(())
    }
}
