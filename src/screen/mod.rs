use std::{
    collections::{BTreeMap, HashMap},
    io::{self, Write},
    time::{Duration, Instant},
};

use jiff::Timestamp;
use ratatui::{
    DefaultTerminal,
    crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind},
    layout::Rect,
};

use crate::{
    burn::{Dish, State, rank, rank_into},
    login::letter,
    mock,
    quota::{Account, GPUS, Status, Tool, minutes},
    reader::{Found, Reader},
    runs::Run,
    tools::{Mode, app},
};

pub mod advice;
pub mod font;
#[cfg(test)]
mod look;
pub mod morph;
pub mod page;
pub mod pen;
pub mod shade;
pub mod stage;
pub mod theme;

use font::Font;
use morph::Morph;
use stage::{Over, Stage};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    Row(usize),
    Filter(Option<Tool>),
    Mode(Mode),
    New,
    Tool(Tool),
    Order(usize),
    Gpu(usize),
    Key(KeyEvent),
    Card,
    Open(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Sure {
    Start,
    Stop(String),
}

#[derive(Debug, Clone)]
pub struct New {
    pub tool: Option<Tool>,
    pub name: String,
}

#[derive(Debug, Clone)]
pub enum End {
    Quit,
    Start(Account),
    Login(Account),
    New(Tool, String),
    Stop(Account),
    Name(Account, String),
    App(Account),
}

#[derive(Debug, Clone)]
pub struct View {
    pub status: Status,
    pub all: Vec<Dish>,
    pub rows: Vec<Dish>,
    pub cursor: usize,
    pub query: String,
    pub filter: Option<Tool>,
    pub new: Option<New>,
    pub name: Option<String>,
    pub apps: Vec<Tool>,
    pub picked: String,
    pub gpu: String,
    pub rates: BTreeMap<String, f64>,
    copies: bool,
    asks: bool,
    inbox: Option<usize>,
    sees: bool,
    pub mode: Mode,
    pub said: Option<String>,
    pub font: Font,
    pub playing: Duration,
    pub alive: bool,
    pub now: Timestamp,
    pub over: Over,
    scene: Option<usize>,
    touched: bool,
    sure: Option<Sure>,
    wiped: bool,
}

const SOON: &str = "agents are coming soon";

fn spell(name: &mut String, code: KeyCode) {
    match code {
        KeyCode::Backspace => drop(name.pop()),
        KeyCode::Char(typed) if letter(typed.to_ascii_lowercase()) && name.len() < 24 => {
            name.push(typed.to_ascii_lowercase());
        }
        _ => {}
    }
}

fn within(tab: Option<Tool>, tool: Tool) -> bool {
    tab.map_or(tool != Tool::Colab, |tab| tab == tool)
}

fn contains_ascii_ci(haystack: &str, needle: &[u8]) -> bool {
    haystack.len() >= needle.len()
        && haystack.as_bytes().windows(needle.len()).any(|part| part.eq_ignore_ascii_case(needle))
}

fn matches_ascii_query(account: &Account, query: &str) -> bool {
    let tool = account.tool.name();
    let name = account.name.as_str();
    let plan = account.plan.as_deref().unwrap_or_default();
    let email = account.email.as_deref().unwrap_or_default();
    query.split_whitespace().all(|word| {
        let needle = word.as_bytes();
        contains_ascii_ci(tool, needle)
            || contains_ascii_ci(name, needle)
            || contains_ascii_ci(plan, needle)
            || contains_ascii_ci(email, needle)
    })
}

fn matches_unicode_query(account: &Account, words: &[&str]) -> bool {
    let tool = account.tool.name();
    let name = account.name.to_lowercase();
    let plan = account.plan.as_deref().map(str::to_lowercase);
    let email = account.email.as_deref().map(str::to_lowercase);
    words.iter().all(|word| {
        tool.contains(word)
            || name.contains(word)
            || plan.as_deref().is_some_and(|text| text.contains(word))
            || email.as_deref().is_some_and(|text| text.contains(word))
    })
}

fn reorder_by_keys<T>(items: &mut [T], keys: &[usize]) {
    let n = items.len();
    if n <= 1 || keys.len() != n {
        return;
    }
    let mut stack_order = [0usize; 64];
    let mut spill_order = Vec::new();
    let order: &mut [usize] = if n <= 64 {
        for (i, slot) in stack_order[..n].iter_mut().enumerate() {
            *slot = i;
        }
        &mut stack_order[..n]
    } else {
        spill_order.extend(0..n);
        &mut spill_order[..]
    };
    order.sort_by_key(|&i| keys[i]);
    if order.iter().enumerate().all(|(i, &src)| i == src) {
        return;
    }
    for i in 0..n {
        let mut target = order[i];
        if target == i {
            continue;
        }
        let mut cur = i;
        while target != i {
            items.swap(cur, target);
            order[cur] = cur;
            cur = target;
            target = order[cur];
        }
        order[cur] = cur;
    }
}

fn apply_account(old: &mut Account, new: Account) {
    let (last, hidden) = (old.last, old.hidden);
    let kept = !old.quota.pools.is_empty() || (old.units.is_some() && new.units.is_none());
    if new.trouble.is_some() && kept {
        (old.reading, old.trouble) = (false, new.trouble);
    } else {
        *old = new;
    }
    (old.last, old.hidden) = (last, hidden);
}

impl View {
    pub fn new(status: Status, mode: Mode) -> Self {
        let (all, now) = (rank(&status), status.at);
        let row_count = all.iter().filter(|dish| within(None, dish.account.tool)).count();
        let mut rows = Vec::with_capacity(row_count);
        for dish in &all {
            if within(None, dish.account.tool) {
                rows.push(dish.clone());
            }
        }
        Self {
            rows,
            all,
            status,
            cursor: 0,
            query: String::new(),
            filter: None,
            new: None,
            name: None,
            apps: Vec::new(),
            picked: "main".into(),
            gpu: GPUS[0].name.into(),
            rates: BTreeMap::new(),
            copies: false,
            asks: false,
            inbox: None,
            sees: true,
            mode,
            said: None,
            font: Font::Plain,
            playing: Duration::ZERO,
            alive: true,
            now,
            over: Over::default(),
            scene: None,
            touched: false,
            sure: None,
            wiped: false,
        }
    }

    pub fn demo(scene: &str) -> Result<Self, String> {
        Self::demo_at(scene, Timestamp::now())
    }

    pub fn demo_at(scene: &str, now: Timestamp) -> Result<Self, String> {
        let status = mock::load(scene, now)?;
        let mut view = Self {
            scene: mock::SCENES.iter().position(|(name, _)| *name == scene),
            picked: "lab".into(),
            apps: vec![Tool::Claude, Tool::Codex, Tool::Agy],
            ..Self::new(status, Mode::Auto)
        };
        view.learn();
        Ok(view)
    }

    pub fn live(&self, run: &Run) -> bool {
        if run.end.is_some() {
            return false;
        }
        self.labs()
            .filter(|dish| dish.account.name == run.account)
            .filter_map(|dish| dish.account.units.as_ref())
            .flat_map(|units| &units.machines)
            .any(|on| on.name.as_ref() == Some(&run.name))
    }

    pub fn rate(&self, gpu: &str) -> Option<(f64, bool)> {
        let guess = || GPUS.iter().find(|known| known.name == gpu).map(|known| (known.rate, false));
        self.rates.get(gpu).map(|rate| (*rate, true)).or_else(guess)
    }

    fn learn(&mut self) {
        for units in self.status.accounts.iter().filter_map(|account| account.units.as_ref()) {
            if let ([machine], 1) = (&units.machines[..], units.on)
                && units.rate > 0.0
            {
                if let Some(slot) = self.rates.get_mut(machine.kind.as_str()) {
                    *slot = units.rate;
                } else {
                    self.rates.insert(machine.kind.clone(), units.rate);
                }
            }
        }
    }

    pub fn chosen(&self) -> Option<&Dish> {
        self.rows.get(self.cursor)
    }

    pub fn coders(&self) -> impl Iterator<Item = &Dish> {
        self.all.iter().filter(|dish| within(None, dish.account.tool))
    }

    pub fn labs(&self) -> impl Iterator<Item = &Dish> {
        self.all.iter().filter(|dish| dish.account.tool == Tool::Colab)
    }

    pub fn tools(&self) -> Vec<Tool> {
        let mut out = Vec::with_capacity(Tool::ALL.len());
        out.extend_from_slice(&[Tool::Claude, Tool::Codex, Tool::Agy]);
        if self.status.accounts.iter().any(|account| account.tool == Tool::Colab) {
            out.push(Tool::Colab);
        }
        out
    }

    pub fn update(&mut self, found: Vec<Found>) {
        let letter = self.inbox.filter(|_| self.sees).and_then(|at| {
            let (len, orders) = advice::orders_ref(self);
            let order = orders[..len].get(at)?.as_ref()?;
            let open = order.open()?;
            Some((matches!(order.action, advice::OrderAction::Renew(_)), open.tool, open.name.clone()))
        });
        let acc_len = self.status.accounts.len();
        let found_len = found.len();
        let use_map =
            found_len > 16 && acc_len > 16 && found.iter().filter(|item| matches!(item, Found::Account(_))).count() > 2;
        if use_map {
            let mut stack_targets = [usize::MAX; 64];
            let mut spill_targets = Vec::new();
            let targets: &mut [usize] = if found_len <= 64 {
                &mut stack_targets[..found_len]
            } else {
                spill_targets.resize(found_len, usize::MAX);
                &mut spill_targets[..]
            };
            {
                let mut by_key: HashMap<(u8, &str), usize> = HashMap::with_capacity(acc_len);
                for (at, old) in self.status.accounts.iter().enumerate() {
                    by_key.entry((old.tool as u8, old.name.as_str())).or_insert(at);
                }
                for (item, slot) in found.iter().zip(targets.iter_mut()) {
                    if let Found::Account(new) = item
                        && let Some(&at) = by_key.get(&(new.tool as u8, new.name.as_str()))
                    {
                        *slot = at;
                    }
                }
            }
            for (item, &target) in found.into_iter().zip(targets.iter()) {
                match item {
                    Found::News(news) if news.offline => {
                        (self.status.news.offline, self.status.news.odds) = (true, Vec::new());
                    }
                    Found::News(news) => self.status.news = news,
                    Found::Runs(runs) => self.status.runs = runs,
                    Found::Account(new) => {
                        if let Some(old) = self.status.accounts.get_mut(target) {
                            apply_account(old, *new);
                        }
                    }
                }
            }
        } else {
            for found in found {
                match found {
                    Found::News(news) if news.offline => {
                        (self.status.news.offline, self.status.news.odds) = (true, Vec::new());
                    }
                    Found::News(news) => self.status.news = news,
                    Found::Runs(runs) => self.status.runs = runs,
                    Found::Account(new) => {
                        if let Some(old) = self.status.accounts.iter_mut().find(|old| old.same(&new)) {
                            apply_account(old, *new);
                        }
                    }
                }
            }
        }
        self.learn();
        self.status.at = Timestamp::now();
        let on_new = self.touched && self.on_new();
        let chosen = self.chosen().filter(|_| self.touched).map(|dish| (dish.account.tool, dish.account.name.clone()));
        if self.touched && !self.all.is_empty() && acc_len > 1 {
            if acc_len <= 64 {
                let mut old_pos = [usize::MAX; 64];
                for (at, dish) in self.all.iter().enumerate() {
                    let (tool, name) = (dish.account.tool, dish.account.name.as_str());
                    if let Some(s_idx) =
                        self.status.accounts.iter().position(|acc| acc.tool == tool && acc.name == name)
                        && old_pos[s_idx] == usize::MAX
                    {
                        old_pos[s_idx] = at;
                    }
                }
                rank_into(&self.status, &mut self.all);
                let all_len = self.all.len();
                if all_len > 1 {
                    let mut stack_keys = [usize::MAX; 64];
                    let mut spill_keys = Vec::new();
                    let keys: &mut [usize] = if all_len <= 64 {
                        &mut stack_keys[..all_len]
                    } else {
                        spill_keys.resize(all_len, usize::MAX);
                        &mut spill_keys[..]
                    };
                    for (dish, slot) in self.all.iter().zip(keys.iter_mut()) {
                        let (tool, name) = (dish.account.tool, dish.account.name.as_str());
                        if let Some(s_idx) =
                            self.status.accounts.iter().position(|acc| acc.tool == tool && acc.name == name)
                        {
                            *slot = old_pos[s_idx];
                        }
                    }
                    reorder_by_keys(&mut self.all, keys);
                }
            } else {
                let mut status_idx: HashMap<(u8, &str), usize> = HashMap::with_capacity(acc_len);
                for (at, account) in self.status.accounts.iter().enumerate() {
                    status_idx.entry((account.tool as u8, account.name.as_str())).or_insert(at);
                }
                let mut old_pos = vec![usize::MAX; acc_len];
                for (at, dish) in self.all.iter().enumerate() {
                    if let Some(&s_idx) = status_idx.get(&(dish.account.tool as u8, dish.account.name.as_str()))
                        && old_pos[s_idx] == usize::MAX
                    {
                        old_pos[s_idx] = at;
                    }
                }
                rank_into(&self.status, &mut self.all);
                let all_len = self.all.len();
                if all_len > 1 {
                    let mut keys = Vec::with_capacity(all_len);
                    for dish in &self.all {
                        let key = status_idx
                            .get(&(dish.account.tool as u8, dish.account.name.as_str()))
                            .map_or(usize::MAX, |&s_idx| old_pos[s_idx]);
                        keys.push(key);
                    }
                    reorder_by_keys(&mut self.all, &keys);
                }
            }
        } else {
            rank_into(&self.status, &mut self.all);
        }
        self.sift();
        if let Some((tool, name)) = chosen {
            match self.rows.iter().position(|dish| dish.account.tool == tool && dish.account.name == name) {
                Some(at) => self.cursor = at,
                None => (self.name, self.sure) = (None, None),
            }
        }
        if on_new {
            self.cursor = self.rows.len();
        }
        if let Some((renews, tool, name)) = letter {
            let same = |order: &advice::OrderRef<'_>| {
                matches!(order.action, advice::OrderAction::Renew(_)) == renews
                    && order.open().is_some_and(|open| open.tool == tool && open.name == name)
            };
            let (len, orders) = advice::orders_ref(self);
            let slice = &orders[..len];
            let before = self.inbox.filter(|at| slice.get(*at).and_then(Option::as_ref).is_some_and(same));
            self.inbox = before.or_else(|| slice.iter().position(|order| order.as_ref().is_some_and(same)));
            if self.inbox.is_none()
                && let Some(row) =
                    self.rows.iter().position(|dish| dish.account.tool == tool && dish.account.name == name)
            {
                (self.cursor, self.touched) = (row, true);
            }
        }
    }

    fn tick(&mut self) {
        self.now = Timestamp::now();
        if minutes(self.status.at, self.now) > 0 {
            self.update(Vec::new());
        }
    }

    pub fn mail(&self) -> Option<usize> {
        self.inbox.filter(|at| self.opens(*at))
    }

    pub fn shown(&self) -> Option<&Dish> {
        let Some(at) = self.inbox.filter(|_| self.sees) else { return self.chosen() };
        let (len, orders) = advice::orders_ref(self);
        let Some(account) = orders[..len].get(at).and_then(Option::as_ref).and_then(advice::OrderRef::open) else {
            return self.chosen();
        };
        let (tool, name) = (account.tool, account.name.as_str());
        self.all.iter().find(|dish| dish.account.tool == tool && dish.account.name == name)
    }

    fn letters(&self) -> (usize, [usize; 2]) {
        if !self.sees {
            return (0, [0, 0]);
        }
        let (len, orders) = advice::orders_ref(self);
        let mut out = [0usize; 2];
        let mut count = 0usize;
        for (at, order) in orders[..len].iter().enumerate() {
            if order.as_ref().is_some_and(|order| order.open().is_some()) {
                out[count] = at;
                count += 1;
            }
        }
        (count, out)
    }

    fn up(&mut self) {
        match self.mail() {
            Some(at) => {
                let (count, letters) = self.letters();
                self.inbox = letters[..count].iter().copied().rfind(|other| *other < at).or(Some(at));
            }
            None if self.cursor == 0 => {
                let (count, letters) = self.letters();
                self.inbox = letters[..count].last().copied();
            }
            None => self.cursor -= 1,
        }
    }

    fn down(&mut self) {
        match self.mail() {
            Some(at) => {
                let (count, letters) = self.letters();
                self.inbox = letters[..count].iter().copied().find(|other| *other > at);
            }
            None => self.cursor = (self.cursor + 1).min(self.end()),
        }
    }

    pub fn on_new(&self) -> bool {
        self.mail().is_none() && self.query.is_empty() && self.cursor == self.rows.len()
    }

    fn end(&self) -> usize {
        self.rows.len().saturating_sub(usize::from(!self.query.is_empty()))
    }

    pub fn sift(&mut self) {
        let filter = self.filter;
        let mut len = 0usize;
        let mut put = |dish: &Dish| {
            if let Some(slot) = self.rows.get_mut(len) {
                slot.clone_from(dish);
            } else {
                self.rows.push(dish.clone());
            }
            len += 1;
        };
        if self.query.is_empty() {
            for dish in &self.all {
                if within(filter, dish.account.tool) {
                    put(dish);
                }
            }
        } else if self.query.is_ascii() {
            let query = self.query.as_str();
            for dish in &self.all {
                if within(filter, dish.account.tool) && matches_ascii_query(&dish.account, query) {
                    put(dish);
                }
            }
        } else {
            let lower = self.query.to_lowercase();
            let words: Vec<&str> = lower.split_whitespace().collect();
            for dish in &self.all {
                if within(filter, dish.account.tool)
                    && (words.is_empty() || matches_unicode_query(&dish.account, &words))
                {
                    put(dish);
                }
            }
        }
        self.rows.truncate(len);
        self.cursor = self.cursor.min(self.end());
    }

    fn widen(&mut self) {
        let chosen = self.chosen().map(|dish| dish.account.clone());
        self.cursor = 0;
        self.sift();
        if let Some(chosen) = chosen {
            self.choose(&chosen);
        }
    }

    fn reveal(&mut self, account: &Account) {
        self.inbox = None;
        self.query.clear();
        if !within(self.filter, account.tool) {
            self.filter = Some(Tool::Colab).filter(|tool| *tool == account.tool);
        }
        self.sift();
        self.choose(account);
    }

    fn turn(&mut self, step: isize) {
        let stops: Vec<_> = [None].into_iter().chain(self.tools().into_iter().map(Some)).collect();
        let at = stops.iter().position(|stop| *stop == self.filter).unwrap_or(0) as isize;
        self.filter = stops[(at + step).rem_euclid(stops.len() as isize) as usize];
        self.cursor = 0;
        self.sift();
    }

    fn hide(&mut self) {
        let Some(dish) = self.chosen() else { return };
        let (name, chosen) = (dish.name(), dish.account.clone());
        if let Some(account) = self.status.accounts.iter_mut().find(|account| account.same(&chosen)) {
            account.hidden = true;
        }
        self.all.retain(|dish| !dish.account.same(&chosen));
        self.sift();
        self.said = Some(format!("{name} is hidden and still signed in; add it again to bring it back"));
    }

    fn rename(&mut self, key: KeyEvent) -> Option<End> {
        let name = self.name.as_mut()?;
        match key.code {
            KeyCode::Esc => self.name = None,
            KeyCode::Enter => {
                let (name, account) = (self.name.take()?, self.chosen()?.account.clone());
                if name.is_empty() || name == account.name {
                    return None;
                }
                if self.status.accounts.iter().any(|old| old.tool == account.tool && old.name == name) {
                    self.said = Some(format!("{} {name} is taken", account.tool.name()));
                    self.name = Some(name);
                    return None;
                }
                if self.scene.is_none() {
                    return Some(End::Name(account, name));
                }
                let old = self.status.accounts.iter_mut().find(|old| old.same(&account))?;
                old.name = name;
                self.touched = false;
                self.update(Vec::new());
            }
            code => spell(name, code),
        }
        None
    }

    fn bring_back(&mut self, hidden: &Account) {
        if let Some(account) = self.status.accounts.iter_mut().find(|account| account.same(hidden)) {
            account.hidden = false;
        }
        self.asks = true;
        self.update(Vec::new());
        self.reveal(hidden);
    }

    pub fn choose(&mut self, account: &Account) {
        if let Some(row) = self.rows.iter().position(|dish| dish.account.same(account)) {
            (self.cursor, self.touched) = (row, true);
        }
    }

    fn write(&mut self, key: KeyEvent) -> Option<End> {
        let tools = self.tools();
        let new = self.new.as_mut()?;
        let step = |tool: Option<Tool>, by: isize| {
            let at = tool.and_then(|tool| tools.iter().position(|known| *known == tool));
            let to = at.map_or(if by < 0 { -1 } else { 0 }, |at| at as isize + by);
            tools.get(to.rem_euclid(tools.len() as isize) as usize).copied()
        };
        match key.code {
            KeyCode::Left => new.tool = step(new.tool, -1),
            KeyCode::Right | KeyCode::Tab => new.tool = step(new.tool, 1),
            KeyCode::Enter if new.tool.is_none() => self.said = Some("choose a tool with left and right first".into()),
            KeyCode::Enter if !new.name.is_empty() => {
                let New { tool, name: typed } = self.new.take()?;
                let tool = tool?;
                let name = format!("{} {typed}", tool.name());
                let old = self.status.accounts.iter().find(|old| old.tool == tool && old.name == typed);
                match old {
                    Some(old) if old.hidden => {
                        let old = old.clone();
                        self.bring_back(&old);
                        self.said = Some(format!("{name} is back in the list"));
                    }
                    Some(old) if old.signed_in => self.said = Some(format!("{name} is already in the list")),
                    Some(old) => return self.login(old.clone()),
                    None => return self.go(End::New(tool, typed), format!("would open the login for {name}")),
                }
            }
            KeyCode::Esc => self.new = None,
            code => spell(&mut new.name, code),
        }
        None
    }

    fn opens(&self, at: usize) -> bool {
        if !self.sees {
            return false;
        }
        let (len, orders) = advice::orders_ref(self);
        orders[..len].get(at).and_then(Option::as_ref).is_some_and(|order| order.open().is_some())
    }

    fn follow(&mut self, at: usize, sure: bool) -> Option<End> {
        let (account, renews) = {
            let (len, orders) = advice::orders_ref(self);
            let order = orders[..len].get(at)?.as_ref()?;
            (order.open()?.clone(), matches!(order.action, advice::OrderAction::Renew(_)))
        };
        if renews {
            return self.login(account);
        }
        let sure = sure && self.chosen().is_some_and(|dish| dish.account.same(&account));
        self.reveal(&account);
        self.cook(sure)
    }

    fn login(&mut self, account: Account) -> Option<End> {
        let would = format!("would open the login for {}", account.title());
        self.go(End::Login(account), would)
    }

    pub fn one(&self) -> String {
        format!("{} {}", if self.gpu.starts_with(['A', 'L', 'H']) { "an" } else { "a" }, self.gpu)
    }

    fn pick(&mut self) {
        let Some(dish) = self.chosen() else { return };
        let (name, state) = (dish.account.name.clone(), dish.state);
        self.copies = name == self.picked && state != State::Cooked;
        self.said = Some(match state {
            _ if self.copies => format!("copied  {}", advice::RUN),
            State::Cooked => format!("your agents now use {name}, but it has no units"),
            _ => format!("your agents now use {name} on {}", self.one()),
        });
        self.picked = name;
    }

    fn go(&mut self, end: End, would: String) -> Option<End> {
        if self.scene.is_some() {
            self.said = Some(would);
            return None;
        }
        Some(end)
    }

    fn delete(&mut self, sure: Option<Sure>) -> Option<End> {
        let dish = self.chosen()?;
        let (name, account) = (dish.name(), dish.account.clone());
        if dish.state != State::On {
            match sure {
                Some(Sure::Stop(_)) => self.said = Some(format!("{name}: {}", dish.why)),
                _ => self.hide(),
            }
            return None;
        }
        let kinds = account.units.as_ref()?.kinds();
        if sure.is_some_and(|sure| sure == Sure::Stop(kinds.clone())) {
            return self.go(End::Stop(account), format!("would stop {kinds} on {name}"));
        }
        self.said = Some(format!("Delete again stops {kinds}; the files on it are gone"));
        self.sure = Some(Sure::Stop(kinds));
        None
    }

    fn app(&mut self) -> Option<End> {
        let dish = self.chosen()?;
        let (name, account) = (dish.name(), dish.account.clone());
        if !self.apps.contains(&account.tool) {
            self.said = Some(format!("the {} app is not on this computer", account.tool.title()));
            return None;
        }
        self.go(End::App(account), format!("would open the app of {name}"))
    }

    fn cook(&mut self, sure: bool) -> Option<End> {
        if self.on_new() {
            self.new = Some(New { tool: self.filter, name: String::new() });
            return None;
        }
        let dish = self.chosen()?;
        if dish.account.tool == Tool::Colab && dish.state != State::Out {
            self.pick();
            return None;
        }
        let (name, account) = (dish.name(), dish.account.clone());
        let warning = match (dish.state, dish.bank) {
            (State::Cooked, Some(bank)) if bank.now => {
                Some(format!("{name} is empty but has a banked reset; Enter again opens it, you spend it there"))
            }
            (State::Cooked, _) => Some(format!("{name} is {}; Enter again starts it anyway", dish.why)),
            _ => None,
        };
        if let Some(warning) = warning.filter(|_| !sure) {
            (self.said, self.sure) = (Some(warning), Some(Sure::Start));
            return None;
        }
        if dish.state == State::Out {
            return self.login(account);
        }
        let mode = if self.mode == Mode::Yolo { "yolo" } else { "auto" };
        self.go(End::Start(account), format!("would start {name} in {mode} mode"))
    }

    pub fn renews(&self) -> Option<&Dish> {
        self.coders().find(|dish| {
            let left = dish.account.login_until.map(|at| minutes(self.status.at, at));
            dish.state != State::Out && left.is_some_and(|left| left <= 7 * 1440)
        })
    }

    pub fn press(&mut self, key: KeyEvent) -> Option<End> {
        self.over = Over::default();
        let (sure, wiped) = (self.sure.take(), std::mem::take(&mut self.wiped));
        (self.said, self.touched) = (None, true);
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return Some(End::Quit);
        }
        if key.code == KeyCode::F(5) {
            self.asks = true;
            return None;
        }
        let held = key.modifiers - KeyModifiers::SHIFT;
        let typed = held.is_empty() || held == KeyModifiers::CONTROL | KeyModifiers::ALT;
        let shortcut = matches!(key.code, KeyCode::Char(_)) && !typed;
        if self.name.is_some() {
            return if shortcut { None } else { self.rename(key) };
        }
        if let Some(at) = self.mail() {
            let held = key.modifiers;
            match key.code {
                KeyCode::Enter if held.intersects(KeyModifiers::SHIFT | KeyModifiers::ALT) => {
                    let account = self.shown()?.account.clone();
                    self.reveal(&account);
                    return self.app();
                }
                KeyCode::Enter => return self.follow(at, sure == Some(Sure::Start)),
                KeyCode::Char(' ') => {
                    self.said = Some(SOON.into());
                    return None;
                }
                KeyCode::Delete | KeyCode::Backspace => return None,
                KeyCode::Char(_) if held.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => return None,
                KeyCode::Esc => {
                    self.inbox = None;
                    return None;
                }
                KeyCode::Up | KeyCode::Down | KeyCode::BackTab | KeyCode::F(_) => {}
                _ => self.inbox = None,
            }
        } else {
            self.inbox = None;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && self.new.is_none() {
            match (key.code, self.chosen()) {
                (KeyCode::Char('r'), Some(dish)) => self.name = Some(dish.account.name.clone()),
                (KeyCode::Char('l'), Some(dish)) => return self.login(dish.account.clone()),
                _ => {}
            }
        }
        if shortcut {
            return None;
        }
        if self.new.is_some() {
            return self.write(key);
        }
        match key.code {
            KeyCode::Up => self.up(),
            KeyCode::Down => self.down(),
            KeyCode::Left => self.turn(-1),
            KeyCode::Right => self.turn(1),
            KeyCode::BackTab if self.filter == Some(Tool::Colab) => {
                let at = GPUS.iter().position(|gpu| gpu.name == self.gpu).map_or(0, |at| at + 1);
                self.gpu = GPUS[at % GPUS.len()].name.into();
            }
            KeyCode::BackTab => self.mode = if self.mode == Mode::Yolo { Mode::Auto } else { Mode::Yolo },
            KeyCode::Enter if key.modifiers.intersects(KeyModifiers::SHIFT | KeyModifiers::ALT) => return self.app(),
            KeyCode::Enter => return self.cook(sure == Some(Sure::Start)),
            KeyCode::Esc if !self.query.is_empty() => {
                self.query.clear();
                self.widen();
            }
            KeyCode::Esc if self.filter.is_some() => {
                self.filter = None;
                self.widen();
            }
            KeyCode::Esc => return Some(End::Quit),
            KeyCode::Backspace if wiped && self.query.is_empty() => self.wiped = true,
            KeyCode::Backspace if !self.query.is_empty() => {
                self.query.pop();
                self.wiped = true;
                self.widen();
            }
            KeyCode::Backspace | KeyCode::Delete => return self.delete(sure),
            KeyCode::F(3) => {
                if let Some(Ok(view)) =
                    self.scene.map(|scene| Self::demo(mock::SCENES[(scene + 1) % mock::SCENES.len()].0))
                {
                    *self = Self {
                        font: self.font,
                        playing: self.playing,
                        mode: self.mode,
                        gpu: self.gpu.clone(),
                        apps: self.apps.clone(),
                        ..view
                    };
                }
            }
            KeyCode::Char(digit @ '1'..='9') if self.query.is_empty() && self.opens(digit as usize - '1' as usize) => {
                return self.follow(digit as usize - '1' as usize, sure == Some(Sure::Start));
            }
            KeyCode::Char(' ') if self.query.is_empty() => self.said = Some(SOON.into()),
            KeyCode::Char(letter) => {
                self.query.push(letter);
                self.cursor = 0;
                self.sift();
            }
            _ => {}
        }
        None
    }

    pub fn click(&mut self, hit: Hit) -> Option<End> {
        if let Hit::Key(key) = hit {
            return self.press(key);
        }
        let sure = self.sure.take();
        (self.said, self.touched, self.wiped) = (None, true, false);
        if let (Hit::Tool(tool), Some(new)) = (hit, &mut self.new) {
            new.tool = Some(tool);
            return None;
        }
        if (self.new.is_some() && hit == Hit::New) || (self.name.is_some() && hit == Hit::Row(self.cursor)) {
            return None;
        }
        (self.new, self.name) = (None, None);
        let row = self.mail().map_or(self.cursor, |_| usize::MAX);
        if hit != Hit::Card {
            self.inbox = None;
        }
        match hit {
            Hit::Tool(_) | Hit::Card | Hit::Key(_) => {}
            Hit::New => {
                self.cursor = self.rows.len();
                return self.cook(sure == Some(Sure::Start));
            }
            Hit::Row(at) if at == row => return self.cook(sure == Some(Sure::Start)),
            Hit::Row(at) => self.cursor = at,
            Hit::Mode(mode) => self.mode = mode,
            Hit::Open(link) => match app::browse(link) {
                Ok(()) => {}
                Err(err) => self.said = Some(err.to_string()),
            },
            Hit::Order(at) => return self.follow(at, sure == Some(Sure::Start)),
            Hit::Gpu(at) => self.gpu = GPUS[at].name.into(),
            Hit::Filter(filter) => {
                self.filter = filter;
                self.cursor = 0;
                self.sift();
            }
        }
        None
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Keep<'a> {
    Colab(&'a str, &'a str),
    Status(&'a Status),
}

pub fn run(view: &mut View, reader: Option<&mut Reader>, keep: &dyn Fn(Keep)) -> io::Result<End> {
    let mut terminal = stage::enter()?;
    let result = serve(&mut terminal, view, reader, keep);
    stage::leave();
    result
}

const COPY: &str = "\x1b]52;c;WW91IGNhbiB1c2UgYSBHUFUgd2l0aCBjb29rIGNvbGFiLiBSdW4gY29vayAtLXNraWxsIGZpcnN0LCBpdCB0ZWxscyB5b3UgaG93Lg==\x07";

fn copy() -> io::Result<()> {
    io::stdout().write_all(COPY.as_bytes())?;
    io::stdout().flush()
}

const FRAME: Duration = Duration::from_millis(70);
const REST: Duration = Duration::from_mins(3);
const TICK: Duration = Duration::from_secs(30);

fn serve(
    terminal: &mut DefaultTerminal,
    view: &mut View,
    mut reader: Option<&mut Reader>,
    keep: &dyn Fn(Keep),
) -> io::Result<End> {
    let mut hits: Vec<(Rect, Hit)> = Vec::new();
    let mut morph = Morph::default();
    let mut stage = Stage::here()?;
    let start = Instant::now();
    let mut active = Instant::now();
    loop {
        view.playing = start.elapsed();
        view.tick();
        let mut waiting = false;
        if let Some(reader) = &mut reader {
            let found = reader.take();
            waiting = reader.left() > 0;
            if !found.is_empty() {
                view.update(found);
                if !waiting {
                    keep(Keep::Status(&view.status));
                }
            }
        }
        view.alive = active.elapsed() < REST || waiting || morph.moving();
        stage.draw(terminal, |buf| hits = page::alive(buf, view, &mut morph))?;
        view.sees = hits.iter().any(|(_, hit)| matches!(hit, Hit::Order(_)));
        stage.point(view.over.at.and_then(|spot| stage::under(&hits, spot)).is_some_and(|hit| hit != Hit::Card))?;
        let Some(event) = stage.next(if view.alive { FRAME } else { TICK })? else { continue };
        active = Instant::now();
        let (end, changed) = match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                if matches!(key.code, KeyCode::Enter | KeyCode::BackTab | KeyCode::F(3) | KeyCode::Char('1'..='9')) {
                    let before = (view.picked.clone(), view.gpu.clone());
                    let end = view.press(key);
                    (end, (&view.picked, &view.gpu) != (&before.0, &before.1))
                } else {
                    (view.press(key), false)
                }
            }
            Event::Mouse(mouse) => match mouse.kind {
                MouseEventKind::ScrollUp if view.cursor == 0 => (None, false),
                MouseEventKind::ScrollUp => (view.press(KeyCode::Up.into()), false),
                MouseEventKind::ScrollDown => (view.press(KeyCode::Down.into()), false),
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some(hit) = stage::under(&hits, (mouse.column, mouse.row)) {
                        if matches!(hit, Hit::Row(_) | Hit::Gpu(_) | Hit::Order(_) | Hit::Key(_)) {
                            let before = (view.picked.clone(), view.gpu.clone());
                            let end = view.click(hit);
                            (end, (&view.picked, &view.gpu) != (&before.0, &before.1))
                        } else {
                            (view.click(hit), false)
                        }
                    } else {
                        (None, false)
                    }
                }
                MouseEventKind::Moved => {
                    view.over.moved(mouse.column, mouse.row);
                    (None, false)
                }
                _ => (None, false),
            },
            _ => (None, false),
        };
        if std::mem::take(&mut view.copies) {
            copy()?;
        }
        if changed {
            keep(Keep::Colab(&view.picked, &view.gpu));
        }
        if let Some(end) = end {
            return Ok(end);
        }
        if let Some(reader) = &mut reader {
            if let Some(status) = reader.again(&view.status, &mut view.asks) {
                view.status = status;
                view.update(Vec::new());
            }
            reader.near(&view.rows, view.cursor);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quota::News;

    fn demo() -> View {
        View::demo("rush").unwrap_or_else(|err| unreachable!("{err}"))
    }

    #[test]
    fn rows_keep_their_place_once_a_person_has_moved() {
        let names = |view: &View| view.all.iter().map(Dish::name).collect::<Vec<_>>();
        let mut view = demo();
        view.press(KeyCode::Down.into());
        let (before, chosen) = (names(&view), view.chosen().map(Dish::name));
        let mut lab = view.status.accounts[3].clone();
        lab.quota.pools[0].windows[0].used = 100.0;
        view.update(vec![Found::Account(Box::new(lab))]);
        assert_eq!((names(&view), view.chosen().map(Dish::name)), (before, chosen));
        assert_eq!(view.chosen().map(|dish| dish.state), Some(State::Cooked));
    }

    #[test]
    fn a_failed_read_keeps_the_old_number() {
        let mut view = demo();
        let mut account = Account::blank(Tool::Codex, "lab".into(), None);
        (account.trouble, account.reading) = (Some("no answer in time".into()), false);
        view.update(vec![Found::Account(Box::new(account))]);
        let lab = view.all.iter().find(|dish| dish.name() == "codex lab");
        assert!(lab.is_some_and(|dish| dish.state == State::Cook && dish.account.trouble.is_some()));
    }

    #[test]
    fn without_a_network_an_announced_reset_stays_and_the_odds_go() {
        let mut view = demo();
        let resets = view.status.news.resets.len();
        view.update(vec![Found::News(News { offline: true, ..News::default() })]);
        let news = &view.status.news;
        assert!(resets > 0 && news.resets.len() == resets && news.odds.is_empty() && news.offline);
    }

    #[test]
    fn enter_opens_the_tool_and_shift_enter_its_app() {
        let mut view = View::new(demo().status, Mode::Auto);
        let shifted = KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT);
        assert!(matches!(view.press(KeyCode::Enter.into()), Some(End::Start(_))));
        assert!(view.press(shifted).is_none() && view.said.is_some());
        view.apps = Tool::ALL.into();
        assert!(matches!(view.press(shifted), Some(End::App(_))));
        assert!(view.press(KeyCode::Char(' ').into()).is_none() && view.said.as_deref() == Some(SOON));
        view.press(KeyCode::Char('a').into());
        assert!(view.press(KeyCode::Char(' ').into()).is_none() && view.query == "a ");
    }

    #[test]
    fn up_from_the_first_row_reaches_the_inbox_and_enter_opens_it() {
        let mut view = demo();
        let first = view.chosen().map(Dish::name);
        view.press(KeyCode::Up.into());
        assert_eq!((view.mail(), view.cursor), (Some(1), 0));
        view.press(KeyCode::Up.into());
        view.press(KeyCode::Up.into());
        assert_eq!((view.mail(), view.shown().map(Dish::name)), (Some(0), Some("codex lab".into())));
        assert!(view.press(KeyCode::Delete.into()).is_none() && view.sure.is_none());
        view.press(KeyCode::Down.into());
        view.press(KeyCode::Down.into());
        assert_eq!((view.mail(), view.shown().map(Dish::name)), (None, first));
        view.press(KeyCode::Up.into());
        view.press(KeyCode::Up.into());
        view.press(KeyCode::Enter.into());
        assert_eq!((view.mail(), view.chosen().map(Dish::name)), (None, Some("codex lab".into())));
        assert!(view.said.is_some_and(|said| said.contains("codex lab")));
    }

    #[test]
    fn a_digit_follows_the_order_on_top_from_any_tab() {
        let mut view = View::new(demo().status, Mode::Auto);
        view.click(Hit::Filter(Some(Tool::Agy)));
        assert!(matches!(view.press(KeyCode::Char('1').into()), Some(End::Start(lab)) if lab.title() == "codex lab"));
        assert!(view.press(KeyCode::Char('2').into()).is_none() && view.said.is_some());
        assert!(matches!(view.press(KeyCode::Char('2').into()), Some(End::Start(night)) if night.name == "night"));
        view.press(KeyCode::Char('9').into());
        assert_eq!(view.query, "9");
    }

    #[test]
    fn a_hidden_account_comes_back_when_you_add_it_again() {
        let mut view = demo();
        let (count, account) = (view.all.len(), view.rows[1].account.clone());
        view.press(KeyCode::Down.into());
        view.press(KeyCode::Delete.into());
        assert_eq!(view.all.len(), count - 1);
        view.new = Some(New { tool: Some(account.tool), name: account.name.clone() });
        view.press(KeyCode::Enter.into());
        assert!(view.all.len() == count && view.chosen().is_some_and(|dish| dish.account.same(&account)));
    }

    #[test]
    fn a_new_account_is_typed_in_its_own_row() {
        let mut view = View::new(demo().status, Mode::Auto);
        view.cursor = view.rows.len() - 1;
        let mut press = |code: KeyCode| view.press(code.into());
        assert!(press(KeyCode::Down).is_none() && press(KeyCode::Enter).is_none());
        assert!(press(KeyCode::Left).is_none() && press(KeyCode::Left).is_none());
        for typed in "Sp are/".chars() {
            assert!(press(KeyCode::Char(typed)).is_none());
        }
        let end = press(KeyCode::Enter);
        assert!(matches!(end, Some(End::New(Tool::Agy, name)) if name == "spare"));
        view.new = Some(New { tool: Some(Tool::Claude), name: "work".into() });
        assert!(view.press(KeyCode::Enter.into()).is_none() && view.said.is_some());
    }

    #[test]
    fn a_new_account_takes_the_tool_you_filter_by_and_never_guesses_one() {
        let mut view = View::new(demo().status, Mode::Auto);
        view.cursor = view.rows.len();
        view.press(KeyCode::Enter.into());
        view.press(KeyCode::Char('x').into());
        assert!(view.press(KeyCode::Enter.into()).is_none() && view.said.is_some());
        assert!(view.new.as_ref().is_some_and(|new| new.tool.is_none() && new.name == "x"));
        view.click(Hit::Tool(Tool::Codex));
        assert!(matches!(view.press(KeyCode::Enter.into()), Some(End::New(Tool::Codex, _))));
        view.click(Hit::Filter(Some(Tool::Agy)));
        view.cursor = view.rows.len();
        view.press(KeyCode::Enter.into());
        assert!(view.new.is_some_and(|new| new.tool == Some(Tool::Agy)));
    }

    fn lab(at: usize) -> View {
        let mut view = View::new(demo().status, Mode::Auto);
        view.click(Hit::Filter(Some(Tool::Colab)));
        view.cursor = at;
        view
    }

    #[test]
    fn colab_has_its_own_tab_only() {
        let mut view = lab(0);
        assert_eq!(view.rows.len(), 3);
        view.click(Hit::Filter(None));
        assert!(view.rows.iter().all(|dish| dish.account.tool != Tool::Colab));
        view.status.accounts.retain(|account| account.tool != Tool::Colab);
        assert!(!view.tools().contains(&Tool::Colab));
    }

    #[test]
    fn enter_picks_the_colab_account_agents_use_and_starts_nothing() {
        let mut view = lab(1);
        assert_eq!(view.picked, "main");
        assert!(view.press(KeyCode::Enter.into()).is_none() && view.picked == "home");
        view.press(KeyCode::Down.into());
        view.press(KeyCode::Enter.into());
        assert!(view.picked == "spare" && view.said.is_some_and(|said| said.contains("no units")));
    }

    #[test]
    fn shift_tab_takes_the_next_gpu_on_the_colab_tab_only() {
        let mut view = lab(0);
        let mode = view.mode;
        view.press(KeyCode::BackTab.into());
        assert_eq!((view.gpu.as_str(), view.mode), ("L4", mode));
        view.click(Hit::Filter(None));
        view.press(KeyCode::BackTab.into());
        assert!(view.gpu == "L4" && view.mode != mode);
    }

    #[test]
    fn a_rate_that_was_seen_replaces_the_guess() {
        let view = demo();
        assert_eq!(view.rates.iter().map(|(gpu, rate)| (gpu.as_str(), *rate)).collect::<Vec<_>>(), [("A100", 11.77)]);
        assert_eq!(
            (view.rate("A100"), view.rate("T4"), view.rate("V6E1")),
            (Some((11.77, true)), Some((1.2, false)), None)
        );
    }

    fn says(note: &advice::Note, word: &str) -> bool {
        note.cells.as_ref().is_some_and(|cells| cells[3].contains(word))
    }

    fn card(view: &View, name: &str) -> Vec<advice::Note> {
        view.labs().find(|dish| dish.account.name == name).map(|dish| advice::notes(view, dish)).unwrap_or_default()
    }

    #[test]
    fn a_colab_account_shows_what_agents_did_with_it() {
        let mut view = demo();
        let names = |notes: Vec<advice::Note>| notes.into_iter().map(|note| note.name).collect::<Vec<_>>();
        assert_eq!(names(card(&view, "lab"))[..5], ["cook", "eval", "sweep", "embed", "warmup"]);
        assert_eq!(names(card(&view, "home")), ["notebook", "probe"]);
        assert!(says(&card(&view, "lab")[0], "train.py") && says(&card(&view, "lab")[2], "failed"));
        view.status.runs.clear();
        let empty = card(&view, "home");
        assert!(
            empty[0].look == advice::Kind::Button && empty[1..].iter().all(|note| note.look == advice::Kind::Ghost)
        );
        assert!(empty[1].cells.as_ref().is_some_and(|cells| cells[0] == "~1.2"));
        assert!(card(&view, "spare").iter().all(|note| note.look == advice::Kind::Ghost));
    }

    #[test]
    fn a_machine_that_does_nothing_is_called_out() {
        let mut view = demo();
        view.click(Hit::Filter(Some(Tool::Colab)));
        assert!(advice::orders(&view)[0].why.contains("train.py"));
        for units in view.status.accounts.iter_mut().filter_map(|account| account.units.as_mut()) {
            units.machines.iter_mut().for_each(|machine| machine.doing = Some(String::new()));
        }
        view.update(Vec::new());
        assert!(advice::orders(&view)[0].why.contains("does nothing"));
        assert!(says(&card(&view, "lab")[0], "idle"));
    }

    #[test]
    fn a_machine_stops_on_the_second_delete() {
        let mut view = lab(0);
        assert!(view.press(KeyCode::Delete.into()).is_none() && view.said.is_some());
        view.press(KeyCode::Up.into());
        assert!(view.press(KeyCode::Delete.into()).is_none());
        assert!(matches!(view.press(KeyCode::Delete.into()), Some(End::Stop(_))));
    }

    #[test]
    fn an_account_gets_a_new_name_but_never_a_taken_one() {
        let mut view = demo();
        let old = view.rows[1].account.clone();
        let taken = view.rows.iter().find(|dish| dish.account.tool == old.tool && dish.account.name != old.name);
        let taken = taken.map(|dish| dish.account.name.clone()).unwrap_or_default();
        view.press(KeyCode::Down.into());
        for typed in [taken.as_str(), "press"] {
            view.press(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
            (0..24).for_each(|_| drop(view.press(KeyCode::Backspace.into())));
            typed.chars().for_each(|letter| drop(view.press(KeyCode::Char(letter).into())));
            view.press(KeyCode::Enter.into());
            view.press(KeyCode::Esc.into());
        }
        let count = |name: &str| {
            view.status.accounts.iter().filter(|account| account.tool == old.tool && account.name == name).count()
        };
        assert_eq!((count(&taken), count("press"), count(&old.name)), (1, 1, 0));
    }

    #[test]
    fn an_empty_account_asks_twice() {
        let mut view = View::new(demo().status, Mode::Auto);
        view.cursor = view.rows.iter().position(|dish| dish.state == State::Cooked).unwrap_or(0);
        assert!(view.press(KeyCode::Enter.into()).is_none() && view.said.is_some());
        assert!(matches!(view.press(KeyCode::Enter.into()), Some(End::Start(_))));
    }

    #[test]
    fn a_warning_to_stop_a_machine_never_hides_the_account_once_it_is_off() {
        let mut view = lab(0);
        let mut account = view.rows[0].account.clone();
        view.press(KeyCode::Delete.into());
        account.units.iter_mut().for_each(|units| (units.on, units.rate, units.machines) = (0, 0.0, Vec::new()));
        view.update(vec![Found::Account(Box::new(account.clone()))]);
        assert!(view.press(KeyCode::Delete.into()).is_none());
        assert!(view.chosen().is_some_and(|dish| dish.account.same(&account)), "{:?}", view.said);
    }

    #[test]
    fn a_machine_that_came_after_the_warning_is_warned_about_too() {
        let mut view = lab(0);
        let mut account = view.rows[0].account.clone();
        view.press(KeyCode::Delete.into());
        if let Some(units) = &mut account.units {
            units.on += 1;
            units.machines.push(crate::quota::Machine {
                name: None,
                id: "late".into(),
                kind: "H100".into(),
                doing: None,
            });
        }
        view.update(vec![Found::Account(Box::new(account))]);
        assert!(view.press(KeyCode::Delete.into()).is_none());
        assert!(view.said.as_ref().is_some_and(|said| said.contains("H100")));
        assert!(matches!(view.press(KeyCode::Delete.into()), Some(End::Stop(_))));
    }

    fn control(letter: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(letter), KeyModifiers::CONTROL)
    }

    #[test]
    fn a_warning_and_a_new_name_go_with_the_account_they_were_for() {
        let mut view = View::new(demo().status, Mode::Auto);
        let windows = view.status.accounts.iter_mut().flat_map(|account| &mut account.quota.pools);
        windows.flat_map(|pool| &mut pool.windows).for_each(|window| window.used = 100.0);
        view.update(Vec::new());
        let lose = |view: &mut View| {
            let gone = view.chosen().map(|dish| dish.account.clone());
            view.status.accounts.retain(|account| gone.as_ref().is_some_and(|gone| !gone.same(account)));
            view.update(Vec::new());
        };
        view.press(KeyCode::Down.into());
        view.press(KeyCode::Enter.into());
        lose(&mut view);
        assert_eq!((view.cursor, view.chosen().map(|dish| dish.state)), (1, Some(State::Cooked)));
        assert!(view.press(KeyCode::Enter.into()).is_none(), "the warning was for another account");
        view.press(control('r'));
        view.press(KeyCode::Char('x').into());
        lose(&mut view);
        assert_eq!(view.name, None);
    }

    #[test]
    fn the_inbox_keeps_its_account_when_the_lines_change() {
        let mut view = demo();
        view.press(KeyCode::Up.into());
        let (night, others): (Vec<_>, Vec<_>) =
            view.status.accounts.clone().into_iter().partition(|account| account.title() == "claude night");
        assert_eq!((view.mail(), view.shown().map(Dish::name)), (Some(1), Some("claude night".into())));
        let burnt = |mut account: Account, used: f64| {
            account.quota.pools.iter_mut().flat_map(|pool| &mut pool.windows).for_each(|window| window.used = used);
            Found::Account(Box::new(account))
        };
        view.update(others.into_iter().map(|account| burnt(account, 100.0)).collect());
        assert_eq!((view.mail(), view.shown().map(Dish::name)), (Some(0), Some("claude night".into())));
        view.update(night.into_iter().map(|account| burnt(account, 50.0)).collect());
        let first = advice::orders(&view)[0].open.is_some();
        assert_eq!((view.mail(), view.shown().map(Dish::name)), (first.then_some(0), Some("claude night".into())));
    }

    #[test]
    fn an_inbox_that_is_not_on_the_screen_opens_nothing() {
        let mut view = View::new(demo().status, Mode::Auto);
        view.press(KeyCode::Up.into());
        view.sees = false;
        let first = view.rows[0].name();
        assert!(matches!(view.press(KeyCode::Enter.into()), Some(End::Start(account)) if account.title() == first));
        view.press(KeyCode::Char('2').into());
        assert_eq!(view.query, "2");
        view.press(KeyCode::Esc.into());
        view.sees = true;
        assert_eq!(view.mail(), None);
    }

    #[test]
    fn a_shortcut_is_not_a_letter_of_a_name_or_a_search() {
        let mut view = demo();
        let name = view.rows[0].account.name.clone();
        (0..2).for_each(|_| drop(view.press(control('r'))));
        view.press(control('l'));
        assert_eq!(view.name, Some(name));
        view.press(KeyCode::Esc.into());
        for held in [KeyModifiers::CONTROL, KeyModifiers::SUPER, KeyModifiers::CONTROL | KeyModifiers::SHIFT] {
            view.press(KeyEvent::new(KeyCode::Char('a'), held));
        }
        assert_eq!(view.query, "");
        view.press(KeyEvent::new(KeyCode::Char('@'), KeyModifiers::CONTROL | KeyModifiers::ALT));
        assert_eq!(view.query, "@");
    }

    #[test]
    fn a_click_on_enter_or_esc_does_what_the_key_does_while_you_type_a_name() {
        let hit = |code: KeyCode| Hit::Key(code.into());
        let mut view = View::new(demo().status, Mode::Auto);
        view.press(control('r'));
        assert!(view.click(hit(KeyCode::Esc)).is_none() && view.name.is_none());
        view.press(control('r'));
        view.press(KeyCode::Char('x').into());
        assert!(matches!(view.click(hit(KeyCode::Enter)), Some(End::Name(_, name)) if name.ends_with('x')));
        view.new = Some(New { tool: Some(Tool::Codex), name: "spare".into() });
        assert!(matches!(view.click(hit(KeyCode::Enter)), Some(End::New(Tool::Codex, name)) if name == "spare"));
    }

    #[test]
    fn a_click_on_the_name_you_type_keeps_it() {
        let mut view = View::new(demo().status, Mode::Auto);
        view.press(control('r'));
        view.press(KeyCode::Char('x').into());
        assert!(view.click(Hit::Row(0)).is_none() && view.name.is_some());
        view.click(Hit::Row(1));
        assert!(view.name.is_none() && view.cursor == 1);
        view.click(Hit::New);
        view.press(KeyCode::Char('x').into());
        view.click(Hit::New);
        assert!(view.new.is_some_and(|new| new.name == "x"));
    }

    #[test]
    fn f5_asks_again_while_you_type_a_name() {
        let mut view = demo();
        view.press(control('r'));
        view.press(KeyCode::F(5).into());
        assert!(view.asks && view.name.is_some());
    }

    #[test]
    fn holding_backspace_clears_a_search_and_hides_nothing() {
        let mut view = demo();
        let count = view.all.len();
        view.press(KeyCode::Char('a').into());
        (0..5).for_each(|_| drop(view.press(KeyCode::Backspace.into())));
        assert_eq!((view.query.as_str(), view.all.len()), ("", count));
        view.press(KeyCode::Down.into());
        view.press(KeyCode::Backspace.into());
        assert_eq!(view.all.len(), count - 1);
    }

    #[test]
    fn a_failed_read_keeps_the_old_units() {
        let mut view = lab(0);
        let old = view.rows[0].account.clone();
        let mut account = Account::blank(Tool::Colab, old.name.clone(), None);
        (account.trouble, account.reading) = (Some("no answer in time".into()), false);
        view.update(vec![Found::Account(Box::new(account))]);
        assert!(view.chosen().is_some_and(|dish| dish.state == State::On && dish.account.trouble.is_some()));
        assert_eq!(view.chosen().map(|dish| &dish.account.units), Some(&old.units));
    }

    fn shake(view: &mut View, dice: &mut impl FnMut(usize) -> usize) {
        let accounts = &mut view.status.accounts;
        let at = dice(accounts.len());
        let mut account = accounts[at].clone();
        match dice(6) {
            0 if accounts.len() > 4 => drop(accounts.remove(at)),
            1 => (account.trouble, account.units) = (Some("no answer in time".into()), None),
            2 => account.signed_in = !account.signed_in,
            3 => account.units.iter_mut().for_each(|units| (units.on, units.machines) = (0, Vec::new())),
            _ => {
                let used = [0.0, 40.0, 100.0][dice(3)];
                let windows = account.quota.pools.iter_mut().flat_map(|pool| &mut pool.windows);
                windows.for_each(|window| window.used = used);
            }
        }
        view.update(vec![Found::Account(Box::new(account))]);
    }

    #[test]
    fn whatever_is_pressed_acts_on_the_account_on_the_screen() {
        const CODES: [KeyCode; 16] = [
            KeyCode::Up,
            KeyCode::Up,
            KeyCode::Down,
            KeyCode::Down,
            KeyCode::Left,
            KeyCode::Right,
            KeyCode::Enter,
            KeyCode::Enter,
            KeyCode::Esc,
            KeyCode::Backspace,
            KeyCode::Delete,
            KeyCode::BackTab,
            KeyCode::Tab,
            KeyCode::F(5),
            KeyCode::Char('a'),
            KeyCode::Char('2'),
        ];
        const SIZES: [(u16, u16); 5] = [(130, 50), (100, 30), (80, 24), (64, 14), (40, 6)];
        let title = |dish: Option<&Dish>| dish.map(Dish::name);
        for (scene, _) in mock::SCENES {
            let mut seed: u64 = 7;
            let mut dice = |sides: usize| {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                (seed >> 33) as usize % sides
            };
            let start = || View::new(View::demo(scene).unwrap_or_else(|err| unreachable!("{err}")).status, Mode::Auto);
            let (mut view, mut size) = (start(), SIZES[0]);
            for step in 0..250 {
                if step % 50 == 0 {
                    view = start();
                    view.apps = Tool::ALL.into();
                }
                let mut buf = ratatui::buffer::Buffer::empty(Rect::new(0, 0, size.0, size.1));
                view.over.moved(dice(size.0.into()) as u16, dice(size.1.into()) as u16);
                let hits = page::draw(&mut buf, &view);
                view.sees = hits.iter().any(|(_, hit)| matches!(hit, Hit::Order(_)));
                let (seen, said) = (title(view.shown()), view.said.clone().unwrap_or_default());
                let states: Vec<_> = view.all.iter().map(|dish| (dish.name(), dish.state)).collect();
                let at = format!("{scene} step {step}");
                let (end, own) = match dice(8) {
                    0 => {
                        size = SIZES[dice(SIZES.len())];
                        (None, true)
                    }
                    1 => {
                        shake(&mut view, &mut dice);
                        let there = view.all.iter().any(|dish| Some(dish.name()) == seen);
                        let listed = view.mail().is_some() || view.rows.iter().any(|dish| Some(dish.name()) == seen);
                        assert!(!(view.touched && there && listed) || title(view.shown()) == seen, "{at}: moved");
                        (None, true)
                    }
                    2 if !hits.is_empty() => {
                        let hit = hits[dice(hits.len())].1;
                        (if matches!(hit, Hit::Open(_)) { None } else { view.click(hit) }, false)
                    }
                    3 => (view.press(control(['r', 'l', 'a'][dice(3)])), true),
                    _ => {
                        let code = CODES[dice(CODES.len())];
                        (view.press(code.into()), code != KeyCode::Char('2'))
                    }
                };
                assert!(view.cursor <= view.end(), "{at}: the cursor is off the list");
                assert!(view.name.is_none() || view.chosen().is_some(), "{at}: a name for nobody");
                let Some(End::Start(on) | End::Login(on) | End::App(on) | End::Stop(on) | End::Name(on, _)) = &end
                else {
                    continue;
                };
                assert!(!own || Some(on.title()) == seen, "{at}: {seen:?} was chosen, {end:?}");
                let cooked = states.contains(&(on.title(), State::Cooked)) && matches!(end, Some(End::Start(_)));
                let warned = said.starts_with(&on.title()) && said.contains("Enter again");
                assert!(!cooked || warned, "{at}: no warning for {}", on.title());
                assert!(!matches!(end, Some(End::Stop(_))) || said.contains("Delete again"), "{at}: no warning");
            }
        }
    }

    #[test]
    fn a_click_on_a_row_under_the_inbox_only_chooses_it() {
        let mut view = View::new(demo().status, Mode::Auto);
        view.press(KeyCode::Up.into());
        assert!(view.click(Hit::Row(0)).is_none() && view.mail().is_none());
        assert!(matches!(view.click(Hit::Row(0)), Some(End::Start(_))));
    }

    #[test]
    fn the_first_enter_picks_and_the_second_copies() {
        let mut view = lab(1);
        view.press(KeyCode::Enter.into());
        assert!(view.picked == "home" && !view.copies);
        view.press(KeyCode::Enter.into());
        assert!(view.picked == "home" && view.copies);
    }

    #[test]
    fn another_tool_starts_at_its_first_row() {
        let mut view = demo();
        view.cursor = 3;
        view.press(KeyCode::Right.into());
        assert_eq!((view.filter, view.cursor), (Some(Tool::Claude), 0));
        view.press(KeyCode::Down.into());
        view.click(Hit::Filter(None));
        assert_eq!((view.filter, view.cursor), (None, 0));
    }

    #[test]
    fn a_hidden_account_stays_hidden_when_its_answer_comes() {
        let mut view = demo();
        let account = view.rows[0].account.clone();
        view.press(KeyCode::Delete.into());
        view.update(vec![Found::Account(Box::new(account.clone()))]);
        assert!(view.all.iter().all(|dish| !dish.account.same(&account)));
    }

    #[test]
    fn the_line_about_a_login_that_ends_renews_it() {
        let mut view = View::new(demo().status, Mode::Auto);
        view.status.accounts.retain(|account| account.title() == "claude work");
        view.status.accounts[0].login_until = Some(Timestamp::now() + jiff::SignedDuration::from_hours(48));
        view.update(Vec::new());
        let at = advice::orders(&view).iter().position(|order| order.renews);
        let end = at.and_then(|at| view.click(Hit::Order(at)));
        assert!(matches!(end, Some(End::Login(account)) if account.title() == "claude work"));
    }

    fn names(view: &View) -> Vec<String> {
        view.rows.iter().map(Dish::name).collect()
    }

    fn type_in(view: &mut View, text: &str) {
        text.chars().for_each(|letter| drop(view.press(KeyCode::Char(letter).into())));
    }

    #[test]
    fn leaving_a_search_keeps_the_account_and_the_tab_you_are_on() {
        for (tab, text) in [(Some(Tool::Colab), "spare"), (Some(Tool::Claude), "side"), (None, "side")] {
            for leave in [vec![KeyCode::Esc], vec![KeyCode::Backspace; text.len()]] {
                let mut view = demo();
                view.click(Hit::Filter(tab));
                let all = view.rows.len();
                type_in(&mut view, text);
                let found = view.chosen().map(Dish::name);
                assert!(found.is_some() && found != view.all.first().map(Dish::name));
                leave.iter().for_each(|code| assert!(view.press((*code).into()).is_none()));
                assert_eq!((view.chosen().map(Dish::name), view.filter, view.rows.len()), (found, tab, all));
            }
        }
    }

    #[test]
    fn esc_leaves_the_search_then_the_tool_then_cook() {
        let mut view = demo();
        view.click(Hit::Filter(Some(Tool::Claude)));
        view.press(KeyCode::Down.into());
        type_in(&mut view, "zzz");
        assert!(view.press(KeyCode::Esc.into()).is_none() && view.filter == Some(Tool::Claude));
        view.press(KeyCode::Down.into());
        let on = view.chosen().map(Dish::name);
        assert!(view.press(KeyCode::Esc.into()).is_none() && view.filter.is_none());
        assert_eq!(view.chosen().map(Dish::name), on);
        assert!(matches!(view.press(KeyCode::Esc.into()), Some(End::Quit)));
    }

    #[test]
    fn delete_works_on_what_a_search_found() {
        let mut view = demo();
        type_in(&mut view, "side");
        let (found, count) = (view.rows[0].account.clone(), view.all.len());
        view.press(KeyCode::Delete.into());
        assert!(view.all.len() == count - 1 && view.all.iter().all(|dish| !dish.account.same(&found)));
        let mut view = lab(0);
        type_in(&mut view, "lab");
        assert!(view.press(KeyCode::Delete.into()).is_none() && view.said.is_some());
        assert!(matches!(view.press(KeyCode::Delete.into()), Some(End::Stop(_))));
    }

    #[test]
    fn backspace_hides_again_after_a_click() {
        let mut view = demo();
        let count = view.all.len();
        type_in(&mut view, "a");
        view.press(KeyCode::Backspace.into());
        view.click(Hit::Row(1));
        view.press(KeyCode::Backspace.into());
        assert_eq!(view.all.len(), count - 1);
    }

    #[test]
    fn an_account_that_comes_back_is_shown_and_asked_and_moves_no_other() {
        for (from, tool) in [
            (Some(Tool::Codex), Tool::Claude),
            (None, Tool::Colab),
            (Some(Tool::Colab), Tool::Codex),
            (None, Tool::Agy),
        ] {
            let mut view = demo();
            view.click(Hit::Filter(Some(tool)));
            let account = view.rows[0].account.clone();
            view.press(KeyCode::Delete.into());
            if view.rows.iter().any(|dish| dish.account.same(&account)) {
                view.status.accounts.iter_mut().filter(|old| old.same(&account)).for_each(|old| old.hidden = true);
                view.update(Vec::new());
            }
            view.click(Hit::Filter(None));
            view.all.swap(0, 1);
            view.sift();
            let before = names(&view);
            view.click(Hit::Filter(from));
            view.cursor = view.rows.len();
            view.press(KeyCode::Enter.into());
            view.new = Some(New { tool: Some(tool), name: account.name.clone() });
            view.press(KeyCode::Enter.into());
            assert!(view.chosen().is_some_and(|dish| dish.account.same(&account)), "{from:?} {tool:?}");
            assert!(view.asks);
            view.click(Hit::Filter(None));
            assert!(names(&view).starts_with(&before), "{from:?} {tool:?} {before:?} {:?}", names(&view));
        }
    }

    #[test]
    fn times_go_on_while_nobody_presses_a_key() {
        let mut view = demo();
        view.press(KeyCode::Down.into());
        let (on, left) = (view.chosen().map(Dish::name), view.rows[1].plate.as_ref().map(|plate| plate.minutes));
        let gone = jiff::SignedDuration::from_mins(90);
        view.status.at -= gone;
        view.status.accounts.iter_mut().for_each(|account| {
            account.quota.pools.iter_mut().flat_map(|pool| &mut pool.windows).for_each(|all| all.resets_at -= gone);
            account.quota.banked.iter_mut().filter_map(|bank| bank.expires_at.as_mut()).for_each(|at| *at -= gone);
        });
        view.status.news.resets.iter_mut().for_each(|reset| reset.at -= gone);
        view.tick();
        let now = view.rows[1].plate.as_ref().map(|plate| plate.minutes);
        assert_eq!(view.chosen().map(Dish::name), on);
        assert!(now.zip(left).is_some_and(|(now, left)| (89..=91).contains(&(left - now))), "{left:?} {now:?}");
        let at = view.status.at;
        view.tick();
        assert_eq!(view.status.at, at, "nothing to do within a minute");
    }
}
