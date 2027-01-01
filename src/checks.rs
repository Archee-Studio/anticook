use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    env, fs,
    io::{self, Read},
    path::{self, Path, PathBuf},
};

use jiff::{Timestamp, ToSpan};

#[cfg(unix)]
use crate::tools::push_stack;
use crate::{
    quota::{Status, Tool, minutes, span},
    share::{self, DirKind, Drift, HomeScan, LinkState, Part},
    store::Picks,
    tools::{DotEntry, FORCED, Home, INSIDE, Mode, claude, codex, colab, has_sign_in, scan_home_dots, there},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Cure {
    Itself,
    Agent,
    You,
    Know,
}

#[derive(Debug, Clone)]
pub struct Finding {
    pub who: String,
    pub says: String,
    pub cure: Cure,
    pub part: Option<Part>,
}

pub struct Facts {
    pub base: PathBuf,
    pub state: Option<PathBuf>,
    pub env: HashMap<String, String>,
    pub path: Vec<PathBuf>,
    pub homes: Vec<Home>,
    pub picks: Picks,
    pub status: Option<Status>,
    pub now: Timestamp,
}

const SYSTEM: [(&str, &str); 2] = [
    ("WSLENV", "check that it passes the account folders to Windows"),
    ("SNAP", "a Snap keeps its own home, so names may be lost"),
];

fn over() -> impl Iterator<Item = (&'static str, &'static str)> {
    Tool::ALL.into_iter().flat_map(|tool| tool.manual().over).copied().chain(SYSTEM)
}

fn env_from_process() -> HashMap<String, String> {
    let mut env = HashMap::new();
    for name in over().map(|(name, _)| name).chain([
        INSIDE,
        "SSH_CONNECTION",
        "DISPLAY",
        "WAYLAND_DISPLAY",
        "DBUS_SESSION_BUS_ADDRESS",
        "WSL_DISTRO_NAME",
        "USER",
    ]) {
        if let Some(value) = env::var_os(name).and_then(|value| value.into_string().ok()) {
            env.insert(name.to_owned(), value);
        }
    }
    env
}

impl Facts {
    pub fn here(picks: &Picks, homes: Vec<Home>, status: Option<Status>, state: Option<PathBuf>) -> Option<Self> {
        let base = env::home_dir()?;
        let path = env::var_os("PATH").map(|raw| env::split_paths(&raw).collect()).unwrap_or_default();
        Some(Self::from_parts(base, state, path, homes, picks.clone(), status, Timestamp::now()))
    }

    pub(crate) fn from_parts(
        base: PathBuf,
        state: Option<PathBuf>,
        path: Vec<PathBuf>,
        homes: Vec<Home>,
        picks: Picks,
        status: Option<Status>,
        now: Timestamp,
    ) -> Self {
        let env = env_from_process();
        Self::new(base, state, env, path, homes, picks, status, now)
    }

    #[expect(clippy::too_many_arguments, reason = "one line per fact")]
    pub fn new(
        base: PathBuf,
        state: Option<PathBuf>,
        env: HashMap<String, String>,
        path: Vec<PathBuf>,
        homes: Vec<Home>,
        picks: Picks,
        mut status: Option<Status>,
        now: Timestamp,
    ) -> Self {
        if let Some(status) = status.as_mut() {
            if picks.hidden.is_empty() {
                for account in &mut status.accounts {
                    account.hidden = false;
                }
            } else {
                let mut key = String::new();
                for account in &mut status.accounts {
                    key.clear();
                    key.push_str(account.tool.name());
                    key.push(' ');
                    key.push_str(&account.name);
                    account.hidden = picks.hidden.contains(&key);
                }
            }
        }
        Self { base, state, env, path, homes, picks, status, now }
    }

    fn homes_of(&self, tool: Tool) -> impl Iterator<Item = &Home> {
        self.homes.iter().filter(move |home| home.tool == tool)
    }

    fn has_tool(&self, tool: Tool) -> bool {
        self.homes.iter().any(|home| home.tool == tool)
    }

    fn folder(&self, home: &Home) -> PathBuf {
        share::folder(home, &self.base)
    }

    fn set(&self, name: &str) -> Option<&str> {
        self.env.get(name).map(String::as_str).filter(|value| on(value))
    }

    fn signed_in(&self, home: &Home) -> bool {
        let known = self.status.as_ref().and_then(|status| status.accounts.iter().find(|account| home.is(account)));
        known.is_none_or(|account| account.signed_in)
    }
}

fn tool_index(tool: Tool) -> usize {
    match tool {
        Tool::Claude => 0,
        Tool::Codex => 1,
        Tool::Agy => 2,
        Tool::Colab => 3,
    }
}

struct RawHit {
    path: PathBuf,
    is_symlink: bool,
}

pub(crate) struct PathScan {
    tools: [Vec<RawHit>; 4],
    cook: Vec<RawHit>,
    has_curl: bool,
    has_gcloud: bool,
}

#[cfg(unix)]
struct PathProbe {
    buf: [u8; 512],
    dir_len: usize,
    overflow: PathBuf,
    use_overflow: bool,
}

#[cfg(unix)]
impl PathProbe {
    fn new() -> Self {
        Self { buf: [0u8; 512], dir_len: 0, overflow: PathBuf::new(), use_overflow: false }
    }

    fn set_dir(&mut self, dir: &Path) {
        use std::os::unix::ffi::OsStrExt;
        let bytes = dir.as_os_str().as_bytes();
        if bytes.is_empty() {
            self.dir_len = 0;
            self.use_overflow = false;
        } else if let Some(len) = push_stack(&mut self.buf, 0, bytes) {
            self.dir_len = len;
            self.use_overflow = false;
        } else {
            self.overflow.clear();
            self.overflow.push(dir);
            self.use_overflow = true;
        }
    }

    fn with_candidate<R>(&mut self, program: &str, f: impl FnOnce(&Path) -> R) -> R {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        if !self.use_overflow
            && let Some(len) = push_stack(&mut self.buf, self.dir_len, program.as_bytes())
        {
            return f(Path::new(OsStr::from_bytes(&self.buf[..len])));
        }
        if !self.use_overflow {
            self.overflow.clear();
            if self.dir_len > 0 {
                self.overflow.push(OsStr::from_bytes(&self.buf[..self.dir_len]));
            }
            self.overflow.push(program);
            f(&self.overflow)
        } else {
            self.overflow.push(program);
            let out = f(&self.overflow);
            self.overflow.pop();
            out
        }
    }

    fn find(&mut self, program: &str, mut hit: impl FnMut(&Path) -> bool) -> bool {
        self.with_candidate(program, |candidate| candidate.is_file() && hit(candidate))
    }

    fn push_hits(&mut self, program: &str, out: &mut Vec<RawHit>) {
        self.with_candidate(program, |candidate| {
            if let Ok(sym) = fs::symlink_metadata(candidate) {
                if sym.is_symlink() {
                    if fs::metadata(candidate).is_ok_and(|target| target.is_file()) {
                        out.push(RawHit { path: candidate.to_path_buf(), is_symlink: true });
                    }
                } else if sym.is_file() {
                    out.push(RawHit { path: candidate.to_path_buf(), is_symlink: false });
                }
            }
        });
    }

    fn probe_tool(&mut self, program: &str, out: &mut Vec<RawHit>, installed: &mut bool) {
        use std::os::unix::fs::PermissionsExt;
        self.with_candidate(program, |candidate| {
            if let Ok(sym) = fs::symlink_metadata(candidate) {
                let is_symlink = sym.is_symlink();
                let meta = if is_symlink { fs::metadata(candidate).ok() } else { Some(sym) };
                if let Some(file) = meta
                    && file.is_file()
                {
                    if !*installed
                        && file.permissions().mode() & 0o111 != 0
                        && (candidate.is_absolute() || path::absolute(candidate).is_ok())
                    {
                        *installed = true;
                    }
                    out.push(RawHit { path: candidate.to_path_buf(), is_symlink });
                }
            }
        });
    }

    fn has_hit(&mut self, program: &str) -> bool {
        self.find(program, |_| true)
    }
}

#[cfg(not(unix))]
struct PathProbe {
    candidate: PathBuf,
    #[cfg(windows)]
    name: String,
}

#[cfg(not(unix))]
impl PathProbe {
    fn new() -> Self {
        Self {
            candidate: PathBuf::with_capacity(128),
            #[cfg(windows)]
            name: String::new(),
        }
    }

    fn set_dir(&mut self, dir: &Path) {
        self.candidate.clear();
        if !dir.as_os_str().is_empty() {
            self.candidate.push(dir);
        }
    }

    #[cfg(windows)]
    fn find(&mut self, program: &str, mut hit: impl FnMut(&Path) -> bool) -> bool {
        for end in [".exe", ".cmd"] {
            self.name.clear();
            self.name.push_str(program);
            self.name.push_str(end);
            self.candidate.push(&self.name);
            let found = self.candidate.is_file() && hit(&self.candidate);
            self.candidate.pop();
            if found {
                return true;
            }
        }
        false
    }

    #[cfg(not(windows))]
    fn find(&mut self, program: &str, mut hit: impl FnMut(&Path) -> bool) -> bool {
        self.candidate.push(program);
        let found = self.candidate.is_file() && hit(&self.candidate);
        self.candidate.pop();
        found
    }

    #[cfg(windows)]
    fn push_hits(&mut self, program: &str, out: &mut Vec<RawHit>) {
        self.find(program, |path| {
            let is_symlink = fs::symlink_metadata(path).is_ok_and(|meta| meta.is_symlink());
            out.push(RawHit { path: path.to_path_buf(), is_symlink });
            false
        });
    }

    #[cfg(not(windows))]
    fn push_hits(&mut self, program: &str, out: &mut Vec<RawHit>) {
        self.candidate.push(program);
        if let Ok(sym) = fs::symlink_metadata(&self.candidate) {
            if sym.is_symlink() {
                if fs::metadata(&self.candidate).is_ok_and(|target| target.is_file()) {
                    out.push(RawHit { path: self.candidate.clone(), is_symlink: true });
                }
            } else if sym.is_file() {
                out.push(RawHit { path: self.candidate.clone(), is_symlink: false });
            }
        }
        self.candidate.pop();
    }

    fn has_hit(&mut self, program: &str) -> bool {
        self.find(program, |_| true)
    }
}

fn is_new_dir<'a>(
    dir: &'a Path,
    seen_small: &mut [&'a Path; 32],
    seen_len: &mut usize,
    seen_big: &mut Option<HashSet<&'a Path>>,
) -> bool {
    if let Some(big) = seen_big.as_mut() {
        big.insert(dir)
    } else if seen_small[..*seen_len].contains(&dir) {
        false
    } else if *seen_len < seen_small.len() {
        seen_small[*seen_len] = dir;
        *seen_len += 1;
        true
    } else {
        let mut big = HashSet::with_capacity(64);
        big.extend(seen_small.iter().copied());
        let inserted = big.insert(dir);
        *seen_big = Some(big);
        inserted
    }
}

fn scan_path_dirs(paths: &[PathBuf], want_gcloud: bool) -> PathScan {
    let mut scan = PathScan { tools: Default::default(), cook: Vec::new(), has_curl: false, has_gcloud: false };
    let mut probe = PathProbe::new();
    let mut seen_small: [&Path; 32] = [Path::new(""); 32];
    let mut seen_len = 0usize;
    let mut seen_big: Option<HashSet<&Path>> = None;
    for folder in paths {
        if paths.len() > 1 && !is_new_dir(folder.as_path(), &mut seen_small, &mut seen_len, &mut seen_big) {
            continue;
        }
        if !folder.as_os_str().is_empty() && !folder.is_dir() {
            continue;
        }
        probe.set_dir(folder);
        for (idx, tool) in Tool::ALL.into_iter().enumerate() {
            probe.push_hits(tool.name(), &mut scan.tools[idx]);
        }
        probe.push_hits("cook", &mut scan.cook);
        if !scan.has_curl {
            scan.has_curl = probe.has_hit("curl");
        }
        if want_gcloud && !scan.has_gcloud {
            scan.has_gcloud = probe.has_hit(colab::GCLOUD);
        }
    }
    scan
}

fn scan_path(facts: &Facts) -> PathScan {
    scan_path_dirs(&facts.path, facts.has_tool(Tool::Colab))
}

#[cfg(unix)]
pub(crate) fn scan_path_and_installed(paths: &[PathBuf]) -> (PathScan, [bool; 4]) {
    let mut scan = PathScan { tools: Default::default(), cook: Vec::new(), has_curl: false, has_gcloud: false };
    let mut installed = [false; 4];
    let mut probe = PathProbe::new();
    let mut seen_small: [&Path; 32] = [Path::new(""); 32];
    let mut seen_len = 0usize;
    let mut seen_big: Option<HashSet<&Path>> = None;
    let mut valid_small: [&Path; 32] = [Path::new(""); 32];
    let mut valid_len = 0usize;
    let mut valid_overflow = false;
    for folder in paths {
        if paths.len() > 1 && !is_new_dir(folder.as_path(), &mut seen_small, &mut seen_len, &mut seen_big) {
            continue;
        }
        if !folder.as_os_str().is_empty() && !folder.is_dir() {
            continue;
        }
        if valid_len < valid_small.len() {
            valid_small[valid_len] = folder.as_path();
            valid_len += 1;
        } else {
            valid_overflow = true;
        }
        probe.set_dir(folder);
        for (idx, tool) in Tool::ALL.into_iter().enumerate() {
            probe.probe_tool(tool.name(), &mut scan.tools[idx], &mut installed[idx]);
        }
        probe.push_hits("cook", &mut scan.cook);
        if !scan.has_curl {
            scan.has_curl = probe.has_hit("curl");
        }
    }
    if installed[tool_index(Tool::Colab)] {
        if !valid_overflow {
            for &folder in &valid_small[..valid_len] {
                probe.set_dir(folder);
                if probe.has_hit(colab::GCLOUD) {
                    scan.has_gcloud = true;
                    break;
                }
            }
        } else {
            let mut seen_small: [&Path; 32] = [Path::new(""); 32];
            let mut seen_len = 0usize;
            let mut seen_big: Option<HashSet<&Path>> = None;
            for folder in paths {
                if paths.len() > 1 && !is_new_dir(folder.as_path(), &mut seen_small, &mut seen_len, &mut seen_big) {
                    continue;
                }
                if !folder.as_os_str().is_empty() && !folder.is_dir() {
                    continue;
                }
                probe.set_dir(folder);
                if probe.has_hit(colab::GCLOUD) {
                    scan.has_gcloud = true;
                    break;
                }
            }
        }
    }
    (scan, installed)
}

#[cfg(not(unix))]
pub(crate) fn scan_path_and_installed(paths: &[PathBuf]) -> (PathScan, [bool; 4]) {
    let installed = crate::tools::installed_in(paths);
    let scan = scan_path_dirs(paths, installed[tool_index(Tool::Colab)]);
    (scan, installed)
}

fn has_nvm_component(path: &Path) -> bool {
    path.components().any(|part| part.as_os_str() == ".nvm")
}

fn resolve_tool(hits: &[RawHit]) -> (usize, bool) {
    if hits.is_empty() {
        return (0, false);
    }
    if hits.len() == 1 && !hits[0].is_symlink {
        return (1, has_nvm_component(&hits[0].path));
    }
    let mut real = BTreeSet::new();
    for hit in hits {
        if let Ok(canon) = fs::canonicalize(&hit.path) {
            real.insert(canon);
        }
    }
    let has_nvm = real.iter().any(|path| has_nvm_component(path));
    (real.len(), has_nvm)
}

fn on(value: &str) -> bool {
    !["", "0", "false"].contains(&value)
}

struct LoginFile {
    is_link: bool,
    is_open: bool,
    real: PathBuf,
}

fn canon_cached(cache: &mut HashMap<PathBuf, Option<PathBuf>>, path: &Path) -> Option<PathBuf> {
    if let Some(cached) = cache.get(path) {
        return cached.clone();
    }
    let real = fs::canonicalize(path).ok();
    cache.insert(path.to_path_buf(), real.clone());
    real
}

struct FolderInfo {
    canon: Option<PathBuf>,
    meta: Option<fs::Metadata>,
}

fn scan_folders(base: &Path, folders: &[PathBuf]) -> Vec<FolderInfo> {
    if folders.is_empty() {
        return Vec::new();
    }
    let canon_base = fs::canonicalize(base).ok();
    let mut infos = Vec::with_capacity(folders.len());
    for folder in folders {
        let meta = fs::symlink_metadata(folder).ok();
        let canon = match (&meta, &canon_base) {
            (Some(sym), Some(cb)) if !sym.is_symlink() && folder.parent() == Some(base) => {
                folder.file_name().map(|name| cb.join(name))
            }
            (Some(_), _) => fs::canonicalize(folder).ok(),
            (None, _) => None,
        };
        infos.push(FolderInfo { canon, meta });
    }
    infos
}

fn scan_logins(
    homes: &[Home],
    folders: &[PathBuf],
    folder_infos: &[FolderInfo],
    home_scans: &[HomeScan],
    canon_cache: &mut HashMap<PathBuf, Option<PathBuf>>,
) -> Vec<Vec<LoginFile>> {
    let mut all = Vec::with_capacity(homes.len());
    #[cfg(unix)]
    let mut buf = [0u8; 512];
    let mut probe = PathBuf::new();
    for (idx, home) in homes.iter().enumerate() {
        if folder_infos[idx].meta.is_none() {
            all.push(Vec::new());
            continue;
        }
        let mut files = Vec::new();
        #[cfg(unix)]
        let dir_len = {
            use std::os::unix::ffi::OsStrExt;
            push_stack(&mut buf, 0, folders[idx].as_os_str().as_bytes())
        };
        for (login_idx, name) in home.tool.manual().logins.iter().enumerate() {
            if home_scans[idx].logins.get(login_idx) == Some(&DirKind::Missing) {
                continue;
            }
            let mut inspect = |candidate: &Path| {
                let sym_meta = fs::symlink_metadata(candidate).ok()?;
                let is_link = sym_meta.is_symlink();
                let is_open =
                    if is_link { is_open_to_all(&fs::metadata(candidate).ok()?) } else { is_open_to_all(&sym_meta) };
                let real = if !is_link && !name.contains('/') {
                    match &folder_infos[idx].canon {
                        Some(canon_dir) => canon_dir.join(name),
                        None => canon_cached(canon_cache, candidate)?,
                    }
                } else {
                    canon_cached(canon_cache, candidate)?
                };
                Some(LoginFile { is_link, is_open, real })
            };
            let found = {
                #[cfg(unix)]
                {
                    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
                    if let Some(dir_len) = dir_len
                        && let Some(len) = push_stack(&mut buf, dir_len, name.as_bytes())
                    {
                        inspect(Path::new(OsStr::from_bytes(&buf[..len])))
                    } else {
                        probe.clear();
                        probe.push(&folders[idx]);
                        probe.push(name);
                        inspect(&probe)
                    }
                }
                #[cfg(not(unix))]
                {
                    probe.clear();
                    probe.push(&folders[idx]);
                    probe.push(name);
                    inspect(&probe)
                }
            };
            if let Some(file) = found {
                files.push(file);
            }
        }
        all.push(files);
    }
    all
}

struct Sheet<'a> {
    facts: &'a Facts,
    found: Vec<Finding>,
    roots: [Vec<PathBuf>; 4],
    home_scans: Vec<HomeScan>,
    scan: PathScan,
    base_entries: &'a [DotEntry],
    folders: Vec<PathBuf>,
    folder_infos: Vec<FolderInfo>,
    login_files: Vec<Vec<LoginFile>>,
    canon_cache: HashMap<PathBuf, Option<PathBuf>>,
}

