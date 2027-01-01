use std::{
    collections::BTreeSet,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Component, Path, PathBuf},
    time::{Duration, SystemTime},
};

use serde::{Deserialize, Serialize};

use crate::{quota::Tool, tools::Home};

const QUIET: Duration = Duration::from_mins(10);

pub fn folder(home: &Home, base: &Path) -> PathBuf {
    home.path.clone().unwrap_or_else(|| home.tool.main(base))
}

fn target(link: &Path) -> Option<PathBuf> {
    let mut place = PathBuf::new();
    for part in link.parent()?.join(fs::read_link(link).ok()?).components() {
        match part {
            Component::ParentDir => _ = place.pop(),
            part => place.push(part),
        }
    }
    Some(place)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Drift {
    Missing,
    Broken,
    Own,
    Elsewhere(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub name: String,
    pub here: PathBuf,
    pub root: PathBuf,
    pub drift: Drift,
}

pub fn roots(tool: Tool, base: &Path, homes: &[Home]) -> Vec<PathBuf> {
    let own = homes.iter().filter(|home| home.tool == tool);
    let belongs = |root: &Path| root.file_name().is_some_and(|name| name.to_string_lossy().starts_with(tool.folder()));
    let named: BTreeSet<PathBuf> = own
        .flat_map(|home| {
            tool.manual().local.iter().map(|name| (*name, folder(home, base).join(name))).collect::<Vec<_>>()
        })
        .filter_map(|(name, link)| {
            let to = target(&link).filter(|to| to.file_name() == link.file_name())?;
            let root = to.parent()?.to_owned();
            (Some(name) == tool.manual().chats || belongs(&root)).then_some(root)
        })
        .filter(|root| root.parent() == Some(base))
        .collect();
    if named.is_empty() { vec![tool.main(base)] } else { named.into_iter().collect() }
}

fn names(tool: Tool, root: &Path) -> Vec<String> {
    let whole = tool.manual().local.iter().map(|name| (*name).to_owned());
    let skills = fs::read_dir(root.join("skills")).into_iter().flatten().flatten();
    let skills = skills
        .filter(|_| tool != Tool::Colab)
        .filter_map(|file| file.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.') && name != "synced")
        .map(|name| format!("skills/{name}"));
    let mut names: Vec<String> = whole.chain(skills).filter(|name| root.join(name).exists()).collect();
    names.sort();
    names
}

pub fn parts(home: &Home, base: &Path, root: &Path) -> Vec<Part> {
    let here = folder(home, base);
    if here == root || fs::symlink_metadata(&here).map_or(true, |file| file.is_symlink()) {
        return Vec::new();
    }
    let skills = fs::symlink_metadata(here.join("skills")).is_ok_and(|file| file.is_symlink());
    let find = |name: String| {
        let (here, root) = (here.join(&name), root.join(&name));
        let drift = match fs::symlink_metadata(&here) {
            Err(_) => Drift::Missing,
            Ok(_) if fs::canonicalize(&here).ok().is_some_and(|here| fs::canonicalize(&root).ok() == Some(here)) => {
                return None;
            }
            Ok(_) if alike(&here, &root) => return None,
            Ok(file) if file.is_symlink() || target(&here).is_some() => match target(&here) {
                Some(to) if to.exists() => Drift::Elsewhere(to),
                _ => Drift::Broken,
            },
            Ok(_) => Drift::Own,
        };
        Some(Part { name, here, root, drift })
    };
    names(home.tool, root)
        .into_iter()
        .filter(|name| !(skills && name.starts_with("skills/")))
        .filter_map(find)
        .collect()
}

fn alike(here: &Path, root: &Path) -> bool {
    cfg!(windows)
        && here.is_file()
        && !here.is_symlink()
        && fs::read(here).is_ok_and(|text| fs::read(root).ok() == Some(text))
}

pub fn joined(home: &Home, base: &Path, root: &Path) -> bool {
    let here = folder(home, base);
    home.tool.manual().local.iter().filter_map(|name| target(&here.join(name))).any(|to| to.parent() == Some(root))
}

#[cfg(unix)]
fn link(to: &Path, at: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(to, at)
}

#[cfg(windows)]
fn link(to: &Path, at: &Path) -> io::Result<()> {
    if !to.is_dir() {
        return fs::hard_link(to, at);
    }
    let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(at).arg(to).output()?;
    if made.status.success() { Ok(()) } else { Err(io::Error::other("Windows did not make the link")) }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Step {
    here: PathBuf,
    root: PathBuf,
    kept: Option<PathBuf>,
}

pub struct Mender {
    folder: PathBuf,
    steps: Vec<Step>,
    now: SystemTime,
}

impl Mender {
    pub fn new(state: &Path) -> Self {
        let now = SystemTime::now();
        let at = now.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_millis();
        Self { folder: state.join("mended").join(format!("{at}-{}", std::process::id())), steps: Vec::new(), now }
    }

    pub fn mend(&mut self, part: &Part) -> Result<String, String> {
        let told = |err: io::Error| format!("{}: {err}", part.name);
        match &part.drift {
            Drift::Elsewhere(_) => Err(format!("{} links to another place, so it stays", part.name)),
            Drift::Missing => {
                if let Some(above) = part.here.parent() {
                    fs::create_dir_all(above).map_err(told)?;
                }
                self.note(part, None).map_err(told)?;
                link(&part.root, &part.here).map_err(told)?;
                Ok(format!("{} is linked", part.name))
            }
            Drift::Broken => {
                let kept = self.kept(part);
                self.note(part, Some(kept)).map_err(told)?;
                self.swap(part).map_err(told)?;
                Ok(format!("{} is linked again", part.name))
            }
            Drift::Own => {
                let count = self.join(part)?;
                Ok(format!("{} joined, {count} new for the other accounts", part.name))
            }
        }
    }

    fn kept(&self, part: &Part) -> PathBuf {
        let owner = part.here.ancestors().nth(part.name.split('/').count()).and_then(Path::file_name);
        self.folder.join(owner.unwrap_or_default()).join(&part.name)
    }

    fn note(&mut self, part: &Part, kept: Option<PathBuf>) -> io::Result<()> {
        self.steps.push(Step { here: part.here.clone(), root: part.root.clone(), kept });
        fs::create_dir_all(&self.folder)?;
        let mut file =
            OpenOptions::new().create(true).write(true).truncate(true).open(self.folder.join("steps.json"))?;
        file.write_all(&serde_json::to_vec_pretty(&self.steps)?)?;
        file.sync_all()
    }

    fn swap(&self, part: &Part) -> io::Result<()> {
        let kept = self.kept(part);
        if let Some(above) = kept.parent() {
            fs::create_dir_all(above)?;
        }
        fs::rename(&part.here, &kept)?;
        link(&part.root, &part.here).inspect_err(|_| {
            let _ = fs::rename(&kept, &part.here);
        })
    }

    fn join(&mut self, part: &Part) -> Result<usize, String> {
        let told = |err: io::Error| format!("{}: {err}", part.name);
        let lines = part.here.extension().is_some_and(|end| end == "jsonl") && part.here.is_file();
        if !lines && !part.here.is_dir() {
            let same = fs::read(&part.here).ok() == fs::read(&part.root).ok();
            if !same {
                return Err(format!("{} differs from the shared one, so it stays", part.name));
            }
        }
        let new = if part.here.is_dir() { self.news(&part.here, &part.root)? } else { Vec::new() };
        self.note(part, Some(self.kept(part))).map_err(told)?;
        for (from, to) in &new {
            if let Some(above) = to.parent() {
                fs::create_dir_all(above).map_err(told)?;
            }
            let stage = to.with_extension("cook-part");
            fs::copy(from, &stage).and_then(|_| fs::rename(&stage, to)).map_err(told)?;
        }
        let mut count = new.len();
        if lines {
            count += union(&part.here, &part.root).map_err(told)?;
        }
        self.swap(part).map_err(told)?;
        if lines {
            count += union(&self.kept(part), &part.root).map_err(told)?;
        }
        Ok(count)
    }

    fn news(&self, from: &Path, to: &Path) -> Result<Vec<(PathBuf, PathBuf)>, String> {
        let mut found = Vec::new();
        let mut todo = vec![(from.to_owned(), to.to_owned())];
        while let Some((from, to)) = todo.pop() {
            for file in fs::read_dir(&from).map_err(|err| err.to_string())? {
                let file = file.map_err(|err| err.to_string())?;
                let (from, to) = (file.path(), to.join(file.file_name()));
                let kind = file.file_type().map_err(|err| err.to_string())?;
                let shown = from.file_name().unwrap_or_default().to_string_lossy().into_owned();
                if kind.is_dir() {
                    todo.push((from, to));
                } else if !kind.is_file() {
                    return Err(format!("{shown} is a link inside, so nothing was moved"));
                } else {
                    let touched = file.metadata().and_then(|about| about.modified()).unwrap_or(self.now);
                    if self.now.duration_since(touched).unwrap_or_default() < QUIET {
                        return Err(format!("{shown} is in use, so nothing was moved; try again later"));
                    }
                    if !to.exists() {
                        found.push((from, to));
                    } else if fs::read(&from).ok() != fs::read(&to).ok() {
                        return Err(format!("{shown} is there twice and differs, so nothing was moved"));
                    }
                }
            }
        }
        Ok(found)
    }
}

fn when(line: &str) -> u64 {
    serde_json::from_str::<serde_json::Value>(line)
        .ok()
        .map_or(0, |line| ["timestamp", "ts"].iter().find_map(|key| line[key].as_u64()).unwrap_or(0))
}

fn union(from: &Path, into: &Path) -> io::Result<usize> {
    let into = &fs::canonicalize(into)?;
    let (more, all) = (fs::read_to_string(from)?, fs::read_to_string(into)?);
    let known: BTreeSet<&str> = all.lines().collect();
    let new: Vec<&str> = more.lines().filter(|line| !line.trim().is_empty() && !known.contains(line)).collect();
    if new.is_empty() {
        return Ok(0);
    }
    let mut lines: Vec<&str> = all.lines().chain(new.iter().copied()).collect();
    lines.sort_by_key(|line| when(line));
    let stage = into.with_extension("cook-part");
    fs::copy(into, &stage)?;
    fs::write(&stage, lines.join("\n") + "\n")?;
    if fs::metadata(into)?.len() != all.len() as u64 {
        fs::remove_file(&stage)?;
        return Err(io::Error::other("it changed meanwhile, so nothing was moved"));
    }
    fs::rename(&stage, into)?;
    Ok(new.len())
}

pub fn undo(state: &Path) -> Result<usize, String> {
    let told = |err: io::Error| err.to_string();
    let folder = state.join("mended");
    let mut runs: Vec<PathBuf> =
        fs::read_dir(folder).into_iter().flatten().flatten().map(|run| run.path().join("steps.json")).collect();
    runs.sort();
    let last = runs.into_iter().rfind(|run| run.is_file()).ok_or("there is nothing to undo")?;
    let steps: Vec<Step> = serde_json::from_slice(&fs::read(&last).map_err(told)?).map_err(|err| err.to_string())?;
    let mut count = 0;
    for step in steps.iter().rev() {
        let kept = step.kept.as_ref().filter(|kept| fs::symlink_metadata(kept).is_ok());
        let linked = target(&step.here).as_ref() == Some(&step.root) || alike(&step.here, &step.root);
        let gone = kept.is_some() && fs::symlink_metadata(&step.here).is_err();
        if !linked && !gone {
            continue;
        }
        if linked {
            fs::remove_file(&step.here).or_else(|_| fs::remove_dir(&step.here)).map_err(told)?;
        }
        if let Some(kept) = kept {
            fs::rename(kept, &step.here).map_err(told)?;
        }
        count += 1;
    }
    fs::rename(&last, last.with_extension("undone")).map_err(told)?;
    Ok(count)
}

pub fn begin(home: &Home, base: &Path, homes: &[Home]) {
    let roots = roots(home.tool, base, homes);
    let [root] = &roots[..] else { return };
    let here = folder(home, base);
    for part in parts(home, base, root) {
        let made = part.drift == Drift::Missing
            && here.join(&part.name).parent().is_some_and(|above| fs::create_dir_all(above).is_ok());
        if made {
            let _ = link(&part.root, &part.here);
        }
    }
}

pub type Print = Vec<(PathBuf, Option<(u64, Option<SystemTime>)>)>;

pub fn print(homes: &[Home], base: &Path) -> Print {
    let look = |path: PathBuf| {
        let seen = fs::symlink_metadata(&path).ok().map(|file| (file.len(), file.modified().ok()));
        (path, seen)
    };
    homes
        .iter()
        .flat_map(|home| home.tool.manual().logins.iter().map(|name| folder(home, base).join(name)).collect::<Vec<_>>())
        .map(look)
        .collect()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    struct Den(PathBuf);

    impl Den {
        fn new(name: &str) -> io::Result<Self> {
            let base = std::env::temp_dir().join(format!("cook-share-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&base);
            fs::create_dir_all(&base)?;
            Ok(Self(fs::canonicalize(base)?))
        }

        fn put(&self, name: &str, text: &str) -> io::Result<PathBuf> {
            let path = self.0.join(name);
            fs::create_dir_all(path.parent().unwrap_or(&self.0))?;
            fs::write(&path, text)?;
            let old = SystemTime::now() - Duration::from_hours(1);
            OpenOptions::new().write(true).open(&path)?.set_modified(old)?;
            Ok(path)
        }

        fn home(&self, name: &str) -> Home {
            Home {
                tool: Tool::Claude,
                name: name.into(),
                path: Some(self.0.join(format!(".claude-{name}"))),
                known: None,
            }
        }
    }

    impl Drop for Den {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_new_account_sees_all_local_work_and_no_login() -> io::Result<()> {
        let den = Den::new("new")?;
        for name in
            ["projects/a/1.jsonl", "skills/draw/SKILL.md", ".credentials.json", ".claude.json", "sessions/1.key"]
        {
            den.put(&format!(".claude/{name}"), "x")?;
        }
        let home = den.home("work");
        fs::create_dir(folder(&home, &den.0))?;
        begin(&home, &den.0, std::slice::from_ref(&home));
        let here = folder(&home, &den.0);
        assert!(here.join("projects/a/1.jsonl").is_file() && here.join("skills/draw/SKILL.md").is_file());
        for own in [".credentials.json", ".claude.json", "sessions"] {
            assert!(!here.join(own).exists(), "{own}");
        }
        Ok(())
    }

    #[test]
    fn a_new_account_joins_the_shared_folder_the_others_reach_by_a_short_link() -> io::Result<()> {
        let den = Den::new("short")?;
        for name in [".claude-shared/projects/a", ".claude-shared/plans/a", ".claude/projects/b"] {
            den.put(name, "x")?;
        }
        let (work, new) = (den.home("work"), den.home("new"));
        for home in [&work, &new] {
            fs::create_dir(folder(home, &den.0))?;
        }
        link(Path::new("../.claude-shared/projects"), &den.0.join(".claude-work/projects"))?;
        let homes = [work, new];
        let root = den.0.join(".claude-shared");
        assert_eq!(roots(Tool::Claude, &den.0, &homes), std::slice::from_ref(&root));
        assert!(joined(&homes[0], &den.0, &root));
        begin(&homes[1], &den.0, &homes);
        assert!(den.0.join(".claude-new/projects/a").is_file());
        Ok(())
    }

    #[test]
    fn a_history_that_went_its_own_way_joins_again_and_can_go_back() -> io::Result<()> {
        let den = Den::new("join")?;
        den.put(".claude-shared/history.jsonl", "{\"timestamp\":1}\n{\"timestamp\":3}\n")?;
        den.put(".claude-shared/projects/a/1.jsonl", "one")?;
        den.put(".claude-work/history.jsonl", "{\"timestamp\":1}\n{\"timestamp\":2}\n")?;
        den.put(".claude-work/projects/b/2.jsonl", "two")?;
        den.put(".claude-work/.credentials.json", "secret")?;
        let (home, root) = (den.home("work"), den.0.join(".claude-shared"));
        let before = print(std::slice::from_ref(&home), &den.0);
        let mut mender = Mender::new(&den.0.join("state"));
        let parts = parts(&home, &den.0, &root);
        assert_eq!(parts.len(), 2);
        for part in &parts {
            assert!(mender.mend(part).is_ok());
        }
        assert_eq!(
            fs::read_to_string(root.join("history.jsonl"))?,
            "{\"timestamp\":1}\n{\"timestamp\":2}\n{\"timestamp\":3}\n"
        );
        assert!(den.0.join(".claude-work/projects/a/1.jsonl").is_file() && root.join("projects/b/2.jsonl").is_file());
        assert_eq!(print(std::slice::from_ref(&home), &den.0), before);
        assert_eq!(undo(&den.0.join("state")), Ok(2));
        assert_eq!(
            fs::read_to_string(den.0.join(".claude-work/history.jsonl"))?,
            "{\"timestamp\":1}\n{\"timestamp\":2}\n"
        );
        assert!(!den.0.join(".claude-work/projects/a").exists());
        Ok(())
    }

    #[test]
    fn a_folder_that_only_holds_your_notes_is_not_the_shared_one() -> io::Result<()> {
        let den = Den::new("notes")?;
        for name in ["dotfiles/CLAUDE.md", "dotfiles/themes/editor", ".claude/projects/a"] {
            den.put(name, "x")?;
        }
        link(&den.0.join("dotfiles/CLAUDE.md"), &den.0.join(".claude/CLAUDE.md"))?;
        let main = Home { path: None, ..den.home("main") };
        assert_eq!(roots(Tool::Claude, &den.0, std::slice::from_ref(&main)), [den.0.join(".claude")]);
        let new = den.home("new");
        fs::create_dir(folder(&new, &den.0))?;
        begin(&new, &den.0, &[main]);
        let here = folder(&new, &den.0);
        assert!(here.join("projects/a").is_file() && here.join("CLAUDE.md").is_file() && !here.join("themes").exists());
        Ok(())
    }

    #[test]
    fn a_link_to_nowhere_in_the_shared_folder_is_not_mended_again_and_again() -> io::Result<()> {
        let den = Den::new("nowhere")?;
        den.put(".claude-shared/projects/a", "x")?;
        link(&den.0.join("gone"), &den.0.join(".claude-shared/plans"))?;
        fs::create_dir(den.0.join(".claude-work"))?;
        let found = parts(&den.home("work"), &den.0, &den.0.join(".claude-shared"));
        assert_eq!(found.iter().map(|part| part.name.as_str()).collect::<Vec<_>>(), ["projects"]);
        Ok(())
    }

    #[test]
    fn a_shared_history_that_is_a_link_itself_stays_one() -> io::Result<()> {
        let den = Den::new("chain")?;
        let real = den.put("drive/history.jsonl", "{\"timestamp\":1}\n")?;
        den.put(".claude-work/history.jsonl", "{\"timestamp\":2}\n")?;
        let root = den.0.join(".claude-shared");
        fs::create_dir(&root)?;
        link(&real, &root.join("history.jsonl"))?;
        let mut mender = Mender::new(&den.0.join("state"));
        for part in parts(&den.home("work"), &den.0, &root) {
            assert!(mender.mend(&part).is_ok());
        }
        assert!(root.join("history.jsonl").is_symlink());
        assert_eq!(fs::read_to_string(real)?.lines().count(), 2);
        Ok(())
    }

    #[test]
    fn taking_back_brings_your_own_work_home_even_if_the_link_is_gone() -> io::Result<()> {
        let den = Den::new("home")?;
        den.put(".claude-shared/plans/a", "x")?;
        den.put(".claude-work/plans/b", "mine")?;
        let here = den.0.join(".claude-work/plans");
        let mut mender = Mender::new(&den.0.join("state"));
        for part in parts(&den.home("work"), &den.0, &den.0.join(".claude-shared")) {
            assert!(mender.mend(&part).is_ok());
        }
        fs::remove_file(&here)?;
        assert_eq!(undo(&den.0.join("state")), Ok(1));
        assert_eq!(fs::read_to_string(here.join("b"))?, "mine");
        Ok(())
    }

    #[test]
    fn taking_back_leaves_what_you_put_there_since() -> io::Result<()> {
        let den = Den::new("since")?;
        den.put(".claude-shared/plans/a", "x")?;
        let here = den.0.join(".claude-work");
        fs::create_dir(&here)?;
        let mut mender = Mender::new(&den.0.join("state"));
        for part in parts(&den.home("work"), &den.0, &den.0.join(".claude-shared")) {
            assert!(mender.mend(&part).is_ok());
        }
        fs::remove_file(here.join("plans"))?;
        fs::write(here.join("plans"), "mine")?;
        assert_eq!(undo(&den.0.join("state")), Ok(0));
        assert_eq!(fs::read_to_string(here.join("plans"))?, "mine");
        Ok(())
    }

    #[test]
    fn work_that_differs_or_is_in_use_stays_where_it_is() -> io::Result<()> {
        let den = Den::new("stay")?;
        den.put(".claude-shared/projects/a/1.jsonl", "one")?;
        den.put(".claude-work/projects/a/1.jsonl", "other")?;
        den.put(".claude-shared/CLAUDE.md", "one")?;
        den.put(".claude-work/CLAUDE.md", "other")?;
        den.put(".claude-shared/plans/a", "x")?;
        fs::create_dir_all(den.0.join(".claude-work/plans"))?;
        fs::write(den.0.join(".claude-work/plans/new"), "now")?;
        let mut mender = Mender::new(&den.0.join("state"));
        for part in parts(&den.home("work"), &den.0, &den.0.join(".claude-shared")) {
            assert!(mender.mend(&part).is_err(), "{part:?}");
            assert!(!fs::symlink_metadata(&part.here)?.is_symlink());
        }
        Ok(())
    }

    #[test]
    fn a_link_to_another_place_is_left_alone_and_a_broken_one_is_mended() -> io::Result<()> {
        let den = Den::new("links")?;
        for name in ["projects/a", "plans/a", "tasks/a"] {
            den.put(&format!(".claude-shared/{name}"), "x")?;
        }
        den.put("elsewhere/a", "x")?;
        let here = den.0.join(".claude-work");
        fs::create_dir(&here)?;
        link(&den.0.join("elsewhere"), &here.join("plans"))?;
        link(&den.0.join("gone"), &here.join("tasks"))?;
        link(&den.0.join(".claude-shared/projects"), &here.join("projects"))?;
        let home = den.home("work");
        assert_eq!(roots(Tool::Claude, &den.0, std::slice::from_ref(&home)), [den.0.join(".claude-shared")]);
        let mut mender = Mender::new(&den.0.join("state"));
        let mended: Vec<bool> =
            parts(&home, &den.0, &den.0.join(".claude-shared")).iter().map(|part| mender.mend(part).is_ok()).collect();
        assert_eq!(mended, [false, true]);
        assert!(here.join("tasks/a").is_file() && fs::read_link(here.join("plans"))? == den.0.join("elsewhere"));
        Ok(())
    }
}
