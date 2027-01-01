use std::{env, path::Path, thread, time::Instant};

use jiff::{Timestamp, tz::TimeZone};

use crate::{
    checks::{Cure, Facts, Finding, check},
    quota::{Account, News, Status, Tool, minutes, span},
    screen::font::Font,
    share::{self, Drift, Mender},
    shell::{Shell, find},
    store::{Picks, Store},
    tools::{Home, homes},
};

fn facts(store: &Store, picks: &Picks) -> Option<Facts> {
    Facts::here(picks, homes(&picks.names), store.status(), store.folder().map(Path::to_owned))
}

pub fn tend(store: &Store) {
    let picks = store.picks();
    let Some(facts) = facts(store, &picks) else { return };
    let found = check(&facts);
    let safe = |found: &Finding| found.part.as_ref().is_none_or(|part| part.drift == Drift::Missing);
    if found.iter().any(|found| found.cure == Cure::Itself && safe(found)) {
        drop(mend(store, &facts, &found, false));
    }
}

fn mend(store: &Store, facts: &Facts, found: &[Finding], all: bool) -> (Vec<String>, bool) {
    let Some(state) = store.folder() else { return (Vec::new(), false) };
    let before = share::print(&facts.homes, &facts.base);
    let mut mender = Mender::new(state);
    let (mut said, mut notes, mut mended) = (Vec::new(), false, false);
    for found in found.iter().filter(|found| found.cure == Cure::Itself) {
        match &found.part {
            Some(part) if all || part.drift == Drift::Missing => {
                let end = mender.mend(part);
                mended |= end.is_ok();
                let (Ok(end) | Err(end)) = end;
                said.push(format!("{} {end}", found.who));
            }
            Some(_) => {}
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
    let picks = store.picks();
    let Some(facts) = facts(store, &picks) else { return "there is no home folder".into() };
    let (said, mended) = mend(store, &facts, &check(&facts), true);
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

struct Report(Vec<String>);

impl Report {
    fn say(&mut self, mark: &str, what: &str, text: &str) {
        self.0.push(format!("{mark:<6}{what:<21} {text}").trim_end().into());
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

fn known(report: &mut Report, account: &Account, how: &str) {
    let name = account.title();
    if !account.signed_in {
        report.say("out", &name, if account.hidden { "signed out, hidden" } else { "signed out" });
    } else if account.trouble.is_none() {
        let units = account.units.as_ref().map(|units| format!("{:.0} units", units.left));
        let plan = units.or(account.plan.clone()).unwrap_or("plan unknown".into());
        report.say("ok", &name, &format!("{plan}, {how}"));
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

fn ask(report: &mut Report, picks: &Picks) -> Vec<Account> {
    let (versions, read) = thread::scope(|scope| {
        let versions = Tool::ALL.map(|tool| (tool, scope.spawn(move || version(tool, &Shell::default()))));
        let asked: Vec<_> = homes(&picks.names)
            .into_iter()
            .map(|home| {
                scope.spawn(move || {
                    let start = Instant::now();
                    let hidden = picks.hidden.contains(&home.title());
                    (Account { hidden, ..home.read(&Shell::default()) }, start.elapsed().as_secs_f64())
                })
            })
            .collect();
        let versions = versions.map(|(tool, said)| (tool, said.join().unwrap_or_else(|_| Err("crashed".into()))));
        (versions, asked.into_iter().filter_map(|said| said.join().ok()).collect::<Vec<_>>())
    });
    for (tool, version) in versions {
        match (find(tool.name()), version) {
            (None, _) => report.say("-", tool.name(), "not installed"),
            (Some(_), Ok(version)) => report.say("ok", tool.name(), &version),
            (Some(_), Err(fault)) => report.say("you", tool.name(), &fault),
        }
    }
    for (account, took) in &read {
        known(report, account, &format!("read in {took:.1}s"));
    }
    read.into_iter().map(|(account, _)| account).collect()
}

pub fn doctor(store: &Store, live: bool) -> (String, bool) {
    let (start, picks) = (Instant::now(), store.picks());
    let mut report = Report(Vec::new());
    let zone = TimeZone::system().iana_name().unwrap_or("unknown timezone").to_owned();
    let font = if Font::here() == Font::Rich { "icons" } else { "plain text" };
    let place = format!("{} {}, {zone}, {font}", env::consts::OS, env::consts::ARCH);
    report.say("ok", &format!("cook {}", env!("CARGO_PKG_VERSION")), &place);
    let Some(mut facts) = facts(store, &picks) else { return ("there is no home folder".into(), false) };
    if live {
        let accounts = ask(&mut report, &picks);
        let (at, news) = (Timestamp::now(), News::default());
        facts.status = Some(Status { version: 1, at, news, runs: Vec::new(), accounts });
    } else {
        for tool in Tool::ALL {
            let there = find(tool.name()).is_some();
            report.say(if there { "ok" } else { "-" }, tool.name(), if there { "installed" } else { "not installed" });
        }
        let now = Timestamp::now();
        for account in facts.status.iter().flat_map(|status| &status.accounts) {
            known(&mut report, account, &format!("read {} ago", span(minutes(account.read_at, now))));
        }
    }
    let found = check(&facts);
    if !found.is_empty() {
        report.0.push(String::new());
    }
    for found in &found {
        report.say(mark(found.cure), &found.who, &found.says);
    }
    let count = |cures: &[Cure]| found.iter().filter(|found| cures.contains(&found.cure)).count();
    let end = match (count(&[Cure::Itself]), count(&[Cure::Agent, Cure::You])) {
        (0, 0) => "nothing to fix".into(),
        (0, rest) => format!("{rest} to look at"),
        (own, 0) => format!("{own} to fix; cook doctor --fix does it"),
        (own, rest) => format!("{own} to fix, cook doctor --fix does it; {rest} more to look at"),
    };
    let took = start.elapsed().as_millis();
    (format!("{}\n\n{end}, {took} ms", report.0.join("\n")), count(&[Cure::Itself, Cure::Agent, Cure::You]) == 0)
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
        let mut report = Report(Vec::new());
        report.say("you", "CLAUDE_CODE_USE_ANTHROPIC_AWS", "not your plan");
        assert_eq!(report.0, ["you   CLAUDE_CODE_USE_ANTHROPIC_AWS not your plan"]);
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