impl Sheet<'_> {
    fn say(&mut self, who: impl Into<String>, says: impl Into<String>, cure: Cure) {
        self.found.push(Finding { who: who.into(), says: says.into(), cure, part: None });
    }
}

pub fn check(facts: &Facts) -> Vec<Finding> {
    check_with(facts, None, None)
}

pub(crate) fn check_with(facts: &Facts, scan: Option<PathScan>, dots: Option<&[DotEntry]>) -> Vec<Finding> {
    let folders: Vec<PathBuf> = facts.homes.iter().map(|home| facts.folder(home)).collect();
    let mut home_scans = (0..facts.homes.len()).map(|_| HomeScan::default()).collect::<Vec<_>>();
    let roots = Tool::ALL.map(|tool| share::roots_cached(tool, &facts.base, &facts.homes, &folders, &mut home_scans));
    let scan = scan.unwrap_or_else(|| scan_path(facts));
    let owned_dots;
    let base_entries = match dots {
        Some(entries) => entries,
        None => {
            owned_dots = scan_home_dots(&facts.base);
            &owned_dots
        }
    };
    let folder_infos = scan_folders(&facts.base, &folders);
    let mut canon_cache = HashMap::new();
    let login_files = if facts.homes.is_empty() {
        Vec::new()
    } else {
        scan_logins(&facts.homes, &folders, &folder_infos, &home_scans, &mut canon_cache)
    };
    let mut sheet = Sheet {
        facts,
        found: Vec::new(),
        roots,
        home_scans,
        scan,
        base_entries,
        folders,
        folder_infos,
        login_files,
        canon_cache,
    };
    for part in [shell, machine, programs, folders_check, links, logins, claude, codex, skills, picks, plans] {
        part(&mut sheet);
    }
    sheet.found.sort_by_key(|found| found.cure);
    sheet.found
}

