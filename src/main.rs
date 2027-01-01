use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    process::{Command, ExitCode},
};

use anticook::{
    burn::rank,
    daily, doctor,
    login::{add, allowed, sign_in},
    quota::{Account, Status, Tool},
    reader::{Ask, Found, Reader},
    report::report,
    runs::Start,
    screen::{End, Keep, View, font::Font, run},
    shell::find,
    store::{Picks, Store},
    tools::{Home, Trouble, app, colab, homes},
};
use jiff::Timestamp;

const HELP: &str = "cook [-- WORDS FOR THE TOOL]
cook status --json
cook colab WORDS FOR THE COLAB CLI
cook doctor [--fix | --undo | --live]
cook daily on|off
cook name claude|codex|agy|colab OLD NEW

Lists your Claude Code, Codex and Antigravity accounts and starts the one you pick.

In the list Enter opens the tool, Shift+Enter its app, a letter searches,
Shift+Tab turns auto and yolo, Ctrl+R renames, Delete hides, Ctrl+L renews a login.

status --json every account, for a program or an agent to read
colab         run the Colab CLI on the account and the GPU you picked
doctor        find what gets in the way; --fix mends links, --undo takes it back, --live asks every tool
daily         ask every account once a day, without a prompt, so its tool can renew the login
name          call an account something else in the list
--scene NAME  made-up accounts: rush, storm, last-call, closed, morning, smoke; F3 shows the next
--skill       the page that teaches an agent to use cook
--version     say which cook this is

COOK_FONT=rich or COOK_FONT=plain overrides what it finds out about your font.";

#[derive(Default)]
struct Asked {
    scene: Option<String>,
    rest: Vec<String>,
}

fn asked(words: Vec<String>) -> Option<Asked> {
    let mut asked = Asked::default();
    let mut words = words.into_iter();
    while let Some(word) = words.next() {
        match word.as_str() {
            "--scene" => asked.scene = Some(words.next()?),
            "--" => asked.rest = words.by_ref().collect(),
            _ => return None,
        }
    }
    Some(asked)
}

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    if words.iter().take_while(|word| *word != "--" && *word != "colab").any(|word| word == "--help" || word == "-h") {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let store = Store::here();
    match words.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["--version" | "-V"] => {
            println!("cook {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        ["doctor", "--fix"] => {
            println!("{}", doctor::fix(&store));
            return ExitCode::SUCCESS;
        }
        ["doctor", "--undo"] => {
            return ended(doctor::undo(&store).map(|said| {
                println!("{said}");
                ExitCode::SUCCESS
            }));
        }
        ["doctor", ref live @ ..] if live.is_empty() || live == ["--live"] => {
            let (report, fine) = doctor::doctor(&store, !live.is_empty());
            println!("{report}");
            return if fine { ExitCode::SUCCESS } else { ExitCode::FAILURE };
        }
        ["--skill"] => {
            print!("{}", include_str!("skill.md"));
            return ExitCode::SUCCESS;
        }
        ["status", "--json"] => return ended(status(&store)),
        ["colab", ..] => return ended(lab(&store, &words[1..])),
        ["daily", way @ ("on" | "off")] => return ended(daily::set(way == "on").map(|()| ExitCode::SUCCESS)),
        ["name", tool, old, new] => return ended(name(&store, tool, old, new).map(|()| ExitCode::SUCCESS)),
        _ => {}
    }
    let Some(asked) = asked(words) else {
        eprintln!("{HELP}");
        return ExitCode::from(2);
    };
    ended(open(&store, asked))
}

fn ended(end: Result<ExitCode, String>) -> ExitCode {
    end.unwrap_or_else(|err| {
        eprintln!("cook: {err}");
        ExitCode::FAILURE
    })
}

fn name(store: &Store, tool: &str, old: &str, new: &str) -> Result<(), String> {
    let tool =
        Tool::ALL.into_iter().find(|known| known.name() == tool).ok_or("the tools are claude, codex, agy and colab")?;
    allowed(new).map_err(told)?;
    let mut picks = store.picks();
    let old_key = format!("{} {old}", tool.name());
    let new_key = format!("{} {new}", tool.name());
    let current = homes(&picks.names);
    if current.iter().any(|home| home.tool == tool && home.name == new) {
        return Err(format!("{new_key} is taken"));
    }
    let home = current
        .into_iter()
        .find(|home| home.tool == tool && home.name == old)
        .ok_or_else(|| format!("{old_key} is not there"))?;
    let own = homes(&BTreeMap::new()).into_iter().find(|own| own.tool == tool && own.path == home.path);
    let first = own.map_or_else(|| old_key.clone(), |own| own.title());
    if first == new_key {
        picks.names.remove(&first);
    } else {
        picks.names.insert(first, new.into());
    }
    if picks.hidden.remove(&old_key) {
        picks.hidden.insert(new_key);
    }
    if let Some((_, last)) = picks.last.as_mut().filter(|(known, name)| *known == tool && name == old) {
        *last = new.into();
    }
    if tool == Tool::Colab && picks.colab == old {
        picks.colab = new.into();
    }
    if let Some(mut status) = store.status() {
        for account in status.accounts.iter_mut().filter(|account| account.tool == tool && account.name == old) {
            account.name = new.into();
        }
        store.keep_status(&status).map_err(told)?;
    }
    store.keep_picks(&picks).map_err(told)
}

