use std::{
    collections::{BTreeMap, HashSet},
    env,
    ffi::OsString,
    fmt, fs,
    path::{self, Path, PathBuf},
    process::Command,
};

use jiff::{SignedDuration, Timestamp};

use crate::{
    login::walled,
    quota::{Account, Quota, Tool, WEEK, Window, masked},
    shell::{Said, Shell, find},
};

pub mod agy;
pub mod app;
pub mod claude;
pub mod codex;
pub mod colab;
pub mod manual;

pub use agy::{FORCED, INSIDE};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trouble(pub String);

impl fmt::Display for Trouble {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(&self.0)
    }
}

impl std::error::Error for Trouble {}

impl From<serde_json::Error> for Trouble {
    fn from(err: serde_json::Error) -> Self {
        Trouble(format!("the answer has a new shape: {err}"))
    }
}

impl From<std::io::Error> for Trouble {
    fn from(err: std::io::Error) -> Self {
        Trouble(err.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Auto,
    Yolo,
}

#[derive(Debug, Clone)]
pub struct Home {
    pub tool: Tool,
    pub name: String,
    pub path: Option<PathBuf>,
    pub known: Option<(String, Option<String>)>,
}

impl Home {
    pub fn of(account: &Account) -> Self {
        Self { tool: account.tool, name: account.name.clone(), path: account.home.clone(), known: None }
    }

    pub fn remember(&mut self, account: &Account) {
        let today = |at: Timestamp| at.as_second() / 86_400;
        let fresh = today(account.read_at) == today(Timestamp::now());
        self.known = account
            .email
            .clone()
            .filter(|_| fresh && (account.plan.is_some() || self.tool == Tool::Colab))
            .map(|email| (email, account.plan.clone()));
    }

    pub fn title(&self) -> String {
        format!("{} {}", self.tool.name(), self.name)
    }

    pub fn is(&self, account: &Account) -> bool {
        (self.tool, &self.name) == (account.tool, &account.name)
    }

    pub fn command(&self) -> Result<Command, Trouble> {
        self.build(true)
    }

    fn build(&self, wall: bool) -> Result<Command, Trouble> {
        if self.tool == Tool::Colab {
            return colab::build(self, "colab");
        }
        let program =
            find(self.tool.name()).ok_or_else(|| Trouble(format!("{} is not installed", self.tool.name())))?;
        let apart = self.tool == Tool::Agy && self.path.is_some();
        let mut command = if apart && wall { walled(&program)? } else { Command::new(program) };
        match (self.tool.manual().place, &self.path) {
            (Some(place), Some(path)) => _ = command.env(place, path),
            (Some(place), None) => _ = command.env_remove(place),
            (None, path) => agy::place(&mut command, path.as_deref()),
        }
        Ok(command)
    }

    pub fn start(&self, mode: Mode, rest: &[String]) -> Result<Command, Trouble> {
        let mut command = self.build(false)?;
        command.args(match mode {
            Mode::Auto => self.tool.manual().auto,
            Mode::Yolo => self.tool.manual().yolo,
        });
        command.args(rest);
        Ok(command)
    }

    pub fn login(&self) -> Result<Command, Trouble> {
        if self.tool == Tool::Colab {
            return colab::login(self);
        }
        let mut command = self.command()?;
        command.args(self.tool.manual().login);
        Ok(command)
    }

    pub fn read(&self, shell: &Shell) -> Account {
        let mut account = Account::blank(self.tool, self.name.clone(), self.path.clone());
        let quota = match self.tool {
            Tool::Claude => claude::read(self, shell, &mut account),
            Tool::Codex => codex::read(self, shell, &mut account),
            Tool::Agy => agy::read(self, shell, &mut account),
            Tool::Colab => colab::read(self, shell, &mut account),
        };
        (account.reading, account.read_at) = (false, Timestamp::now());
        match quota
            .and_then(|quota| if account.signed_in && self.tool != Tool::Colab { sound(quota) } else { Ok(quota) })
        {
            Ok(quota) => account.quota = quota,
            Err(trouble) => account.trouble = Some(trouble.0),
        }
        account
    }
}

fn tool_slot(tool: Tool) -> usize {
    match tool {
        Tool::Claude => 0,
        Tool::Codex => 1,
        Tool::Agy => 2,
        Tool::Colab => 3,
    }
}

pub(crate) struct DotEntry {
    pub(crate) tool: Tool,
    pub(crate) name: OsString,
    pub(crate) path: PathBuf,
}

pub(crate) fn scan_home_dots(base: &Path) -> Vec<DotEntry> {
    let mut entries = Vec::new();
    let base_len = base.as_os_str().len();
    for entry in fs::read_dir(base).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let bytes = name.as_encoded_bytes();
        if bytes.first() != Some(&b'.') {
            continue;
        }
        let Some(tool) = Tool::ALL.into_iter().find(|tool| bytes.starts_with(tool.folder().as_bytes())) else {
            continue;
        };
        let mut path = PathBuf::with_capacity(base_len + bytes.len() + 1);
        path.push(base);
        path.push(&name);
        entries.push(DotEntry { tool, name, path });
    }
    entries
}

#[cfg(unix)]
pub(crate) fn push_stack(buf: &mut [u8; 512], dir_len: usize, part: &[u8]) -> Option<usize> {
    if part.is_empty() {
        return Some(dir_len);
    }
    if part.first() == Some(&b'/') && dir_len > 0 {
        return None;
    }
    let mut len = dir_len;
    if len > 0 && buf[len - 1] != b'/' {
        if len >= buf.len() {
            return None;
        }
        buf[len] = b'/';
        len += 1;
    }
    let end = len.checked_add(part.len())?;
    if end > buf.len() {
        return None;
    }
    buf[len..end].copy_from_slice(part);
    Some(end)
}

#[cfg(unix)]
fn has_sign_in_buf(tool: Tool, buf: &mut [u8; 512], dir_len: usize) -> bool {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    for sign in tool.manual().signs {
        if let Some(len) = push_stack(buf, dir_len, sign.as_bytes()) {
            if Path::new(OsStr::from_bytes(&buf[..len])).exists() {
                return true;
            }
        } else if Path::new(OsStr::from_bytes(&buf[..dir_len])).join(sign).exists() {
            return true;
        }
    }
    false
}

#[cfg(unix)]
pub(crate) fn has_sign_in(tool: Tool, path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let mut buf = [0u8; 512];
    if let Some(dir_len) = push_stack(&mut buf, 0, path.as_os_str().as_bytes()) {
        return has_sign_in_buf(tool, &mut buf, dir_len);
    }
    let mut probe = path.to_path_buf();
    for sign in tool.manual().signs {
        probe.push(sign);
        let found = probe.exists();
        probe.pop();
        if found {
            return true;
        }
    }
    false
}

#[cfg(not(unix))]
pub(crate) fn has_sign_in(tool: Tool, path: &Path) -> bool {
    let mut probe = path.to_path_buf();
    for sign in tool.manual().signs {
        probe.push(sign);
        let found = probe.exists();
        probe.pop();
        if found {
            return true;
        }
    }
    false
}

#[cfg(unix)]
fn runs_on_path(candidate: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    candidate.metadata().is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
        && (candidate.is_absolute() || path::absolute(candidate).is_ok())
}

#[cfg(not(unix))]
fn runs_on_path(candidate: &Path) -> bool {
    candidate.is_file() && (candidate.is_absolute() || path::absolute(candidate).is_ok())
}

#[cfg(unix)]
fn installed_tools() -> [bool; 4] {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let mut found = [false; 4];
    let Some(paths) = env::var_os("PATH") else { return found };
    let mut remaining = found.len();
    let mut buf = [0u8; 512];
    let mut overflow = PathBuf::new();
    let mut seen_small = [&[][..]; 32];
    let mut seen_len = 0usize;
    let mut seen_big: Option<HashSet<&[u8]>> = None;
    for seg in paths.as_bytes().split(|&byte| byte == b':') {
        let is_new = if let Some(big) = seen_big.as_mut() {
            big.insert(seg)
        } else if seen_small[..seen_len].contains(&seg) {
            false
        } else if seen_len < seen_small.len() {
            seen_small[seen_len] = seg;
            seen_len += 1;
            true
        } else {
            let mut big = HashSet::with_capacity(64);
            big.extend(seen_small.iter().copied());
            let inserted = big.insert(seg);
            seen_big = Some(big);
            inserted
        };
        if !is_new {
            continue;
        }
        if let Some(dir_len) = push_stack(&mut buf, 0, seg)
            && dir_len + 6 <= buf.len()
        {
            for (slot, tool) in Tool::ALL.iter().enumerate() {
                if found[slot] {
                    continue;
                }
                let name = tool.name().as_bytes();
                let Some(len) = push_stack(&mut buf, dir_len, name) else { continue };
                if runs_on_path(Path::new(OsStr::from_bytes(&buf[..len]))) {
                    found[slot] = true;
                    remaining -= 1;
                    if remaining == 0 {
                        return found;
                    }
                }
            }
        } else {
            overflow.clear();
            if !seg.is_empty() {
                overflow.push(OsStr::from_bytes(seg));
            }
            for (slot, tool) in Tool::ALL.iter().enumerate() {
                if found[slot] {
                    continue;
                }
                overflow.push(tool.name());
                if runs_on_path(&overflow) {
                    found[slot] = true;
                    remaining -= 1;
                    if remaining == 0 {
                        return found;
                    }
                }
                overflow.pop();
            }
        }
    }
    found
}

#[cfg(not(unix))]
fn installed_tools() -> [bool; 4] {
    let Some(paths) = env::var_os("PATH") else { return [false; 4] };
    let dirs: Vec<PathBuf> = env::split_paths(&paths).collect();
    installed_in(&dirs)
}

#[cfg(not(unix))]
pub(crate) fn installed_in(paths: &[PathBuf]) -> [bool; 4] {
    let mut found = [false; 4];
    let mut remaining = found.len();
    let mut candidate = PathBuf::new();
    #[cfg(windows)]
    let mut name = OsString::new();
    for folder in paths {
        candidate.clear();
        candidate.push(folder);
        for (slot, tool) in Tool::ALL.iter().enumerate() {
            if found[slot] {
                continue;
            }
            #[cfg(windows)]
            let hit = ["exe", "cmd", "bat"].iter().any(|end| {
                name.clear();
                name.push(tool.name());
                name.push(".");
                name.push(end);
                candidate.push(&name);
                let ok = runs_on_path(&candidate);
                candidate.pop();
                ok
            });
            #[cfg(not(windows))]
            let hit = {
                candidate.push(tool.name());
                let ok = runs_on_path(&candidate);
                candidate.pop();
                ok
            };
            if hit {
                found[slot] = true;
                remaining -= 1;
                if remaining == 0 {
                    return found;
                }
            }
        }
    }
    found
}

pub(crate) fn homes_from(installed: [bool; 4], dots: &[DotEntry], names: &BTreeMap<String, String>) -> Vec<Home> {
    let installed_count = installed.iter().filter(|&&on| on).count();
    if installed_count == 0 {
        return Vec::new();
    }
    let mut by_tool: [Vec<(String, PathBuf)>; 4] = Default::default();
    for entry in dots {
        let slot = tool_slot(entry.tool);
        if !installed[slot] {
            continue;
        }
        let prefix = entry.tool.folder();
        let Some(rest) = entry.name.to_str().and_then(|name| name.strip_prefix(prefix)) else {
            continue;
        };
        if has_sign_in(entry.tool, &entry.path) {
            by_tool[slot].push((rest.to_owned(), entry.path.clone()));
        }
    }
    let cap = installed_count + by_tool.iter().map(Vec::len).sum::<usize>();
    let mut homes = Vec::with_capacity(cap);
    for (slot, found) in by_tool.into_iter().enumerate() {
        if !installed[slot] {
            continue;
        }
        let tool = Tool::ALL[slot];
        homes.push(Home { tool, name: "main".into(), path: None, known: None });
        let more = prune(tool, found);
        homes.extend(more.into_iter().map(|(name, path)| Home { tool, name, path: Some(path), known: None }));
    }
    label(&mut homes, names);
    homes
}

pub fn homes(names: &BTreeMap<String, String>) -> Vec<Home> {
    let Some(base) = env::home_dir() else { return Vec::new() };
    let installed = installed_tools();
    let installed_count = installed.iter().filter(|&&on| on).count();
    if installed_count == 0 {
        return Vec::new();
    }
    let mut by_tool: [Vec<(String, PathBuf)>; 4] = Default::default();
    if let Ok(entries) = fs::read_dir(&base) {
        #[cfg(unix)]
        let (mut buf, base_len) = {
            use std::os::unix::ffi::OsStrExt;
            let mut buf = [0u8; 512];
            let base_len = push_stack(&mut buf, 0, base.as_os_str().as_bytes());
            (buf, base_len)
        };
        let mut probe = PathBuf::new();
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let bytes = file_name.as_encoded_bytes();
            if bytes.first() != Some(&b'.') {
                continue;
            }
            for (slot, &tool) in Tool::ALL.iter().enumerate() {
                if !installed[slot] {
                    continue;
                }
                let prefix = tool.folder();
                if bytes.starts_with(prefix.as_bytes()) {
                    let Some(rest) = file_name.to_str().and_then(|name| name.strip_prefix(prefix)) else {
                        break;
                    };
                    #[cfg(unix)]
                    {
                        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
                        if let Some(base_len) = base_len
                            && let Some(dir_len) = push_stack(&mut buf, base_len, bytes)
                        {
                            if has_sign_in_buf(tool, &mut buf, dir_len) {
                                let path = PathBuf::from(OsStr::from_bytes(&buf[..dir_len]));
                                by_tool[slot].push((rest.to_owned(), path));
                            }
                            break;
                        }
                    }
                    if probe.as_os_str().is_empty() {
                        probe = base.clone();
                    }
                    probe.push(&file_name);
                    if has_sign_in(tool, &probe) {
                        by_tool[slot].push((rest.to_owned(), probe.clone()));
                    }
                    probe.pop();
                    break;
                }
            }
        }
    }
    let cap = installed_count + by_tool.iter().map(Vec::len).sum::<usize>();
    let mut homes = Vec::with_capacity(cap);
    for (slot, found) in by_tool.into_iter().enumerate() {
        if !installed[slot] {
            continue;
        }
        let tool = Tool::ALL[slot];
        homes.push(Home { tool, name: "main".into(), path: None, known: None });
        let more = prune(tool, found);
        homes.extend(more.into_iter().map(|(name, path)| Home { tool, name, path: Some(path), known: None }));
    }
    label(&mut homes, names);
    homes
}

