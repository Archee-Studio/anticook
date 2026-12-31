use std::{
    collections::{BTreeMap, HashSet},
    env,
    ffi::OsString,
    fmt, fs,
    path::{Path, PathBuf},
    process::Command,
};

use jiff::{SignedDuration, Timestamp};

use crate::{
    login::walled,
    quota::{Account, Quota, Tool, WEEK, Window},
    shell::{Shell, find},
};

pub(crate) mod agy;
mod claude;
mod codex;
pub mod colab;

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
        let folder = match self.tool {
            Tool::Claude => "CLAUDE_CONFIG_DIR",
            Tool::Codex => "CODEX_HOME",
            Tool::Agy | Tool::Colab => {
                if let Some(path) = &self.path {
                    let mut folder = OsString::from("--gemini_dir=");
                    folder.push(path);
                    command.arg(folder).env("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1");
                }
                return Ok(command);
            }
        };
        match &self.path {
            Some(path) => command.env(folder, path),
            None => command.env_remove(folder),
        };
        Ok(command)
    }

    pub fn start(&self, mode: Mode, rest: &[String]) -> Result<Command, Trouble> {
        let mut command = self.build(false)?;
        command.args(match (self.tool, mode) {
            (Tool::Claude, Mode::Auto) => &["--permission-mode", "auto"][..],
            (Tool::Codex, Mode::Auto) => &["--approve-for-me"],
            (Tool::Agy, Mode::Auto) => &["--mode", "auto"],
            (Tool::Codex, Mode::Yolo) => &["--dangerously-bypass-approvals-and-sandbox"],
            (Tool::Colab, _) => &[],
            (_, Mode::Yolo) => &["--dangerously-skip-permissions"],
        });
        command.args(rest);
        Ok(command)
    }

    pub fn login(&self) -> Result<Command, Trouble> {
        if self.tool == Tool::Colab {
            return colab::login(self);
        }
        let mut command = self.command()?;
        command.args(if self.tool == Tool::Claude { &["auth", "login"][..] } else { &["login"] });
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

pub fn homes(names: &BTreeMap<String, String>) -> Vec<Home> {
    let Some(base) = env::home_dir() else { return Vec::new() };
    let mut homes = Vec::new();
    for tool in Tool::ALL.into_iter().filter(|tool| find(tool.name()).is_some()) {
        homes.push(Home { tool, name: "main".into(), path: None, known: None });
        let more = folders(&base, tool.folder(), signs(tool)).into_iter();
        homes.extend(more.map(|(name, path)| Home { tool, name, path: Some(path), known: None }));
    }
    label(&mut homes, names);
    homes
}

fn label(homes: &mut [Home], names: &BTreeMap<String, String>) {
    let mut taken = HashSet::new();
    for home in homes {
        if let Some(name) = names.get(&home.title()) {
            home.name.clone_from(name);
        }
        while !taken.insert(home.title()) {
            home.name.push_str("-2");
        }
    }
}

fn signs(tool: Tool) -> &'static [&'static str] {
    match tool {
        Tool::Claude => &[".claude.json"],
        Tool::Codex => &["config.toml", "auth.json"],
        Tool::Agy => &["antigravity-cli"],
        Tool::Colab => &["sessions.json"],
    }
}

fn used(path: &Path) -> bool {
    path.join("auth.json").exists()
        || fs::read_to_string(path.join(".claude.json")).is_ok_and(|text| text.contains("\"oauthAccount\""))
}

fn folders(base: &Path, start: &str, signs: &[&str]) -> Vec<(String, PathBuf)> {
    let inside = |folder: &Path| fs::read_dir(folder).into_iter().flatten().flatten().map(|file| file.path());
    let mut found: Vec<(String, PathBuf)> = inside(base)
        .filter_map(|path| Some((path.file_name()?.to_str()?.strip_prefix(start)?.to_owned(), path)))
        .filter(|(_, path)| signs.iter().any(|sign| path.join(sign).exists()))
        .collect();
    let shared: HashSet<PathBuf> = found
        .iter()
        .flat_map(|(_, path)| inside(path))
        .filter_map(|file| {
            let target = file.parent()?.join(fs::read_link(&file).ok()?);
            fs::canonicalize(target.parent()?).ok()
        })
        .collect();
    let shared = |path: &Path| fs::canonicalize(path).is_ok_and(|path| shared.contains(&path));
    found.retain(|(_, path)| used(path) || !shared(path));
    found.sort();
    found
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

fn title(name: &str) -> String {
    let mut letters = name.split(['_', '-', ' ']).next().unwrap_or_default().chars();
    letters.next().map_or(String::new(), |first| first.to_uppercase().chain(letters).collect())
}

#[cfg(test)]
mod tests {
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
        let names: Vec<String> =
            folders(&base, ".claude-", &[".claude.json"]).into_iter().map(|(name, _)| name).collect();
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
