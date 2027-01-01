use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    env,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

use serde::{Deserialize, Serialize};

use crate::{
    quota::{GPUS, Status, Tool, format_rfc3339_utc},
    runs::{DateCache, Start, find_json_special, parse_rfc3339_bytes_cached, stream_lines},
    tools::{Mode, there},
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Picks {
    pub mode: Mode,
    pub last: Option<(Tool, String)>,
    pub names: BTreeMap<String, String>,
    pub hidden: BTreeSet<String>,
    pub colab: String,
    pub gpu: String,
    pub rates: BTreeMap<String, f64>,
}

impl Default for Picks {
    fn default() -> Self {
        Self {
            mode: Mode::Auto,
            last: None,
            names: BTreeMap::new(),
            hidden: BTreeSet::new(),
            colab: "main".into(),
            gpu: GPUS[0].name.into(),
            rates: BTreeMap::new(),
        }
    }
}

static TURN: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug, Clone)]
pub struct Store {
    folder: Option<PathBuf>,
}

enum ReadPicks {
    Valid(Picks),
    Missing,
    Aside(String),
}

impl Store {
    pub fn here() -> Self {
        let set = |name: &str| env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
        let base = if cfg!(windows) {
            set("LOCALAPPDATA")
        } else {
            set("XDG_STATE_HOME").or_else(|| env::home_dir().map(|home| home.join(".local/state")))
        };
        Self { folder: base.map(|base| base.join("anticook")) }
    }

    pub fn folder(&self) -> Option<&Path> {
        self.folder.as_deref()
    }

    pub fn tidy(&self, base: &Path) -> io::Result<String> {
        let Some(folder) = &self.folder else {
            return Ok("cook forgot names of folders that are gone".into());
        };
        let _turn = self.turn(folder)?;
        match self.read_or_aside(folder)? {
            ReadPicks::Aside(name) => Ok(format!("cook kept its broken notes as {name} and starts new ones")),
            ReadPicks::Missing => Ok("cook forgot names of folders that are gone".into()),
            ReadPicks::Valid(mut picks) => {
                let before = picks.names.len();
                picks.names.retain(|title, _| there(title, base));
                if picks.names.len() != before {
                    self.save(folder, "picks.json", &picks)?;
                }
                Ok("cook forgot names of folders that are gone".into())
            }
        }
    }

