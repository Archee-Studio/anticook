use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    quota::{GPUS, Status, Tool},
    runs::Start,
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
        let turn = self.turn()?;
        if let Some(name) = self.aside()? {
            return Ok(format!("cook kept its broken notes as {name} and starts new ones"));
        }
        drop(turn);
        self.change(|picks| picks.names.retain(|title, _| there(title, base)))?;
        Ok("cook forgot names of folders that are gone".into())
    }

    fn aside(&self) -> io::Result<Option<String>> {
        let Some(folder) = &self.folder else { return Ok(None) };
        let file = folder.join("picks.json");
        let text = match fs::read(&file) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            text => text?,
        };
        if serde_json::from_slice::<Picks>(&text).is_ok() {
            return Ok(None);
        }
        let free = |at: usize| if at == 1 { "picks.bad.json".into() } else { format!("picks.bad.{at}.json") };
        let name = (1..).map(free).find(|name| !folder.join(name).exists()).unwrap_or_default();
        fs::rename(file, folder.join(&name))?;
        Ok(Some(name))
    }

    pub fn picks(&self) -> Picks {
        self.load("picks.json").unwrap_or_default()
    }

    pub fn status(&self) -> Option<Status> {
        self.load("status.json").filter(|status: &Status| status.version == 1)
    }

    pub fn starts(&self) -> Vec<Start> {
        let file = self.folder.as_ref().and_then(|folder| fs::read_to_string(folder.join("starts.jsonl")).ok());
        file.unwrap_or_default().lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
    }

    pub fn note_start(&self, start: &Start) -> io::Result<()> {
        let Some(folder) = &self.folder else { return Ok(()) };
        fs::create_dir_all(folder)?;
        let mut file = secret().create(true).append(true).open(folder.join("starts.jsonl"))?;
        file.write_all(format!("{}\n", serde_json::to_string(start)?).as_bytes())
    }

    pub fn keep_picks(&self, picks: &Picks) -> io::Result<()> {
        self.change(|kept| kept.clone_from(picks)).map(drop)
    }

    pub fn change(&self, edit: impl FnOnce(&mut Picks)) -> io::Result<Picks> {
        let _turn = self.turn()?;
        self.aside()?;
        let mut picks = self.picks();
        edit(&mut picks);
        self.save("picks.json", &picks)?;
        Ok(picks)
    }

    fn turn(&self) -> io::Result<Option<File>> {
        let Some(folder) = &self.folder else { return Ok(None) };
        fs::create_dir_all(folder)?;
        let file = secret().create(true).write(true).truncate(false).open(folder.join("picks.lock"))?;
        let _ = file.lock();
        Ok(Some(file))
    }

    pub fn keep_status(&self, status: &Status) -> io::Result<()> {
        self.save("status.json", status)
    }

    fn load<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        serde_json::from_slice(&fs::read(self.folder.as_ref()?.join(name)).ok()?).ok()
    }

    fn save(&self, name: &str, what: &impl Serialize) -> io::Result<()> {
        let Some(folder) = &self.folder else { return Ok(()) };
        fs::create_dir_all(folder)?;
        let turn = TURN.fetch_add(1, Ordering::Relaxed);
        let part = folder.join(format!("{name}.{}.{turn}", std::process::id()));
        let write = || {
            let mut file = secret().create(true).write(true).truncate(true).open(&part)?;
            file.write_all(&serde_json::to_vec_pretty(what)?)?;
            if name == "picks.json" {
                file.sync_all()?;
            }
            fs::rename(&part, folder.join(name))
        };
        write().inspect_err(|_| drop(fs::remove_file(&part)))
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
}
