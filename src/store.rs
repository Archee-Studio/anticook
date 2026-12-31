use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::PathBuf,
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    quota::{GPUS, Status, Tool},
    runs::Start,
    tools::Mode,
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
        self.save("picks.json", picks)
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
        let part = folder.join(format!("{name}.{}", std::process::id()));
        let mut file = secret().create(true).write(true).truncate(true).open(&part)?;
        file.write_all(&serde_json::to_vec_pretty(what)?)?;
        fs::rename(part, folder.join(name))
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
}