fn shell(sheet: &mut Sheet) {
    let facts = sheet.facts;
    let inside = facts.set(INSIDE).is_some();
    for (name, means) in over().filter(|(name, _)| facts.set(name).is_some() && !(*name == FORCED && inside)) {
        let sure = ![" may ", "check that"].iter().any(|word| means.contains(word));
        sheet.say(name, means, if sure { Cure::You } else { Cure::Know });
    }
}

fn machine(sheet: &mut Sheet) {
    let facts = sheet.facts;
    let far = facts.set("SSH_CONNECTION").is_some();
    if far && cfg!(target_os = "macos") {
        sheet.say("ssh", "over SSH the keychain can be locked, so an account may look signed out", Cure::Know);
    }
    if cfg!(target_os = "linux") {
        if far && facts.set("DISPLAY").is_none() && facts.set("WAYLAND_DISPLAY").is_none() {
            sheet.say("ssh", "there is no browser here, so sign in with the code the tool shows", Cure::Know);
        }
        if facts.set("DBUS_SESSION_BUS_ADDRESS").is_none() && facts.has_tool(Tool::Agy) {
            sheet.say("keyring", "there is none here, so agy main may forget its login", Cure::Know);
        }
        if facts.has_tool(Tool::Codex) {
            let value = fs::read_to_string("/proc/sys/kernel/apparmor_restrict_unprivileged_userns");
            let wall = value.is_ok_and(|text| text.trim() == "1") && !Path::new("/etc/apparmor.d/bwrap").exists();
            if wall {
                sheet.say("sandbox", "this Linux blocks the sandbox of Codex, so its commands may fail", Cure::Agent);
            }
        }
        if Path::new("/.dockerenv").exists() {
            sheet.say("container", "logins are gone when it is rebuilt, unless your home is a volume", Cure::Know);
        }
        if facts.set("WSL_DISTRO_NAME").is_some() {
            for tool in Tool::ALL {
                let hits = &sheet.scan.tools[tool_index(tool)];
                let is_win = hits.iter().any(|hit| {
                    if hit.is_symlink {
                        canon_cached(&mut sheet.canon_cache, &hit.path).is_some_and(|real| real.starts_with("/mnt/"))
                    } else {
                        hit.path.starts_with("/mnt/")
                    }
                });
                if is_win {
                    sheet.say(tool.name(), "this is the Windows one, so every account acts as one", Cure::You);
                }
            }
        }
    }
    if facts.set("USER") == Some("root") && facts.picks.mode == Mode::Yolo {
        sheet.say("yolo", "Claude Code refuses yolo when you are root", Cure::You);
    }
    if !sheet.scan.has_curl {
        sheet.say("curl", "not installed, so there is no news about resets", Cure::You);
    }
    if facts.has_tool(Tool::Colab) && !sheet.scan.has_gcloud {
        sheet.say("gcloud", "not installed; you need it to add another colab account", Cure::Know);
    }
}