    fn read_or_aside(&self, folder: &Path) -> io::Result<ReadPicks> {
        let file = folder.join("picks.json");
        let text = match fs::read(&file) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(ReadPicks::Missing),
            text => text?,
        };
        if let Ok(picks) = serde_json::from_slice(&text) {
            return Ok(ReadPicks::Valid(picks));
        }
        let free = |at: usize| if at == 1 { "picks.bad.json".into() } else { format!("picks.bad.{at}.json") };
        let name = (1..).map(free).find(|name| !folder.join(name).exists()).unwrap_or_default();
        fs::rename(file, folder.join(&name))?;
        Ok(ReadPicks::Aside(name))
    }

    pub fn picks(&self) -> Picks {
        self.load_small("picks.json").unwrap_or_default()
    }

    pub fn status(&self) -> Option<Status> {
        let bytes = read_child_vec(self.folder.as_ref()?, "status.json")?;
        serde_json::from_slice::<Status>(&bytes).ok().filter(|status| status.version == 1)
    }

    pub fn starts(&self) -> Vec<Start> {
        let Some(folder) = &self.folder else { return Vec::new() };
        let Some(mut file) = open_child(folder, "starts.jsonl") else { return Vec::new() };
        let size = file.metadata().ok().and_then(|meta| usize::try_from(meta.len()).ok()).unwrap_or(0);
        let mut starts = Vec::with_capacity(if size == 0 { 0 } else { (size / 56).max(8) });
        let mut cache = DateCache::new();
        let res = stream_lines::<65_536>(&mut file, |line| {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if line.is_empty() {
                return;
            }
            if let Some(start) = parse_start(line, &mut cache).or_else(|| parse_start_fallback(line)) {
                starts.push(start);
            }
        });
        if res.is_err() {
            return Vec::new();
        }
        starts
    }

    pub(crate) fn starts_matching(&self, names: &[&str]) -> Vec<Start> {
        if names.is_empty() {
            return Vec::new();
        }
        let Some(folder) = &self.folder else { return Vec::new() };
        let Some(mut file) = open_child(folder, "starts.jsonl") else { return Vec::new() };
        let mut starts = Vec::new();
        let mut cache = DateCache::new();
        if let [only] = names {
            let only_bytes = only.as_bytes();
            let only_plain = is_plain_json_str(only_bytes);
            let res = stream_lines::<65_536>(&mut file, |line| {
                let line = line.strip_suffix(b"\r").unwrap_or(line);
                if line.is_empty() {
                    return;
                }
                match parse_start_if_matching_one(line, only, only_bytes, only_plain, &mut cache) {
                    Some(Some(start)) => starts.push(start),
                    Some(None) => {}
                    None => {
                        if let Some(start) = parse_start_fallback(line)
                            && start.name.as_bytes() == only_bytes
                        {
                            starts.push(start);
                        }
                    }
                }
            });
            if res.is_err() {
                return Vec::new();
            }
            return starts;
        }
        let name_set = (names.len() > 8).then(|| names.iter().map(|name| name.as_bytes()).collect::<HashSet<_>>());
        let res = stream_lines::<65_536>(&mut file, |line| {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if line.is_empty() {
                return;
            }
            match parse_start_if_matching(line, names, name_set.as_ref(), &mut cache) {
                Some(Some(start)) => starts.push(start),
                Some(None) => {}
                None => {
                    if let Some(start) = parse_start_fallback(line)
                        && name_matches(start.name.as_bytes(), names, name_set.as_ref())
                    {
                        starts.push(start);
                    }
                }
            }
        });
        if res.is_err() {
            return Vec::new();
        }
        starts
    }

    pub fn note_start(&self, start: &Start) -> io::Result<()> {
        let Some(folder) = &self.folder else { return Ok(()) };
        let mut stack = [0u8; 256];
        let heap;
        let buf: &[u8] = if let Some(len) = format_start_fast(start, &mut stack) {
            stack.get(..len).unwrap_or(&[])
        } else {
            let mut vec = Vec::with_capacity(320);
            serde_json::to_writer(&mut vec, start)?;
            vec.push(b'\n');
            heap = vec;
            &heap
        };
        let mut options = secret();
        options.create(true).append(true);
        with_child(folder, "starts.jsonl", |path| {
            let mut file = open_in(folder, &options, path)?;
            file.write_all(buf)
        })
    }

    pub fn keep_picks(&self, picks: &Picks) -> io::Result<()> {
        let Some(folder) = &self.folder else { return Ok(()) };
        let _turn = self.turn(folder)?;
        if matches!(self.read_or_aside(folder)?, ReadPicks::Valid(ref kept) if kept == picks) {
            return Ok(());
        }
        self.save(folder, "picks.json", picks)
    }

    pub fn change(&self, edit: impl FnOnce(&mut Picks)) -> io::Result<Picks> {
        let Some(folder) = &self.folder else {
            let mut picks = Picks::default();
            edit(&mut picks);
            return Ok(picks);
        };
        let _turn = self.turn(folder)?;
        let (mut picks, original) = match self.read_or_aside(folder)? {
            ReadPicks::Valid(picks) => {
                let original = picks.clone();
                (picks, Some(original))
            }
            ReadPicks::Missing | ReadPicks::Aside(_) => (Picks::default(), None),
        };
        edit(&mut picks);
        if original.as_ref() != Some(&picks) {
            self.save(folder, "picks.json", &picks)?;
        }
        Ok(picks)
    }

    fn turn(&self, folder: &Path) -> io::Result<File> {
        let mut options = secret();
        options.create(true).write(true).truncate(false);
        let file = open_in(folder, &options, &folder.join("picks.lock"))?;
        let _ = file.lock();
        Ok(file)
    }

    pub fn keep_status(&self, status: &Status) -> io::Result<()> {
        let Some(folder) = &self.folder else { return Ok(()) };
        self.save(folder, "status.json", status)
    }

    fn load_small(&self, name: &str) -> Option<Picks> {
        let mut file = open_child(self.folder.as_ref()?, name)?;
        let mut stack = [0u8; 2048];
        let mut filled = 0;
        while filled < stack.len() {
            match file.read(&mut stack[filled..]) {
                Ok(0) => return serde_json::from_slice(&stack[..filled]).ok(),
                Ok(n) => filled += n,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return None,
            }
        }
        let size = file.metadata().ok().and_then(|meta| usize::try_from(meta.len()).ok()).unwrap_or(0);
        let mut buf = Vec::with_capacity(size.max(filled).saturating_add(64));
        buf.extend_from_slice(&stack);
        file.read_to_end(&mut buf).ok()?;
        serde_json::from_slice(&buf).ok()
    }

    fn save(&self, folder: &Path, name: &str, what: &impl Serialize) -> io::Result<()> {
        let turn = TURN.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let mut name_buf = [0u8; 64];
        let fallback_name;
        let tmp_name = match temp_name(&mut name_buf, name, pid, turn) {
            Some(tmp) => tmp,
            None => {
                fallback_name = format!("{name}.{pid}.{turn}");
                fallback_name.as_str()
            }
        };
        let durable = name == "picks.json";
        with_child(folder, tmp_name, |part| {
            let write = || {
                let mut buf = Vec::with_capacity(if durable { 256 } else { 16_384 });
                serde_json::to_writer(&mut buf, what)?;
                let mut options = secret();
                options.create(true).write(true).truncate(true);
                let mut file = open_in(folder, &options, part)?;
                file.write_all(&buf)?;
                if durable {
                    file.sync_all()?;
                }
                drop(file);
                with_child(folder, name, |dest| fs::rename(part, dest))
            };
            write().inspect_err(|_| drop(fs::remove_file(part)))
        })
    }
}

