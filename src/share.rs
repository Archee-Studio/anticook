use std::{
    borrow::Cow,
    cell::OnceCell,
    collections::HashSet,
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    time::{Duration, SystemTime},
};

use serde::{Deserialize, Serialize};

#[cfg(unix)]
use crate::tools::push_stack;
use crate::{quota::Tool, tools::Home};

const QUIET: Duration = Duration::from_mins(10);

pub fn folder(home: &Home, base: &Path) -> PathBuf {
    home.path.clone().unwrap_or_else(|| home.tool.main(base))
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum DirKind {
    #[default]
    Unknown,
    Missing,
    NotLink,
    Link,
}

#[derive(Default)]
pub(crate) struct HomeScan {
    pub(crate) links: Vec<LinkState>,
    pub(crate) skills: DirKind,
    pub(crate) private: [DirKind; 2],
    pub(crate) logins: [DirKind; 3],
}

pub(crate) enum LinkState {
    Missing,
    Link(PathBuf),
    NotLink,
    Unknown,
}

fn belongs_root(root: &Path, prefix: &str) -> bool {
    root.file_name().is_some_and(|name| name.to_string_lossy().starts_with(prefix))
}

#[cfg(unix)]
fn is_not_link(err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::InvalidInput
}

#[cfg(not(unix))]
fn is_not_link(_: &io::Error) -> bool {
    false
}

fn resolve_target(parent: &Path, dest: PathBuf) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let raw = dest.as_os_str().as_bytes();
        if dest.is_absolute()
            && raw.len() > 1
            && !raw.ends_with(b"/")
            && !raw.windows(2).any(|pair| pair == b"//")
            && !dest.components().any(|part| matches!(part, Component::ParentDir | Component::CurDir))
        {
            return dest;
        }
    }
    let cap =
        if dest.is_absolute() { dest.as_os_str().len() } else { parent.as_os_str().len() + dest.as_os_str().len() + 1 };
    let mut place = PathBuf::with_capacity(cap);
    let push_all = |path: &Path, into: &mut PathBuf| {
        for part in path.components() {
            match part {
                Component::ParentDir => _ = into.pop(),
                part => into.push(part),
            }
        }
    };
    if dest.is_absolute() {
        push_all(&dest, &mut place);
    } else {
        #[cfg(unix)]
        {
            push_all(parent, &mut place);
            push_all(&dest, &mut place);
        }
        #[cfg(not(unix))]
        push_all(&parent.join(dest), &mut place);
    }
    place
}

fn target(link: &Path) -> Option<PathBuf> {
    let parent = link.parent()?;
    let dest = fs::read_link(link).ok()?;
    Some(resolve_target(parent, dest))
}