fn programs(sheet: &mut Sheet) {
    let facts = sheet.facts;
    let mut probe = PathBuf::new();
    for tool in Tool::ALL {
        let (count, has_nvm) = resolve_tool(&sheet.scan.tools[tool_index(tool)]);
        if count > 1 {
            sheet.say(tool.name(), format!("{count} different copies are installed"), Cure::Agent);
        }
        if has_nvm {
            sheet.say(tool.name(), "it belongs to one Node version and goes away when you change it", Cure::Know);
        }
        if count == 0 {
            let usual =
                [".local/bin", ".bun/bin", ".npm-global/bin", ".cargo/bin", "/opt/homebrew/bin", "/usr/local/bin"];
            let hidden = usual.iter().any(|folder| {
                probe.clear();
                let dir = Path::new(folder);
                if !dir.is_absolute() {
                    probe.push(&facts.base);
                }
                probe.push(dir);
                probe.push(tool.name());
                probe.is_file()
            });
            if hidden {
                sheet.say(tool.name(), "it is installed, but this terminal can't find it", Cure::Agent);
            } else if sheet.base_entries.iter().any(|entry| entry.tool == tool && has_sign_in(tool, &entry.path)) {
                sheet.say(tool.name(), "you have accounts for it, but it is not installed", Cure::You);
            }
        }
    }
    let other_cook = match sheet.scan.cook.as_slice() {
        [] => false,
        [only] if !only.is_symlink => env::current_exe().ok().is_some_and(|me| {
            if me == only.path {
                return false;
            }
            match (canon_cached(&mut sheet.canon_cache, &me), canon_cached(&mut sheet.canon_cache, &only.path)) {
                (Some(me), Some(only)) => me != only,
                _ => false,
            }
        }),
        cooks => {
            let mut real = BTreeSet::new();
            for hit in cooks {
                if let Some(canon) = canon_cached(&mut sheet.canon_cache, &hit.path) {
                    real.insert(canon);
                }
            }
            real.len() > 1
                || (!real.is_empty()
                    && env::current_exe()
                        .ok()
                        .and_then(|me| canon_cached(&mut sheet.canon_cache, &me))
                        .is_some_and(|me| !real.contains(&me)))
        }
    };
    if other_cook {
        sheet.say("cook", "another program with this name is on your PATH", Cure::Know);
    }
}

fn folders_check(sheet: &mut Sheet) {
    let facts = sheet.facts;
    let known_set: Option<HashSet<&Path>> =
        (sheet.folders.len() > 16).then(|| sheet.folders.iter().map(PathBuf::as_path).collect());
    let mut probe = PathBuf::new();
    for entry in sheet.base_entries {
        let tool = entry.tool;
        let idx = tool_index(tool);
        if sheet.scan.tools[idx].is_empty() {
            continue;
        }
        let is_known = match &known_set {
            Some(set) => set.contains(entry.path.as_path()),
            None => sheet.folders.iter().any(|folder| folder == &entry.path),
        };
        if is_known || sheet.roots[idx].contains(&entry.path) || !entry.path.is_dir() {
            continue;
        }
        if !has_sign_in(tool, &entry.path) {
            sheet.found.push(Finding {
                who: format!("~/{}", entry.name.to_string_lossy()),
                says: "looks like an account, but nobody signed in there".into(),
                cure: Cure::Know,
                part: None,
            });
        }
    }
    if facts.homes.is_empty() {
        return;
    }
    #[cfg(unix)]
    let mine = fs::metadata(&facts.base).ok().map(|file| {
        use std::os::unix::fs::MetadataExt;
        file.uid()
    });
    let mut base_git = None;
    let mut git_cache: HashMap<PathBuf, bool> = HashMap::new();
    let mut real: HashMap<&Path, &Home> =
        if facts.homes.len() > 1 { HashMap::with_capacity(facts.homes.len()) } else { HashMap::new() };
    for (idx, home) in facts.homes.iter().enumerate() {
        let path = &sheet.folders[idx];
        let info = &sheet.folder_infos[idx];
        let mut who: Option<String> = None;
        if facts.homes.len() > 1
            && let Some(canon) = info.canon.as_deref()
            && let Some(other) = real.insert(canon, home)
        {
            let title = who.get_or_insert_with(|| home.title()).clone();
            sheet.found.push(Finding {
                who: title,
                says: format!("is the same folder as {}", other.title()),
                cure: Cure::You,
                part: None,
            });
        }
        let text = path.to_string_lossy();
        if ["OneDrive", "Dropbox", "Mobile Documents", "Google Drive"].iter().any(|cloud| text.contains(cloud)) {
            let title = who.get_or_insert_with(|| home.title()).clone();
            sheet.found.push(Finding {
                who: title,
                says: "this folder is synced to a cloud, and its login with it".into(),
                cure: Cure::You,
                part: None,
            });
        }
        #[cfg(unix)]
        let why = mine.and_then(|uid| closed_with(path, info.meta.as_ref(), uid));
        #[cfg(not(unix))]
        let why = closed_with(path, info.meta.as_ref());
        if let Some(why) = why {
            let title = who.get_or_insert_with(|| home.title()).clone();
            sheet.found.push(Finding { who: title, says: why.into(), cure: Cure::You, part: None });
        }
        if !sheet.login_files[idx].is_empty()
            && has_git_ancestor(path, &facts.base, &mut base_git, &mut git_cache, &mut probe)
        {
            let title = who.get_or_insert_with(|| home.title()).clone();
            sheet.found.push(Finding {
                who: title,
                says: "its login is inside a git repository; keep it out of commits".into(),
                cure: Cure::You,
                part: None,
            });
        }
    }
}

fn exists_dot_git(dir: &Path, probe: &mut PathBuf) -> bool {
    #[cfg(unix)]
    {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        let mut buf = [0u8; 512];
        if let Some(dir_len) = push_stack(&mut buf, 0, dir.as_os_str().as_bytes())
            && let Some(len) = push_stack(&mut buf, dir_len, b".git")
        {
            return Path::new(OsStr::from_bytes(&buf[..len])).exists();
        }
    }
    probe.clear();
    probe.push(dir);
    probe.push(".git");
    probe.exists()
}

fn has_git_ancestor(
    path: &Path,
    base: &Path,
    base_git: &mut Option<bool>,
    cache: &mut HashMap<PathBuf, bool>,
    probe: &mut PathBuf,
) -> bool {
    for above in path.ancestors().take_while(|above| above.starts_with(base)) {
        if above == base {
            return *base_git.get_or_insert_with(|| exists_dot_git(base, probe));
        }
        if above == path {
            if exists_dot_git(above, probe) {
                return true;
            }
            continue;
        }
        if let Some(&has) = cache.get(above) {
            if has {
                return true;
            }
            continue;
        }
        let has = exists_dot_git(above, probe);
        cache.insert(above.to_path_buf(), has);
        if has {
            return true;
        }
    }
    false
}

#[cfg(unix)]
fn closed_with(path: &Path, sym: Option<&fs::Metadata>, mine: u32) -> Option<&'static str> {
    use std::os::unix::fs::MetadataExt;
    let sym = sym?;
    if !sym.is_symlink() {
        return (sym.uid() != mine).then_some("the folder belongs to another user, so nothing can be saved in it");
    }
    let file = fs::metadata(path).ok()?;
    (file.uid() != mine).then_some("the folder belongs to another user, so nothing can be saved in it")
}

#[cfg(not(unix))]
fn closed_with(path: &Path, sym: Option<&fs::Metadata>) -> Option<&'static str> {
    let sym = sym?;
    if !sym.is_symlink() {
        return sym.permissions().readonly().then_some("the folder is read-only");
    }
    fs::metadata(path).is_ok_and(|file| file.permissions().readonly()).then_some("the folder is read-only")
}

#[cfg(unix)]
fn is_open_to_all(file: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    file.permissions().mode() & 0o077 != 0
}

#[cfg(not(unix))]
fn is_open_to_all(_: &fs::Metadata) -> bool {
    false
}

#[cfg(unix)]
fn open_to_all(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|file| is_open_to_all(&file))
}