#[cfg(unix)]
pub(crate) fn with_child<R>(folder: &Path, name: &str, f: impl FnOnce(&Path) -> R) -> R {
    use std::os::unix::ffi::OsStrExt;
    let dir = folder.as_os_str().as_bytes();
    let tail = name.as_bytes();
    if !dir.is_empty() && dir.len() + 1 + tail.len() <= 256 {
        let mut buf = [0u8; 256];
        let sep = usize::from(dir.last() != Some(&b'/'));
        let len = dir.len() + sep + tail.len();
        buf[..dir.len()].copy_from_slice(dir);
        if sep == 1 {
            buf[dir.len()] = b'/';
        }
        buf[dir.len() + sep..len].copy_from_slice(tail);
        return f(Path::new(std::ffi::OsStr::from_bytes(&buf[..len])));
    }
    f(&folder.join(name))
}

#[cfg(not(unix))]
pub(crate) fn with_child<R>(folder: &Path, name: &str, f: impl FnOnce(&Path) -> R) -> R {
    f(&folder.join(name))
}

pub(crate) fn open_child(folder: &Path, name: &str) -> Option<File> {
    with_child(folder, name, |path| File::open(path).ok())
}

fn read_child_vec(folder: &Path, name: &str) -> Option<Vec<u8>> {
    let mut file = open_child(folder, name)?;
    let size = file.metadata().ok().and_then(|meta| usize::try_from(meta.len()).ok()).unwrap_or(0);
    let mut buf = Vec::with_capacity(size.saturating_add(1));
    file.read_to_end(&mut buf).ok()?;
    Some(buf)
}

#[inline]
fn is_plain_json_str(bytes: &[u8]) -> bool {
    find_json_special(bytes).is_none()
}