fn target_state(link: &Path) -> LinkState {
    let Some(parent) = link.parent() else {
        return LinkState::Unknown;
    };
    match fs::read_link(link) {
        Ok(dest) => LinkState::Link(resolve_target(parent, dest)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => LinkState::Missing,
        Err(err) if is_not_link(&err) => LinkState::NotLink,
        Err(_) => LinkState::Unknown,
    }
}

#[cfg(unix)]
fn target_state_at(dir: &Path, name: &str) -> LinkState {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let mut buf = [0u8; 512];
    if let Some(dir_len) = push_stack(&mut buf, 0, dir.as_os_str().as_bytes())
        && let Some(len) = push_stack(&mut buf, dir_len, name.as_bytes())
    {
        let link = Path::new(OsStr::from_bytes(&buf[..len]));
        let parent = if name.contains('/') {
            match link.parent() {
                Some(parent) => parent,
                None => return LinkState::Unknown,
            }
        } else {
            dir
        };
        return match fs::read_link(link) {
            Ok(dest) => LinkState::Link(resolve_target(parent, dest)),
            Err(err) if err.kind() == io::ErrorKind::NotFound => LinkState::Missing,
            Err(err) if is_not_link(&err) => LinkState::NotLink,
            Err(_) => LinkState::Unknown,
        };
    }
    target_state(&dir.join(name))
}

#[cfg(unix)]
fn exists_at(dir: &Path, name: &str) -> bool {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let mut buf = [0u8; 512];
    if let Some(dir_len) = push_stack(&mut buf, 0, dir.as_os_str().as_bytes())
        && let Some(len) = push_stack(&mut buf, dir_len, name.as_bytes())
    {
        return Path::new(OsStr::from_bytes(&buf[..len])).exists();
    }
    dir.join(name).exists()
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
    let manual = tool.manual();
    let prefix = tool.folder();
    let belongs = |root: &Path| root.file_name().is_some_and(|name| name.to_string_lossy().starts_with(prefix));
    let mut named = Vec::new();
    let mut main = None;
    for home in homes.iter().filter(|home| home.tool == tool) {
        let dir = match &home.path {
            Some(path) => path.as_path(),
            None => main.get_or_insert_with(|| tool.main(base)).as_path(),
        };
        let mut link = dir.to_path_buf();
        for name in manual.local {
            let normal =
                !name.is_empty() && Path::new(name).components().all(|part| matches!(part, Component::Normal(_)));
            let owned;
            let current = if normal {
                link.push(name);
                link.as_path()
            } else {
                owned = dir.join(name);
                owned.as_path()
            };
            if let Some(to) = target(current)
                && to.file_name() == current.file_name()
                && let Some(root) = to.parent()
                && root.parent() == Some(base)
                && (Some(*name) == manual.chats || belongs(root))
            {
                named.push(root.to_owned());
            }
            if normal {
                while link.as_path() != dir && link.pop() {}
            }
        }
    }
    if named.is_empty() {
        return vec![main.unwrap_or_else(|| tool.main(base))];
    }
    named.sort();
    named.dedup();
    named
}

#[cfg(unix)]
fn scan_home_dir(
    dir: &Path,
    base: &Path,
    manual: &crate::tools::manual::Manual,
    prefix: &str,
    scan: &mut HomeScan,
    named: &mut Vec<PathBuf>,
) -> bool {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            scan.links.clear();
            scan.links.resize_with(manual.local.len(), || LinkState::Missing);
            scan.skills = DirKind::Missing;
            for (slot, name) in scan.private.iter_mut().zip(manual.private.iter()) {
                if !name.contains('/') {
                    *slot = DirKind::Missing;
                }
            }
            for (slot, name) in scan.logins.iter_mut().zip(manual.logins.iter()) {
                if !name.contains('/') {
                    *slot = DirKind::Missing;
                }
            }
            return true;
        }
        Err(_) => return false,
    };
    scan.links.clear();
    scan.links.resize_with(manual.local.len(), || LinkState::Missing);
    scan.skills = DirKind::Missing;
    for (slot, name) in scan.private.iter_mut().zip(manual.private.iter()) {
        if !name.contains('/') {
            *slot = DirKind::Missing;
        }
    }
    for (slot, name) in scan.logins.iter_mut().zip(manual.logins.iter()) {
        if !name.contains('/') {
            *slot = DirKind::Missing;
        }
    }
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else { continue };
        let mut kind = None;
        let mut entry_kind = |item: &fs::DirEntry| -> DirKind {
            *kind.get_or_insert_with(|| match item.file_type() {
                Ok(ft) if ft.is_symlink() => DirKind::Link,
                Ok(_) => DirKind::NotLink,
                Err(_) => DirKind::Unknown,
            })
        };
        if name == "skills" {
            scan.skills = entry_kind(&entry);
        }
        if let Some(pos) = manual.private.iter().position(|&item| item == name)
            && pos < scan.private.len()
        {
            scan.private[pos] = entry_kind(&entry);
        }
        if let Some(pos) = manual.logins.iter().position(|&item| item == name)
            && pos < scan.logins.len()
        {
            scan.logins[pos] = entry_kind(&entry);
        }
        if let Some(local_idx) = manual.local.iter().position(|&item| item == name) {
            if entry_kind(&entry) == DirKind::NotLink {
                scan.links[local_idx] = LinkState::NotLink;
            } else {
                let state = target_state_at(dir, name);
                if let LinkState::Link(to) = &state
                    && to.file_name() == Path::new(name).file_name()
                    && let Some(root) = to.parent()
                    && root.parent() == Some(base)
                    && (Some(manual.local[local_idx]) == manual.chats || belongs_root(root, prefix))
                {
                    named.push(root.to_owned());
                }
                scan.links[local_idx] = state;
            }
        }
    }
    if manual.local.iter().any(|name| name.contains('/')) {
        for (local_idx, name) in manual.local.iter().enumerate() {
            if !name.contains('/') {
                continue;
            }
            let state = target_state_at(dir, name);
            if let LinkState::Link(to) = &state
                && to.file_name() == Path::new(name).file_name()
                && let Some(root) = to.parent()
                && root.parent() == Some(base)
                && (Some(*name) == manual.chats || belongs_root(root, prefix))
            {
                named.push(root.to_owned());
            }
            scan.links[local_idx] = state;
        }
    }
    true
}

pub(crate) fn roots_cached(
    tool: Tool,
    base: &Path,
    homes: &[Home],
    folders: &[PathBuf],
    home_scans: &mut [HomeScan],
) -> Vec<PathBuf> {
    let manual = tool.manual();
    let prefix = tool.folder();
    let mut named = Vec::new();
    for (idx, home) in homes.iter().enumerate() {
        if home.tool != tool {
            continue;
        }
        let dir = folders[idx].as_path();
        let scan = &mut home_scans[idx];
        #[cfg(unix)]
        let scanned = manual.local.len() >= 4 && scan_home_dir(dir, base, manual, prefix, scan, &mut named);
        #[cfg(not(unix))]
        let scanned = false;
        if scanned {
            continue;
        }
        let mut link = dir.to_path_buf();
        let states = &mut scan.links;
        states.clear();
        states.reserve(manual.local.len());
        for name in manual.local {
            let normal =
                !name.is_empty() && Path::new(name).components().all(|part| matches!(part, Component::Normal(_)));
            let owned;
            let current = if normal {
                link.push(name);
                link.as_path()
            } else {
                owned = dir.join(name);
                owned.as_path()
            };
            let state = target_state(current);
            if let LinkState::Link(to) = &state
                && to.file_name() == current.file_name()
                && let Some(root) = to.parent()
                && root.parent() == Some(base)
                && (Some(*name) == manual.chats || belongs_root(root, prefix))
            {
                named.push(root.to_owned());
            }
            states.push(state);
            if normal {
                while link.as_path() != dir && link.pop() {}
            }
        }
    }
    if named.is_empty() {
        return vec![tool.main(base)];
    }
    named.sort();
    named.dedup();
    named
}