#[cfg(not(unix))]
fn open_to_all(_: &Path) -> bool {
    false
}

fn links(sheet: &mut Sheet) {
    let facts = sheet.facts;
    for tool in Tool::ALL {
        let roots = &sheet.roots[tool_index(tool)];
        let [root] = roots.as_slice() else {
            sheet.found.push(Finding {
                who: tool.name().into(),
                says: format!("local work is split over {} folders", roots.len()),
                cure: Cure::Agent,
                part: None,
            });
            continue;
        };
        let chats = tool.manual().chats;
        let mut snap: Option<share::RootSnap> = None;
        for (idx, home) in facts.homes.iter().enumerate() {
            if home.tool != tool || !facts.signed_in(home) {
                continue;
            }
            let here = &sheet.folders[idx];
            if here == root || !sheet.folder_infos[idx].meta.as_ref().is_some_and(|file| !file.is_symlink()) {
                continue;
            }
            let snap = snap.get_or_insert_with(|| {
                if let Some(root_idx) = sheet.folders.iter().position(|folder| folder == root)
                    && facts.homes[root_idx].tool == tool
                {
                    share::RootSnap::from_scan(tool, root, &sheet.home_scans[root_idx])
                } else {
                    share::RootSnap::new(tool, root)
                }
            });
            let scan = &sheet.home_scans[idx];
            let states = scan.links.as_slice();
            let (parts, known_joined) = share::parts_at(here, snap, states, scan.skills);
            if parts.is_empty() {
                continue;
            }
            let needs_joined = parts
                .iter()
                .any(|part| !matches!(part.drift, Drift::Elsewhere(_)) || Some(part.name.as_str()) == chats);
            let joined = known_joined || (needs_joined && snap.joined_rest(here, states));
            let mut who: Option<String> = None;
            if !joined && parts.iter().any(|part| Some(part.name.as_str()) == chats) {
                sheet.found.push(Finding {
                    who: who.get_or_insert_with(|| home.title()).clone(),
                    says: "keeps its own chats, apart from the other accounts".into(),
                    cure: Cure::Know,
                    part: None,
                });
            }
            for part in parts {
                let (says, cure) = match &part.drift {
                    Drift::Missing => (format!("{} is not linked yet", part.name), Cure::Itself),
                    Drift::Broken => (format!("the link {} is broken", part.name), Cure::Itself),
                    Drift::Own => (format!("{} went its own way", part.name), Cure::Itself),
                    Drift::Elsewhere(_) => (format!("{} links to another place", part.name), Cure::Know),
                };
                let cure = if joined || cure == Cure::Know { cure } else { continue };
                sheet.found.push(Finding {
                    who: who.get_or_insert_with(|| home.title()).clone(),
                    says,
                    cure,
                    part: Some(part),
                });
            }
        }
    }
}

fn logins(sheet: &mut Sheet) {
    let facts = sheet.facts;
    let mut seen: HashMap<&Path, &Home> = HashMap::new();
    let mut probe = PathBuf::new();
    for (idx, home) in facts.homes.iter().enumerate() {
        let folder = &sheet.folders[idx];
        let mut who: Option<String> = None;
        let files = &sheet.login_files[idx];
        let filed = !files.is_empty();
        for info in files {
            if let Some(other) = seen.insert(info.real.as_path(), home) {
                let title = who.get_or_insert_with(|| home.title()).clone();
                sheet.found.push(Finding {
                    who: title,
                    says: format!("has the same login file as {}", other.title()),
                    cure: Cure::You,
                    part: None,
                });
            }
            if info.is_link {
                let title = who.get_or_insert_with(|| home.title()).clone();
                sheet.found.push(Finding {
                    who: title,
                    says: "its login is a link; it should be a file of its own".into(),
                    cure: Cure::You,
                    part: None,
                });
            }
            if info.is_open {
                let title = who.get_or_insert_with(|| home.title()).clone();
                sheet.found.push(Finding {
                    who: title,
                    says: "other users of this computer can read its login".into(),
                    cure: Cure::You,
                    part: None,
                });
            }
        }
        for (private_idx, private) in home.tool.manual().private.iter().enumerate() {
            let is_link = match sheet.home_scans[idx].private.get(private_idx) {
                Some(DirKind::Link) => true,
                Some(DirKind::Missing | DirKind::NotLink) => false,
                Some(DirKind::Unknown) | None => {
                    probe.clear();
                    probe.push(folder);
                    probe.push(private);
                    fs::symlink_metadata(&probe).is_ok_and(|file| file.is_symlink())
                }
            };
            if is_link {
                let title = who.get_or_insert_with(|| home.title()).clone();
                sheet.found.push(Finding {
                    who: title,
                    says: format!("{private} is linked, but belongs to one account"),
                    cure: Cure::Know,
                    part: None,
                });
            }
        }
        if home.tool == Tool::Claude && cfg!(target_os = "macos") && filed {
            let title = who.get_or_insert_with(|| home.title()).clone();
            sheet.found.push(Finding {
                who: title,
                says: "has a second login in a file, from a time the keychain was locked".into(),
                cure: Cure::Know,
                part: None,
            });
        }
    }
    for tool in Tool::ALL {
        let roots = &sheet.roots[tool_index(tool)];
        if roots.is_empty() {
            continue;
        }
        let main_rel = Path::new(tool.manual().main);
        for root in roots {
            let is_main = root.strip_prefix(&facts.base).is_ok_and(|tail| tail == main_rel);
            let shared = !is_main && !facts.homes_of(tool).any(|home| home.path.as_deref() == Some(root.as_path()));
            let has_login = shared
                && tool.manual().logins.iter().any(|name| {
                    probe.clear();
                    probe.push(root);
                    probe.push(name);
                    probe.exists()
                });
            if has_login {
                sheet.found.push(Finding {
                    who: tool.name().into(),
                    says: "there is a login in the shared folder; it belongs to one account".into(),
                    cure: Cure::You,
                    part: None,
                });
            }
        }
    }
    let soon = facts.now.checked_add((7 * 24).hours()).unwrap_or(facts.now);
    for account in facts.status.iter().flat_map(|status| &status.accounts) {
        if let Some(at) = account.login_until.filter(|at| account.signed_in && !account.hidden && *at < soon) {
            sheet.say(
                account.title(),
                format!("the login expires in {}; Ctrl+L in cook renews it", span(minutes(facts.now, at))),
                Cure::You,
            );
        }
    }
}