#[inline]
fn push_bytes(buf: &mut [u8], pos: &mut usize, src: &[u8]) -> Option<()> {
    let end = pos.checked_add(src.len())?;
    buf.get_mut(*pos..end)?.copy_from_slice(src);
    *pos = end;
    Some(())
}

#[inline]
fn fmt_u64(mut value: u64, buf: &mut [u8; 20]) -> &[u8] {
    let mut pos = buf.len();
    loop {
        pos -= 1;
        if let Some(slot) = buf.get_mut(pos) {
            *slot = b'0' + u8::try_from(value % 10).unwrap_or(0);
        }
        value /= 10;
        if value == 0 {
            break;
        }
    }
    buf.get(pos..).unwrap_or(&[])
}

#[inline]
fn temp_name<'a>(buf: &'a mut [u8; 64], name: &str, pid: u32, turn: usize) -> Option<&'a str> {
    let mut pos = 0;
    let mut digits = [0u8; 20];
    push_bytes(buf, &mut pos, name.as_bytes())?;
    push_bytes(buf, &mut pos, b".")?;
    push_bytes(buf, &mut pos, fmt_u64(u64::from(pid), &mut digits))?;
    push_bytes(buf, &mut pos, b".")?;
    push_bytes(buf, &mut pos, fmt_u64(u64::try_from(turn).ok()?, &mut digits))?;
    std::str::from_utf8(buf.get(..pos)?).ok()
}

#[inline]
fn format_start_fast(start: &Start, buf: &mut [u8; 256]) -> Option<usize> {
    let name_bytes = start.name.as_bytes();
    if !is_plain_json_str(name_bytes) {
        return None;
    }
    let home_bytes = match &start.home {
        None => None,
        Some(path) => {
            let bytes = path.to_str()?.as_bytes();
            if !is_plain_json_str(bytes) {
                return None;
            }
            Some(bytes)
        }
    };
    let mut ts_buf = [0u8; 32];
    let ts = format_rfc3339_utc(start.at, &mut ts_buf)?;
    let mut pos = 0;
    push_bytes(buf, &mut pos, b"{\"at\":\"")?;
    push_bytes(buf, &mut pos, ts.as_bytes())?;
    push_bytes(buf, &mut pos, b"\",\"name\":\"")?;
    push_bytes(buf, &mut pos, name_bytes)?;
    push_bytes(buf, &mut pos, b"\",\"home\":")?;
    match home_bytes {
        None => push_bytes(buf, &mut pos, b"null}\n")?,
        Some(bytes) => {
            push_bytes(buf, &mut pos, b"\"")?;
            push_bytes(buf, &mut pos, bytes)?;
            push_bytes(buf, &mut pos, b"\"}\n")?;
        }
    }
    Some(pos)
}

#[inline]
fn raw_json_str(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let idx = find_json_special(bytes)?;
    if bytes[idx] == b'"' { Some((&bytes[..idx], &bytes[idx + 1..])) } else { None }
}

#[inline(always)]
fn split_at_field(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    if bytes.len() > 20 && bytes[19] == b'Z' && bytes[20] == b'"' {
        return Some((&bytes[..20], &bytes[21..]));
    }
    if bytes.len() > 20 && bytes[19] == b'.' {
        let rel = bytes[20..].iter().position(|&b| b == b'"')?;
        let end = 20 + rel;
        return Some((&bytes[..end], &bytes[end + 1..]));
    }
    let end = bytes.iter().position(|&b| b == b'"')?;
    Some((&bytes[..end], &bytes[end + 1..]))
}

#[inline]
fn name_matches(name: &[u8], names: &[&str], name_set: Option<&HashSet<&[u8]>>) -> bool {
    if let Some(set) = name_set {
        set.contains(name)
    } else {
        names.iter().any(|candidate| candidate.as_bytes() == name)
    }
}