struct RootItem {
    name: Cow<'static, str>,
    local_idx: Option<usize>,
    is_link: bool,
    canon: OnceCell<Option<PathBuf>>,
}

pub(crate) struct RootSnap {
    tool: Tool,
    root: PathBuf,
    local: Vec<RootItem>,
    local_mask: u32,
    has_skills: bool,
    skills: OnceCell<Vec<RootItem>>,
    canon_root: OnceCell<Option<PathBuf>>,
    canon_skills: OnceCell<Option<PathBuf>>,
}

impl RootSnap {
    pub(crate) fn from_scan(tool: Tool, root: &Path, scan: &HomeScan) -> Self {
        let local_names = tool.manual().local;
        if scan.links.len() != local_names.len()
            || scan.skills == DirKind::Unknown
            || scan.links.iter().any(|state| matches!(state, LinkState::Unknown))
        {
            return Self::new(tool, root);
        }
        let mut local = Vec::new();
        let mut local_mask = 0u32;
        #[cfg(not(unix))]
        let mut probe = PathBuf::new();
        for (local_idx, (name, state)) in local_names.iter().zip(scan.links.iter()).enumerate() {
            let is_link = match state {
                LinkState::Missing => continue,
                LinkState::NotLink => false,
                LinkState::Link(_) => {
                    #[cfg(unix)]
                    let exists = exists_at(root, name);
                    #[cfg(not(unix))]
                    let exists = {
                        if probe.as_os_str().is_empty() {
                            probe = root.to_path_buf();
                        }
                        probe.push(name);
                        let exists = probe.exists();
                        while probe.as_path() != root && probe.pop() {}
                        exists
                    };
                    if !exists {
                        continue;
                    }
                    true
                }
                LinkState::Unknown => continue,
            };
            if local_idx < 32 {
                local_mask |= 1u32 << local_idx;
            }
            local.push(RootItem {
                name: Cow::Borrowed(name),
                local_idx: Some(local_idx),
                is_link,
                canon: OnceCell::new(),
            });
        }
        local.sort_by(|a, b| a.name.cmp(&b.name));
        Self {
            tool,
            root: root.to_path_buf(),
            local,
            local_mask,
            has_skills: tool != Tool::Colab && scan.skills != DirKind::Missing,
            skills: OnceCell::new(),
            canon_root: OnceCell::new(),
            canon_skills: OnceCell::new(),
        }
    }

    pub(crate) fn new(tool: Tool, root: &Path) -> Self {
        let local_names = tool.manual().local;
        if local_names.is_empty() && tool == Tool::Colab {
            return Self {
                tool,
                root: root.to_path_buf(),
                local: Vec::new(),
                local_mask: 0,
                has_skills: false,
                skills: OnceCell::new(),
                canon_root: OnceCell::new(),
                canon_skills: OnceCell::new(),
            };
        }
        let mut local = Vec::new();
        let mut local_mask = 0u32;
        let has_skills = match fs::read_dir(root) {
            Ok(entries) => {
                let mut found_skills = false;
                let mut probe = PathBuf::new();
                for entry in entries.flatten() {
                    let file_name = entry.file_name();
                    let Some(name) = file_name.to_str() else { continue };
                    if tool != Tool::Colab && name == "skills" {
                        found_skills = true;
                    }
                    let Some(local_idx) = local_names.iter().position(|&item| item == name) else { continue };
                    let is_link = match entry.file_type() {
                        Ok(kind) => kind.is_symlink(),
                        Err(_) => {
                            if probe.as_os_str().is_empty() {
                                probe = root.to_path_buf();
                            }
                            probe.push(name);
                            let sym = fs::symlink_metadata(&probe).ok().map(|meta| meta.is_symlink());
                            probe.pop();
                            match sym {
                                Some(is_link) => is_link,
                                None => continue,
                            }
                        }
                    };
                    if is_link {
                        if probe.as_os_str().is_empty() {
                            probe = root.to_path_buf();
                        }
                        probe.push(name);
                        let exists = probe.exists();
                        probe.pop();
                        if !exists {
                            continue;
                        }
                    }
                    if local_idx < 32 {
                        local_mask |= 1u32 << local_idx;
                    }
                    local.push(RootItem {
                        name: Cow::Borrowed(local_names[local_idx]),
                        local_idx: Some(local_idx),
                        is_link,
                        canon: OnceCell::new(),
                    });
                }
                if local_names.iter().any(|name| name.contains('/')) {
                    if probe.as_os_str().is_empty() {
                        probe = root.to_path_buf();
                    }
                    for (local_idx, name) in local_names.iter().enumerate() {
                        if !name.contains('/') {
                            continue;
                        }
                        probe.push(name);
                        let is_link = match fs::symlink_metadata(&probe) {
                            Ok(sym) if sym.is_symlink() => probe.exists().then_some(true),
                            Ok(_) => Some(false),
                            Err(_) => None,
                        };
                        while probe.as_path() != root && probe.pop() {}
                        let Some(is_link) = is_link else { continue };
                        if local_idx < 32 {
                            local_mask |= 1u32 << local_idx;
                        }
                        local.push(RootItem {
                            name: Cow::Borrowed(name),
                            local_idx: Some(local_idx),
                            is_link,
                            canon: OnceCell::new(),
                        });
                    }
                }
                found_skills
            }
            Err(_) => {
                let mut probe = PathBuf::with_capacity(root.as_os_str().len() + 24);
                for (local_idx, name) in local_names.iter().enumerate() {
                    probe.clear();
                    probe.push(root);
                    probe.push(name);
                    let Ok(sym) = fs::symlink_metadata(&probe) else { continue };
                    let is_link = sym.is_symlink();
                    if is_link && !probe.exists() {
                        continue;
                    }
                    if local_idx < 32 {
                        local_mask |= 1u32 << local_idx;
                    }
                    local.push(RootItem {
                        name: Cow::Borrowed(name),
                        local_idx: Some(local_idx),
                        is_link,
                        canon: OnceCell::new(),
                    });
                }
                tool != Tool::Colab
            }
        };
        local.sort_by(|a, b| a.name.cmp(&b.name));
        Self {
            tool,
            root: root.to_path_buf(),
            local,
            local_mask,
            has_skills,
            skills: OnceCell::new(),
            canon_root: OnceCell::new(),
            canon_skills: OnceCell::new(),
        }
    }

