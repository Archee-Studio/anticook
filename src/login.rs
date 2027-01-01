use std::{collections::BTreeMap, env, ffi::OsString, fs, path::Path, process::Command};

use crate::{
    quota::Tool,
    share,
    shell::{Shell, find},
    tools::{Home, Trouble, agy, colab, homes},
};

pub fn letter(letter: char) -> bool {
    letter.is_ascii_lowercase() || letter.is_ascii_digit() || letter == '-'
}

pub fn allowed(name: &str) -> Result<(), Trouble> {
    if name.is_empty() || name.starts_with('-') || !name.chars().all(letter) {
        return Err(Trouble("a name is made of small letters, digits and -, and starts without -".into()));
    }
    Ok(())
}

pub fn add(tool: Tool, name: &str) -> Result<Home, Trouble> {
    let base = env::home_dir().ok_or_else(|| Trouble("no home folder".into()))?;
    if tool == Tool::Colab && find(colab::GCLOUD).is_none() {
        return Err(Trouble("an added colab account signs in with gcloud; install the Google Cloud CLI first".into()));
    }
    let home = make(&base, tool, name)?;
    share::begin(&home, &base, &homes(&BTreeMap::new()));
    Ok(home)
}

fn make(base: &Path, tool: Tool, name: &str) -> Result<Home, Trouble> {
    allowed(name)?;
    let path = base.join(format!("{}{name}", tool.folder()));
    if name == "main" || fs::symlink_metadata(&path).is_ok() {
        return Err(Trouble(format!("{} is already there, so nothing was changed", path.display())));
    }
    folder(&path)?;
    let (sign, fresh) = (path.join(tool.manual().signs[0]), tool.manual().fresh);
    if fresh.is_empty() {
        fs::create_dir(sign)?
    } else {
        fs::write(sign, fresh)?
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
    let same = before.map_or(Some(true), |before| agy::still(&main, &shell, &before));
    if same == Some(false) {
        return Err(Trouble("your main agy login changed; run agy login to sign in to it again".into()));
    }
    let end = if ended { "is signed in" } else { "is not signed in yet" };
    let unsure = if same.is_none() { "; agy did not say if your main login is still the same" } else { "" };
    Ok(format!("{} {end}{unsure}", home.title()))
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
    let folder = base.join("Library/Keychains");
    keys.push(fs::canonicalize(&folder).unwrap_or(folder));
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
            let path = made.ok().and_then(|home| home.path).unwrap_or_default();
            assert!(path.is_dir());
            #[cfg(unix)]
            assert_eq!(std::os::unix::fs::PermissionsExt::mode(&path.metadata()?.permissions()) & 0o777, 0o700);
            if tool == Tool::Codex {
                let text = fs::read_to_string(path.join("config.toml"))?;
                assert_eq!(text, "cli_auth_credentials_store = \"file\"\n");
            }
            assert!(make(&base, tool, "work").is_err());
            for name in ["", "main", "-x", "../x", "A b", "a/b"] {
                assert!(make(&base, tool, name).is_err(), "{name}");
            }
        }
        fs::remove_dir_all(base)
    }

    #[cfg(unix)]
    #[test]
    fn the_main_agy_login_is_called_changed_only_when_it_did() -> std::io::Result<()> {
        let agy = "cat \"$HOME/who\"";
        let test = "login::tests::the_main_agy_login_is_called_changed_only_when_it_did";
        let Some(base) = crate::shell::tests::den(test, &[("agy", agy)])? else { return Ok(()) };
        let home = Home { tool: Tool::Agy, name: "work".into(), path: Some(base.join(".gemini-work")), known: None };
        let after = |text: &str| {
            fs::write(base.join("who"), "Signed in as chef@example.com (Google OAuth).\n")?;
            sign_in(&home, |_| Ok(fs::write(base.join("who"), text).is_ok()))
        };
        assert_eq!(after("Signed in as chef@example.com (Google OAuth).\n"), Ok("agy work is signed in".into()));
        assert!(after("Signed in as other@example.com (Google OAuth).\n").is_err());
        assert!(after("Error: not signed in\n").is_err());
        for text in ["", "Error: the server took too long\n"] {
            assert!(after(text).is_ok_and(|said| said.starts_with("agy work is signed in; ")), "{text}");
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_walled_program_cannot_write_to_the_keychain_folder() -> std::io::Result<()> {
        let test = "login::tests::a_walled_program_cannot_write_to_the_keychain_folder";
        let Some(base) = crate::shell::tests::den(test, &[])? else { return Ok(()) };
        fs::create_dir_all(base.join("Library/Keychains"))?;
        for (name, open) in [("Library/other", true), ("Library/Keychains/login", false)] {
            let ended = walled(Path::new("/usr/bin/touch")).map(|mut touch| touch.arg(base.join(name)).status());
            assert_eq!(ended.map(|ended| ended.is_ok_and(|ended| ended.success())), Ok(open), "{name}");
            assert_eq!(base.join(name).exists(), open);
        }
        Ok(())
    }
}