#[inline(always)]
fn parse_home_raw(rest: &[u8]) -> Option<Option<&[u8]>> {
    let rest = rest.strip_prefix(b",\"home\":")?;
    if rest == b"null}" {
        return Some(None);
    }
    let inner = rest.strip_prefix(b"\"")?.strip_suffix(b"\"}")?;
    is_plain_json_str(inner).then_some(Some(inner))
}

#[inline]
fn finish_start(at_raw: &[u8], name_raw: &[u8], rest: &[u8], cache: &mut DateCache) -> Option<Start> {
    let home_raw = parse_home_raw(rest)?;
    let at = parse_rfc3339_bytes_cached(at_raw, cache)?;
    let name = std::str::from_utf8(name_raw).ok()?;
    let home_str = match home_raw {
        None => None,
        Some(path_raw) => Some(std::str::from_utf8(path_raw).ok()?),
    };
    Some(Start { at, name: name.to_owned(), home: home_str.map(PathBuf::from) })
}

#[inline]
fn finish_start_with_name(at_raw: &[u8], name: &str, rest: &[u8], cache: &mut DateCache) -> Option<Start> {
    let home_raw = parse_home_raw(rest)?;
    let at = parse_rfc3339_bytes_cached(at_raw, cache)?;
    let home_str = match home_raw {
        None => None,
        Some(path_raw) => Some(std::str::from_utf8(path_raw).ok()?),
    };
    Some(Start { at, name: name.to_owned(), home: home_str.map(PathBuf::from) })
}

#[cold]
#[inline(never)]
fn parse_start_fallback(line: &[u8]) -> Option<Start> {
    serde_json::from_slice(line).ok()
}

#[inline]
fn parse_start(line: &[u8], cache: &mut DateCache) -> Option<Start> {
    let rest = line.strip_prefix(b"{\"at\":\"")?;
    let (at_raw, rest) = split_at_field(rest)?;
    let rest = rest.strip_prefix(b",\"name\":\"")?;
    let (name_raw, rest) = raw_json_str(rest)?;
    finish_start(at_raw, name_raw, rest, cache)
}

#[inline]
fn parse_start_if_matching_one(
    line: &[u8],
    only: &str,
    only_bytes: &[u8],
    only_plain: bool,
    cache: &mut DateCache,
) -> Option<Option<Start>> {
    if !only_plain {
        return None;
    }
    let rest = line.strip_prefix(b"{\"at\":\"")?;
    let (at_raw, rest) = split_at_field(rest)?;
    let rest = rest.strip_prefix(b",\"name\":\"")?;
    if !rest.starts_with(only_bytes) || rest.get(only_bytes.len()) != Some(&b'"') {
        return Some(None);
    }
    finish_start_with_name(at_raw, only, &rest[only_bytes.len() + 1..], cache).map(Some)
}

#[inline]
fn parse_start_if_matching(
    line: &[u8],
    names: &[&str],
    name_set: Option<&HashSet<&[u8]>>,
    cache: &mut DateCache,
) -> Option<Option<Start>> {
    let rest = line.strip_prefix(b"{\"at\":\"")?;
    let (at_raw, rest) = split_at_field(rest)?;
    let rest = rest.strip_prefix(b",\"name\":\"")?;
    let (name_raw, rest) = raw_json_str(rest)?;
    if !name_matches(name_raw, names, name_set) {
        return Some(None);
    }
    finish_start(at_raw, name_raw, rest, cache).map(Some)
}

fn open_in(folder: &Path, options: &OpenOptions, path: &Path) -> io::Result<File> {
    match options.open(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(folder)?;
            options.open(path)
        }
        opened => opened,
    }
}

#[cfg(unix)]
fn secret() -> OpenOptions {
    use std::os::unix::fs::OpenOptionsExt;
    let mut options = OpenOptions::new();
    options.mode(0o600);
    options
}