    fn skills(&self) -> &[RootItem] {
        if !self.has_skills {
            return &[];
        }
        self.skills
            .get_or_init(|| {
                let mut found = Vec::new();
                for file in fs::read_dir(self.root.join("skills")).into_iter().flatten().flatten() {
                    let Ok(name) = file.file_name().into_string() else { continue };
                    if name.starts_with('.') || name == "synced" {
                        continue;
                    }
                    let (exists, is_link) = match file.file_type() {
                        Ok(kind) if !kind.is_symlink() => (true, false),
                        Ok(_) => (file.path().exists(), true),
                        Err(_) => {
                            let path = file.path();
                            match fs::symlink_metadata(&path) {
                                Ok(meta) if !meta.is_symlink() => (true, false),
                                Ok(_) => (path.exists(), true),
                                Err(_) => (false, false),
                            }
                        }
                    };
                    if exists {
                        let mut full = String::with_capacity(7 + name.len());
                        full.push_str("skills/");
                        full.push_str(&name);
                        found.push(RootItem {
                            name: Cow::Owned(full),
                            local_idx: None,
                            is_link,
                            canon: OnceCell::new(),
                        });
                    }
                }
                found.sort_by(|a, b| a.name.cmp(&b.name));
                found
            })
            .as_slice()
    }

    fn resolve_canon(&self, item: &RootItem, root_part: &Path) -> Option<PathBuf> {
        item.canon
            .get_or_init(|| {
                if !item.is_link {
                    if item.local_idx.is_none() {
                        let rest = item.name.strip_prefix("skills/").unwrap_or(item.name.as_ref());
                        let base = self.canon_skills.get_or_init(|| fs::canonicalize(self.root.join("skills")).ok());
                        return base.as_ref().map(|dir| dir.join(rest));
                    }
                    let base = self.canon_root.get_or_init(|| fs::canonicalize(&self.root).ok());
                    return base.as_ref().map(|dir| dir.join(item.name.as_ref()));
                }
                fs::canonicalize(root_part).ok()
            })
            .clone()
    }

    pub(crate) fn joined_rest(&self, here: &Path, local_states: &[LinkState]) -> bool {
        let local_names = self.tool.manual().local;
        if self.local.len() == local_names.len() {
            return false;
        }
        let mut probe = PathBuf::new();
        for (local_idx, name) in local_names.iter().enumerate() {
            let present = if local_idx < 32 {
                self.local_mask & (1u32 << local_idx) != 0
            } else {
                self.local.iter().any(|item| item.local_idx == Some(local_idx))
            };
            if present {
                continue;
            }
            if let Some(state) = local_states.get(local_idx) {
                match state {
                    LinkState::Link(to) => {
                        if to.parent() == Some(self.root.as_path()) {
                            return true;
                        }
                        continue;
                    }
                    LinkState::Missing | LinkState::NotLink => continue,
                    LinkState::Unknown => {}
                }
            }
            if probe.as_os_str().is_empty() {
                probe = PathBuf::with_capacity(here.as_os_str().len() + 24);
            }
            probe.clear();
            probe.push(here);
            probe.push(name);
            if target(&probe).is_some_and(|to| to.parent() == Some(self.root.as_path())) {
                return true;
            }
        }
        false
    }
}