fn label(homes: &mut [Home], names: &BTreeMap<String, String>) {
    apart(homes);
    if names.is_empty() {
        return;
    }
    let mut key = String::new();
    let mut changed = false;
    for home in homes.iter_mut() {
        key.clear();
        key.push_str(home.tool.name());
        key.push(' ');
        key.push_str(&home.name);
        if let Some(name) = names.get(key.as_str())
            && home.name != *name
        {
            home.name.clone_from(name);
            changed = true;
        }
    }
    if changed {
        apart(homes);
    }
}

fn apart(homes: &mut [Home]) {
    if homes.len() <= 1 {
        return;
    }
    let has_dup = if homes.len() <= 16 {
        (0..homes.len()).any(|i| {
            let left = (homes[i].tool, homes[i].name.as_str());
            homes[i + 1..].iter().any(|right| left == (right.tool, right.name.as_str()))
        })
    } else {
        let mut seen = HashSet::with_capacity(homes.len());
        homes.iter().any(|home| !seen.insert((home.tool.name(), home.name.as_str())))
    };
    if !has_dup {
        return;
    }
    let all: HashSet<String> = homes
        .iter()
        .map(|home| {
            let tool = home.tool.name();
            let mut title = String::with_capacity(tool.len() + 1 + home.name.len());
            title.push_str(tool);
            title.push(' ');
            title.push_str(&home.name);
            title
        })
        .collect();
    let mut taken = HashSet::with_capacity(homes.len());
    let mut title = String::new();
    for home in homes.iter_mut() {
        title.clear();
        title.push_str(home.tool.name());
        title.push(' ');
        title.push_str(&home.name);
        if taken.contains(title.as_str()) {
            loop {
                title.push_str("-2");
                home.name.push_str("-2");
                if !all.contains(title.as_str()) && !taken.contains(title.as_str()) {
                    break;
                }
            }
        }
        taken.insert(title.clone());
    }
}