#[cfg(not(unix))]
fn secret() -> OpenOptions {
    OpenOptions::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_come_back_and_a_broken_file_is_forgotten() -> io::Result<()> {
        let folder = env::temp_dir().join(format!("cook-store-{}", std::process::id()));
        let store = Store { folder: Some(folder.clone()) };
        assert_eq!(store.picks(), Picks::default());
        let picks = Picks { mode: Mode::Yolo, last: Some((Tool::Codex, "main".into())), ..Picks::default() };
        store.keep_picks(&picks)?;
        assert_eq!(store.picks(), picks);
        fs::write(folder.join("picks.json"), "{")?;
        assert_eq!(store.picks(), Picks::default());
        let start = |home: Option<&str>| Start {
            at: jiff::Timestamp::UNIX_EPOCH,
            name: "a".into(),
            home: home.map(Into::into),
        };
        for home in [None, Some("/w")] {
            store.note_start(&start(home))?;
        }
        assert_eq!(store.starts(), [start(None), start(Some("/w"))]);
        fs::remove_dir_all(folder)
    }

    #[test]
    fn picks_it_cannot_read_are_put_aside_before_new_ones_are_written() -> io::Result<()> {
        let folder = env::temp_dir().join(format!("cook-aside-{}", std::process::id()));
        let store = Store { folder: Some(folder.clone()) };
        fs::create_dir_all(&folder)?;
        let newer = r#"{"names":{"codex work":"client"},"mode":"later"}"#;
        fs::write(folder.join("picks.json"), newer)?;
        store.keep_picks(&Picks::default())?;
        assert_eq!(fs::read_to_string(folder.join("picks.bad.json"))?, newer);
        fs::write(folder.join("picks.json"), "{")?;
        store.tidy(&folder)?;
        store.keep_picks(&Picks::default())?;
        let all = fs::read_dir(&folder)?.flatten().filter_map(|file| fs::read_to_string(file.path()).ok());
        let all: Vec<String> = all.collect();
        assert!(all.iter().any(|text| text == newer) && all.iter().any(|text| text == "{"), "{all:?}");
        fs::remove_dir_all(folder)
    }

    #[test]
    fn a_status_of_another_version_is_not_used() -> io::Result<()> {
        let folder = env::temp_dir().join(format!("cook-version-{}", std::process::id()));
        let store = Store { folder: Some(folder.clone()) };
        let mut status = crate::mock::load("rush", jiff::Timestamp::now()).unwrap_or_else(|err| unreachable!("{err}"));
        for version in [1, 2] {
            status.version = version;
            store.keep_status(&status)?;
            assert_eq!(store.status().is_some(), version == 1);
        }
        fs::remove_dir_all(folder)
    }

    #[test]
    fn a_save_that_fails_leaves_no_half_file() -> io::Result<()> {
        let folder = env::temp_dir().join(format!("cook-half-{}", std::process::id()));
        let store = Store { folder: Some(folder.clone()) };
        fs::create_dir_all(folder.join("status.json"))?;
        let status = crate::mock::load("rush", jiff::Timestamp::now()).unwrap_or_else(|err| unreachable!("{err}"));
        assert!(store.keep_status(&status).is_err());
        assert_eq!(fs::read_dir(&folder)?.count(), 1);
        fs::remove_dir_all(folder)
    }

    #[test]
    fn changes_made_at_the_same_time_are_all_kept() -> io::Result<()> {
        let folder = env::temp_dir().join(format!("cook-turns-{}", std::process::id()));
        let store = Store { folder: Some(folder.clone()) };
        std::thread::scope(|scope| {
            for hand in 0..4 {
                let store = &store;
                scope.spawn(move || {
                    for at in 0..25 {
                        let _ = store.change(|picks| picks.hidden.extend([format!("codex {hand}-{at}")]));
                    }
                });
            }
        });
        assert_eq!(store.picks().hidden.len(), 100);
        fs::remove_dir_all(folder)
    }

    #[test]
    fn two_threads_can_save_at_once() -> io::Result<()> {
        let folder = env::temp_dir().join(format!("cook-threads-{}", std::process::id()));
        let store = Store { folder: Some(folder.clone()) };
        let failed = std::thread::scope(|scope| {
            let save = || (0..200).filter(|_| store.keep_picks(&Picks::default()).is_err()).count();
            let hands: Vec<_> = (0..4).map(|_| scope.spawn(save)).collect();
            hands.into_iter().map(|hand| hand.join().unwrap_or(1)).sum::<usize>()
        });
        assert_eq!((failed, store.picks()), (0, Picks::default()));
        fs::remove_dir_all(folder)
    }

    #[test]
    fn starts_matching_filters_and_handles_fallback() -> io::Result<()> {
        let folder = env::temp_dir().join(format!("cook-match-{}", std::process::id()));
        let store = Store { folder: Some(folder.clone()) };
        let start = |name: &str, home: Option<&str>| Start {
            at: jiff::Timestamp::UNIX_EPOCH,
            name: name.into(),
            home: home.map(Into::into),
        };
        store.note_start(&start("job-1", None))?;
        store.note_start(&start("sess-main", Some("/w")))?;
        store.note_start(&start("job-2", Some("/x")))?;
        let reordered = "{\"name\":\"sess-main\",\"at\":\"1970-01-01T00:00:00Z\",\"home\":null}\r\n";
        let mut raw = fs::read(folder.join("starts.jsonl"))?;
        raw.extend_from_slice(reordered.as_bytes());
        fs::write(folder.join("starts.jsonl"), raw)?;
        assert_eq!(store.starts_matching(&[]), []);
        assert_eq!(store.starts_matching(&["none"]), []);
        assert_eq!(store.starts_matching(&["sess-main"]), [start("sess-main", Some("/w")), start("sess-main", None)]);
        let many = ["a", "b", "c", "d", "e", "f", "g", "h", "job-2"];
        assert_eq!(store.starts_matching(&many), [start("job-2", Some("/x"))]);
        fs::remove_dir_all(folder)
    }

    #[test]
    fn fast_start_parse_and_format_match_serde_json() {
        let samples = [
            Start { at: jiff::Timestamp::UNIX_EPOCH, name: "main".into(), home: None },
            Start { at: jiff::Timestamp::UNIX_EPOCH, name: "work".into(), home: Some("/w/a".into()) },
            Start {
                at: jiff::Timestamp::new(1_797_569_191, 120_000_000).unwrap_or(jiff::Timestamp::UNIX_EPOCH),
                name: "gpu-café".into(),
                home: Some("/w/colab".into()),
            },
            Start {
                at: jiff::Timestamp::new(1_797_569_191, 1).unwrap_or(jiff::Timestamp::UNIX_EPOCH),
                name: "tiny".into(),
                home: None,
            },
        ];
        let mut cache = DateCache::new();
        let mut stack = [0u8; 256];
        for start in &samples {
            let mut expected = serde_json::to_vec(start).unwrap_or_default();
            assert_eq!(parse_start(&expected, &mut cache), Some(start.clone()));
            assert_eq!(parse_start_if_matching(&expected, &["other"], None, &mut cache), Some(None));
            assert_eq!(
                parse_start_if_matching(&expected, &[start.name.as_str()], None, &mut cache),
                Some(Some(start.clone()))
            );
            expected.push(b'\n');
            let len = format_start_fast(start, &mut stack);
            assert_eq!(len.and_then(|n| stack.get(..n)), Some(expected.as_slice()));
        }
        for escaped in [
            Start { at: jiff::Timestamp::UNIX_EPOCH, name: "a\"b".into(), home: None },
            Start { at: jiff::Timestamp::UNIX_EPOCH, name: "ok".into(), home: Some("a\\b".into()) },
            Start { at: jiff::Timestamp::UNIX_EPOCH, name: "a\nb".into(), home: None },
        ] {
            assert_eq!(format_start_fast(&escaped, &mut stack), None);
        }
        let mut name_buf = [0u8; 64];
        assert_eq!(temp_name(&mut name_buf, "picks.json", 42, 7), Some("picks.json.42.7"));
    }
}