pub(crate) fn parts_at(
    here: &Path,
    snap: &RootSnap,
    local_states: &[LinkState],
    here_skills: DirKind,
) -> (Vec<Part>, bool) {
    let skills = if !snap.has_skills || snap.tool == Tool::Colab {
        &[][..]
    } else {
        let skip_skills = match here_skills {
            DirKind::Link => true,
            DirKind::Missing | DirKind::NotLink => false,
            DirKind::Unknown => {
                #[cfg(unix)]
                {
                    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
                    let mut buf = [0u8; 512];
                    if let Some(dir_len) = push_stack(&mut buf, 0, here.as_os_str().as_bytes())
                        && let Some(len) = push_stack(&mut buf, dir_len, b"skills")
                    {
                        fs::symlink_metadata(Path::new(OsStr::from_bytes(&buf[..len])))
                            .is_ok_and(|file| file.is_symlink())
                    } else {
                        fs::symlink_metadata(here.join("skills")).is_ok_and(|file| file.is_symlink())
                    }
                }
                #[cfg(not(unix))]
                {
                    fs::symlink_metadata(here.join("skills")).is_ok_and(|file| file.is_symlink())
                }
            }
        };
        if skip_skills { &[][..] } else { snap.skills() }
    };
    if snap.local.is_empty() && skills.is_empty() {
        return (Vec::new(), false);
    }
    #[cfg(unix)]
    let (mut here_buf, here_len) = {
        use std::os::unix::ffi::OsStrExt;
        let mut buf = [0u8; 512];
        let len = push_stack(&mut buf, 0, here.as_os_str().as_bytes());
        (buf, len)
    };
    let mut here_part = PathBuf::new();
    let mut root_part = PathBuf::new();
    let mut here_real: Option<Option<PathBuf>> = None;
    let mut skills_here_real: Option<Option<PathBuf>> = None;
    let mut found = Vec::new();
    let mut joined = false;
    let mut li = 0usize;
    let mut si = 0usize;
    loop {
        let item = match (snap.local.get(li), skills.get(si)) {
            (Some(a), Some(b)) => {
                if a.name <= b.name {
                    li += 1;
                    a
                } else {
                    si += 1;
                    b
                }
            }
            (Some(a), None) => {
                li += 1;
                a
            }
            (None, Some(b)) => {
                si += 1;
                b
            }
            (None, None) => break,
        };
        let name = item.name.as_ref();
        let is_local = item.local_idx.is_some();
        let cached = item.local_idx.and_then(|idx| local_states.get(idx));
        let drift = match cached {
            Some(LinkState::Missing) => Drift::Missing,
            Some(LinkState::Link(to)) => {
                if is_local && to.parent() == Some(snap.root.as_path()) {
                    joined = true;
                }
                if to.strip_prefix(&snap.root).is_ok_and(|tail| tail == Path::new(name)) {
                    continue;
                }
                root_part.clear();
                root_part.push(&snap.root);
                root_part.push(name);
                here_part.clear();
                here_part.push(here);
                here_part.push(name);
                if let Ok(here_canon) = fs::canonicalize(&here_part)
                    && Some(here_canon) == snap.resolve_canon(item, &root_part)
                {
                    continue;
                }
                if to.exists() { Drift::Elsewhere(to.clone()) } else { Drift::Broken }
            }
            Some(LinkState::NotLink) => {
                let here_canon = {
                    let base = here_real.get_or_insert_with(|| fs::canonicalize(here).ok());
                    base.as_ref().map(|dir| dir.join(name))
                };
                let same_canon = if item.is_link {
                    root_part.clear();
                    root_part.push(&snap.root);
                    root_part.push(name);
                    here_canon.is_some() && here_canon == snap.resolve_canon(item, &root_part)
                } else {
                    here_canon.is_some() && here_canon == snap.resolve_canon(item, Path::new(""))
                };
                if same_canon {
                    continue;
                }
                if cfg!(windows) {
                    here_part.clear();
                    here_part.push(here);
                    here_part.push(name);
                    root_part.clear();
                    root_part.push(&snap.root);
                    root_part.push(name);
                    if alike(&here_part, &root_part) {
                        continue;
                    }
                }
                Drift::Own
            }
            Some(LinkState::Unknown) | None => {
                let sym = {
                    #[cfg(unix)]
                    {
                        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
                        if let Some(here_len) = here_len
                            && let Some(len) = push_stack(&mut here_buf, here_len, name.as_bytes())
                        {
                            fs::symlink_metadata(Path::new(OsStr::from_bytes(&here_buf[..len])))
                        } else {
                            here_part.clear();
                            here_part.push(here);
                            here_part.push(name);
                            fs::symlink_metadata(&here_part)
                        }
                    }
                    #[cfg(not(unix))]
                    {
                        here_part.clear();
                        here_part.push(here);
                        here_part.push(name);
                        fs::symlink_metadata(&here_part)
                    }
                };
                match sym {
                    Err(_) => Drift::Missing,
                    Ok(file) => {
                        let is_link = file.is_symlink();
                        let link_to = if cfg!(windows) || is_link {
                            #[cfg(unix)]
                            {
                                use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
                                if let Some(here_len) = here_len
                                    && let Some(len) = push_stack(&mut here_buf, here_len, name.as_bytes())
                                {
                                    target(Path::new(OsStr::from_bytes(&here_buf[..len])))
                                } else {
                                    here_part.clear();
                                    here_part.push(here);
                                    here_part.push(name);
                                    target(&here_part)
                                }
                            }
                            #[cfg(not(unix))]
                            {
                                here_part.clear();
                                here_part.push(here);
                                here_part.push(name);
                                target(&here_part)
                            }
                        } else {
                            None
                        };
                        if let Some(to) = &link_to
                            && is_local
                            && to.parent() == Some(snap.root.as_path())
                        {
                            joined = true;
                        }
                        if link_to
                            .as_ref()
                            .is_some_and(|to| to.strip_prefix(&snap.root).is_ok_and(|tail| tail == Path::new(name)))
                        {
                            continue;
                        }
                        if let Some(to) = link_to {
                            here_part.clear();
                            here_part.push(here);
                            here_part.push(name);
                            root_part.clear();
                            root_part.push(&snap.root);
                            root_part.push(name);
                            if let Ok(here_canon) = fs::canonicalize(&here_part)
                                && Some(here_canon) == snap.resolve_canon(item, &root_part)
                            {
                                continue;
                            }
                            if to.exists() { Drift::Elsewhere(to) } else { Drift::Broken }
                        } else {
                            let here_canon = if !is_local {
                                let rest = name.strip_prefix("skills/").unwrap_or(name);
                                let base =
                                    skills_here_real.get_or_insert_with(|| fs::canonicalize(here.join("skills")).ok());
                                base.as_ref().map(|dir| dir.join(rest))
                            } else {
                                let base = here_real.get_or_insert_with(|| fs::canonicalize(here).ok());
                                base.as_ref().map(|dir| dir.join(name))
                            };
                            let same_canon = if item.is_link {
                                root_part.clear();
                                root_part.push(&snap.root);
                                root_part.push(name);
                                here_canon.is_some() && here_canon == snap.resolve_canon(item, &root_part)
                            } else {
                                here_canon.is_some() && here_canon == snap.resolve_canon(item, Path::new(""))
                            };
                            if same_canon {
                                continue;
                            }
                            if cfg!(windows) {
                                here_part.clear();
                                here_part.push(here);
                                here_part.push(name);
                                root_part.clear();
                                root_part.push(&snap.root);
                                root_part.push(name);
                                if alike(&here_part, &root_part) {
                                    continue;
                                }
                            }
                            Drift::Own
                        }
                    }
                }
            }
        };
        found.push(Part {
            name: item.name.clone().into_owned(),
            here: here.join(name),
            root: snap.root.join(name),
            drift,
        });
    }
    (found, joined)
}