#[cfg(unix)]
pub fn there(title: &str, base: &Path) -> bool {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let Some((tool, name)) = title.split_once(' ') else { return false };
    let Some(tool) = Tool::ALL.into_iter().find(|known| known.name() == tool) else { return false };
    if name == "main" {
        return true;
    }
    let prefix = tool.folder();
    let mut buf = [0u8; 512];
    if let Some(dir_len) = push_stack(&mut buf, 0, base.as_os_str().as_bytes())
        && let Some(prefix_len) = push_stack(&mut buf, dir_len, prefix.as_bytes())
    {
        let check = |buf: &mut [u8; 512], name: &str| {
            let end = prefix_len.checked_add(name.len())?;
            if name.as_bytes().first() == Some(&b'/') || end > buf.len() {
                return None;
            }
            buf[prefix_len..end].copy_from_slice(name.as_bytes());
            Some(Path::new(OsStr::from_bytes(&buf[..end])).exists())
        };
        if let Some(hit) = check(&mut buf, name) {
            if hit {
                return true;
            }
            if name.trim_end_matches("-2") == "main"
                && let Some(hit) = check(&mut buf, "main")
            {
                return hit;
            }
            return false;
        }
    }
    let mut probe = PathBuf::with_capacity(base.as_os_str().len() + prefix.len() + name.len() + 2);
    let mut text = String::with_capacity(prefix.len() + name.len());
    let is = |name: &str, probe: &mut PathBuf, text: &mut String| {
        text.clear();
        text.push_str(prefix);
        text.push_str(name);
        probe.clear();
        probe.push(base);
        probe.push(text.as_str());
        probe.exists()
    };
    is(name, &mut probe, &mut text) || (name.trim_end_matches("-2") == "main" && is("main", &mut probe, &mut text))
}