fn forget(status: &mut Status, tool: Tool, name: &str) {
    for old in status.accounts.iter_mut().filter(|old| old.tool == tool && old.name == name) {
        old.read_at = Timestamp::UNIX_EPOCH;
    }
}

fn status(store: &Store) -> Result<ExitCode, String> {
    let picks = store.picks();
    let (mut reader, mut status) = Reader::start(store.status(), &picks, None, Ask::Old);
    let mut updated = false;
    while reader.left() > 0 {
        updated = true;
        for found in reader.wait() {
            match found {
                Found::News(news) if news.offline => {
                    (status.news.offline, status.news.odds) = (true, Vec::new());
                }
                Found::News(news) => status.news = news,
                Found::Runs(runs) => status.runs = runs,
                Found::Account(new) => {
                    let Some(old) = status.accounts.iter_mut().find(|old| old.same(&new)) else { continue };
                    let (last, hidden) = (old.last, old.hidden);
                    let kept = !old.quota.pools.is_empty() || (old.units.is_some() && new.units.is_none());
                    if new.trouble.is_some() && kept {
                        (old.reading, old.trouble) = (false, new.trouble);
                    } else {
                        *old = *new;
                    }
                    (old.last, old.hidden) = (last, hidden);
                }
            }
        }
    }
    if updated {
        status.at = Timestamp::now();
    }
    let all = rank(&status);
    if let Err(err) = store.keep_status(&status) {
        eprintln!("cook: could not remember what it read: {err}");
    }
    println!("{}", report(&all, (&picks.colab, &picks.gpu), status.at));
    Ok(ExitCode::SUCCESS)
}

fn lab(store: &Store, words: &[String]) -> Result<ExitCode, String> {
    let picks = store.picks();
    let home = homes(&picks.names).into_iter().find(|home| home.tool == Tool::Colab && home.name == picks.colab);
    let Some(home) = home else {
        let gone = format!("there is no colab {}; pick an account on the colab tab of cook", picks.colab);
        return Err(if find(Tool::Colab.name()).is_some() { gone } else { "colab is not installed".into() });
    };
    let (words, name) = colab::on(words, &picks.gpu);
    if let Some(name) = name {
        store.note_start(&Start { at: Timestamp::now(), name, home: home.path.clone() }).map_err(told)?;
    }
    if let Some(mut status) = store.status() {
        forget(&mut status, home.tool, &home.name);
        store.keep_status(&status).map_err(told)?;
    }
    begin(home.start(picks.mode, &words).map_err(told)?)
}

