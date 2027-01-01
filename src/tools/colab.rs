use std::{path::Path, process::Command};

use jiff::Timestamp;

use super::{
    Home, Trouble, blame,
    manual::{App, Manual},
};
use crate::{
    quota::{Account, Machine, Quota, Units},
    shell::{Shell, find},
};

pub const GCLOUD: &str = "gcloud";
pub const SITE: &str = "colab.research.google.com";
const LOGIN: &str = "application_default_credentials.json";
pub const MANUAL: Manual = Manual {
    name: "colab",
    title: "colab",
    main: ".config/colab-cli",
    folder: ".colab-",
    place: None,
    fresh: "{}\n",
    signs: &["sessions.json"],
    used: &[LOGIN],
    login: &["usage"],
    auto: &[],
    yolo: &[],
    logins: &[LOGIN],
    private: &[],
    chats: None,
    local: &[],
    over: &[
        ("GOOGLE_APPLICATION_CREDENTIALS", "your main Colab account may be another login"),
        ("CLOUDSDK_CONFIG", "your main Colab account may be another login"),
    ],
    app: App { mac: &[], windows: &[], program: None, open: &[], takes: &[] },
    words: &[
        "--auth",
        "--config",
        "Active assignments:",
        "Current balance:",
        "Email:",
        "Usage rate:",
        "Hardware: ",
        "Status: ",
        "session_created",
        "session_terminated",
        "T4",
        "L4",
        "A100",
        "G4",
        "H100",
    ],
};

const OUT: [&str; 2] = ["authorize colab-cli", "No valid default credentials"];
const SCOPES: &str = concat!(
    "--scopes=openid,https://www.googleapis.com/auth/cloud-platform,",
    "https://www.googleapis.com/auth/userinfo.email,https://www.googleapis.com/auth/colaboratory",
);

pub fn units(answer: &str) -> Result<Units, Trouble> {
    let number = |name: &str| {
        let rest = answer.lines().find_map(|line| line.trim().strip_prefix(name));
        rest.and_then(|rest| rest.trim().split([' ', '/']).next()?.parse::<f64>().ok())
            .filter(|number| number.is_finite())
            .ok_or_else(|| Trouble(format!("the answer has a new shape: no {name}")))
    };
    Ok(Units {
        left: number("Current balance:")?.max(0.0),
        rate: number("Usage rate:")?.max(0.0),
        on: number("Active assignments:")?.max(0.0) as usize,
        machines: Vec::new(),
    })
}

pub fn machines(answer: &str) -> Vec<Machine> {
    let machine = |line: &str| {
        let (name, rest) = line.trim().strip_prefix('[')?.split_once("] ")?;
        let mut parts = rest.split(" | ");
        let id = parts.next()?.trim().to_owned();
        let kind = parts.find_map(|part| part.strip_prefix("Hardware: "))?.trim().to_owned();
        Some(Machine { name: (name != "?").then(|| name.to_owned()), id, kind, doing: None })
    };
    answer.lines().filter_map(machine).collect()
}

pub fn doing(answer: &str, name: &str) -> Option<String> {
    let line = answer.lines().find(|line| line.trim().starts_with(&format!("[{name}] ")))?;
    let said = line.split(" | ").find_map(|part| part.strip_prefix("Status: "))?.trim();
    match said.strip_prefix("BUSY (").and_then(|said| said.strip_suffix(')')) {
        Some(work) => Some(work.split_once('(').map_or(work, |(_, file)| file.trim_end_matches(')')).to_owned()),
        None => (said == "IDLE").then(String::new),
    }
}

pub fn email(answer: &str) -> Option<String> {
    let email = answer.lines().find_map(|line| line.trim().strip_prefix("Email:"))?.trim();
    email.contains('@').then(|| email.to_owned())
}

pub fn build(home: &Home, program: &str) -> Result<Command, Trouble> {
    let found = find(program).ok_or_else(|| Trouble(format!("{program} is not installed")))?;
    Ok(apart(home, program, Command::new(found)))
}

fn apart(home: &Home, program: &str, mut command: Command) -> Command {
    if let Some(path) = &home.path {
        command.env("CLOUDSDK_CONFIG", path).env("NO_GCE_CHECK", "true").env_remove("GOOGLE_APPLICATION_CREDENTIALS");
        if program == "colab" {
            command.args(["--auth", "adc", "--config"]).arg(path.join("sessions.json"));
        }
    }
    command
}

pub fn login(home: &Home) -> Result<Command, Trouble> {
    let mut command = build(home, if home.path.is_some() { GCLOUD } else { "colab" })?;
    if home.path.is_some() {
        command.args(["auth", "application-default", "login", SCOPES]);
        command.env("CLOUDSDK_CORE_DISABLE_FILE_LOGGING", "1");
    } else {
        command.args(MANUAL.login);
    }
    Ok(command)
}

pub fn stop(home: &Home, machine: &Machine) -> Result<Command, Trouble> {
    let mut command = build(home, "colab")?;
    command.args(["stop", "-s", machine.name.as_ref().unwrap_or(&machine.id)]);
    Ok(command)
}

pub fn read(home: &Home, shell: &Shell, account: &mut Account) -> Result<Quota, Trouble> {
    if home.path.as_ref().is_some_and(|path| !path.join(LOGIN).is_file()) {
        account.signed_in = false;
        return Ok(Quota::default());
    }
    let ask = |word: &str| -> Result<_, Trouble> { Ok(shell.ask(home.command()?.arg(word), "", 0)?) };
    let said = ask("usage")?;
    if OUT.iter().any(|word| said.out.contains(word) || said.err.contains(word)) {
        account.signed_in = false;
        return Ok(Quota::default());
    }
    let mut found = units(&said.out).map_err(|trouble| blame(&said, trouble))?;
    if found.on > 0 {
        found.machines = machines(&ask("sessions")?.out);
        let said = ask("status").map(|said| said.out).unwrap_or_default();
        for machine in &mut found.machines {
            machine.doing = machine.name.as_ref().and_then(|name| doing(&said, name));
        }
    }
    account.units = Some(found);
    account.email = match &home.known {
        Some((email, _)) => Some(email.clone()),
        None => email(&ask("whoami")?.out),
    };
    Ok(Quota::default())
}