#[cfg(not(unix))]
pub fn there(title: &str, base: &Path) -> bool {
    let Some((tool, name)) = title.split_once(' ') else { return false };
    let Some(tool) = Tool::ALL.into_iter().find(|known| known.name() == tool) else { return false };
    if name == "main" {
        return true;
    }
    let prefix = tool.folder();
    let mut probe = PathBuf::with_capacity(base.as_os_str().len() + prefix.len() + name.len() + 2);
    let mut buf = String::with_capacity(prefix.len() + name.len());
    let is = |name: &str, probe: &mut PathBuf, buf: &mut String| {
        buf.clear();
        buf.push_str(prefix);
        buf.push_str(name);
        probe.clear();
        probe.push(base);
        probe.push(buf.as_str());
        probe.exists()
    };
    is(name, &mut probe, &mut buf) || (name.trim_end_matches("-2") == "main" && is("main", &mut probe, &mut buf))
}

fn used(tool: Tool, path: &Path) -> bool {
    let signs = tool.manual().used;
    if !signs.is_empty() {
        #[cfg(unix)]
        {
            use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
            let mut buf = [0u8; 512];
            if let Some(dir_len) = push_stack(&mut buf, 0, path.as_os_str().as_bytes()) {
                for sign in signs {
                    let hit = match push_stack(&mut buf, dir_len, sign.as_bytes()) {
                        Some(end) => Path::new(OsStr::from_bytes(&buf[..end])).exists(),
                        None => path.join(sign).exists(),
                    };
                    if hit {
                        return true;
                    }
                }
                return tool == Tool::Claude && claude::used(path);
            }
        }
        let mut probe = PathBuf::with_capacity(path.as_os_str().len() + 32);
        probe.push(path);
        for sign in signs {
            probe.push(sign);
            let hit = probe.exists();
            probe.clear();
            probe.push(path);
            if hit {
                return true;
            }
        }
    }
    tool == Tool::Claude && claude::used(path)
}