fn open(store: &Store, asked: Asked) -> Result<ExitCode, String> {
    let mut picks = store.picks();
    if let Some(scene) = &asked.scene {
        let mut view = View::demo(scene)?;
        (view.mode, view.font) = (picks.mode, Font::here());
        run(&mut view, None, &|_| ()).map_err(told)?;
        return Ok(ExitCode::SUCCESS);
    }
    let (mut said, mut tab, mut at) = (None, None, None);
    loop {
        let (mut reader, status) = Reader::start(store.status(), &picks, Some(store), Ask::Old);
        let mut view = View::new(status, picks.mode);
        (view.font, view.said) = (Font::here(), said.take());
        view.picked.clone_from(&picks.colab);
        view.gpu.clone_from(&picks.gpu);
        view.rates.clone_from(&picks.rates);
        view.filter = tab.take();
        view.apps = view.tools().into_iter().filter(|tool| app::there(*tool)).collect();
        view.sift();
        if let Some(at) = at.take() {
            view.choose(&at);
        }
        let end = run(&mut view, Some(&mut reader), &|what| match what {
            Keep::Colab(name, gpu) => {
                kept(store.change(|picks| (picks.colab, picks.gpu) = (name.into(), gpu.into())).map(drop));
            }
            Keep::Status(status) => drop(store.keep_status(status)),
        })
        .map_err(told)?;
        drop(reader);
        if let End::Stop(account) = &end {
            forget(&mut view.status, account.tool, &account.name);
        }
        tab = view.filter;
        at = view.chosen().map(|dish| dish.account.clone());
        let (before, turned) = (picks.hidden.clone(), view.mode != picks.mode);
        let edit = |picks: &mut Picks| {
            if turned {
                picks.mode = view.mode;
            }
            picks.rates.extend(view.rates.clone());
            hide(&mut picks.hidden, &before, &view.status.accounts);
            if let End::Start(account) | End::App(account) = &end {
                picks.last = Some((account.tool, account.name.clone()));
            }
        };
        let saved = store.change(edit).map(|new| picks = new);
        if saved.is_err() {
            edit(&mut picks);
        }
        kept(saved.and_then(|()| store.keep_status(&view.status)));
        let home = match end {
            End::Quit => return Ok(ExitCode::SUCCESS),
            End::Start(account) => return begin(Home::of(&account).start(view.mode, &asked.rest).map_err(told)?),
            End::Login(account) => Ok(Home::of(&account)),
            End::New(tool, name) => add(tool, &name),
            End::Name(account, new) => {
                let named = name(store, account.tool.name(), &account.name, &new);
                said = Some(named.map_or_else(|err| err, |()| format!("{} is now called {new}", account.title())));
                picks = store.picks();
                at = Some(Account { name: new, ..account });
                continue;
            }
            End::App(account) => {
                let home = Home::of(&account);
                said = Some(match app::start(&home, &asked.rest).and_then(run_it) {
                    Ok(true) => app::note(&home).into(),
                    Ok(false) => format!("the app of {} ended with an error", home.title()),
                    Err(err) => err.to_string(),
                });
                continue;
            }
            End::Stop(account) => {
                said = Some(stop(&account).unwrap_or_else(|err| err.to_string()));
                continue;
            }
        };
        said = Some(home.and_then(|home| sign_in(&home, run_it)).unwrap_or_else(|err| err.to_string()));
    }
}

fn run_it(mut command: Command) -> Result<bool, Trouble> {
    Ok(command.status()?.success())
}

fn stop(account: &Account) -> Result<String, Trouble> {
    let (name, home) = (account.title(), Home::of(account));
    let machines = account.units.as_ref().map_or(&[][..], |units| &units.machines);
    if machines.is_empty() {
        return Ok(format!("colab did not say what is on for {name}; stop it at {}", colab::SITE));
    }
    for machine in machines {
        if !run_it(colab::stop(&home, machine)?)? {
            return Ok(format!("{name} did not stop; look at {}", colab::SITE));
        }
    }
    Ok(format!("{name} is stopped"))
}

fn kept(end: std::io::Result<()>) {
    if let Err(err) = end {
        eprintln!("cook: could not remember your picks: {err}");
    }
}

fn hide(kept: &mut BTreeSet<String>, before: &BTreeSet<String>, seen: &[Account]) {
    if before.is_empty() {
        for account in seen.iter().filter(|account| account.hidden) {
            kept.insert(account.title());
        }
        return;
    }
    let mut tools = [false; Tool::ALL.len()];
    let mut present = HashSet::with_capacity(seen.len());
    for account in seen {
        if let Some(at) = Tool::ALL.iter().position(|known| *known == account.tool) {
            tools[at] = true;
        }
        present.insert((account.tool.name(), account.name.as_str()));
    }
    for title in before {
        if let Some((tool, name)) = title.split_once(' ')
            && let Some(at) = Tool::ALL.iter().position(|known| known.name() == tool)
            && tools[at]
            && !present.contains(&(tool, name))
        {
            kept.remove(title);
        }
    }
    let before_pairs: HashSet<(&str, &str)> = before.iter().filter_map(|title| title.split_once(' ')).collect();
    for account in seen {
        if account.hidden != before_pairs.contains(&(account.tool.name(), account.name.as_str())) {
            let title = account.title();
            if account.hidden {
                kept.insert(title);
            } else {
                kept.remove(&title);
            }
        }
    }
}

fn told(err: impl std::fmt::Display) -> String {
    err.to_string()
}

#[cfg(unix)]
fn begin(mut command: Command) -> Result<ExitCode, String> {
    use std::os::unix::process::CommandExt;
    Err(command.exec().to_string())
}

#[cfg(not(unix))]
fn begin(mut command: Command) -> Result<ExitCode, String> {
    let code = command.status().map_err(told)?.code().unwrap_or(1);
    Ok(ExitCode::from(u8::try_from(code).unwrap_or(1)))
}

#[cfg(all(test, unix))]
mod tests {
    use std::{env, fs, io, os::unix::fs::PermissionsExt, path::PathBuf};

    use super::*;