fn called(script: Option<&String>) -> String {
    let stem = script.and_then(|path| Path::new(path).file_stem()?.to_str()).unwrap_or("lab");
    let clean: String = stem.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).take(12).collect();
    let part = Timestamp::now().as_nanosecond() / 1000 % 0x10000;
    format!("{}-{part:04x}", clean.trim_matches('-').to_lowercase()).trim_start_matches('-').to_owned()
}

pub fn on(words: &[String], gpu: &str) -> (Vec<String>, Option<String>) {
    let mut words = words.to_vec();
    let own = words.iter().take_while(|word| !word.ends_with(".py")).count();
    let said = |flags: &[&str]| words[..own].iter().any(|word| flags.iter().any(|flag| word.starts_with(flag)));
    if !matches!(words.first().map(String::as_str), Some("run" | "new")) || said(&["--help", "-h"]) {
        return (words, None);
    }
    let value = |long: &str, short: Option<&str>| {
        words[..own].iter().enumerate().find_map(|(at, word)| {
            if word == long || Some(word.as_str()) == short {
                return words.get(at + 1).cloned();
            }
            let tail = word.strip_prefix(long).and_then(|tail| tail.strip_prefix('='));
            tail.or_else(|| word.strip_prefix(short?)).map(str::to_owned)
        })
    };
    let picks = !said(&["--gpu", "--tpu"]);
    let named = value("--session", Some("-s"));
    let name = named.clone().unwrap_or_else(|| called(words.get(own)));
    if named.is_none() {
        words.splice(1..1, ["-s".into(), name.clone()]);
    }
    if picks {
        words.splice(1..1, ["--gpu".into(), gpu.into()]);
    }
    (words, Some(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colab_text_becomes_units() {
        let read = units(include_str!("../../answers/colab-0.8.1.txt"));
        assert_eq!(read, Ok(Units { left: 1840.25, rate: 11.77, on: 2, machines: Vec::new() }));
        assert!(units("Current balance: plenty").is_err() && units("").is_err());
    }

    #[test]
    fn a_status_says_what_a_machine_is_doing() {
        let said = include_str!("../../answers/colab-0.8.1-status.txt");
        assert_eq!(doing(said, "cook").as_deref(), Some("train.py"));
        assert_eq!(doing(said, "left").as_deref(), Some(""));
        assert_eq!(doing(said, "other"), None);
        assert_eq!(doing("[x] y | Status: BUSY (repl)", "x").as_deref(), Some("repl"));
    }

    #[test]
    fn an_added_account_never_reaches_the_first_login() {
        let home = |path: Option<&str>| Home {
            tool: crate::quota::Tool::Colab,
            name: "x".into(),
            path: path.map(Into::into),
            known: None,
        };
        let first = apart(&home(None), "colab", Command::new("colab"));
        assert!(first.get_args().next().is_none() && first.get_envs().next().is_none());
        let added = apart(&home(Some("/x")), "colab", Command::new("colab"));
        assert_eq!(added.get_args().take(3).collect::<Vec<_>>(), ["--auth", "adc", "--config"]);
        let login = apart(&home(Some("/x")), "gcloud", Command::new("gcloud"));
        for command in [added, login] {
            let set: Vec<_> = command.get_envs().collect();
            assert!(set.contains(&("CLOUDSDK_CONFIG".as_ref(), Some("/x".as_ref()))));
            assert!(set.contains(&("GOOGLE_APPLICATION_CREDENTIALS".as_ref(), None)));
        }
    }

    #[test]
    fn a_machine_started_elsewhere_has_no_name() {
        let found = machines(include_str!("../../answers/colab-0.8.1-sessions.txt"));
        let seen: Vec<_> = found.iter().map(|one| (one.name.as_deref(), one.kind.as_str(), one.id.as_str())).collect();
        assert_eq!(seen, [(Some("cook"), "A100", "gpu-a100-s-made-up"), (None, "CPU", "m-s-made-up")]);
        assert!(machines("[colab] No active sessions found on server.").is_empty());
    }

    #[test]
    fn an_email_is_found_in_its_own_line() {
        assert_eq!(email("Auth provider: adc\nEmail:         chef@example.com\n"), Some("chef@example.com".into()));
        assert_eq!(email("Email: <none>"), None);
    }

    #[test]
    fn the_picked_gpu_and_a_name_go_in_unless_the_agent_said_them() {
        let said = |line: &str| {
            let words: Vec<String> = line.split(' ').map(str::to_owned).collect();
            let (words, name) = on(&words, "L4");
            (words.join(" "), name)
        };
        let (line, name) = said("run My_Train.py --gpu 1");
        let name = name.unwrap_or_default();
        assert!(name.starts_with("my-train-") && name.len() == 13, "{name}");
        assert_eq!(line, format!("run --gpu L4 -s {name} My_Train.py --gpu 1"));
        assert!(said("new").1.is_some_and(|name| name.starts_with("lab-")));
        assert_eq!(said("new -s work"), ("new --gpu L4 -s work".into(), Some("work".into())));
        for kept in ["run --gpu=T4 --session=work train.py", "new -s work --tpu V6E1", "new --tpu V6E1 -swork"] {
            assert_eq!(said(kept), (kept.into(), Some("work".into())));
        }
    }
}
