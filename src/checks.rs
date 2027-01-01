use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    env, fs,
    path::{Path, PathBuf},
};

use jiff::{Timestamp, ToSpan};

use crate::{
    quota::{Status, Tool, minutes, span},
    share::{self, Drift, Part},
    store::Picks,
    tools::{FORCED, Home, INSIDE, Mode, claude, codex, colab, there},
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

impl Facts {
    pub fn here(picks: &Picks, homes: Vec<Home>, status: Option<Status>, state: Option<PathBuf>) -> Option<Self> {
        let env: HashMap<String, String> = env::vars_os()
            .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
            .collect();
        let path = env::split_paths(&env::var_os("PATH").unwrap_or_default()).collect();
        let base = env::home_dir()?;
        Some(Self::new(base, state, env, path, homes, picks.clone(), status, Timestamp::now()))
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
        for account in status.iter_mut().flat_map(|status| &mut status.accounts) {
            account.hidden = picks.hidden.contains(&account.title());
        }
        Self { base, state, env, path, homes, picks, status, now }
    }

    fn of(&self, tool: Tool) -> Vec<&Home> {
        self.homes.iter().filter(|home| home.tool == tool).collect()
    }

    fn folder(&self, home: &Home) -> PathBuf {
        share::folder(home, &self.base)
    }

    fn set(&self, name: &str) -> Option<&str> {
        self.env.get(name).map(String::as_str).filter(|value| on(value))
    }

    fn hits(&self, program: &str) -> BTreeSet<PathBuf> {
        let ends: &[&str] = if cfg!(windows) { &[".exe", ".cmd"] } else { &[""] };
        self.path
            .iter()
            .flat_map(|folder| ends.iter().map(move |end| folder.join(format!("{program}{end}"))))
            .filter(|path| path.is_file())
            .filter_map(|path| fs::canonicalize(path).ok())
            .collect()
    }

    fn signed_in(&self, home: &Home) -> bool {
        let known = self.status.as_ref().and_then(|status| status.accounts.iter().find(|account| home.is(account)));
        known.is_none_or(|account| account.signed_in)
    }
}

fn on(value: &str) -> bool {
    !["", "0", "false"].contains(&value)
}

struct Sheet<'a> {
    facts: &'a Facts,
    found: Vec<Finding>,
}

impl Sheet<'_> {
    fn say(&mut self, who: impl Into<String>, says: impl Into<String>, cure: Cure) {
        self.found.push(Finding { who: who.into(), says: says.into(), cure, part: None });
    }
}

pub fn check(facts: &Facts) -> Vec<Finding> {
    let mut sheet = Sheet { facts, found: Vec::new() };
    for part in [shell, machine, programs, folders, links, logins, claude, codex, skills, picks, plans] {
        part(&mut sheet);
    }
    sheet.found.sort_by_key(|found| found.cure);
    sheet.found
}

fn shell(sheet: &mut Sheet) {
    let facts = sheet.facts;
    let own = |name: &str| name == FORCED && facts.set(INSIDE).is_some();
    for (name, means) in over().filter(|(name, _)| facts.set(name).is_some() && !own(name)) {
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
        if facts.set("DBUS_SESSION_BUS_ADDRESS").is_none() && !facts.of(Tool::Agy).is_empty() {
            sheet.say("keyring", "there is none here, so agy main may forget its login", Cure::Know);
        }
        let value = fs::read_to_string("/proc/sys/kernel/apparmor_restrict_unprivileged_userns");
        let wall = value.is_ok_and(|text| text.trim() == "1") && !Path::new("/etc/apparmor.d/bwrap").exists();
        if wall && !facts.of(Tool::Codex).is_empty() {
            sheet.say("sandbox", "this Linux blocks the sandbox of Codex, so its commands may fail", Cure::Agent);
        }
        if Path::new("/.dockerenv").exists() {
            sheet.say("container", "logins are gone when it is rebuilt, unless your home is a volume", Cure::Know);
        }
        if facts.set("WSL_DISTRO_NAME").is_some() {
            for tool in Tool::ALL {
                if facts.hits(tool.name()).iter().any(|path| path.starts_with("/mnt/")) {
                    sheet.say(tool.name(), "this is the Windows one, so every account acts as one", Cure::You);
                }
            }
        }
    }
    if facts.set("USER") == Some("root") && facts.picks.mode == Mode::Yolo {
        sheet.say("yolo", "Claude Code refuses yolo when you are root", Cure::You);
    }
    if !facts.hits("curl").iter().any(|path| path.is_file()) {
        sheet.say("curl", "not installed, so there is no news about resets", Cure::You);
    }
    if !facts.of(Tool::Colab).is_empty() && facts.hits(colab::GCLOUD).is_empty() {
        sheet.say("gcloud", "not installed; you need it to add another colab account", Cure::Know);
    }
}