fn claude(sheet: &mut Sheet) {
    let facts = sheet.facts;
    let mut kept: BTreeMap<PathBuf, BTreeSet<i64>> = BTreeMap::new();
    let chats = Tool::Claude.manual().chats;
    let chats_idx = chats.and_then(|name| Tool::Claude.manual().local.iter().position(|entry| *entry == name));
    let mut probe = PathBuf::new();
    for (idx, home) in facts.homes.iter().enumerate() {
        if home.tool != Tool::Claude {
            continue;
        }
        let folder = &sheet.folders[idx];
        let Ok(settings) = claude::settings(folder) else {
            sheet.say(home.title(), "settings.json has a mistake, so none of it counts", Cure::Agent);
            continue;
        };
        let mut who: Option<String> = None;
        for (name, _) in settings.env.iter().filter(|(_, value)| on(value)) {
            if let Some((_, means)) = Tool::Claude.manual().over.iter().find(|(known, _)| known == name) {
                let title = who.get_or_insert_with(|| home.title()).clone();
                sheet.found.push(Finding {
                    who: title,
                    says: format!("its settings set {name}: {means}"),
                    cure: Cure::You,
                    part: None,
                });
            }
        }
        for key in settings.pays {
            let title = who.get_or_insert_with(|| home.title()).clone();
            sheet.found.push(Finding {
                who: title,
                says: format!("its settings have {key}, which decides who pays"),
                cure: Cure::You,
                part: None,
            });
        }
        if settings.yolo {
            let title = who.get_or_insert_with(|| home.title()).clone();
            sheet.found.push(Finding {
                who: title,
                says: "asks for nothing when you start it without cook".into(),
                cure: Cure::Know,
                part: None,
            });
        }
        if !settings.runs.is_empty() {
            let gone = scripts(&settings.runs, &facts.base)
                .into_iter()
                .filter(|path| !path.exists())
                .map(|path| short(&path, &facts.base))
                .min();
            if let Some(first) = gone {
                let title = who.get_or_insert_with(|| home.title()).clone();
                sheet.found.push(Finding {
                    who: title,
                    says: format!("its settings run {first}, which is gone"),
                    cure: Cure::Agent,
                    part: None,
                });
            }
        }
        if settings.plugins_gone {
            let title = who.get_or_insert_with(|| home.title()).clone();
            sheet.found.push(Finding {
                who: title,
                says: "has plugins turned on that are not installed".into(),
                cure: Cure::Agent,
                part: None,
            });
        }
        if facts.signed_in(home)
            && let Some(chats) = chats
        {
            let real = match chats_idx.and_then(|pos| sheet.home_scans[idx].links.get(pos)) {
                Some(LinkState::Missing) => None,
                Some(LinkState::NotLink) => match &sheet.folder_infos[idx].canon {
                    Some(canon_dir) => Some(canon_dir.join(chats)),
                    None => {
                        probe.clear();
                        probe.push(folder);
                        probe.push(chats);
                        canon_cached(&mut sheet.canon_cache, &probe)
                    }
                },
                Some(LinkState::Link(target)) => canon_cached(&mut sheet.canon_cache, target),
                _ => {
                    probe.clear();
                    probe.push(folder);
                    probe.push(chats);
                    canon_cached(&mut sheet.canon_cache, &probe)
                }
            };
            if let Some(real) = real {
                kept.entry(real).or_default().insert(settings.days);
            }
        }
    }
    for days in kept.values().filter(|days| days.len() > 1) {
        let least = days.first().copied().unwrap_or_default();
        let says = format!("one account deletes shared chats after {least} days, the others later");
        sheet.say("claude", says, Cure::Agent);
    }
    if kept.values().any(|days| days.len() == 1 && days.contains(&30)) {
        sheet.say("claude", "deletes chats after 30 days; cleanupPeriodDays keeps them longer", Cure::Know);
    }
    let mut first: Option<BTreeSet<String>> = None;
    for home in facts.homes_of(Tool::Claude).filter(|home| facts.signed_in(home)) {
        let Some(current) = claude::servers(home, &facts.base) else { continue };
        match &first {
            None => first = Some(current),
            Some(base) if *base != current => {
                sheet.say("claude", "not every account has the same MCP servers", Cure::Know);
                break;
            }
            Some(_) => {}
        }
    }
}

fn short(path: &Path, base: &Path) -> String {
    path.strip_prefix(base).map_or_else(|_| path.display().to_string(), |tail| format!("~/{}", tail.display()))
}

fn split(line: &str) -> Vec<String> {
    let (mut words, mut quote, mut letters) = (vec![String::new()], None, line.chars());
    while let Some(letter) = letters.next() {
        let word = words.len() - 1;
        match (letter, quote) {
            ('\\', None | Some('"')) => words[word].extend(letters.next()),
            ('"' | '\'', None) => quote = Some(letter),
            (_, Some(mark)) if mark == letter => quote = None,
            (_, None) if letter.is_whitespace() => words.push(String::new()),
            _ => words[word].push(letter),
        }
    }
    words
}

fn scripts(runs: &[String], base: &Path) -> Vec<PathBuf> {
    let is = |word: &str| word.starts_with('/') || word.starts_with("~/") || word.starts_with("$HOME/");
    let place = |word: &str| {
        let tail = word.strip_prefix("~/").or_else(|| word.strip_prefix("$HOME/"));
        tail.map_or_else(|| PathBuf::from(word), |tail| base.join(tail))
    };
    let find_word = |line: &str| {
        for word in split(line) {
            if is(&word) {
                return Some(word);
            }
            if word.contains(|ch: char| ch.is_whitespace() || matches!(ch, '"' | '\'' | '\\'))
                && let Some(inner) = split(&word).into_iter().find(|part| is(part))
            {
                return Some(inner);
            }
        }
        None
    };
    let script = |line: &String| {
        let word = find_word(line)?;
        let head = word.split_whitespace().next().unwrap_or_default();
        if head == word {
            return Some(place(&word));
        }
        let first = place(head);
        Some(if word.contains(['&', '|', '<', '>']) || first.exists() { first } else { place(&word) })
    };
    let clear = |path: &PathBuf| !path.to_string_lossy().contains(['$', '*', ';', '`']);
    runs.iter().filter_map(script).filter(clear).collect()
}

fn codex(sheet: &mut Sheet) {
    let facts = sheet.facts;
    for (idx, home) in facts.homes.iter().enumerate() {
        if home.tool != Tool::Codex {
            continue;
        }
        let config = codex::config(&sheet.folders[idx]);
        let mut who: Option<String> = None;
        if config.elsewhere {
            let title = who.get_or_insert_with(|| home.title()).clone();
            sheet.say(title, "talks to another server, so this quota is not used", Cure::You);
        }
        if config.forced {
            let title = who.get_or_insert_with(|| home.title()).clone();
            sheet.say(title, "its settings force one way to sign in and can sign you out", Cure::You);
        }
        if home.path.is_some() && !config.filed {
            let title = who.get_or_insert_with(|| home.title()).clone();
            sheet.say(title, "does not say that its login stays in its own folder", Cure::You);
        }
        if config.keyring && cfg!(target_os = "linux") && facts.set("DBUS_SESSION_BUS_ADDRESS").is_none() {
            let title = who.get_or_insert_with(|| home.title()).clone();
            sheet.say(title, "keeps its login in a keyring this computer doesn't have", Cure::You);
        }
    }
}

fn scan_broken_skills(dir: &Path) -> Vec<String> {
    let mut broken = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else { return broken };
    let mut entry_path = PathBuf::with_capacity(dir.as_os_str().len() + 32);
    entry_path.push(dir);
    for file in entries.flatten() {
        let file_name = file.file_name();
        let is_link = match file.file_type() {
            Ok(kind) => kind.is_symlink(),
            Err(_) => {
                entry_path.push(&file_name);
                let sym = entry_path.is_symlink();
                entry_path.pop();
                sym
            }
        };
        if is_link {
            entry_path.push(&file_name);
            let exists = entry_path.exists();
            entry_path.pop();
            if !exists {
                broken.push(file_name.to_string_lossy().into_owned());
            }
        }
    }
    broken
}

fn skills(sheet: &mut Sheet) {
    let facts = sheet.facts;
    let mut probe = PathBuf::new();
    let mut by_canon: HashMap<PathBuf, Vec<String>> = HashMap::new();
    for tool in Tool::ALL {
        for (idx, home) in facts.homes.iter().enumerate() {
            if home.tool != tool {
                continue;
            }
            let is_link = match sheet.home_scans[idx].skills {
                DirKind::Missing => continue,
                DirKind::Link => true,
                DirKind::NotLink => false,
                DirKind::Unknown => {
                    probe.clear();
                    probe.push(&sheet.folders[idx]);
                    probe.push("skills");
                    let Ok(meta) = fs::symlink_metadata(&probe) else { continue };
                    meta.is_symlink()
                }
            };
            probe.clear();
            probe.push(&sheet.folders[idx]);
            probe.push("skills");
            let mut who: Option<String> = None;
            if is_link {
                let Some(real) = canon_cached(&mut sheet.canon_cache, &probe) else { continue };
                let broken = by_canon.entry(real).or_insert_with(|| scan_broken_skills(&probe));
                for name in broken {
                    let title = who.get_or_insert_with(|| home.title()).clone();
                    sheet.say(title, format!("the skill {name} is a link to nowhere"), Cure::Agent);
                }
            } else {
                for name in scan_broken_skills(&probe) {
                    let title = who.get_or_insert_with(|| home.title()).clone();
                    sheet.say(title, format!("the skill {name} is a link to nowhere"), Cure::Agent);
                }
            }
        }
    }
}

