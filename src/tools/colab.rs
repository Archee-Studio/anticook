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

const POW10: [f64; 16] = [
    1.0,
    10.0,
    100.0,
    1_000.0,
    10_000.0,
    100_000.0,
    1_000_000.0,
    10_000_000.0,
    100_000_000.0,
    1_000_000_000.0,
    10_000_000_000.0,
    100_000_000_000.0,
    1_000_000_000_000.0,
    10_000_000_000_000.0,
    100_000_000_000_000.0,
    1_000_000_000_000_000.0,
];

#[inline(always)]
fn trim_start_str(text: &str) -> &str {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b > b' ' && b < 0x80 {
            return &text[i..];
        }
        if b == b' ' || b == b'\t' {
            i += 1;
        } else if b >= 0x80 || (0x09..=0x0d).contains(&b) {
            return text[i..].trim_start();
        } else {
            break;
        }
    }
    &text[i..]
}

#[inline(always)]
fn trim_str(text: &str) -> &str {
    let text = trim_start_str(text);
    let bytes = text.as_bytes();
    let mut end = bytes.len();
    while end > 0 {
        let b = bytes[end - 1];
        if b > b' ' && b < 0x80 {
            return &text[..end];
        }
        if b == b' ' || b == b'\t' {
            end -= 1;
        } else if b >= 0x80 || (0x09..=0x0d).contains(&b) {
            return text[..end].trim_end();
        } else {
            break;
        }
    }
    &text[..end]
}

#[inline(always)]
fn split_once_bracket_space(text: &str) -> Option<(&str, &str)> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == b']' && bytes[i + 1] == b' ' {
            return Some((&text[..i], &text[i + 2..]));
        }
        i += 1;
    }
    None
}

#[inline(always)]
fn split_once_pipe(text: &str) -> Option<(&str, &str)> {
    let bytes = text.as_bytes();
    let mut i = 1;
    while i + 1 < bytes.len() {
        if bytes[i] == b'|' && bytes[i - 1] == b' ' && bytes[i + 1] == b' ' {
            return Some((&text[..i - 1], &text[i + 2..]));
        }
        i += 1;
    }
    None
}

#[inline(always)]
fn split_once_pipe_prefix<'a>(text: &'a str, after_pipe: &[u8]) -> Option<(&'a str, &'a str)> {
    let bytes = text.as_bytes();
    let need = after_pipe.len();
    let mut i = 1;
    while i + need < bytes.len() {
        if bytes[i] == b'|' && bytes[i - 1] == b' ' && &bytes[i + 1..i + 1 + need] == after_pipe {
            return Some((&text[..i - 1], &text[i + 1 + need..]));
        }
        i += 1;
    }
    None
}

#[inline(always)]
fn parse_pos_f64(bytes: &[u8]) -> Option<f64> {
    let mut i = 0;
    while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    let mut mantissa = 0u64;
    let mut digits = 0usize;
    let mut int_digits = 0usize;
    while i < bytes.len() {
        let d = bytes[i].wrapping_sub(b'0');
        if d >= 10 {
            break;
        }
        int_digits += 1;
        if digits > 0 || d != 0 {
            digits += 1;
            if digits > 15 {
                return None;
            }
            mantissa = mantissa * 10 + u64::from(d);
        }
        i += 1;
    }
    let mut frac_digits = 0usize;
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        while i < bytes.len() {
            let d = bytes[i].wrapping_sub(b'0');
            if d >= 10 {
                break;
            }
            frac_digits += 1;
            if digits > 0 || d != 0 {
                digits += 1;
                if digits > 15 {
                    return None;
                }
                mantissa = mantissa * 10 + u64::from(d);
            }
            i += 1;
        }
        if frac_digits == 0 || frac_digits >= POW10.len() {
            return None;
        }
    }
    if int_digits == 0 && frac_digits == 0 {
        return None;
    }
    if i < bytes.len() && bytes[i] != b' ' && bytes[i] != b'/' {
        return None;
    }
    Some((mantissa as f64) / POW10[frac_digits])
}

#[cold]
#[inline(never)]
fn missing_number(name: &str) -> Trouble {
    Trouble(format!("the answer has a new shape: no {name}"))
}