fn programs(sheet: &mut Sheet) {
    let facts = sheet.facts;
    for tool in Tool::ALL {
        let hits = facts.hits(tool.name());
        if hits.len() > 1 {
            sheet.say(tool.name(), format!("{} different copies are installed", hits.len()), Cure::Agent);
        }
        if hits.iter().any(|path| path.components().any(|part| part.as_os_str() == ".nvm")) {
            sheet.say(tool.name(), "it belongs to one Node version and goes away when you change it", Cure::Know);
        }
        if hits.is_empty() {
            let left = fs::read_dir(&facts.base).into_iter().flatten().flatten().any(|file| {
                let name = file.file_name().to_string_lossy().into_owned();
                name.starts_with(tool.folder()) && tool.is_account(&file.path())
            });
            let usual =
                [".local/bin", ".bun/bin", ".npm-global/bin", ".cargo/bin", "/opt/homebrew/bin", "/usr/local/bin"];
            let hidden =
                usual.iter().map(|folder| facts.base.join(folder).join(tool.name())).find(|path| path.is_file());
            if hidden.is_some() {
                sheet.say(tool.name(), "it is installed, but this terminal can't find it", Cure::Agent);
            } else if left {
                sheet.say(tool.name(), "you have accounts for it, but it is not installed", Cure::You);
            }
        }
    }
    let me = env::current_exe().and_then(fs::canonicalize).ok();
    let cooks = facts.hits("cook");
    if me.is_some_and(|me| !cooks.is_empty() && !cooks.contains(&me)) || cooks.len() > 1 {
        sheet.say("cook", "another program with this name is on your PATH", Cure::Know);
    }
}

fn folders(sheet: &mut Sheet) {
    let facts = sheet.facts;
    let known: BTreeSet<PathBuf> = facts.homes.iter().map(|home| facts.folder(home)).collect();
    for file in fs::read_dir(&facts.base).into_iter().flatten().flatten() {
        let name = file.file_name().to_string_lossy().into_owned();
        let Some(tool) = Tool::ALL.into_iter().find(|tool| name.starts_with(tool.folder())) else { continue };
        let path = file.path();
        let shared = share::roots(tool, &facts.base, &facts.homes).contains(&path);
        if known.contains(&path) || shared || !path.is_dir() || facts.hits(tool.name()).is_empty() {
            continue;
        }
        if !tool.is_account(&path) {
            sheet.say(format!("~/{name}"), "looks like an account, but nobody signed in there", Cure::Know);
        }
    }
    let mut real: BTreeMap<PathBuf, String> = BTreeMap::new();
    for home in &facts.homes {
        let (path, title) = (facts.folder(home), home.title());
        if let Ok(path) = fs::canonicalize(&path)
            && let Some(other) = real.insert(path, title.clone())
        {
            sheet.say(&title, format!("is the same folder as {other}"), Cure::You);
        }
        let text = path.to_string_lossy();
        if ["OneDrive", "Dropbox", "Mobile Documents", "Google Drive"].iter().any(|cloud| text.contains(cloud)) {
            sheet.say(&title, "this folder is synced to a cloud, and its login with it", Cure::You);
        }
        if let Some(why) = closed(&path) {
            sheet.say(&title, why, Cure::You);
        }
        let tracked = path
            .ancestors()
            .take_while(|above| above.starts_with(&facts.base))
            .any(|above| above.join(".git").exists());
        if tracked && home.tool.manual().logins.iter().any(|name| path.join(name).exists()) {
            sheet.say(&title, "its login is inside a git repository; keep it out of commits", Cure::You);
        }
    }
}

#[cfg(unix)]
fn closed(path: &Path) -> Option<&'static str> {
    use std::os::unix::fs::MetadataExt;
    let mine = fs::metadata(env::home_dir()?).ok()?.uid();
    let file = fs::metadata(path).ok()?;
    (file.uid() != mine).then_some("the folder belongs to another user, so nothing can be saved in it")
}

#[cfg(not(unix))]
fn closed(path: &Path) -> Option<&'static str> {
    fs::metadata(path).is_ok_and(|file| file.permissions().readonly()).then_some("the folder is read-only")
}

#[cfg(unix)]
fn open_to_all(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|file| file.permissions().mode() & 0o077 != 0)
}

#[cfg(not(unix))]
fn open_to_all(_: &Path) -> bool {
    false
}