fn read_picks_broken(opened: &mut fs::File, size: u64) -> bool {
    if size <= 4096 {
        let mut buf = [0u8; 4096];
        let mut filled = 0;
        let full = loop {
            if filled == buf.len() {
                break Ok(true);
            }
            match opened.read(&mut buf[filled..]) {
                Ok(0) => break Ok(false),
                Ok(read) => filled += read,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => break Err(err),
            }
        };
        match full {
            Ok(false) => serde_json::from_slice::<Picks>(&buf[..filled]).is_err(),
            Ok(true) => {
                let mut extra = [0u8; 1];
                loop {
                    match opened.read(&mut extra) {
                        Ok(0) => break serde_json::from_slice::<Picks>(&buf[..filled]).is_err(),
                        Ok(1) => {
                            let mut text = Vec::with_capacity(filled + 256);
                            text.extend_from_slice(&buf[..filled]);
                            text.push(extra[0]);
                            break opened.read_to_end(&mut text).is_ok()
                                && serde_json::from_slice::<Picks>(&text).is_err();
                        }
                        Ok(_) => continue,
                        Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) => break false,
                    }
                }
            }
            Err(_) => false,
        }
    } else {
        let mut text = Vec::with_capacity(usize::try_from(size).unwrap_or(0));
        opened.read_to_end(&mut text).is_ok() && serde_json::from_slice::<Picks>(&text).is_err()
    }
}

fn picks(sheet: &mut Sheet) {
    let facts = sheet.facts;
    let Some(state) = &facts.state else {
        sheet.say("cook", "has no place to remember anything", Cure::You);
        return;
    };
    let mut handle_open = |res: io::Result<fs::File>, path: &Path| match res {
        Ok(mut opened) => {
            let meta = opened.metadata().ok();
            let size = meta.as_ref().map_or(u64::MAX, fs::Metadata::len);
            if read_picks_broken(&mut opened, size) {
                sheet.say("cook", "its own notes are broken; it keeps them aside and starts new ones", Cure::Itself);
            }
            if meta.as_ref().is_some_and(is_open_to_all) {
                sheet.say("cook", "other users can read its notes", Cure::Know);
            }
        }
        Err(err) if err.kind() != io::ErrorKind::NotFound && state.exists() && open_to_all(path) => {
            sheet.say("cook", "other users can read its notes", Cure::Know);
        }
        Err(_) => {}
    };
    #[cfg(unix)]
    {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        let mut buf = [0u8; 512];
        if let Some(dir_len) = push_stack(&mut buf, 0, state.as_os_str().as_bytes())
            && let Some(len) = push_stack(&mut buf, dir_len, b"picks.json")
        {
            let path = Path::new(OsStr::from_bytes(&buf[..len]));
            handle_open(fs::File::open(path), path);
        } else {
            let path = state.join("picks.json");
            handle_open(fs::File::open(&path), &path);
        }
        if state.strip_prefix(&facts.base).ok() != Some(Path::new(".local/state/anticook")) {
            let exists = if let Some(dir_len) = push_stack(&mut buf, 0, facts.base.as_os_str().as_bytes())
                && let Some(len) = push_stack(&mut buf, dir_len, b".local/state/anticook/picks.json")
            {
                Path::new(OsStr::from_bytes(&buf[..len])).exists()
            } else {
                facts.base.join(".local/state/anticook/picks.json").exists()
            };
            if exists {
                sheet.say("cook", "XDG_STATE_HOME changed, so older names and picks are elsewhere", Cure::Know);
            }
        }
    }
    #[cfg(not(unix))]
    {
        let mut probe = PathBuf::with_capacity(state.as_os_str().len().max(facts.base.as_os_str().len()) + 36);
        probe.push(state);
        probe.push("picks.json");
        handle_open(fs::File::open(&probe), &probe);
        if state.strip_prefix(&facts.base).ok() != Some(Path::new(".local/state/anticook")) {
            probe.clear();
            probe.push(&facts.base);
            probe.push(".local/state/anticook/picks.json");
            if probe.exists() {
                sheet.say("cook", "XDG_STATE_HOME changed, so older names and picks are elsewhere", Cure::Know);
            }
        }
    }
    for title in facts.picks.names.keys().filter(|title| !there(title, &facts.base)) {
        sheet.say(title, "has a name in cook, but its folder is gone", Cure::Itself);
    }
}

