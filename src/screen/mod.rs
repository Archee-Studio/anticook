use std::{
    collections::VecDeque,
    io,
    time::{Duration, Instant},
};

use jiff::Timestamp;
use ratatui::{
    DefaultTerminal,
    crossterm::{
        event::{
            self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers,
            MouseButton, MouseEventKind,
        },
        execute,
        terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate},
    },
    layout::Rect,
};

use crate::{
    burn::{Dish, State, rank},
    login::letter,
    mock,
    quota::{Account, Status, Tool},
    reader::{Found, Reader},
    tools::{
        Mode,
        colab::{GPUS, MACHINE},
    },
};

pub mod font;
pub mod page;
pub mod shade;
pub mod theme;

use font::Font;
use theme::{EVERY, Ear, Theme};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    Row(usize),
    Filter(Option<Tool>),
    Mode(Mode),
    New,
    Tool(Tool),
    Gpu(usize),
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
    Open(Account, String, Option<&'static str>),
    Stop(Account),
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
    pub gpu: Option<usize>,
    pub mode: Mode,
    pub said: Option<String>,
    pub font: Font,
    pub playing: Duration,
    pub waiting: bool,
    scene: Option<usize>,
    touched: bool,
    sure: bool,
}

impl View {
    pub fn new(status: Status, mode: Mode) -> Self {
        let all = rank(&status);
        Self {
            rows: all.iter().filter(|dish| dish.account.tool != Tool::Colab).cloned().collect(),
            all,
            status,
            cursor: 0,
            query: String::new(),
            filter: None,
            new: None,
            gpu: None,
            mode,
            said: None,
            font: Font::Plain,
            playing: Duration::ZERO,
            waiting: false,
            scene: None,
            touched: false,
            sure: false,
        }
    }

    pub fn demo(scene: &str) -> Result<Self, String> {
        let status = mock::load(scene, Timestamp::now())?;
        Ok(Self { scene: mock::SCENES.iter().position(|(name, _)| *name == scene), ..Self::new(status, Mode::Auto) })
    }

    pub fn chosen(&self) -> Option<&Dish> {
        self.rows.get(self.cursor)
    }

    pub fn agents(&self) -> impl Iterator<Item = &Dish> {
        self.all.iter().filter(|dish| dish.account.tool != Tool::Colab)
    }

    pub fn labs(&self) -> impl Iterator<Item = &Dish> {
        self.all.iter().filter(|dish| dish.account.tool == Tool::Colab)
    }

    pub fn tools(&self) -> Vec<Tool> {
        let lab = self.status.accounts.iter().any(|account| account.tool == Tool::Colab);
        Tool::ALL.into_iter().filter(|tool| *tool != Tool::Colab || lab).collect()
    }

    pub fn update(&mut self, found: Vec<Found>) {
        for found in found {
            match found {
                Found::News(news) if news.offline => {
                    (self.status.news.offline, self.status.news.odds) = (true, Vec::new());
                }
                Found::News(news) => self.status.news = news,
                Found::Account(new) => {
                    let Some(old) = self.status.accounts.iter_mut().find(|old| old.same(&new)) else { continue };
                    let (last, hidden) = (old.last, old.hidden);
                    if new.trouble.is_some() && !old.quota.pools.is_empty() {
                        (old.reading, old.trouble) = (false, new.trouble);
                    } else {
                        *old = *new;
                    }
                    (old.last, old.hidden) = (last, hidden && !old.signed_in);
                }
            }
        }
        self.status.at = Timestamp::now();
        let on_new = self.touched && self.on_new();
        let chosen = self.chosen().filter(|_| self.touched).map(|dish| dish.account.clone());
        let mut all = rank(&self.status);
        if self.touched {
            all.sort_by_key(|dish| {
                self.all.iter().position(|old| old.account.same(&dish.account)).unwrap_or(usize::MAX)
            });
        }
        self.all = all;
        self.sift();
        if let Some(chosen) = chosen {
            self.cursor = self.rows.iter().position(|dish| dish.account.same(&chosen)).unwrap_or(0);
        }
        if on_new {
            self.cursor = self.rows.len();
        }
    }

    pub fn on_new(&self) -> bool {
        self.query.is_empty() && self.cursor == self.rows.len()
    }

    fn end(&self) -> usize {
        self.rows.len().saturating_sub(usize::from(!self.query.is_empty()))
    }