fn prune(tool: Tool, mut found: Vec<(String, PathBuf)>) -> Vec<(String, PathBuf)> {
    if found.is_empty() {
        return found;
    }
    let mut targets = HashSet::new();
    let mut seen_dirs = HashSet::new();
    let mut entry_path = PathBuf::new();
    let mut dir_buf = PathBuf::new();
    for (_, path) in &found {
        let Ok(entries) = fs::read_dir(path) else { continue };
        entry_path.clear();
        entry_path.push(path);
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|kind| kind.is_symlink()) {
                continue;
            }
            entry_path.push(entry.file_name());
            let link = fs::read_link(&entry_path);
            entry_path.pop();
            if let Ok(link) = link {
                let dir = if link.is_absolute() {
                    link.parent()
                } else {
                    dir_buf.clear();
                    dir_buf.push(&entry_path);
                    dir_buf.push(&link);
                    dir_buf.parent()
                };
                if let Some(dir) = dir
                    && !seen_dirs.contains(dir)
                {
                    seen_dirs.insert(dir.to_path_buf());
                    if let Ok(real) = fs::canonicalize(dir) {
                        targets.insert(real);
                    }
                }
            }
        }
    }
    if !targets.is_empty() {
        found.retain(|(_, path)| {
            (!targets.contains(path) && !fs::canonicalize(path).is_ok_and(|real| targets.contains(&real)))
                || used(tool, path)
        });
    }
    found.sort();
    found
}

#[cfg(test)]
fn folders(base: &Path, tool: Tool) -> Vec<(String, PathBuf)> {
    let prefix = tool.folder();
    let mut found = Vec::new();
    if let Ok(entries) = fs::read_dir(base) {
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            if let Some(rest) = file_name.to_str().and_then(|name| name.strip_prefix(prefix)) {
                let path = entry.path();
                if tool.is_account(&path) {
                    found.push((rest.to_owned(), path));
                }
            }
        }
    }
    prune(tool, found)
}

fn window(minutes: i64, used: f64, resets_at: Option<Timestamp>, now: Timestamp) -> Result<Option<Window>, Trouble> {
    let untouched = used == 0.0 && minutes >= WEEK;
    let resets_at = resets_at.or_else(|| untouched.then(|| now + SignedDuration::from_mins(minutes)));
    match resets_at {
        Some(resets_at) => Ok(Some(Window { minutes, used, resets_at })),
        None if used == 0.0 => Ok(None),
        None => Err(Trouble("a used window without a reset".into())),
    }
}

fn sound(quota: Quota) -> Result<Quota, Trouble> {
    if quota.pools.iter().all(|pool| pool.windows.is_empty()) {
        return Err(Trouble("no quota in the answer".into()));
    }
    if quota.pools.iter().flat_map(|pool| &pool.windows).any(|window| !(0.0..=100.0).contains(&window.used)) {
        return Err(Trouble("a percentage outside 0 to 100".into()));
    }
    Ok(quota)
}

fn blame(said: &Said, trouble: Trouble) -> Trouble {
    match said.err.lines().find(|line| !line.trim().is_empty()) {
        Some(line) if said.out.trim().is_empty() => {
            let mut out = String::with_capacity(line.len());
            for (at, word) in line.split_whitespace().enumerate() {
                if at > 0 {
                    out.push(' ');
                }
                if word.contains('@') {
                    out.push_str(&masked(word, '*'));
                } else {
                    out.push_str(word);
                }
            }
            Trouble(out)
        }
        _ => trouble,
    }
}