fn plans(sheet: &mut Sheet) {
    let facts = sheet.facts;
    let Some(status) = &facts.status else { return };
    let mut people: HashMap<(&str, &str), &crate::quota::Account> = HashMap::new();
    for account in status.accounts.iter().filter(|account| account.signed_in && !account.hidden) {
        let mut who: Option<String> = None;
        if let Some(trouble) = &account.trouble {
            let title = who.get_or_insert_with(|| account.title()).clone();
            sheet.say(title, trouble, Cure::Agent);
        }
        if let Some(email) = &account.email
            && let Some(other) = people.insert((account.tool.name(), email), account)
        {
            let title = who.get_or_insert_with(|| account.title()).clone();
            sheet.say(
                title,
                format!("has the same email as {}, so it may be the same quota", other.title()),
                Cure::Know,
            );
        }
        let idle = account.units.as_ref().is_some_and(|units| units.machines.iter().any(|machine| machine.idle()));
        if idle {
            let title = who.get_or_insert_with(|| account.title()).clone();
            sheet.say(title, "a machine is on and does nothing", Cure::You);
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::quota::{Account, News};

    fn den(name: &str) -> std::io::Result<PathBuf> {
        let base = env::temp_dir().join(format!("cook-checks-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base)?;
        fs::canonicalize(base)
    }

    fn home(base: &Path, tool: Tool, name: &str) -> Home {
        let path = Some(base.join(format!("{}{name}", tool.folder())));
        Home { tool, name: name.into(), path, known: None }
    }

    fn facts(base: &Path, homes: Vec<Home>, env: &[(&str, &str)]) -> Facts {
        let env = env.iter().map(|(name, value)| ((*name).into(), (*value).into())).collect();
        let bin = vec![base.join("bin")];
        let state = Some(base.join(".local/state/anticook"));
        Facts::new(base.into(), state, env, bin, homes, Picks::default(), None, Timestamp::now())
    }

    fn put(path: PathBuf, text: &str) -> std::io::Result<()> {
        fs::create_dir_all(path.parent().unwrap_or(&path))?;
        fs::write(path, text)
    }

    fn says(found: &[Finding], words: &str) -> bool {
        found.iter().any(|found| format!("{} {}", found.who, found.says).contains(words))
    }

    #[test]
    fn it_sees_who_really_pays() -> std::io::Result<()> {
        let base = den("pays")?;
        let forced = ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1");
        assert!(says(&check(&facts(&base, Vec::new(), &[forced])), "find its login in the keychain"));
        assert!(!says(&check(&facts(&base, Vec::new(), &[forced, (INSIDE, "1")])), "find its login in the keychain"));
        let homes = vec![home(&base, Tool::Claude, "work"), home(&base, Tool::Codex, "work")];
        put(
            base.join(".claude-work/settings.json"),
            r#"{"env":{"ANTHROPIC_API_KEY":"sk-secret"},"apiKeyHelper":"/x/key","hooks":{"Stop":[{"hooks":[{"command":"bash ~/gone.sh"}]}]}}"#,
        )?;
        put(base.join(".codex-work/config.toml"), "model_provider = \"other\"\n[x]\nforced_login_method = \"api\"\n")?;
        let found = check(&facts(&base, homes, &[("CODEX_API_KEY", "sk-secret"), ("OPENAI_API_KEY", "sk-secret")]));
        for words in [
            "settings set ANTHROPIC_API_KEY",
            "have apiKeyHelper",
            "~/gone.sh, which is gone",
            "codex work talks to another server",
            "codex work does not say that its login stays",
            "CODEX_API_KEY codex exec may bill",
        ] {
            assert!(says(&found, words), "{words}: {found:#?}");
        }
        assert!(!says(&found, "sk-secret") && !says(&found, "OPENAI_API_KEY") && !says(&found, "force one way"));
        fs::remove_dir_all(base)
    }

    #[test]
    fn a_variable_that_is_off_or_belongs_to_another_tool_is_no_fault() -> std::io::Result<()> {
        let base = den("off")?;
        put(
            base.join(".claude-work/settings.json"),
            r#"{"env":{"ANTHROPIC_API_KEY":"","GEMINI_API_KEY":"x","CLAUDE_CODE_USE_MANTLE":"1"},"enabledPlugins":{"a@b":false}}"#,
        )?;
        let env = [("CLAUDE_CODE_USE_BEDROCK", "0"), ("CLAUDE_CODE_USE_ANTHROPIC_AWS", "1")];
        let found = check(&facts(&base, vec![home(&base, Tool::Claude, "work")], &env));
        assert!(says(&found, "set CLAUDE_CODE_USE_MANTLE") && says(&found, "CLAUDE_CODE_USE_ANTHROPIC_AWS Claude"));
        for quiet in ["set ANTHROPIC_API_KEY", "GEMINI_API_KEY", "USE_BEDROCK", "plugins turned on"] {
            assert!(!says(&found, quiet), "{quiet}: {found:#?}");
        }
        fs::remove_dir_all(base)
    }

    #[test]
    fn an_account_without_settings_still_deletes_shared_chats_after_30_days() -> std::io::Result<()> {
        let base = den("days")?;
        put(base.join(".claude/projects/a"), "x")?;
        put(base.join(".claude-work/settings.json"), r#"{"cleanupPeriodDays":365}"#)?;
        let homes = vec![Home { path: None, ..home(&base, Tool::Claude, "main") }, home(&base, Tool::Claude, "work")];
        put(base.join(".claude-work/projects/b"), "x")?;
        assert!(!says(&check(&facts(&base, homes.clone(), &[])), "deletes shared chats"));
        fs::remove_dir_all(base.join(".claude-work/projects"))?;
        std::os::unix::fs::symlink(base.join(".claude/projects"), base.join(".claude-work/projects"))?;
        assert!(says(&check(&facts(&base, homes, &[])), "one account deletes shared chats after 30 days"));
        fs::remove_dir_all(base)
    }

    #[test]
    fn the_servers_of_the_main_account_are_read_from_its_own_file() -> std::io::Result<()> {
        let base = den("servers")?;
        put(base.join(".claude.json"), r#"{"mcpServers":{"maps":{}}}"#)?;
        put(base.join(".claude-work/.claude.json"), r#"{"mcpServers":{}}"#)?;
        let homes = vec![Home { path: None, ..home(&base, Tool::Claude, "main") }, home(&base, Tool::Claude, "work")];
        assert!(says(&check(&facts(&base, homes, &[])), "not every account has the same MCP servers"));
        fs::remove_dir_all(base)
    }

    #[test]
    fn a_login_is_called_old_when_the_screen_does_too() -> std::io::Result<()> {
        let base = den("old")?;
        let mut facts = facts(&base, Vec::new(), &[]);
        for (days, old) in [(6, true), (9, false)] {
            let login_until = facts.now.checked_add((days * 24).hours()).ok();
            let account = Account { login_until, ..Account::blank(Tool::Claude, "work".into(), None) };
            let (at, news) = (facts.now, News::default());
            facts.status = Some(Status { version: 1, at, news, runs: Vec::new(), accounts: vec![account] });
            assert_eq!(says(&check(&facts), "the login expires in"), old, "{days}");
        }
        fs::remove_dir_all(base)
    }

    #[test]
    fn a_codex_setting_is_read_however_it_is_written() -> std::io::Result<()> {
        let base = den("toml")?;
        let homes = vec![home(&base, Tool::Codex, "work")];
        for text in [
            "cli_auth_credentials_store = \"file\" # stays here\nmodel_provider = 'openai'\n",
            "cli_auth_credentials_store='file'\nmodel_provider=\"openai\"# mine\n",
        ] {
            put(base.join(".codex-work/config.toml"), text)?;
            let found = check(&facts(&base, homes.clone(), &[]));
            assert!(!says(&found, "codex work"), "{found:#?}");
        }
        fs::remove_dir_all(base)
    }

    #[test]
    fn a_script_in_a_folder_with_a_space_is_not_gone() -> std::io::Result<()> {
        let base = den("space")?;
        put(base.join("My App/hook.sh"), "")?;
        put(base.join("fine.sh"), "")?;
        put(base.join("My App/it's.sh"), "")?;
        for (command, gone) in [
            (r#"\"$HOME/My App/hook.sh\" --now"#, false),
            (r"sh ~/My\\ App/hook.sh", false),
            (r#"\"~/My App/it's.sh\""#, false),
            (r"'~/My App/other.sh'", true),
            (r"bash -c '~/fine.sh && ~/other.sh'", false),
            (r"bash -c '~/fine.sh 1'", false),
            (r"bash -c '~/gone.sh && ~/fine.sh'", true),
            (r"bash -c 'node ~/gone.js'", true),
        ] {
            let text = format!(r#"{{"statusLine":{{"type":"command","command":"{command}"}}}}"#);
            put(base.join(".claude-work/settings.json"), &text)?;
            let found = check(&facts(&base, vec![home(&base, Tool::Claude, "work")], &[]));
            assert_eq!(says(&found, "which is gone"), gone, "{command} {found:#?}");
        }
        fs::remove_dir_all(base)
    }

    #[test]
    fn a_shared_folder_may_be_an_account_or_have_none() -> std::io::Result<()> {
        let base = den("root")?;
        for (root, account) in [(".codex-a", true), (".codex-shared", false)] {
            let _ = fs::remove_dir_all(base.join(".codex-b"));
            put(base.join(root).join("sessions/1"), "x")?;
            fs::create_dir_all(base.join(".codex-b"))?;
            std::os::unix::fs::symlink(base.join(root).join("sessions"), base.join(".codex-b/sessions"))?;
            put(base.join("bin/codex"), "")?;
            let mut homes = vec![home(&base, Tool::Codex, "b")];
            if account {
                put(base.join(root).join("auth.json"), "x")?;
                homes.push(home(&base, Tool::Codex, "a"));
            }
            let found = check(&facts(&base, homes, &[]));
            assert!(!says(&found, "login in the shared folder"), "{found:#?}");
            assert!(!says(&found, "nobody signed in there"), "{found:#?}");
        }
        put(base.join(".codex-shared/auth.json"), "x")?;
        let found = check(&facts(&base, vec![home(&base, Tool::Codex, "b")], &[]));
        assert!(says(&found, "login in the shared folder"));
        fs::remove_dir_all(base)
    }

    #[test]
    fn it_sees_one_login_used_twice_without_opening_it() -> std::io::Result<()> {
        let base = den("twice")?;
        put(base.join(".codex-a/auth.json"), "secret")?;
        fs::create_dir_all(base.join(".codex-b"))?;
        std::os::unix::fs::symlink(base.join(".codex-a/auth.json"), base.join(".codex-b/auth.json"))?;
        let homes = vec![home(&base, Tool::Codex, "a"), home(&base, Tool::Codex, "b")];
        let found = check(&facts(&base, homes, &[]));
        assert!(says(&found, "codex b has the same login file as codex a") && says(&found, "its login is a link"));
        assert!(says(&found, "codex a other users of this computer can read its login"));
        assert!(found.iter().filter(|found| found.says.contains("login")).all(|found| found.cure == Cure::You));
        fs::remove_dir_all(base)
    }

    #[test]
    fn only_links_and_its_own_notes_mend_themselves() -> std::io::Result<()> {
        let base = den("mend")?;
        for name in ["projects/a", "plans/a", "history.jsonl"] {
            put(base.join(".claude").join(name), "x")?;
        }
        let homes = vec![home(&base, Tool::Claude, "work"), home(&base, Tool::Claude, "apart")];
        put(base.join(".claude-work/history.jsonl"), "y")?;
        put(base.join(".claude-apart/projects/b"), "y")?;
        std::os::unix::fs::symlink(base.join(".claude/projects"), base.join(".claude-work/projects"))?;
        put(base.join(".local/state/anticook/picks.json"), "{")?;
        let found = check(&facts(&base, homes, &[]));
        let own: Vec<String> = found
            .iter()
            .filter(|found| found.cure == Cure::Itself)
            .map(|found| format!("{} {}", found.who, found.says))
            .collect();
        assert_eq!(own.len(), 3, "{own:?}");
        assert!(says(&found, "claude work plans is not linked yet") && says(&found, "history.jsonl went its own way"));
        assert!(says(&found, "claude apart keeps its own chats, apart from"));
        fs::remove_dir_all(base)
    }
}