    fn den(test: &str) -> io::Result<Option<PathBuf>> {
        if env::var_os("COOK_DEN").is_some() {
            return Ok(env::home_dir());
        }
        let base = env::temp_dir().join(format!("cook-main-{test}-{}", std::process::id()));
        for tool in Tool::ALL {
            let program = base.join("bin").join(tool.name());
            fs::create_dir_all(base.join("bin"))?;
            fs::write(&program, "#!/bin/sh\n")?;
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
        }
        let said = Command::new(env::current_exe()?)
            .args([&format!("tests::{test}"), "--exact", "--nocapture"])
            .env_clear()
            .envs([("HOME", &base), ("XDG_STATE_HOME", &base.join("state")), ("PATH", &base.join("bin"))])
            .env("COOK_DEN", "1")
            .output()?;
        fs::remove_dir_all(base)?;
        assert!(said.status.success(), "{}", String::from_utf8_lossy(&said.stderr));
        Ok(None)
    }

    fn codex(base: &std::path::Path, name: &str) -> io::Result<PathBuf> {
        let path = base.join(format!(".codex-{name}"));
        fs::create_dir_all(&path)?;
        fs::write(path.join("config.toml"), "")?;
        Ok(path)
    }

    fn called(store: &Store, path: &std::path::Path) -> Option<String> {
        homes(&store.picks().names).into_iter().find(|home| home.path.as_deref() == Some(path)).map(|home| home.name)
    }

    #[test]
    fn a_new_name_reaches_the_account_you_see() -> io::Result<()> {
        let Some(base) = den("a_new_name_reaches_the_account_you_see")? else { return Ok(()) };
        let store = Store::here();
        let work = codex(&base, "work")?;
        let names = [("codex gone".to_owned(), "work".to_owned())].into();
        store.keep_picks(&Picks { names, ..Picks::default() })?;
        for odd in ["", "-x", "A", "a b", "é", "../x"] {
            assert!(name(&store, "codex", "work", odd).is_err(), "{odd}");
        }
        assert_eq!(name(&store, "codex", "work", "client"), Ok(()));
        assert_eq!(called(&store, &work).as_deref(), Some("client"));
        Ok(())
    }

    #[test]
    fn an_account_whose_folder_is_called_main_can_be_renamed() -> io::Result<()> {
        let Some(base) = den("an_account_whose_folder_is_called_main_can_be_renamed")? else { return Ok(()) };
        let store = Store::here();
        let other = codex(&base, "main")?;
        assert_eq!(called(&store, &other).as_deref(), Some("main-2"));
        assert_eq!(name(&store, "codex", "main-2", "client"), Ok(()));
        assert_eq!(called(&store, &other).as_deref(), Some("client"));
        assert_eq!(homes(&store.picks().names)[1].name, "main");
        store.tidy(&base)?;
        assert_eq!(called(&store, &other).as_deref(), Some("client"));
        assert_eq!(name(&store, "codex", "main", "own"), Ok(()));
        assert_eq!(called(&store, &other).as_deref(), Some("client"));
        Ok(())
    }

    #[test]
    fn a_status_for_an_agent_leaves_the_picks_alone() -> io::Result<()> {
        let Some(base) = den("a_status_for_an_agent_leaves_the_picks_alone")? else { return Ok(()) };
        let file = base.join("state/anticook/picks.json");
        fs::create_dir_all(base.join("state/anticook"))?;
        fs::write(&file, r#"{"names":{"codex work":"client"},"mode":"later"}"#)?;
        let before = fs::read(&file)?;
        assert!(status(&Store::here()).is_ok());
        assert_eq!(fs::read(&file)?, before);
        Ok(())
    }

    #[test]
    fn an_account_of_a_tool_that_is_missing_today_stays_hidden() {
        let kept = ["codex work", "claude old", "claude spare"].map(str::to_owned).into();
        let account = |name: &str, hidden: bool| Account {
            hidden,
            ..Account::blank(Tool::Claude, name.into(), Some(format!("/x/.claude-{name}").into()))
        };
        let seen = [account("spare", false), account("work", true)];
        let before: BTreeSet<String> = kept;
        let mut now = before.clone();
        hide(&mut now, &before, &seen);
        assert_eq!(now, ["claude work", "codex work"].map(str::to_owned).into());
    }

    #[test]
    fn two_open_cooks_keep_what_the_other_one_hid() {
        let seen = |hidden: &str| {
            ["spare", "work"].map(|name| Account {
                hidden: name == hidden,
                ..Account::blank(Tool::Claude, name.into(), Some(format!("/x/.claude-{name}").into()))
            })
        };
        let (before, mut kept) = (BTreeSet::new(), BTreeSet::new());
        hide(&mut kept, &before, &seen("spare"));
        hide(&mut kept, &before, &seen("work"));
        assert_eq!(kept, ["claude spare", "claude work"].map(str::to_owned).into());
    }
}
