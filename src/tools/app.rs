use std::{
    env,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use super::{Home, Trouble};
use crate::{quota::Tool, shell::find};

fn find_place(tool: Tool) -> Option<PathBuf> {
    let app = &tool.manual().app;
    if cfg!(target_os = "macos") {
        let system = Path::new("/Applications");
        let mut home_apps = None;
        for name in app.mac {
            let path = system.join(name);
            if path.exists() {
                return Some(path);
            }
            let user = home_apps.get_or_insert_with(|| env::home_dir().unwrap_or_default().join("Applications"));
            let path = user.join(name);
            if path.exists() {
                return Some(path);
            }
        }
        return None;
    }
    if cfg!(windows) {
        let data = env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default();
        return app.windows.iter().map(|path| data.join(path)).find(|path| path.exists());
    }
    None
}

fn program(tool: Tool) -> Option<PathBuf> {
    tool.manual().app.program.and_then(find)
}

pub fn browse(link: &str) -> Result<(), Trouble> {
    let mut command = if cfg!(target_os = "macos") {
        Command::new("open")
    } else if cfg!(windows) {
        let mut command = Command::new("rundll32");
        command.arg("url.dll,FileProtocolHandler");
        command
    } else {
        Command::new("xdg-open")
    };
    command.arg(link).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    Ok(())
}

pub fn there(tool: Tool) -> bool {
    find_place(tool).is_some() || program(tool).is_some()
}

pub fn start(home: &Home, rest: &[String]) -> Result<Command, Trouble> {
    if home.tool == Tool::Agy && home.path.is_none() {
        let place = program(home.tool).or_else(|| find_place(home.tool));
        let place = place.ok_or_else(|| Trouble(format!("the {} app is not installed", home.tool.title())))?;
        let mut command = Command::new(&place);
        if place.extension().is_some_and(|end| end == "app") {
            command = Command::new("open");
            command.arg("-a").arg(place);
        }
        command.arg(env::current_dir()?);
        return Ok(command);
    }
    let app = &home.tool.manual().app;
    let mut command = home.command()?;
    command.args(app.open).args(fit(app.takes, rest));
    Ok(command)
}

fn fit<'a>(takes: &[&str], rest: &'a [String]) -> Vec<&'a String> {
    let takes = |word: &String| takes.contains(&word.as_str());
    let session =
        |at: usize| at > 0 && rest[at - 1] == "--resume" && takes(&rest[at - 1]) && !rest[at].starts_with('-');
    rest.iter().enumerate().filter(|(at, word)| takes(word) || session(*at)).map(|(_, word)| word).collect()
}

pub fn note(home: &Home) -> &'static str {
    match (home.tool, &home.path) {
        (Tool::Claude, _) => "the Claude app has its own sign-in; check the name in its corner",
        (Tool::Agy, Some(_)) => "Antigravity opens in your browser and asks you to sign in once",
        (Tool::Agy, None) => "the app and this account share one login",
        _ => "the ChatGPT app shows the account it uses in its corner",
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn the_app_of_an_added_account_never_reaches_the_main_login() -> std::io::Result<()> {
        let test = "tools::app::tests::the_app_of_an_added_account_never_reaches_the_main_login";
        let programs = [("claude", ""), ("codex", ""), ("agy", "")];
        let Some(base) = crate::shell::tests::den(test, &programs)? else { return Ok(()) };
        for (tool, name) in [
            (Tool::Claude, "CLAUDE_CONFIG_DIR"),
            (Tool::Codex, "CODEX_HOME"),
            (Tool::Agy, "AGY_CLI_FORCE_FILE_TOKEN_STORAGE"),
        ] {
            let path = base.join(format!("{}work", tool.folder()));
            let home = Home { tool, name: "work".into(), path: Some(path.clone()), known: None };
            let words = ["--model", "opus", "--resume", "a-1", "fix it", "--verbose"].map(str::to_owned);
            let said = start(&home, &words).map(|command| {
                let args: Vec<_> = command.get_args().map(|arg| arg.to_string_lossy().into_owned()).collect();
                let set = command.get_envs().find(|(known, _)| *known == name).and_then(|(_, value)| value);
                (set.map(|value| value.to_owned()), args.join(" "))
            });
            let Ok((Some(set), args)) = said else { unreachable!("{name} is not set") };
            if tool == Tool::Agy {
                assert!(args.ends_with(&format!("--gemini_dir={} --hub --hub-port 0", path.display())), "{args}");
                assert_eq!(args.contains("com.apple.SecurityServer"), cfg!(target_os = "macos"));
            } else {
                assert_eq!(set, path);
                assert_eq!(args, if tool == Tool::Claude { "--desktop --resume a-1 --verbose" } else { "app" });
            }
        }
        Ok(())
    }
}
