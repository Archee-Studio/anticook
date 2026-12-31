use std::process::{Command, ExitCode};

use anticook::{
    doctor::doctor,
    login::{add, letter, sign_in},
    quota::{Account, Status, Tool},
    reader::Reader,
    screen::{End, View, font::Font, run},
    store::{Picks, Store},
    tools::{Home, Trouble, colab, homes},
};
use jiff::Timestamp;

const HELP: &str = "cook [-- WORDS FOR THE TOOL]
cook doctor
cook name claude|codex|agy|colab OLD NEW

Lists your Claude Code, Codex and Antigravity accounts and starts the one you pick.

doctor        check the tools, the accounts and what gets in their way
name          call an account something else in the list
--scene NAME  made-up accounts: rush, storm, last-call, closed, morning, smoke; F3 shows the next
--version     say which cook this is

COOK_FONT=rich or COOK_FONT=plain overrides what it finds out about your font.
COOK_THEME=light or COOK_THEME=dark overrides what your terminal says.";

#[derive(Default)]
struct Asked {
    scene: Option<String>,
    rest: Vec<String>,
}

fn asked() -> Option<Asked> {
    let mut asked = Asked::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--scene" => asked.scene = Some(args.next()?),
            "--" => asked.rest = args.by_ref().collect(),
            _ => return None,
        }
    }
    Some(asked)
}

fn main() -> ExitCode {
    if std::env::args().skip(1).take_while(|arg| arg != "--").any(|arg| arg == "--help" || arg == "-h") {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let words: Vec<String> = std::env::args().skip(1).collect();
    let store = Store::here();
    match words.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["--version" | "-V"] => {
            println!("cook {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        ["doctor"] => {
            let (report, fine) = doctor(&store.picks());
            println!("{report}");
            return if fine { ExitCode::SUCCESS } else { ExitCode::FAILURE };
        }
        ["name", tool, old, new] => return ended(name(&store, tool, old, new).map(|()| ExitCode::SUCCESS)),
        _ => {}
    }
    let Some(asked) = asked() else {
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
    if new.is_empty() || !new.chars().all(letter) {
        return Err("a name is made of small letters, digits and -".into());
    }
    let mut picks = store.picks();
    let named = |name: &str| homes(&picks.names).into_iter().any(|home| home.tool == tool && home.name == name);
    if !named(old) || named(new) {
        return Err(format!(
            "{} {}",
            tool.name(),
            if named(new) { format!("{new} is taken") } else { format!("{old} is not there") }
        ));
    }
    let key = |name: &str| format!("{} {name}", tool.name());
    let first =
        picks.names.iter().find(|(from, to)| from.starts_with(&key("")) && *to == old).map(|(from, _)| from.clone());
    let first = first.unwrap_or_else(|| key(old));
    if first == key(new) {
        picks.names.remove(&first)
    } else {
        picks.names.insert(first, new.into())
    };
    if picks.hidden.remove(&key(old)) {
        picks.hidden.insert(key(new));
    }
    if let Some((_, last)) = picks.last.as_mut().filter(|(known, name)| *known == tool && name == old) {
        *last = new.into();
    }
    if let Some(mut status) = store.status() {
        for account in status.accounts.iter_mut().filter(|account| account.tool == tool && account.name == old) {
            account.name = new.into();
        }
        store.keep_status(&status).map_err(told)?;
    }
    store.keep_picks(&picks).map_err(told)
}

fn open(store: &Store, asked: Asked) -> Result<ExitCode, String> {
    let mut picks = store.picks();
    if let Some(scene) = &asked.scene {
        let mut view = View::demo(scene)?;
        (view.mode, view.font) = (picks.mode, Font::here());
        run(&mut view, None).map_err(told)?;
        picks.mode = view.mode;
        keep(store, &picks, None);
        return Ok(ExitCode::SUCCESS);
    }
    let (mut said, mut tab) = (None, None);
    loop {
        let (mut reader, status) = Reader::start(store.status(), &picks);
        let mut view = View::new(status, picks.mode);
        (view.font, view.waiting, view.said) = (Font::here(), reader.left() > 0, said.take());
        view.filter = tab.take();
        view.sift();
        let end = run(&mut view, Some(&mut reader)).map_err(told)?;
        drop(reader);
        picks = Picks { mode: view.mode, last: picks.last, ..store.picks() };
        if let End::Open(account, ..) | End::Stop(account) = &end {
            for old in view.status.accounts.iter_mut().filter(|old| old.same(account)) {
                old.read_at = Timestamp::UNIX_EPOCH;
            }
            tab = Some(account.tool);
        }
        picks.hidden = view.status.accounts.iter().filter(|account| account.hidden).map(Account::title).collect();
        if let End::Start(account) = &end {
            picks.last = Some((account.tool, account.name.clone()));
        }
        keep(store, &picks, Some(&view.status));
        let home = match end {
            End::Quit => return Ok(ExitCode::SUCCESS),
            End::Start(account) => return begin(Home::of(&account).start(view.mode, &asked.rest).map_err(told)?),
            End::Login(account) => Ok(Home::of(&account)),
            End::New(tool, name) => add(tool, &name),
            End::Open(account, machine, gpu) => {
                said = Some(shell(&account, &machine, gpu).unwrap_or_else(|err| err.to_string()));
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

fn shell(account: &Account, machine: &str, gpu: Option<&str>) -> Result<String, Trouble> {
    let name = account.title();
    if !run_it(colab::open(&Home::of(account), machine, gpu)?)? {
        eprintln!("\nEnter goes back to cook");
        std::io::stdin().read_line(&mut String::new())?;
    }
    Ok(format!("back from {name}; a machine stays on until Delete stops it"))
}

fn stop(account: &Account) -> Result<String, Trouble> {
    let (name, home) = (account.title(), Home::of(account));
    let machines = account.units.as_ref().map_or(&[][..], |units| &units.machines);
    if machines.is_empty() {
        return Ok(format!("colab did not say what is on for {name}; stop it at colab.research.google.com"));
    }
    for machine in machines {
        if !run_it(colab::stop(&home, machine)?)? {
            return Ok(format!("{name} did not stop; look at colab.research.google.com"));
        }
    }
    Ok(format!("{name} is stopped"))
}

fn keep(store: &Store, picks: &Picks, status: Option<&Status>) {
    let kept = store.keep_picks(picks).and_then(|()| status.map_or(Ok(()), |status| store.keep_status(status)));
    if let Err(err) = kept {
        eprintln!("cook: could not remember your picks: {err}");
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