pub fn parts(home: &Home, base: &Path, root: &Path) -> Vec<Part> {
    let main;
    let here = match &home.path {
        Some(path) => path.as_path(),
        None => {
            main = home.tool.main(base);
            main.as_path()
        }
    };
    if here == root || !fs::symlink_metadata(here).is_ok_and(|file| !file.is_symlink()) {
        return Vec::new();
    }
    let snap = RootSnap::new(home.tool, root);
    parts_at(here, &snap, &[], DirKind::Unknown).0
}

fn read_exact_or_eof(file: &mut fs::File, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match file.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(filled)
}

fn same_sized(left: &Path, left_meta: &fs::Metadata, right: &Path, right_meta: &fs::Metadata) -> io::Result<bool> {
    if !left_meta.is_file() || !right_meta.is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    if left_meta.len() != right_meta.len() {
        return Ok(false);
    }
    let (mut left_file, mut right_file) = (fs::File::open(left)?, fs::File::open(right)?);
    let (mut left_buf, mut right_buf) = ([0u8; 8192], [0u8; 8192]);
    loop {
        let left_read = read_exact_or_eof(&mut left_file, &mut left_buf)?;
        let right_read = read_exact_or_eof(&mut right_file, &mut right_buf)?;
        if left_read != right_read || left_buf[..left_read] != right_buf[..right_read] {
            return Ok(false);
        }
        if left_read == 0 {
            return Ok(true);
        }
    }
}

fn same_content(left: &Path, right: &Path) -> io::Result<bool> {
    let (left_meta, right_meta) = (fs::metadata(left)?, fs::metadata(right)?);
    same_sized(left, &left_meta, right, &right_meta)
}

fn alike(here: &Path, root: &Path) -> bool {
    cfg!(windows) && here.is_file() && !here.is_symlink() && same_content(here, root).unwrap_or(false)
}

