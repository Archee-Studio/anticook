use std::{env, ffi::OsString, fs, path::Path, process::Command};

use crate::{
    quota::Tool,
    shell::{Shell, find},
    tools::{Home, Trouble, agy},
};

const NAME: &str = "a name is made of small letters, digits and -";

pub fn letter(letter: char) -> bool {
    letter.is_ascii_lowercase() || letter.is_ascii_digit() || letter == '-'
}

pub fn add(tool: Tool, name: &str) -> Result<Home, Trouble> {
    let base = env::home_dir().ok_or_else(|| Trouble("no home folder".into()))?;
    if tool == Tool::Colab && find("gcloud").is_none() {
        return Err(Trouble("an added colab account signs in with gcloud; install the Google Cloud CLI first".into()));
    }
    make(&base, tool, name)
}

fn make(base: &Path, tool: Tool, name: &str) -> Result<Home, Trouble> {
    if name.is_empty() || name.starts_with('-') || !name.chars().all(letter) {
        return Err(Trouble(NAME.into()));
    }
    let path = base.join(format!("{}{name}", tool.folder()));
    if name == "main" || fs::symlink_metadata(&path).is_ok() {
        return Err(Trouble(format!("{} is already there, so nothing was changed", path.display())));
    }
    folder(&path)?;
    match tool {
        Tool::Claude => fs::write(path.join(".claude.json"), "{}\n")?,
        Tool::Codex => fs::write(path.join("config.toml"), "cli_auth_credentials_store = \"file\"\n")?,
        Tool::Agy => fs::create_dir(path.join("antigravity-cli"))?,
        Tool::Colab => fs::write(path.join("sessions.json"), "{}\n")?,
    }
    Ok(Home { tool, name: name.into(), path: Some(path), known: None })
}

#[cfg(unix)]
fn folder(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(path)
}

#[cfg(not(unix))]
fn folder(path: &Path) -> std::io::Result<()> {
    fs::create_dir(path)
}

pub fn sign_in(home: &Home, run: impl FnOnce(Command) -> Result<bool, Trouble>) -> Result<String, Trouble> {
    let shell = Shell::default();
    let main = Home { tool: Tool::Agy, name: "main".into(), path: None, known: None };
    let watched = home.tool == Tool::Agy && home.path.is_some();
    let before = watched.then(|| agy::who(&main, &shell)).flatten();
    let ended = run(home.login()?)?;
    if watched && before.is_some() && agy::who(&main, &shell) != before {
        return Err(Trouble("your main agy login changed; run agy login to sign in to it again".into()));
    }
    let name = home.title();
    Ok(if ended { format!("{name} is signed in") } else { format!("{name} is not signed in yet") })
}

pub fn walled(program: &Path) -> Result<Command, Trouble> {
    if !cfg!(target_os = "macos") {
        return Ok(Command::new(program));
    }
    let wall = Path::new("/usr/bin/sandbox-exec");
    let base = env::home_dir().filter(|_| wall.is_file());
    let base = base.ok_or_else(|| Trouble("this macOS can't keep a login out of your keychain".into()))?;
    let mut command = Command::new(wall);
    let mut keys = OsString::from("KEYS=");
    keys.push(base.join("Library/Keychains"));
    command.arg("-D").arg(keys).arg("-p").arg(WALL).arg(program);
    Ok(command)
}

const WALL: &str = concat!(
    "(version 1)(allow default)",
    "(deny mach-lookup (global-name \"com.apple.SecurityServer\")",
    " (global-name \"com.apple.securityd\") (global-name \"com.apple.securityd.xpc\"))",
    "(deny file-write* (subpath (param \"KEYS\")))",
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_account_never_lands_in_a_folder_that_exists() -> std::io::Result<()> {
        let base = env::temp_dir().join(format!("cook-add-{}", std::process::id()));
        fs::create_dir_all(&base)?;
        for tool in Tool::ALL {
            let made = make(&base, tool, "work");
            assert!(made.is_ok_and(|home| home.path.is_some_and(|path| path.is_dir())));
            assert!(make(&base, tool, "work").is_err());
            for name in ["", "main", "-x", "../x", "A b", "a/b"] {
                assert!(make(&base, tool, name).is_err(), "{name}");
            }
        }
        fs::remove_dir_all(base)
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_walled_program_cannot_write_to_the_keychain_folder() {
        let shut = walled(Path::new("/usr/bin/touch")).and_then(|mut touch| {
            let file =
                env::home_dir().unwrap_or_default().join(format!("Library/Keychains/cook-{}", std::process::id()));
            let said = touch.arg(&file).output()?;
            Ok(!said.status.success() && !file.exists())
        });
        assert_eq!(shut, Ok(true));
    }
}
