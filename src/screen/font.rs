use std::{
    env, fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Font {
    Rich,
    Plain,
}

const BUNDLED: [&str; 3] = ["ghostty", "kitty", "wezterm"];

impl Font {
    pub fn here() -> Self {
        let get = |name: &str| env::var(name).unwrap_or_default().to_lowercase();
        match get("COOK_FONT").as_str() {
            "rich" => return Font::Rich,
            "plain" => return Font::Plain,
            _ => {}
        }
        let (term, program) = (get("TERM"), get("TERM_PROGRAM"));
        if BUNDLED.iter().any(|name| term.contains(name) || program.contains(name)) {
            return Font::Rich;
        }
        let away = ["SSH_CONNECTION", "SSH_TTY"].iter().any(|name| env::var_os(name).is_some());
        if away || term == "linux" || term == "dumb" {
            return Font::Plain;
        }
        if folders().iter().any(|folder| holds(folder, 3)) { Font::Rich } else { Font::Plain }
    }
}

fn folders() -> Vec<PathBuf> {
    let base = |name: &str| env::var_os(name).map(PathBuf::from);
    let home = base("HOME").or_else(|| base("USERPROFILE"));
    let own = |tail: &str| home.as_ref().map(|home| home.join(tail));
    let data = base("XDG_DATA_HOME").map(|data| data.join("fonts"));
    let all = if cfg!(target_os = "macos") {
        vec![own("Library/Fonts"), Some("/Library/Fonts".into())]
    } else if cfg!(windows) {
        vec![
            base("LOCALAPPDATA").map(|local| local.join("Microsoft/Windows/Fonts")),
            base("WINDIR").map(|windows| windows.join("Fonts")),
        ]
    } else {
        vec![
            data,
            own(".local/share/fonts"),
            own(".fonts"),
            Some("/usr/share/fonts".into()),
            Some("/usr/local/share/fonts".into()),
        ]
    };
    all.into_iter().flatten().collect()
}

fn nerd(name: &str) -> bool {
    let name: String = name.to_lowercase().chars().filter(char::is_ascii_alphanumeric).collect();
    name.contains("nerdfont") && !name.contains("propo")
}

fn holds(folder: &Path, depth: u8) -> bool {
    let Ok(files) = fs::read_dir(folder) else { return false };
    files.flatten().any(|file| {
        nerd(&file.file_name().to_string_lossy())
            || (depth > 0 && file.file_type().is_ok_and(|kind| kind.is_dir()) && holds(&file.path(), depth - 1))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_even_width_nerd_fonts_count() {
        assert!(nerd("JetBrainsMonoNerdFontMono-Bold.ttf"));
        assert!(nerd("Hack Nerd Font.ttf"));
        assert!(!nerd("JetBrainsMonoNerdFontPropo-Bold.ttf"));
        assert!(!nerd("Menlo.ttc"));
    }
}