pub fn joined(home: &Home, base: &Path, root: &Path) -> bool {
    let main;
    let here = match &home.path {
        Some(path) => path.as_path(),
        None => {
            main = home.tool.main(base);
            main.as_path()
        }
    };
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

#[cfg(unix)]
type FileStamp = (u64, SystemTime, u64, u64);

#[cfg(not(unix))]
type FileStamp = (u64, SystemTime);

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some((meta.len(), modified, meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        Some((meta.len(), modified))
    }
}

pub struct Mender {
    folder: PathBuf,
    steps: Vec<Step>,
    now: SystemTime,
    dir_made: bool,
}

impl Mender {
    pub fn new(state: &Path) -> Self {
        let now = SystemTime::now();
        let at = now.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_millis();
        Self {
            folder: state.join("mended").join(format!("{at}-{}", std::process::id())),
            steps: Vec::new(),
            now,
            dir_made: false,
        }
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
                self.note(part, Some(kept.clone())).map_err(told)?;
                self.swap(part, &kept).map_err(told)?;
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
        if !self.dir_made {
            fs::create_dir_all(&self.folder)?;
            self.dir_made = true;
        }
        let mut buf = Vec::with_capacity(512.max(self.steps.len() * 192));
        serde_json::to_writer(&mut buf, &self.steps)?;
        let mut file =
            OpenOptions::new().create(true).write(true).truncate(true).open(self.folder.join("steps.json"))?;
        file.write_all(&buf)?;
        file.sync_all()
    }

    fn swap(&self, part: &Part, kept: &Path) -> io::Result<()> {
        if let Some(above) = kept.parent() {
            fs::create_dir_all(above)?;
        }
        fs::rename(&part.here, kept)?;
        link(&part.root, &part.here).inspect_err(|_| {
            let _ = fs::rename(kept, &part.here);
        })
    }

    fn join(&mut self, part: &Part) -> Result<usize, String> {
        let told = |err: io::Error| format!("{}: {err}", part.name);
        let here_meta = fs::metadata(&part.here).ok();
        let is_file = here_meta.as_ref().is_some_and(fs::Metadata::is_file);
        let is_dir = here_meta.as_ref().is_some_and(fs::Metadata::is_dir);
        let lines = is_file && part.here.extension().is_some_and(|end| end == "jsonl");
        if !lines && !is_dir {
            let same = match same_content(&part.here, &part.root) {
                Ok(same) => same,
                Err(_) => fs::read(&part.here).is_err() && fs::read(&part.root).is_err(),
            };
            if !same {
                return Err(format!("{} differs from the shared one, so it stays", part.name));
            }
        }
        let new = if is_dir { self.news(&part.here, &part.root)? } else { Vec::new() };
        let kept = self.kept(part);
        self.note(part, Some(kept.clone())).map_err(told)?;
        for (from, to) in &new {
            if let Some(above) = to.parent() {
                fs::create_dir_all(above).map_err(told)?;
            }
            let stage = to.with_extension("cook-part");
            fs::copy(from, &stage).and_then(|_| fs::rename(&stage, to)).map_err(told)?;
        }
        let mut count = new.len();
        let before = if lines { file_stamp(&part.here) } else { None };
        if lines {
            count += union(&part.here, &part.root).map_err(told)?;
        }
        self.swap(part, &kept).map_err(told)?;
        if lines && (before.is_none() || file_stamp(&kept) != before) {
            count += union(&kept, &part.root).map_err(told)?;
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
                if kind.is_dir() {
                    todo.push((from, to));
                } else if !kind.is_file() {
                    let shown = from.file_name().unwrap_or_default().to_string_lossy();
                    return Err(format!("{shown} is a link inside, so nothing was moved"));
                } else {
                    let meta = file.metadata().ok();
                    let touched = meta.as_ref().and_then(|about| about.modified().ok()).unwrap_or(self.now);
                    if self.now.duration_since(touched).unwrap_or_default() < QUIET {
                        let shown = from.file_name().unwrap_or_default().to_string_lossy();
                        return Err(format!("{shown} is in use, so nothing was moved; try again later"));
                    }
                    match fs::metadata(&to) {
                        Err(_) => found.push((from, to)),
                        Ok(to_meta) => {
                            let same = meta
                                .as_ref()
                                .is_some_and(|from_meta| same_sized(&from, from_meta, &to, &to_meta).unwrap_or(false));
                            if !same {
                                let shown = from.file_name().unwrap_or_default().to_string_lossy();
                                return Err(format!("{shown} is there twice and differs, so nothing was moved"));
                            }
                        }
                    }
                }
            }
        }
        Ok(found)
    }
}

struct MaybeU64(Option<u64>);

impl<'de> Deserialize<'de> for MaybeU64 {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Pick;

        impl<'de> serde::de::Visitor<'de> for Pick {
            type Value = MaybeU64;

            fn expecting(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                out.write_str("any json value")
            }

            fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
                Ok(MaybeU64(Some(value)))
            }

            fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
                Ok(MaybeU64(None))
            }

            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
                Ok(MaybeU64(None))
            }

            fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
                Ok(MaybeU64(None))
            }

            fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
                Ok(MaybeU64(None))
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(MaybeU64(None))
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                Ok(MaybeU64(None))
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?.is_some() {}
                Ok(MaybeU64(None))
            }
        }

        deserializer.deserialize_any(Pick)
    }
}

struct Stamp(u64);

impl<'de> Deserialize<'de> for Stamp {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        enum Key {
            Timestamp,
            Ts,
            Other,
        }

        impl<'de> Deserialize<'de> for Key {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                struct Pick;

                impl serde::de::Visitor<'_> for Pick {
                    type Value = Key;

                    fn expecting(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                        out.write_str("a json key")
                    }

                    fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
                        Ok(match value {
                            "timestamp" => Key::Timestamp,
                            "ts" => Key::Ts,
                            _ => Key::Other,
                        })
                    }
                }

                deserializer.deserialize_identifier(Pick)
            }
        }

        struct Pick;

        impl<'de> serde::de::Visitor<'de> for Pick {
            type Value = Stamp;

            fn expecting(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                out.write_str("a json object")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut timestamp = None;
                let mut ts = None;
                while let Some(key) = map.next_key::<Key>()? {
                    match key {
                        Key::Timestamp => timestamp = map.next_value::<MaybeU64>()?.0,
                        Key::Ts => ts = map.next_value::<MaybeU64>()?.0,
                        Key::Other => {
                            map.next_value::<serde::de::IgnoredAny>()?;
                        }
                    }
                }
                Ok(Stamp(timestamp.or(ts).unwrap_or(0)))
            }
        }

        deserializer.deserialize_map(Pick)
    }
}

fn skip_ws(mut bytes: &[u8]) -> &[u8] {
    while let Some(&first) = bytes.first() {
        if matches!(first, b' ' | b'\t' | b'\n' | b'\r') {
            bytes = &bytes[1..];
        } else {
            break;
        }
    }
    bytes
}

