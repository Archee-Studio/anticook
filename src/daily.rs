use std::{
    env, fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    process::Command,
};

use crate::shell::find;

const NAME: &str = "anticook-daily";

fn place() -> Option<PathBuf> {
    let home = env::home_dir()?;
    Some(if cfg!(target_os = "macos") {
        home.join("Library/LaunchAgents").join(format!("{NAME}.plist"))
    } else {
        home.join(".config/systemd/user").join(format!("{NAME}.timer"))
    })
}

fn run(program: &str, args: &[&str]) -> Result<(), String> {
    let said = Command::new(program).args(args).output().map_err(|err| format!("{program}: {err}"))?;
    if said.status.success() { Ok(()) } else { Err(format!("{program} refused the daily check")) }
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn plist(cook: &Path, path: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>{NAME}</string>
<key>ProgramArguments</key><array><string>{}</string><string>status</string><string>--json</string></array>
<key>EnvironmentVariables</key><dict><key>PATH</key><string>{}</string></dict>
<key>AbandonProcessGroup</key><true/>
<key>StartCalendarInterval</key><dict><key>Hour</key><integer>10</integer><key>Minute</key><integer>10</integer></dict>
<key>StandardOutPath</key><string>/dev/null</string>
<key>StandardErrorPath</key><string>/dev/null</string>
</dict></plist>
"#,
        escaped(&cook.display().to_string()),
        escaped(path)
    )
}

fn unit(cook: &str, path: &str) -> String {
    let plain = |text: &str| text.replace('\\', r"\\").replace('"', r#"\""#).replace('%', "%%");
    let (cook, path) = (plain(cook), plain(path));
    format!(
        "[Service]\nType=oneshot\nKillMode=process\nEnvironment=\"PATH={path}\"\nExecStart=\"{cook}\" status --json\nStandardOutput=null\n"
    )
}

fn lasting(running: PathBuf) -> PathBuf {
    let real = fs::canonicalize(&running).ok();
    find("cook").filter(|found| real.is_some() && fs::canonicalize(found).ok() == real).unwrap_or(running)
}

fn remove(file: &Path) -> Result<(), String> {
    match fs::remove_file(file) {
        Err(err) if err.kind() != ErrorKind::NotFound => Err(err.to_string()),
        _ => Ok(()),
    }
}

pub fn set(turn_on: bool) -> Result<(), String> {
    let cook = lasting(env::current_exe().map_err(|err| err.to_string())?);
    let shown = cook.display().to_string();
    if cfg!(windows) {
        let run_it = format!("\"{shown}\" status --json");
        return match turn_on {
            true => run("schtasks", &["/Create", "/F", "/SC", "DAILY", "/ST", "10:10", "/TN", NAME, "/TR", &run_it]),
            false => run("schtasks", &["/Delete", "/F", "/TN", NAME]),
        };
    }
    let place = place().ok_or("no home folder")?;
    let told = |err: std::io::Error| err.to_string();
    let path = env::var("PATH").unwrap_or_default();
    if let Some(folder) = place.parent() {
        fs::create_dir_all(folder).map_err(told)?;
    }
    let file = place.display().to_string();
    if cfg!(target_os = "macos") {
        let _ = run("launchctl", &["unload", &file]);
        if !turn_on {
            return remove(&place);
        }
        fs::write(&place, plist(&cook, &path)).map_err(told)?;
        return run("launchctl", &["load", &file]);
    }
    let timer = format!("{NAME}.timer");
    let service = place.with_extension("service");
    if !turn_on {
        let _ = run("systemctl", &["--user", "disable", "--now", &timer]);
        return remove(&service).and(remove(&place));
    }
    fs::write(service, unit(&shown, &path)).map_err(told)?;
    fs::write(&place, "[Timer]\nOnCalendar=daily\nPersistent=true\n\n[Install]\nWantedBy=timers.target\n")
        .map_err(told)?;
    run("systemctl", &["--user", "enable", "--now", &timer])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_daily_check_sends_no_prompt() {
        let text = plist(Path::new("/a&b/cook"), "/bin");
        assert!(text.contains("<string>/a&amp;b/cook</string><string>status</string><string>--json</string></array>"));
    }

    #[test]
    fn a_tool_that_still_saves_a_login_outlives_the_daily_check() {
        assert!(plist(Path::new("/cook"), "/bin").contains("<key>AbandonProcessGroup</key><true/>"));
        assert!(unit("/cook", "/bin").lines().any(|line| line == "KillMode=process"));
    }

    #[test]
    fn a_path_with_a_percent_reaches_the_daily_check() {
        let text = unit("/c%k/cook", r#"/bin:%SystemRoot%\"x"#);
        assert!(text.contains(r#"Environment="PATH=/bin:%%SystemRoot%%\\\"x""#), "{text}");
        assert!(text.contains(r#"ExecStart="/c%%k/cook" status"#), "{text}");
    }

    #[cfg(unix)]
    #[test]
    fn the_daily_check_outlives_an_update() -> std::io::Result<()> {
        let test = "daily::tests::the_daily_check_outlives_an_update";
        let Some(base) = crate::shell::tests::den(test, &[("curl", "")])? else { return Ok(()) };
        let (old, linked) = (base.join("1.0-cook"), base.join("bin/cook"));
        fs::copy(base.join("bin/curl"), &old)?;
        assert_eq!(lasting(old.clone()), old);
        std::os::unix::fs::symlink(&old, &linked)?;
        assert_eq!(lasting(old), linked);
        assert_eq!(lasting(base.join("bin/curl")), base.join("bin/curl"));
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn turning_it_on_again_takes_the_new_path() -> std::io::Result<()> {
        let test = "daily::tests::turning_it_on_again_takes_the_new_path";
        let launchctl = r#"case "$1" in
unload) rm "$HOME/loaded";;
load) [ -e "$HOME/loaded" ] && { echo "Load failed: 5" >&2; exit 0; }; cp "$2" "$HOME/loaded";;
esac"#;
        let Some(base) = crate::shell::tests::den(test, &[("launchctl", launchctl)])? else { return Ok(()) };
        assert_eq!(set(true), Ok(()));
        fs::write(base.join("loaded"), "an older plist")?;
        assert_eq!(set(true), Ok(()));
        assert!(fs::read_to_string(base.join("loaded"))?.contains("<string>status</string>"));
        assert_eq!(set(false), Ok(()));
        assert!(!base.join("loaded").exists());
        assert_eq!(set(false), Ok(()));
        Ok(())
    }
}