    pub fn sift(&mut self) {
        let words: Vec<String> = self.query.to_lowercase().split_whitespace().map(str::to_owned).collect();
        let fits = |dish: &&Dish| {
            let account = &dish.account;
            let text = format!(
                "{} {} {} {}",
                account.tool.name(),
                account.name,
                account.plan.as_deref().unwrap_or_default(),
                account.email.as_deref().unwrap_or_default()
            )
            .to_lowercase();
            self.filter.map_or(account.tool != Tool::Colab, |tool| tool == account.tool)
                && words.iter().all(|word| text.contains(word))
        };
        self.rows = self.all.iter().filter(fits).cloned().collect();
        self.cursor = self.cursor.min(self.end());
    }

    fn turn(&mut self, step: isize) {
        let stops: Vec<_> = [None].into_iter().chain(self.tools().into_iter().map(Some)).collect();
        let at = stops.iter().position(|stop| *stop == self.filter).unwrap_or(0) as isize;
        self.filter = stops[(at + step).rem_euclid(stops.len() as isize) as usize];
        self.cursor = 0;
        self.sift();
    }

    fn hide(&mut self) {
        let Some(dish) = self.chosen().filter(|dish| dish.state == State::Out) else { return };
        let (name, chosen) = (dish.name(), dish.account.clone());
        if let Some(account) = self.status.accounts.iter_mut().find(|account| account.same(&chosen)) {
            account.hidden = true;
        }
        self.all.retain(|dish| !dish.account.same(&chosen));
        self.sift();
        self.said = Some(format!("{name} is hidden; its folder stays as it is"));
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
            KeyCode::Backspace => {
                new.name.pop();
            }
            KeyCode::Char(typed) if letter(typed.to_ascii_lowercase()) && new.name.len() < 24 => {
                new.name.push(typed.to_ascii_lowercase());
            }
            KeyCode::Enter if new.tool.is_none() => self.said = Some("choose a tool with left and right first".into()),
            KeyCode::Enter if !new.name.is_empty() => {
                let New { tool, name: typed } = self.new.take()?;
                let tool = tool?;
                let name = format!("{} {typed}", tool.name());
                let old = self.status.accounts.iter().find(|old| old.tool == tool && old.name == typed);
                match old {
                    Some(old) if old.signed_in => self.said = Some(format!("{name} is already in the list")),
                    _ if self.scene.is_some() => self.said = Some(format!("would open the login for {name}")),
                    Some(old) => return Some(End::Login(old.clone())),
                    None => return Some(End::New(tool, typed)),
                }
            }
            KeyCode::Esc => self.new = None,
            _ => {}
        }
        None
    }

    fn lab(&mut self) -> Option<End> {
        let dish = self.chosen()?;
        let (name, account) = (dish.name(), dish.account.clone());
        let units = account.units.as_ref()?;
        match dish.state {
            State::On => match units.machines.iter().find_map(|machine| machine.name.clone()) {
                Some(machine) => {
                    return self.go(End::Open(account, machine, None), format!("would open a shell on {name}"));
                }
                None => self.said = Some(format!("{name} was started somewhere else; Delete stops it")),
            },
            State::Cooked => self.said = Some(format!("{name} has no units, and Colab allows a shell only with units")),
            _ => self.gpu = Some(0),
        }
        None
    }

    fn go(&mut self, end: End, would: String) -> Option<End> {
        if self.scene.is_some() {
            self.said = Some(would);
            return None;
        }
        Some(end)
    }

    fn pick(&mut self, gpu: usize) -> Option<End> {
        self.gpu = None;
        let account = self.chosen()?.account.clone();
        let would = format!("would start a {} on {}", GPUS[gpu], account.title());
        self.go(End::Open(account, MACHINE.into(), Some(GPUS[gpu])), would)
    }

    fn delete(&mut self, sure: bool) -> Option<End> {
        let Some(dish) = self.chosen().filter(|dish| dish.state == State::On) else {
            self.hide();
            return None;
        };
        let (name, account) = (dish.name(), dish.account.clone());
        let kinds = account.units.as_ref()?.kinds();
        if sure {
            return self.go(End::Stop(account), format!("would stop {kinds} on {name}"));
        }
        (self.said, self.sure) = (Some(format!("Delete again stops {kinds}; the files on it are gone")), true);
        None
    }

    fn cook(&mut self, sure: bool) -> Option<End> {
        if self.on_new() {
            self.new = Some(New { tool: self.filter, name: String::new() });
            return None;
        }
        if self.chosen().is_some_and(|dish| dish.account.units.is_some() && dish.state != State::Out) {
            return self.lab();
        }
        let dish = self.chosen()?;
        if dish.account.tool == Tool::Colab && dish.state != State::Out {
            self.said = Some(format!("{}: {}", dish.name(), dish.why));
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
            (self.said, self.sure) = (Some(warning), true);
            return None;
        }
        let end = if dish.state == State::Out { End::Login(account) } else { End::Start(account) };
        if self.scene.is_some() {
            self.said = Some(match end {
                End::Login(_) => format!("would open the login for {name}"),
                _ => format!("would start {name} in {} mode", if self.mode == Mode::Yolo { "yolo" } else { "auto" }),
            });
            return None;
        }
        Some(end)
    }

    pub fn press(&mut self, key: KeyEvent) -> Option<End> {
        let sure = std::mem::take(&mut self.sure);
        (self.said, self.touched) = (None, true);
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return Some(End::Quit);
        }
        if matches!(key.code, KeyCode::Char(_)) && [KeyModifiers::CONTROL, KeyModifiers::ALT].contains(&key.modifiers) {
            return None;
        }
        if self.new.is_some() {
            return self.write(key);
        }
        if let Some(gpu) = self.gpu.take() {
            match key.code {
                KeyCode::Left => self.gpu = Some((gpu + GPUS.len() - 1) % GPUS.len()),
                KeyCode::Right | KeyCode::Tab => self.gpu = Some((gpu + 1) % GPUS.len()),
                KeyCode::Enter => return self.pick(gpu),
                _ => {}
            }
            if matches!(key.code, KeyCode::Left | KeyCode::Right | KeyCode::Tab | KeyCode::Esc) {
                return None;
            }
        }
        match key.code {
            KeyCode::Up => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Down => self.cursor = (self.cursor + 1).min(self.end()),
            KeyCode::Left => self.turn(-1),
            KeyCode::Right => self.turn(1),
            KeyCode::BackTab => self.mode = if self.mode == Mode::Yolo { Mode::Auto } else { Mode::Yolo },
            KeyCode::Enter => return self.cook(sure),
            KeyCode::Esc if !self.query.is_empty() || self.filter.is_some() => {
                self.query.clear();
                self.filter = None;
                self.sift();
            }
            KeyCode::Esc => return Some(End::Quit),
            KeyCode::Backspace | KeyCode::Delete if self.query.is_empty() => return self.delete(sure),
            KeyCode::Backspace => {
                self.query.pop();
                self.sift();
            }
            KeyCode::F(3) => {
                if let Some(Ok(view)) =
                    self.scene.map(|scene| Self::demo(mock::SCENES[(scene + 1) % mock::SCENES.len()].0))
                {
                    *self = Self { font: self.font, playing: self.playing, mode: self.mode, ..view };
                }
            }
            KeyCode::Char(' ') if self.query.is_empty() => {}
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
        let sure = std::mem::take(&mut self.sure);
        (self.said, self.touched) = (None, true);
        if let (Hit::Tool(tool), Some(new)) = (hit, &mut self.new) {
            new.tool = Some(tool);
            return None;
        }
        let gpu = self.gpu.take();
        self.new = None;
        match hit {
            Hit::Tool(_) => {}
            Hit::Gpu(at) if gpu == Some(at) => return self.pick(at),
            Hit::Gpu(at) => self.gpu = Some(at),
            Hit::New => {
                self.cursor = self.rows.len();
                return self.cook(sure);
            }
            Hit::Row(row) if row == self.cursor => return self.cook(sure),
            Hit::Row(row) => self.cursor = row,
            Hit::Mode(mode) => self.mode = mode,
            Hit::Filter(filter) => {
                self.filter = filter;
                self.cursor = 0;
                self.sift();
            }
        }
        None
    }
}