fn links(sheet: &mut Sheet) {
    let facts = sheet.facts;
    for tool in Tool::ALL {
        let homes = facts.of(tool);
        let roots = share::roots(tool, &facts.base, &facts.homes);
        let [root] = &roots[..] else {
            sheet.say(tool.name(), format!("local work is split over {} folders", roots.len()), Cure::Agent);
            continue;
        };
        for home in homes.into_iter().filter(|home| facts.signed_in(home)) {
            let joined = share::joined(home, &facts.base, root);
            let parts = share::parts(home, &facts.base, root);
            if !joined && parts.iter().any(|part| Some(part.name.as_str()) == tool.manual().chats) {
                sheet.say(home.title(), "keeps its own chats, apart from the other accounts", Cure::Know);
            }
            for part in parts {
                let (says, cure) = match &part.drift {
                    Drift::Missing => (format!("{} is not linked yet", part.name), Cure::Itself),
                    Drift::Broken => (format!("the link {} is broken", part.name), Cure::Itself),
                    Drift::Own => (format!("{} went its own way", part.name), Cure::Itself),
                    Drift::Elsewhere(_) => (format!("{} links to another place", part.name), Cure::Know),
                };
                let cure = if joined || cure == Cure::Know { cure } else { continue };
                sheet.found.push(Finding { who: home.title(), says, cure, part: Some(part) });
            }
        }
    }
}