fn title(name: &str) -> String {
    let mut letters = name.split(['_', '-', ' ']).next().unwrap_or_default().chars();
    letters.next().map_or(String::new(), |first| first.to_uppercase().chain(letters).collect())
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::ffi::OsString;

    use super::*;

    fn parse(tool: Tool, answer: &str, now: Timestamp) -> Result<Quota, Trouble> {
        let quota = match tool {
            Tool::Claude => claude::parse(answer, now),
            Tool::Codex => codex::parse(answer, now),
            Tool::Agy => agy::parse(answer, now),
            Tool::Colab => Ok(Quota::default()),
        }?;
        sound(quota)
    }

    fn now() -> Timestamp {
        Timestamp::constant(1_798_722_000, 0)
    }

    fn read(tool: Tool, answer: &str) -> Quota {
        parse(tool, answer, now()).unwrap_or_else(|err| unreachable!("{err}"))
    }

    fn said(result: &str) -> Result<Quota, Trouble> {
        parse(Tool::Claude, &serde_json::json!({ "result": result }).to_string(), now())
    }

    #[test]
    fn claude_text_becomes_quota() {
        let quota = read(Tool::Claude, include_str!("../../answers/claude-2.1.358.json"));
        assert_eq!(quota.pools.len(), 2);
        assert_eq!(quota.pools[0].windows[0].used, 64.0);
        assert_eq!(quota.pools[0].windows[0].resets_at.to_string(), "2027-01-02T03:00:00Z");
        assert_eq!(quota.pools[1].part_of.as_deref(), Some("all"));
    }

    #[test]
    fn the_quick_claude_answer_says_the_same_as_the_text() {
        let quick = claude::quick(include_str!("../../answers/claude-2.1.358-get-usage.json"), now());
        let quota = quick.and_then(sound).unwrap_or_else(|err| unreachable!("{err}"));
        assert_eq!(quota, read(Tool::Claude, include_str!("../../answers/claude-2.1.358.json")));
        let odd = |answer: &str| claude::quick(answer, now()).is_err();
        assert!(odd("") && odd(r#"{"type":"control_response","response":{"subtype":"error","error":"no"}}"#));
    }

    #[test]
    fn claude_without_quota_is_trouble() {
        let answer = include_str!("../../answers/claude-2.1.358-no-quota.json");
        assert_eq!(parse(Tool::Claude, answer, now()), Err(Trouble("no quota in the answer".into())));
    }

    #[test]
    fn a_changed_claude_line_is_trouble_and_never_a_guess() {
        assert!(said("Current week (all models): 64% used · resets soon").is_err());
        assert!(said("Current month (all models): 64% used · resets Jan 2, 2027 at 10am (UTC)").is_err());
    }

    #[test]
    fn a_claude_time_without_a_date_is_the_next_one() {
        let at = |text: &str| said(text).map(|quota| quota.pools[0].windows[0].resets_at.to_string());
        assert_eq!(at("Current session: 5% used · resets 2:30pm (UTC)"), Ok("2026-12-31T14:30:00Z".into()));
        assert_eq!(at("Current session: 5% used · resets 1am (UTC)"), Ok("2027-01-01T01:00:00Z".into()));
        assert_eq!(at("Current week: 5% used · resets Jan 3 at 9am (UTC)"), Ok("2027-01-03T09:00:00Z".into()));
    }

    #[test]
    fn a_claude_reset_that_just_passed_is_not_a_day_or_a_year_away() {
        let at = |now: &str, text: &str| {
            let now = now.parse().unwrap_or_default();
            let answer = serde_json::json!({ "result": text }).to_string();
            claude::parse(&answer, now).map(|quota| quota.pools[0].windows[0].resets_at.to_string())
        };
        let session = "Current session: 5% used · resets 2pm (UTC)";
        assert_eq!(at("2026-12-31T14:00:30Z", session), Ok("2026-12-31T14:00:00Z".into()));
        let week = |when: &str| format!("Current week: 5% used · resets {when} (UTC)");
        assert_eq!(at("2026-12-31T14:00:30Z", &week("Dec 31 at 2pm")), Ok("2026-12-31T14:00:00Z".into()));
        assert_eq!(at("2027-01-01T00:00:30Z", &week("Dec 31 at 11:59pm")), Ok("2026-12-31T23:59:00Z".into()));
        assert_eq!(at("2026-12-31T14:00:30Z", &week("2pm")), Ok("2027-01-01T14:00:00Z".into()));
    }

    #[test]
    fn codex_answer_becomes_quota() {
        let quota = read(Tool::Codex, include_str!("../../answers/codex-0.180.0.json"));
        assert_eq!((quota.pools[0].windows[0].used, quota.pools[0].windows[0].minutes), (32.0, WEEK));
        assert_eq!(quota.banked.len(), 2);
        assert!(quota.banked[0].expires_at.is_some() && quota.banked[1].expires_at.is_none());
    }

    #[test]
    fn agy_answer_becomes_quota() {
        let quota = read(Tool::Agy, include_str!("../../answers/agy-1.6.7.json"));
        let names: Vec<&str> = quota.pools.iter().map(|pool| pool.name.as_str()).collect();
        assert_eq!(names, ["gemini", "others"]);
        assert_eq!(quota.pools[0].long().map(|window| window.used), Some(52.6));
        assert_eq!(quota.pools[0].short().map(|window| window.minutes), Some(300));
    }

    #[test]
    fn an_untouched_agy_window_has_no_reset_yet() {
        let bucket = |left: f64| {
            let bucket = format!(r#"{{"window":"5h","remaining_fraction":{left}}}"#);
            let week = r#"{"window":"weekly","remaining_fraction":0.5,"reset_time":"2027-01-02T00:00:00Z"}"#;
            let group = format!(r#"{{"name":"Gemini Models","buckets":[{week},{bucket}]}}"#);
            parse(Tool::Agy, &format!(r#"{{"command":{{"data":{{"groups":[{group}]}}}}}}"#), now())
        };
        assert_eq!(bucket(1.0).map(|quota| quota.pools[0].windows.len()), Ok(1));
        assert!(bucket(0.4).is_err());
        let week = r#"{"window":"weekly","remaining_fraction":0,"reset_time":"2027-01-02T00:00:00Z"}"#;
        let off = r#"{"window":"5h","disabled":true,"remaining_fraction":0}"#;
        let group = format!(r#"{{"name":"Claude and GPT models","buckets":[{week},{off}]}}"#);
        let empty = parse(Tool::Agy, &format!(r#"{{"command":{{"data":{{"groups":[{group}]}}}}}}"#), now());
        assert_eq!(empty.map(|quota| quota.pools[0].windows.len()), Ok(1));
    }

    #[test]
    fn agy_says_who_it_is_when_a_session_opens() {
        assert_eq!(agy::email("Signed in as chef@example.com (Google OAuth).").as_deref(), Some("chef@example.com"));
        assert_eq!(agy::email("Error: not signed in"), None);
        for (id, plan) in [("g1-ultra-tier", "Ultra"), ("g1-pro-tier", "Pro"), ("free-tier", "Free")] {
            let tier = format!(r#"{{"tier":{{"id":"{id}","name":"Google AI"}}}}"#);
            let answer = format!(
                r#"{{"id":0,"result":{{}}}}
{{"id":1,"result":{{"sessionId":"a-1","_meta":{{"antigravity":{tier}}}}}}}"#
            );
            assert_eq!(agy::tier(&answer), Some((plan.into(), "a-1".into())));
        }
        assert_eq!(agy::tier(r#"{"id":1,"error":{"message":"Authentication required"}}"#), None);
    }

    #[test]
    fn an_added_agy_account_never_shares_the_login_of_the_main_one() {
        let home = Home { tool: Tool::Agy, name: "work".into(), path: Some("/x/.gemini-work".into()), known: None };
        let Ok(command) = home.command() else { return };
        assert!(command.get_args().any(|arg| arg == "--gemini_dir=/x/.gemini-work"));
        assert!(command.get_envs().any(|(name, on)| name == "AGY_CLI_FORCE_FILE_TOKEN_STORAGE" && on.is_some()));
        assert_eq!(command.get_program() == "/usr/bin/sandbox-exec", cfg!(target_os = "macos"));
    }

    #[cfg(unix)]
    #[test]
    fn a_tool_is_sent_to_its_own_folder_and_asked_to_renew_nothing() -> std::io::Result<()> {
        let test = "tools::tests::a_tool_is_sent_to_its_own_folder_and_asked_to_renew_nothing";
        let codex = r#"head -n 4 > "$HOME/said"; echo '{"id":0,"result":{}}'; echo '{"id":1,"result":{"account":null}}'; echo '{"id":2,"error":{}}'"#;
        let programs = [("claude", ""), ("codex", codex), ("colab", "touch \"$HOME/asked\"")];
        let Some(base) = crate::shell::tests::den(test, &programs)? else { return Ok(()) };
        let home = |tool: Tool, added: bool| Home {
            tool,
            name: "x".into(),
            path: added.then(|| base.join(format!("{}x", tool.folder()))),
            known: None,
        };
        for (tool, folder, words) in
            [(Tool::Claude, "CLAUDE_CONFIG_DIR", &["auth", "login"][..]), (Tool::Codex, "CODEX_HOME", &["login"])]
        {
            for added in [false, true] {
                let home = home(tool, added);
                for command in [home.command(), home.login(), home.start(Mode::Auto, &[])] {
                    let set = (folder.as_ref(), home.path.as_ref().map(|path| path.as_os_str()));
                    assert!(command.is_ok_and(|command| command.get_envs().any(|known| known == set)), "{folder}");
                }
                assert!(home.login().is_ok_and(|command| command.get_args().eq(words.iter().copied())));
            }
        }
        assert!(!home(Tool::Codex, true).read(&Shell::default()).signed_in);
        let said = fs::read_to_string(base.join("said"))?;
        assert!(said.contains(r#""refreshToken":false"#) && !said.contains("true"), "{said}");
        assert!(!home(Tool::Colab, true).read(&Shell::default()).signed_in && !base.join("asked").exists());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn cook_started_by_an_added_agy_account_still_finds_the_main_login() -> std::io::Result<()> {
        let test = "tools::tests::cook_started_by_an_added_agy_account_still_finds_the_main_login";
        let Some(base) = crate::shell::tests::den(test, &[("agy", "")])? else { return Ok(()) };
        let home = |path: Option<PathBuf>| Home { tool: Tool::Agy, name: "x".into(), path, known: None };
        let freed =
            home(None).command().is_ok_and(|command| command.get_envs().any(|set| set == (FORCED.as_ref(), None)));
        if env::var_os(FORCED).is_some() {
            assert_eq!(freed, env::var_os(INSIDE).is_some());
            return Ok(());
        }
        assert!(!freed);
        let inner = home(Some(base.join(".gemini-work"))).start(Mode::Auto, &[]);
        let inner: Vec<(OsString, OsString)> = inner
            .iter()
            .flat_map(|command| command.get_envs())
            .filter_map(|(name, value)| Some((name.to_owned(), value?.to_owned())))
            .collect();
        assert!(inner.iter().any(|(name, _)| name == INSIDE), "{inner:?}");
        for set in [inner, vec![(FORCED.into(), "1".into())]] {
            let said = Command::new(env::current_exe()?).args([test, "--exact", "--nocapture"]).envs(set).output()?;
            assert!(said.status.success(), "{}", String::from_utf8_lossy(&said.stderr));
        }
        Ok(())
    }

    #[test]
    fn a_plan_is_one_word() {
        let mut account = Account::blank(Tool::Claude, "main".into(), None);
        for (name, plan) in [("max_20x", "Ultra"), ("max_5x", "Max"), ("max", "Max"), ("pro", "Pro")] {
            let answer = format!(r#"{{"loggedIn":true,"subscriptionType":"max","planTier":"{name}"}}"#);
            assert_eq!(claude::login(&answer, &mut account), Ok(()));
            assert_eq!(account.plan.as_deref(), Some(plan));
        }
        assert_eq!(claude::login(r#"{"loggedIn":false}"#, &mut account), Ok(()));
        assert!(!account.signed_in && account.plan.is_none());
        for (name, plan) in [("free", "Free"), ("go", "Go"), ("plus", "Plus"), ("prolite", "Pro"), ("team", "Business")]
        {
            let answer = format!(r#"{{"id":1,"result":{{"account":{{"planType":"{name}"}}}}}}"#);
            assert_eq!(codex::login(&answer, &mut account), Ok(()));
            assert_eq!(account.plan.as_deref(), Some(plan));
        }
        assert_eq!(codex::login(r#"{"id":1,"result":{"account":null}}"#, &mut account), Ok(()));
        assert!(!account.signed_in);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_the_others_link_into_is_listed_only_if_someone_signed_in_there() -> std::io::Result<()> {
        let base = env::temp_dir().join(format!("cook-homes-{}", std::process::id()));
        for (name, text) in [("work", "{}"), ("shared", "{}"), ("home", r#"{"oauthAccount":{}}"#)] {
            fs::create_dir_all(base.join(format!(".claude-{name}")))?;
            fs::write(base.join(format!(".claude-{name}/.claude.json")), text)?;
        }
        fs::create_dir_all(base.join(".claude-empty"))?;
        std::os::unix::fs::symlink("../.claude-shared/plans", base.join(".claude-work/plans"))?;
        std::os::unix::fs::symlink(base.join(".claude-home/skills"), base.join(".claude-work/skills"))?;
        let names: Vec<String> = folders(&base, Tool::Claude).into_iter().map(|(name, _)| name).collect();
        fs::remove_dir_all(&base)?;
        assert_eq!(names, ["home", "work"]);
        Ok(())
    }

    #[test]
    fn two_accounts_never_share_a_name() {
        let home = |name: &str, path: Option<&str>| Home {
            tool: Tool::Codex,
            name: name.into(),
            path: path.map(Into::into),
            known: None,
        };
        let mut homes =
            [home("main", None), home("main", Some("/x/.codex-main")), home("work", Some("/x/.codex-work"))];
        label(&mut homes, &BTreeMap::from([("codex main".into(), "work".into())]));
        let names: HashSet<String> = homes.iter().map(Home::title).collect();
        assert_eq!(names.len(), 3, "{names:?}");
        let mut homes =
            [home("main", None), home("main", Some("/x/.codex-main")), home("main-2", Some("/x/.codex-main-2"))];
        label(&mut homes, &BTreeMap::from([("codex main-2".into(), "client".into())]));
        assert_eq!(homes.map(|home| home.name), ["main", "main-2-2", "client"]);
        let mut homes = ["a", "b", "c"].map(|name| home(name, Some("/x")));
        label(&mut homes, &["a", "b", "c"].map(|name| (format!("codex {name}"), "same".into())).into());
        assert_eq!(homes.map(|home| home.name), ["same", "same-2", "same-2-2"]);
    }

    #[test]
    fn a_name_cook_made_up_for_a_folder_called_main_is_not_forgotten() -> std::io::Result<()> {
        let base = env::temp_dir().join(format!("cook-there-{}", std::process::id()));
        fs::create_dir_all(base.join(".codex-main"))?;
        let known = ["codex main-2", "codex main-2-2", "codex gone-2"].map(|title| there(title, &base));
        fs::remove_dir_all(base)?;
        assert_eq!(known, [true, true, false]);
        Ok(())
    }

    #[test]
    fn the_words_of_a_tool_show_no_email() {
        let said = Said { out: String::new(), err: "no units for chef@example.com today\n".into() };
        assert_eq!(blame(&said, Trouble("x".into())), Trouble("no units for c**f@ex** today".into()));
    }

    #[test]
    fn a_week_nobody_touched_is_full_and_a_used_one_needs_its_reset() {
        let week = window(WEEK, 0.0, None, now());
        assert!(week.is_ok_and(|week| week.is_some_and(|week| week.left() == 100.0 && week.resets_at > now())));
        assert_eq!(window(300, 0.0, None, now()), Ok(None));
        assert!(window(WEEK, 3.0, None, now()).is_err());
        assert!(said("Current week (all models): 0% used").is_ok_and(|quota| quota.pools[0].windows.len() == 1));
        assert!(said("Current week (all models): 4% used").is_err());
    }

    #[test]
    fn a_mode_becomes_the_flags_of_its_tool() {
        for tool in Tool::ALL.into_iter().filter(|tool| *tool != Tool::Colab) {
            let Ok(command) =
                (Home { tool, name: "main".into(), path: None, known: None }).start(Mode::Yolo, &["hi".into()])
            else {
                continue;
            };
            let args: Vec<_> = command.get_args().filter_map(|arg| arg.to_str()).collect();
            assert!(args[0].starts_with("--dangerously-") && args[1] == "hi");
        }
    }
}
