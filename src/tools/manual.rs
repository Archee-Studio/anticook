use std::path::{Path, PathBuf};

use super::{agy, claude, codex, colab};
use crate::quota::Tool;

pub struct Manual {
    pub name: &'static str,
    pub title: &'static str,
    pub main: &'static str,
    pub folder: &'static str,
    pub place: Option<&'static str>,
    pub fresh: &'static str,
    pub signs: &'static [&'static str],
    pub used: &'static [&'static str],
    pub login: &'static [&'static str],
    pub auto: &'static [&'static str],
    pub yolo: &'static [&'static str],
    pub logins: &'static [&'static str],
    pub private: &'static [&'static str],
    pub chats: Option<&'static str>,
    pub local: &'static [&'static str],
    pub over: &'static [(&'static str, &'static str)],
    pub app: App,
    pub words: &'static [&'static str],
}

pub struct App {
    pub mac: &'static [&'static str],
    pub windows: &'static [&'static str],
    pub program: Option<&'static str>,
    pub open: &'static [&'static str],
    pub takes: &'static [&'static str],
}

impl Tool {
    pub fn manual(self) -> &'static Manual {
        match self {
            Tool::Claude => &claude::MANUAL,
            Tool::Codex => &codex::MANUAL,
            Tool::Agy => &agy::MANUAL,
            Tool::Colab => &colab::MANUAL,
        }
    }

    pub fn name(self) -> &'static str {
        self.manual().name
    }

    pub fn title(self) -> &'static str {
        self.manual().title
    }

    pub fn folder(self) -> &'static str {
        self.manual().folder
    }

    pub fn main(self, base: &Path) -> PathBuf {
        base.join(self.manual().main)
    }

    pub fn is_account(self, path: &Path) -> bool {
        self.manual().signs.iter().any(|sign| path.join(sign).exists())
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, thread};

    use super::*;
    use crate::shell::find;

    fn text(path: &Path, into: &mut Vec<u8>) {
        if path.is_dir() {
            fs::read_dir(path).into_iter().flatten().flatten().for_each(|file| text(&file.path(), into));
        } else if let Ok(bytes) = fs::read(path) {
            into.extend(bytes);
        }
    }

    fn body(program: &Path) -> Vec<u8> {
        let (program, mut all) = (fs::canonicalize(program).unwrap_or_default(), Vec::new());
        text(&program, &mut all);
        if all.starts_with(b"#!") {
            let script = String::from_utf8_lossy(&all).into_owned();
            let words = script.lines().skip(1).flat_map(|line| line.split(['"', '\'', ' ']));
            words
                .map(Path::new)
                .filter(|path| path.is_absolute() && path.is_file())
                .for_each(|path| text(path, &mut all));
            let root = program.ancestors().nth(2).map(|root| root.join("lib")).unwrap_or_default();
            for python in fs::read_dir(root).into_iter().flatten().flatten() {
                text(&python.path().join("site-packages/colab_cli"), &mut all);
            }
        }
        all
    }

    fn names(manual: &'static Manual) -> Vec<&'static str> {
        let over = manual.over.iter().map(|(name, _)| *name).filter(|name| !name.starts_with("CLOUDSDK_"));
        let lists = [manual.signs, manual.login, manual.auto, manual.yolo];
        let more = [manual.private, manual.local, manual.words, manual.app.open, manual.app.takes];
        let all = lists.into_iter().chain(more).flatten().copied().chain(manual.place).chain(over);
        all.filter_map(|name| name.rsplit('/').next()).map(|name| name.trim_start_matches('-')).collect()
    }

    #[test]
    #[ignore = "reads the tools installed here"]
    fn the_tools_still_know_every_name_we_use() {
        let mut gone = Vec::new();
        for tool in Tool::ALL {
            let Some(program) = find(tool.name()) else {
                gone.push(format!("{} is not installed", tool.name()));
                continue;
            };
            let body = body(&program);
            thread::scope(|scope| {
                let body = &body;
                let ask = |name: &'static str| (name, scope.spawn(move || holds(body, name.as_bytes())));
                let asked: Vec<_> = names(tool.manual()).into_iter().map(ask).collect();
                let missing =
                    asked.into_iter().filter_map(|(name, has)| (!has.join().is_ok_and(|has| has)).then_some(name));
                gone.extend(missing.map(|name| format!("{} no longer knows {name}", tool.name())));
            });
        }
        assert!(gone.is_empty(), "{}", gone.join("\n"));
    }

    fn holds(body: &[u8], name: &[u8]) -> bool {
        body.windows(name.len()).any(|part| part == name)
    }

    #[test]
    fn every_word_it_looks_for_is_one_we_use() {
        let mut code = Vec::new();
        text(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut code);
        let code = String::from_utf8_lossy(&code);
        for word in Tool::ALL.into_iter().flat_map(|tool| tool.manual().words) {
            let plain: String = word.split('_').collect();
            let used = code.matches(word).count() > 1
                || code.to_lowercase().replace('_', "").matches(&plain.to_lowercase()).count() > 1;
            assert!(used, "nothing uses {word}");
        }
    }
}