#[cold]
#[inline(never)]
fn parse_number_slow(rest: &str, name: &str) -> Result<f64, Trouble> {
    let rest = rest.trim();
    let end = rest.bytes().position(|b| b == b' ' || b == b'/').unwrap_or(rest.len());
    let token = &rest[..end];
    if let Ok(number) = token.parse::<f64>()
        && number.is_finite()
    {
        return Ok(number);
    }
    Err(missing_number(name))
}

#[inline(always)]
fn parse_number(found: Option<&str>, name: &str) -> Result<f64, Trouble> {
    let Some(rest) = found else {
        return Err(missing_number(name));
    };
    if let Some(number) = parse_pos_f64(rest.as_bytes()) {
        return Ok(number);
    }
    parse_number_slow(rest, name)
}

pub fn units(answer: &str) -> Result<Units, Trouble> {
    let mut left = None;
    let mut rate = None;
    let mut on = None;
    for raw in answer.split('\n') {
        let line = trim_start_str(raw.strip_suffix('\r').unwrap_or(raw));
        match line.as_bytes().first() {
            Some(b'C') if left.is_none() => {
                if let Some(rest) = line.strip_prefix("Current balance:") {
                    left = Some(rest);
                    if rate.is_some() && on.is_some() {
                        break;
                    }
                }
            }
            Some(b'U') if rate.is_none() => {
                if let Some(rest) = line.strip_prefix("Usage rate:") {
                    rate = Some(rest);
                    if left.is_some() && on.is_some() {
                        break;
                    }
                }
            }
            Some(b'A') if on.is_none() => {
                if let Some(rest) = line.strip_prefix("Active assignments:") {
                    on = Some(rest);
                    if left.is_some() && rate.is_some() {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    Ok(Units {
        left: parse_number(left, "Current balance:")?.max(0.0),
        rate: parse_number(rate, "Usage rate:")?.max(0.0),
        on: parse_number(on, "Active assignments:")?.max(0.0) as usize,
        machines: Vec::new(),
    })
}

pub fn machines(answer: &str) -> Vec<Machine> {
    let mut found = Vec::new();
    for raw in answer.split('\n') {
        let line = trim_start_str(raw.strip_suffix('\r').unwrap_or(raw));
        let Some(after) = line.strip_prefix('[') else { continue };
        let Some((name, rest)) = split_once_bracket_space(after) else { continue };
        let Some((id, rest)) = split_once_pipe(rest) else { continue };
        let kind_rest = if let Some(kind) = rest.strip_prefix("Hardware: ") {
            kind
        } else {
            let Some((_, kind)) = split_once_pipe_prefix(rest, b" Hardware: ") else { continue };
            kind
        };
        let kind = split_once_pipe(kind_rest).map_or(kind_rest, |(kind, _)| kind);
        if found.is_empty() {
            found.reserve_exact(2);
        }
        found.push(Machine {
            name: (name != "?").then(|| name.to_owned()),
            id: trim_str(id).to_owned(),
            kind: trim_str(kind).to_owned(),
            doing: None,
        });
    }
    found
}

pub fn doing(answer: &str, name: &str) -> Option<String> {
    let rest = answer.split('\n').find_map(|raw| {
        let line = trim_start_str(raw.strip_suffix('\r').unwrap_or(raw));
        line.strip_prefix('[')?.strip_prefix(name)?.strip_prefix("] ")
    })?;
    let (_, status) = split_once_pipe_prefix(rest, b" Status: ")?;
    let said = trim_str(split_once_pipe(status).map_or(status, |(part, _)| part));
    match said.strip_prefix("BUSY (").and_then(|said| said.strip_suffix(')')) {
        Some(work) => Some(work.split_once('(').map_or(work, |(_, file)| file.trim_end_matches(')')).to_owned()),
        None => (said == "IDLE").then(String::new),
    }
}

pub fn email(answer: &str) -> Option<String> {
    let rest = answer.split('\n').find_map(|raw| {
        let line = trim_start_str(raw.strip_suffix('\r').unwrap_or(raw));
        (line.as_bytes().first() == Some(&b'E')).then(|| line.strip_prefix("Email:")).flatten()
    })?;
    let email = trim_str(rest);
    email.as_bytes().contains(&b'@').then(|| email.to_owned())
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