pub fn run(view: &mut View, reader: Option<&mut Reader>) -> io::Result<End> {
    let mut terminal = ratatui::init();
    let result = execute!(io::stdout(), EnableMouseCapture).and_then(|()| serve(&mut terminal, view, reader));
    let _ = execute!(io::stdout(), DisableMouseCapture);
    ratatui::restore();
    result
}

const FRAME: Duration = Duration::from_millis(70);
const REST: Duration = Duration::from_secs(20);
const TICK: Duration = Duration::from_secs(30);

fn serve(terminal: &mut DefaultTerminal, view: &mut View, mut reader: Option<&mut Reader>) -> io::Result<End> {
    let mut hits: Vec<(Rect, Hit)> = Vec::new();
    let mut early = VecDeque::new();
    let full = shade::full();
    let start = Instant::now();
    let mut active = Instant::now();
    let mut ear = Ear::here();
    loop {
        ear.ask()?;
        if let Some(wait) = ear.wait() {
            if event::poll(wait)? {
                let event = event::read()?;
                if !ear.hears(&event) {
                    early.push_back(event);
                }
            } else {
                ear.rest();
            }
            continue;
        }
        view.playing = start.elapsed();
        if let Some(reader) = &mut reader {
            let found = reader.take();
            view.waiting = reader.left() > 0;
            if !found.is_empty() {
                view.update(found);
            }
        }
        let wait = match active.elapsed() < REST || view.waiting {
            true => FRAME,
            false => TICK,
        };
        let wait = if ear.asks() { wait.min(EVERY) } else { wait };
        let drawn = Instant::now();
        execute!(io::stdout(), BeginSynchronizedUpdate)?;
        terminal.draw(|frame| {
            hits = page::draw(frame.buffer_mut(), view);
            if ear.theme == Some(Theme::Light) {
                shade::light(frame.buffer_mut());
            }
            if !full {
                shade::thin(frame.buffer_mut());
            }
        })?;
        execute!(io::stdout(), EndSynchronizedUpdate)?;
        let event = match early.pop_front() {
            Some(event) => event,
            None if event::poll(wait.saturating_sub(drawn.elapsed()))? => event::read()?,
            None => continue,
        };
        if ear.hears(&event) {
            continue;
        }
        active = Instant::now();
        let end = match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => view.press(key),
            Event::Mouse(mouse) => match mouse.kind {
                MouseEventKind::ScrollUp => view.press(KeyCode::Up.into()),
                MouseEventKind::ScrollDown => view.press(KeyCode::Down.into()),
                MouseEventKind::Down(MouseButton::Left) => {
                    let spot = (mouse.column, mouse.row).into();
                    let hit = hits.iter().rev().find(|(area, _)| area.contains(spot)).map(|(_, hit)| *hit);
                    hit.and_then(|hit| view.click(hit))
                }
                _ => None,
            },
            _ => None,
        };
        if let Some(end) = end {
            return Ok(end);
        }
        if let Some(reader) = &mut reader {
            if reader.old() {
                view.status = reader.again(&view.status);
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
    fn a_shortcut_is_not_a_search() {
        let mut view = demo();
        view.press(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
        assert!(view.query.is_empty());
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
    fn a_gpu_starts_only_on_an_account_with_units() {
        let mut view = lab(1);
        assert!(view.press(KeyCode::Enter.into()).is_none() && view.gpu == Some(0));
        view.press(KeyCode::Right.into());
        let end = view.press(KeyCode::Enter.into());
        assert!(matches!(end, Some(End::Open(account, _, Some("L4"))) if account.name == "home"));
        let mut empty = lab(2);
        assert!(empty.press(KeyCode::Enter.into()).is_none() && empty.gpu.is_none() && empty.said.is_some());
        view = lab(1);
        view.press(KeyCode::Enter.into());
        view.press(KeyCode::Down.into());
        assert!(view.gpu.is_none() && view.cursor == 2);
    }

    #[test]
    fn a_machine_opens_at_once_and_stops_on_the_second_delete() {
        let mut view = lab(0);
        assert!(matches!(view.press(KeyCode::Enter.into()), Some(End::Open(_, name, None)) if name == "cook"));
        assert!(view.press(KeyCode::Delete.into()).is_none() && view.said.is_some());
        view.press(KeyCode::Up.into());
        assert!(view.press(KeyCode::Delete.into()).is_none());
        assert!(matches!(view.press(KeyCode::Delete.into()), Some(End::Stop(_))));
    }

    #[test]
    fn only_a_signed_out_account_can_be_hidden() {
        let mut view = demo();
        let count = view.rows.len();
        view.press(KeyCode::Delete.into());
        assert_eq!(view.rows.len(), count);
        view.cursor = count - 1;
        view.press(KeyCode::Backspace.into());
        assert_eq!((view.rows.len(), view.status.accounts.iter().filter(|old| old.hidden).count()), (count - 1, 1));
        view.update(Vec::new());
        assert_eq!(view.rows.len(), count - 1);
    }

    #[test]
    fn an_empty_account_asks_twice() {
        let mut view = View::new(demo().status, Mode::Auto);
        view.cursor = view.rows.iter().position(|dish| dish.state == State::Cooked).unwrap_or(0);
        assert!(view.press(KeyCode::Enter.into()).is_none() && view.said.is_some());
        assert!(matches!(view.press(KeyCode::Enter.into()), Some(End::Start(_))));
    }
}