fn logins(sheet: &mut Sheet) {
    let facts = sheet.facts;
    let mut seen: BTreeMap<PathBuf, String> = BTreeMap::new();
    for home in &facts.homes {
        let folder = facts.folder(home);
        for name in home.tool.manual().logins {
            let path = folder.join(name);
            let Ok(real) = fs::canonicalize(&path) else { continue };
            if let Some(other) = seen.insert(real, home.title()) {
                sheet.say(home.title(), format!("has the same login file as {other}"), Cure::You);
            }
            if fs::symlink_metadata(&path).is_ok_and(|file| file.is_symlink()) {
                sheet.say(home.title(), "its login is a link; it should be a file of its own", Cure::You);
            }
            if open_to_all(&path) {
                sheet.say(home.title(), "other users of this computer can read its login", Cure::You);
            }
        }
        for private in home.tool.manual().private {
            if fs::symlink_metadata(folder.join(private)).is_ok_and(|file| file.is_symlink()) {
                sheet.say(home.title(), format!("{private} is linked, but belongs to one account"), Cure::Know);
            }
        }
        let filed = home.tool.manual().logins.iter().any(|name| folder.join(name).exists());
        if home.tool == Tool::Claude && cfg!(target_os = "macos") && filed {
            sheet.say(home.title(), "has a second login in a file, from a time the keychain was locked", Cure::Know);
        }
    }
    for tool in Tool::ALL {
        for root in share::roots(tool, &facts.base, &facts.homes) {
            let shared =
                root != tool.main(&facts.base) && !facts.of(tool).iter().any(|home| facts.folder(home) == root);
            if shared && tool.manual().logins.iter().any(|name| root.join(name).exists()) {
                sheet.say(tool.name(), "there is a login in the shared folder; it belongs to one account", Cure::You);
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
    let homes = facts.of(Tool::Claude);
    let mut kept: BTreeMap<PathBuf, BTreeSet<i64>> = BTreeMap::new();
    for home in &homes {
        let (title, folder) = (home.title(), facts.folder(home));
        let Ok(settings) = claude::settings(&folder) else {
            sheet.say(title, "settings.json has a mistake, so none of it counts", Cure::Agent);
            continue;
        };
        for (name, _) in settings.env.iter().filter(|(_, value)| on(value)) {
            if let Some((_, means)) = Tool::Claude.manual().over.iter().find(|(known, _)| known == name) {
                sheet.say(&title, format!("its settings set {name}: {means}"), Cure::You);
            }
        }
        for key in settings.pays {
            sheet.say(&title, format!("its settings have {key}, which decides who pays"), Cure::You);
        }
        if settings.yolo {
            sheet.say(&title, "asks for nothing when you start it without cook", Cure::Know);
        }
        let gone: BTreeSet<String> = scripts(&settings.runs, &facts.base)
            .into_iter()
            .filter(|path| !path.exists())
            .map(|path| short(&path, &facts.base))
            .collect();
        if let Some(first) = gone.first() {
            sheet.say(&title, format!("its settings run {first}, which is gone"), Cure::Agent);
        }
        if settings.plugins_gone {
            sheet.say(&title, "has plugins turned on that are not installed", Cure::Agent);
        }
        let chats = Tool::Claude.manual().chats.and_then(|chats| fs::canonicalize(folder.join(chats)).ok());
        if let Some(chats) = chats.filter(|_| facts.signed_in(home)) {
            kept.entry(chats).or_default().insert(settings.days);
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
    let servers = |home: &&Home| claude::servers(home, &facts.base);
    let sets: Vec<BTreeSet<String>> = homes.iter().filter(|home| facts.signed_in(home)).filter_map(servers).collect();
    if sets.windows(2).any(|pair| pair[0] != pair[1]) {
        sheet.say("claude", "not every account has the same MCP servers", Cure::Know);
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
    let is = |word: &String| ["/", "~/", "$HOME/"].iter().any(|start| word.starts_with(start));
    let place = |word: &str| {
        let tail = word.strip_prefix("~/").or_else(|| word.strip_prefix("$HOME/"));
        tail.map_or_else(|| PathBuf::from(word), |tail| base.join(tail))
    };
    let script = |line: &String| {
        let words = split(line).into_iter().flat_map(|word| if is(&word) { vec![word] } else { split(&word) });
        let word = words.into_iter().find(is)?;
        let first = place(word.split_whitespace().next().unwrap_or_default());
        Some(if first.exists() || word.contains(['&', '|', '<', '>']) { first } else { place(&word) })
    };
    let clear = |path: &PathBuf| !path.to_string_lossy().contains(['$', '*', ';', '`']);
    runs.iter().filter_map(script).filter(clear).collect()
}

fn codex(sheet: &mut Sheet) {
    let facts = sheet.facts;
    for home in facts.of(Tool::Codex) {
        let (title, config) = (home.title(), codex::config(&facts.folder(home)));
        if config.elsewhere {
            sheet.say(&title, "talks to another server, so this quota is not used", Cure::You);
        }
        if config.forced {
            sheet.say(&title, "its settings force one way to sign in and can sign you out", Cure::You);
        }
        if home.path.is_some() && !config.filed {
            sheet.say(&title, "does not say that its login stays in its own folder", Cure::You);
        }
        if config.keyring && cfg!(target_os = "linux") && facts.set("DBUS_SESSION_BUS_ADDRESS").is_none() {
            sheet.say(&title, "keeps its login in a keyring this computer doesn't have", Cure::You);
        }
    }
}

fn skills(sheet: &mut Sheet) {
    let facts = sheet.facts;
    for tool in Tool::ALL {
        for home in facts.of(tool) {
            let folder = facts.folder(home);
            for file in fs::read_dir(folder.join("skills")).into_iter().flatten().flatten() {
                if file.path().is_symlink() && !file.path().exists() {
                    let name = file.file_name().to_string_lossy().into_owned();
                    sheet.say(home.title(), format!("the skill {name} is a link to nowhere"), Cure::Agent);
                }
            }
        }
    }
}

fn picks(sheet: &mut Sheet) {
    let facts = sheet.facts;
    let Some(state) = &facts.state else {
        sheet.say("cook", "has no place to remember anything", Cure::You);
        return;
    };
    let file = state.join("picks.json");
    if fs::read(&file).is_ok_and(|text| serde_json::from_slice::<Picks>(&text).is_err()) {
        sheet.say("cook", "its own notes are broken; it keeps them aside and starts new ones", Cure::Itself);
    }
    if state.exists() && open_to_all(&file) {
        sheet.say("cook", "other users can read its notes", Cure::Know);
    }
    let usual = facts.base.join(".local/state/anticook");
    if *state != usual && usual.join("picks.json").exists() {
        sheet.say("cook", "XDG_STATE_HOME changed, so older names and picks are elsewhere", Cure::Know);
    }
    for title in facts.picks.names.keys().filter(|title| !there(title, &facts.base)) {
        sheet.say(title, "has a name in cook, but its folder is gone", Cure::Itself);
    }
}

fn plans(sheet: &mut Sheet) {
    let facts = sheet.facts;
    let Some(status) = &facts.status else { return };
    let mut people: HashMap<(&str, &str), String> = HashMap::new();
    for account in status.accounts.iter().filter(|account| account.signed_in && !account.hidden) {
        if let Some(trouble) = &account.trouble {
            sheet.say(account.title(), trouble, Cure::Agent);
        }
        if let Some(email) = &account.email
            && let Some(other) = people.insert((account.tool.name(), email), account.title())
        {
            sheet.say(
                account.title(),
                format!("has the same email as {other}, so it may be the same quota"),
                Cure::Know,
            );
        }
        let idle = account.units.as_ref().is_some_and(|units| units.machines.iter().any(|machine| machine.idle()));
        if idle {
            sheet.say(account.title(), "a machine is on and does nothing", Cure::You);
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