fn scan_plain_str(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let rest = bytes.strip_prefix(b"\"")?;
    for (idx, &byte) in rest.iter().enumerate() {
        if byte == b'"' {
            return Some((&rest[..idx], &rest[idx + 1..]));
        }
        if byte == b'\\' || byte < 0x20 {
            return None;
        }
    }
    None
}

fn scan_u64(bytes: &[u8]) -> Option<(u64, &[u8])> {
    let first = *bytes.first()?;
    if first == b'0' {
        let rest = &bytes[1..];
        if rest.first().is_some_and(u8::is_ascii_digit) {
            return None;
        }
        return Some((0, rest));
    }
    if !first.is_ascii_digit() {
        return None;
    }
    let mut val = u64::from(first - b'0');
    let mut idx = 1;
    while let Some(&byte) = bytes.get(idx) {
        if !byte.is_ascii_digit() {
            break;
        }
        val = val.checked_mul(10)?.checked_add(u64::from(byte - b'0'))?;
        idx += 1;
    }
    Some((val, &bytes[idx..]))
}

fn fast_when(line: &str) -> Option<u64> {
    let mut bytes = skip_ws(line.as_bytes()).strip_prefix(b"{")?;
    let mut timestamp = None;
    let mut ts = None;
    let mut first = true;
    loop {
        bytes = skip_ws(bytes);
        if let Some(rest) = bytes.strip_prefix(b"}") {
            return skip_ws(rest).is_empty().then_some(timestamp.or(ts).unwrap_or(0));
        }
        if !first {
            bytes = skip_ws(bytes.strip_prefix(b",")?);
        }
        first = false;
        let (key, rest) = scan_plain_str(bytes)?;
        bytes = skip_ws(skip_ws(rest).strip_prefix(b":")?);
        if key == b"timestamp" {
            let (val, rest) = scan_u64(bytes)?;
            timestamp = Some(val);
            bytes = rest;
        } else if key == b"ts" {
            let (val, rest) = scan_u64(bytes)?;
            ts = Some(val);
            bytes = rest;
        } else if let Some(&lead) = bytes.first() {
            bytes = match lead {
                b'"' => scan_plain_str(bytes)?.1,
                b'0'..=b'9' => scan_u64(bytes)?.1,
                b't' => bytes.strip_prefix(b"true")?,
                b'f' => bytes.strip_prefix(b"false")?,
                b'n' => bytes.strip_prefix(b"null")?,
                b'{' => skip_ws(&bytes[1..]).strip_prefix(b"}")?,
                _ => return None,
            };
        } else {
            return None;
        }
    }
}

fn when(line: &str) -> u64 {
    fast_when(line).unwrap_or_else(|| serde_json::from_str::<Stamp>(line).ok().map_or(0, |stamp| stamp.0))
}

fn union(from: &Path, into: &Path) -> io::Result<usize> {
    let into = &fs::canonicalize(into)?;
    let more = fs::read_to_string(from)?;
    let mut into_file = fs::File::open(into)?;
    let into_meta = into_file.metadata()?;
    let perms = into_meta.permissions();
    let mut all = String::with_capacity(usize::try_from(into_meta.len()).unwrap_or(0));
    into_file.read_to_string(&mut all)?;
    drop(into_file);
    let est = (all.len() / 64).max(16);
    let mut lines: Vec<&str> = Vec::with_capacity(est + (more.len() / 64));
    let mut known: HashSet<&str> = HashSet::with_capacity(est);
    for line in all.lines() {
        lines.push(line);
        known.insert(line);
    }
    let before = lines.len();
    for line in more.lines() {
        if !line.trim().is_empty() && !known.contains(line) {
            lines.push(line);
        }
    }
    let added = lines.len() - before;
    if added == 0 {
        return Ok(0);
    }
    drop(known);
    lines.sort_by_cached_key(|line| when(line));
    let stage = into.with_extension("cook-part");
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        opts.mode(perms.mode());
    }
    let mut out = io::BufWriter::with_capacity(64 * 1024, opts.open(&stage)?);
    for line in &lines {
        out.write_all(line.as_bytes())?;
        out.write_all(b"\n")?;
    }
    let file = out.into_inner().map_err(io::IntoInnerError::into_error)?;
    file.set_permissions(perms)?;
    drop(file);
    if fs::metadata(into)?.len() != all.len() as u64 {
        fs::remove_file(&stage)?;
        return Err(io::Error::other("it changed meanwhile, so nothing was moved"));
    }
    fs::rename(&stage, into)?;
    Ok(added)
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
    for part in parts(home, base, root) {
        let made =
            part.drift == Drift::Missing && part.here.parent().is_some_and(|above| fs::create_dir_all(above).is_ok());
        if made {
            let _ = link(&part.root, &part.here);
        }
    }
}

pub type Print = Vec<(PathBuf, Option<(u64, Option<SystemTime>)>)>;

pub fn print(homes: &[Home], base: &Path) -> Print {
    let total = homes.iter().map(|home| home.tool.manual().logins.len()).sum();
    let mut out = Vec::with_capacity(total);
    for home in homes {
        let main;
        let dir = match &home.path {
            Some(path) => path.as_path(),
            None => {
                main = home.tool.main(base);
                main.as_path()
            }
        };
        for name in home.tool.manual().logins {
            let path = dir.join(name);
            let seen = fs::symlink_metadata(&path).ok().map(|file| (file.len(), file.modified().ok()));
            out.push((path, seen));
        }
    }
    out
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
