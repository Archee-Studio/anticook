use std::{collections::HashMap, env, path::Path, thread, time::Instant};

use jiff::tz::TimeZone;

use crate::{
    quota::{Account, Tool},
    screen::font::Font,
    shell::{Shell, find},
    store::Picks,
    tools::colab,
    tools::{Home, homes},
};

const SET: [(&str, &str); 13] = [
    ("ANTHROPIC_API_KEY", "Claude Code bills this key, not your plan"),
    ("ANTHROPIC_AUTH_TOKEN", "Claude Code uses this token, not your account"),
    ("CLAUDE_CODE_OAUTH_TOKEN", "every Claude account becomes this one"),
    ("ANTHROPIC_BASE_URL", "Claude Code talks to another server"),
    ("CLAUDE_CODE_USE_BEDROCK", "Claude Code uses Bedrock, not your plan"),
    ("CLAUDE_CODE_USE_VERTEX", "Claude Code uses Vertex, not your plan"),
    ("OPENAI_API_KEY", "Codex may use this key, not your plan"),
    ("CODEX_API_KEY", "Codex bills this key, not your plan"),
    ("CODEX_ACCESS_TOKEN", "every Codex account becomes this one"),
    ("GEMINI_API_KEY", "Antigravity may use this key, not your plan"),
    ("GOOGLE_API_KEY", "Antigravity may use this key, not your plan"),
    ("GEMINI_HOME", "Antigravity looks for its folder elsewhere"),
    ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "your main agy account can't find its login in the keychain"),
];

struct Report {
    lines: Vec<String>,
    faults: usize,
}

impl Report {
    fn say(&mut self, mark: &str, what: &str, text: &str) {
        self.lines.push(format!("{mark:<5}{what:<22}{text}").trim_end().into());
    }

    fn fault(&mut self, what: &str, text: &str) {
        self.faults += 1;
        self.say("fix", what, text);
    }
}

fn short(path: &Path) -> String {
    let inside = env::home_dir().and_then(|home| path.strip_prefix(home).ok().map(Path::to_owned));
    inside.map_or_else(|| path.display().to_string(), |tail| format!("~/{}", tail.display()))
}

fn version(tool: Tool, shell: &Shell) -> Result<String, String> {
    let home = Home { tool, name: "main".into(), path: None, known: None };
    let ask =
        || shell.ask(home.command().ok()?.arg(if tool == Tool::Colab { "version" } else { "--version" }), "", 0).ok();
    let said = ask().ok_or("does not start")?;
    let number = |word: &&str| word.starts_with(|first: char| first.is_ascii_digit()) && word.contains('.');
    said.out.split_whitespace().find(number).map(str::to_owned).ok_or_else(|| "does not say its version".into())
}

fn accounts(report: &mut Report, read: &[(Account, u128)], picks: &Picks) {
    let mut people: HashMap<(&str, &str), String> = HashMap::new();
    for (account, took) in read {
        let name = account.title();
        if !account.signed_in {
            let hidden = if picks.hidden.contains(&name) { ", hidden" } else { "" };
            report.say("out", &name, &format!("signed out{hidden}"));
            continue;
        }
        match &account.trouble {
            Some(trouble) => report.fault(&name, trouble),
            None => {
                let units = account.units.as_ref().map(|units| format!("{:.0} units", units.left));
                let plan = units.or(account.plan.clone()).unwrap_or("plan unknown".into());
                report.say("ok", &name, &format!("{plan}, read in {:.1}s", *took as f64 / 1000.0));
            }
        }
        if let Some(email) = &account.email
            && let Some(other) = people.insert((account.tool.name(), email), name.clone())
        {
            report.say("note", &name, &format!("has the same email as {other}, so it may be the same quota"));
        }
    }
}

pub fn doctor(picks: &Picks) -> (String, bool) {
    let shell = Shell::default();
    let mut report = Report { lines: Vec::new(), faults: 0 };
    let zone = TimeZone::system().iana_name().unwrap_or("unknown timezone").to_owned();
    let font = if Font::here() == Font::Rich { "icons" } else { "plain text" };
    let place = format!("{} {}, {zone}, {font}", env::consts::OS, env::consts::ARCH);
    report.say("ok", &format!("cook {}", env!("CARGO_PKG_VERSION")), &place);
    let (versions, read) = thread::scope(|scope| {
        let versions = Tool::ALL.map(|tool| (tool, scope.spawn(move || version(tool, &Shell::default()))));
        let homes: Vec<_> = homes(&picks.names).into_iter().map(|home| (home, shell.clone())).collect();
        let asked: Vec<_> = homes
            .into_iter()
            .map(|(home, shell)| {
                scope.spawn(move || {
                    let start = Instant::now();
                    (home.read(&shell), start.elapsed().as_millis())
                })
            })
            .collect();
        let versions = versions.map(|(tool, said)| (tool, said.join().unwrap_or_else(|_| Err("crashed".into()))));
        (versions, asked.into_iter().filter_map(|said| said.join().ok()).collect::<Vec<_>>())
    });
    for (tool, version) in versions {
        match (find(tool.name()), version) {
            (None, _) => report.say("-", tool.name(), "not installed"),
            (Some(path), Ok(version)) => report.say("ok", tool.name(), &format!("{version}, {}", short(&path))),
            (Some(path), Err(fault)) => report.fault(tool.name(), &format!("{fault}, {}", short(&path))),
        }
    }
    accounts(&mut report, &read, picks);
    if find("colab").is_some() {
        if find("gcloud").is_none() {
            report.say("note", "gcloud", "not installed; you need it to add another colab account");
        }
        if !colab::key() {
            report.say("note", "ssh key", "none in ~/.ssh; colab needs one: ssh-keygen -t ed25519");
        }
    }
    if find("curl").is_none() {
        report.fault("curl", "not installed, so there is no news about resets");
    }
    for (name, means) in SET.into_iter().filter(|(name, _)| env::var_os(name).is_some_and(|value| !value.is_empty())) {
        if means.contains(" may ") { report.say("note", name, means) } else { report.fault(name, means) }
    }
    let end = match report.faults {
        0 => "nothing to fix".into(),
        1 => "1 thing to fix".into(),
        count => format!("{count} things to fix"),
    };
    (format!("{}\n\n{end}", report.lines.join("\n")), report.faults == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_names_no_email_and_finds_one_login_used_twice() {
        let person = |name: &str| {
            let mut account = Account::blank(Tool::Agy, name.into(), None);
            account.email = Some("chef@example.com".into());
            (account, 1200)
        };
        let mut report = Report { lines: Vec::new(), faults: 0 };
        let mut out = person("old");
        out.0.signed_in = false;
        accounts(&mut report, &[person("work"), person("home"), out], &Picks::default());
        let text = report.lines.join("\n");
        assert_eq!(report.faults, 0, "{text}");
        assert!(text.contains("the same email as agy work") && text.contains("signed out") && !text.contains('@'));
    }
}
