use jiff::Timestamp;
use ratatui::style::Color;

use super::{
    View,
    shade::{AMBER, ASH, BONE, CRIMSON, FAINT, LIGHT, STEEL, STONE},
};
use crate::{
    burn::{Deadline, Dish, Plate, State},
    quota::{Account, GPUS, Machine, Tool, WEEK, local, minutes, span},
    runs::Run,
};

const ROWS: usize = 6;

#[derive(Debug, Clone)]
pub struct Order {
    pub open: Option<Account>,
    pub does: String,
    pub why: String,
    pub color: Color,
}

#[derive(Debug, Clone)]
pub struct Bar {
    pub share: f64,
    pub color: Color,
    pub alive: bool,
    pub open: bool,
}

#[derive(Debug, Clone)]
pub struct Note {
    pub name: String,
    pub kind: String,
    pub bar: Option<Bar>,
    pub text: String,
    pub look: Look,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Plain,
    Ghost,
    Button,
}

impl Note {
    fn say(name: impl Into<String>, text: impl Into<String>) -> Self {
        Self { name: name.into(), kind: String::new(), bar: None, text: text.into(), look: Look::Plain }
    }

    fn enter(does: &str, text: &str) -> Self {
        Self { look: Look::Button, ..Self::say(format!("Enter  {does}"), text) }
    }

    fn bar(name: impl Into<String>, share: f64, color: Color, text: String) -> Self {
        let bar = Bar { share, color, alive: color == CRIMSON, open: false };
        Self { name: name.into(), kind: String::new(), bar: Some(bar), text, look: Look::Plain }
    }
}

pub fn verdict(view: &View) -> (&'static str, Color) {
    if view.filter == Some(Tool::Colab) {
        let on = view.labs().any(|dish| dish.state == State::On);
        return if on { ("COOKING", AMBER) } else { ("LET IT COOK", LIGHT) };
    }
    match view.agents().any(|dish| dish.state == State::Cook) {
        true => ("LET IT COOK", LIGHT),
        false if view.agents().next().is_none() => ("NO ACCOUNTS YET", LIGHT),
        false if view.all.iter().any(|dish| dish.state == State::Reading) => ("READING", LIGHT),
        false if view.all.iter().all(|dish| dish.state != State::Cooked) => ("NOTHING TO COOK", LIGHT),
        false => ("WE'RE COOKED", CRIMSON),
    }
}

pub fn orders(view: &View) -> Vec<Order> {
    let say = |why: String| Order { open: None, does: String::new(), why, color: BONE };
    let open = |dish: &Dish, why: String, color: Color| Order {
        open: Some(dish.account.clone()),
        does: format!("open {}", dish.name()),
        why,
        color,
    };
    if view.filter == Some(Tool::Colab) {
        let first = view.labs().find(|dish| dish.state == State::On);
        let idle = view
            .labs()
            .find(|dish| dish.account.units.as_ref().is_some_and(|units| units.machines.iter().any(Machine::idle)));
        let units = || view.labs().filter_map(|dish| dish.account.units.as_ref());
        let (machines, rate) = (units().map(|all| all.on).sum::<usize>(), units().map(|all| all.rate).sum::<f64>());
        let line = match (idle, first) {
            (Some(dish), _) => {
                let why = format!("{}: a machine is on and does nothing; Delete stops it", dish.name());
                Order { color: CRIMSON, ..say(why) }
            }
            (None, Some(_)) if machines > 1 => say(format!("{machines} machines on, {rate:.1} units an hour together")),
            (None, Some(dish)) => say(format!("{}: {}", dish.name(), dish.why)),
            _ => {
                let ready = view.labs().find(|dish| dish.account.name == view.picked);
                let left = ready.and_then(|dish| dish.account.units.as_ref()).map(|units| units.left);
                let ready = left.map_or(String::new(), |left| format!(", {left:.0} units ready"));
                say(format!("your agents use {} on a {}{ready}", view.picked, view.gpu))
            }
        };
        return vec![line, Order { color: ASH, ..say(week(view)) }];
    }
    let mut lines = Vec::new();
    let hot = || view.agents().filter(|dish| dish.hurry);
    if let Some(dish) = hot().find(|dish| !dish.pinned).or_else(|| hot().next()) {
        lines.push(open(dish, dish.why.clone(), BONE));
    }
    if let Some((dish, bank)) =
        view.agents().find_map(|dish| dish.bank.filter(|bank| bank.now).map(|bank| (dish, bank)))
    {
        let until = bank.minutes.map_or("any time".into(), |at| format!("within {}", span(at)));
        lines.push(open(dish, format!("use its banked reset {until}"), STEEL));
    }
    if !lines.is_empty() {
        return lines;
    }
    vec![match view.agents().next() {
        Some(dish) if dish.state == State::Cook => open(dish, "no hurry, nothing goes to waste soon".into(), BONE),
        Some(dish) if dish.state == State::Cooked => {
            let back = dish.plate.as_ref().map_or(0, |plate| plate.minutes);
            say(format!("{} is first, back in {}", dish.name(), span(back)))
        }
        Some(dish) if dish.state == State::Reading => say("asking every account for its quota".into()),
        Some(dish) if dish.state == State::Out => open(dish, "sign in".into(), BONE),
        Some(dish) => say(format!("{}: {}", dish.name(), dish.why)),
        None => say("install and sign in to Claude Code, Codex or Antigravity".into()),
    }]
}

fn speed(pace: f64, until: i64) -> String {
    let (much, each) = if until >= 2 * 1440 { (pace * 1440.0, "a day") } else { (pace * 60.0, "an hour") };
    if much < 9.95 { format!("{much:.1}% {each}") } else { format!("{much:.0}% {each}") }
}

fn pace(plate: &Plate) -> [Note; 2] {
    let need = plate.left / plate.minutes.max(1) as f64;
    let hot = if plate.hurry { CRIMSON } else { LIGHT };
    let goal = if plate.empty_in.is_some() { "to make it last" } else { "to use it all" };
    let Some(pace) = plate.pace else {
        return [Note::say("your pace", "too early to tell"), Note::bar(goal, 100.0, hot, speed(need, plate.minutes))];
    };
    let most = need.max(pace).max(f64::MIN_POSITIVE);
    let times = need / pace.max(f64::MIN_POSITIVE);
    let than = match times {
        20.0.. => ", all you can".into(),
        9.95.. => format!(", {times:.0}x faster"),
        1.1.. => format!(", {times:.1}x faster"),
        0.9.. => ", keep going".into(),
        _ => ", slow down".into(),
    };
    [
        Note::bar("your pace", 100.0 * pace / most, STONE, speed(pace, plate.minutes)),
        Note::bar(goal, 100.0 * need / most, hot, speed(need, plate.minutes) + &than),
    ]
}

fn pools(view: &View, dish: &Dish) -> Vec<Note> {
    let now = view.status.at;
    let shown = dish.plate.as_ref().map(|plate| (plate.pool.as_str(), plate.minutes));
    let mut notes = Vec::new();
    for pool in &dish.account.quota.pools {
        for window in &pool.windows {
            let (long, mine) = (window.minutes >= WEEK, shown.is_some_and(|(name, _)| name == pool.name));
            let name = match (pool.name.as_str(), long) {
                (_, true) if mine => continue,
                ("all", true) => "week".into(),
                ("all", false) => "5 hours".into(),
                (name, true) => name.to_owned(),
                (name, false) => format!("{name} 5 hours"),
            };
            let more = shown.map_or(0, |(_, until)| (until - minutes(now, window.resets_at)) / window.minutes.max(1));
            let then = match dish.state {
                State::Cook if !long && mine && more > 0 => format!("{more} more to come"),
                _ => format!("until {}", local(window.resets_at)),
            };
            notes.push(Note::bar(name, window.used, STONE, format!("{:.0}% used, {then}", window.used)));
        }
    }
    notes
}

fn bank(dish: &Dish) -> Option<Note> {
    let bank = dish.bank?;
    let ends = bank.minutes.map_or(String::new(), |at| format!(", gone in {}", span(at)));
    let does = match dish.state {
        _ if bank.now => "use one now",
        State::Cooked => "keep it, a free reset comes first",
        _ => "keep it until this is empty",
    };
    let count = format!("{} reset{}", bank.count, if bank.count == 1 { "" } else { "s" });
    Some(Note::say("bank", format!("{count}{ends}: {does}")))
}

fn instead(view: &View, dish: &Dish) -> Option<Note> {
    let others = || view.agents().filter(|other| other.state == State::Cook);
    let best = others().find(|other| other.account.tool == dish.account.tool).or_else(|| others().next())?;
    Some(Note::say("use instead", format!("{}, {}", best.name(), best.why)))
}

fn brief(minutes: i64) -> String {
    match minutes {
        1440.. => format!("{}d", minutes / 1440),
        60.. => format!("{}h", minutes / 60),
        _ => format!("{minutes}m"),
    }
}

struct Spent {
    name: String,
    gpu: String,
    units: Option<(f64, bool)>,
    minutes: Option<i64>,
    says: String,
    color: Color,
    on: bool,
}

fn on(view: &View, runs: &[&Run], machine: &Machine, now: Timestamp) -> Spent {
    let run = runs.iter().find(|run| run.end.is_none() && Some(&run.name) == machine.name.as_ref());
    let long = run.map(|run| now.duration_since(run.start).as_secs_f64() / 60.0);
    let quiet = run.map_or(String::new(), |run| format!(" {}", brief(minutes(run.seen, now))));
    Spent {
        name: machine.name.clone().unwrap_or("elsewhere".into()),
        gpu: machine.kind.clone(),
        units: view.rate(&machine.kind).zip(long).map(|((rate, sure), long)| (rate * long / 60.0, sure)),
        minutes: long.map(|long| long as i64),
        says: match &machine.doing {
            Some(_) if machine.idle() => format!("idle{quiet}"),
            Some(file) => file.clone(),
            None => "on".into(),
        },
        color: if machine.idle() { CRIMSON } else { AMBER },
        on: true,
    }
}

fn past(view: &View, run: &Run, now: Timestamp) -> Spent {
    let end = run.end.unwrap_or(run.seen);
    let long = end.duration_since(run.start).as_secs_f64() / 60.0;
    Spent {
        name: run.name.clone(),
        gpu: run.gpu.clone(),
        units: view.rate(&run.gpu).map(|(rate, sure)| (rate * long / 60.0, sure)),
        minutes: Some(long as i64),
        says: match minutes(end, now) {
            _ if run.failed => "failed".into(),
            0 => "just now".into(),
            ago => format!("{} ago", brief(ago)),
        },
        color: STONE,
        on: false,
    }
}

fn spent(view: &View, dish: &Dish, now: Timestamp) -> Vec<Spent> {
    let runs: Vec<&Run> = view.status.runs.iter().filter(|run| run.account == dish.account.name).collect();
    let machines = dish.account.units.as_ref().map_or(&[][..], |units| &units.machines);
    let mut all: Vec<Spent> = machines.iter().map(|machine| on(view, &runs, machine, now)).collect();
    all.extend(runs.iter().filter(|run| !view.live(run)).map(|run| past(view, run, now)));
    all
}

fn ghosts(view: &View, dish: &Dish) -> Vec<Note> {
    let (rate, _) = view.rate(&view.gpu).unwrap_or_default();
    let ghost = |(name, hours): (&str, f64)| Note {
        name: name.into(),
        kind: view.gpu.clone(),
        bar: Some(Bar { share: 100.0 * hours / 24.0, color: FAINT, alive: true, open: true }),
        text: format!("{:>6} units", few(rate * hours, false)),
        look: Look::Ghost,
    };
    let does = if dish.account.name == view.picked { "copy" } else { "pick, copy" };
    let ready = (dish.state != State::Cooked).then(|| Note::enter(does, "cook colab run train.py"));
    ready.into_iter().chain([("an hour", 1.0), ("a night", 8.0), ("a day", 24.0)].map(ghost)).collect()
}

fn few(units: f64, sure: bool) -> String {
    let about = if sure { "" } else { "~" };
    if units < 1.0 { format!("{about}{units:.2}") } else { format!("{about}{units:.1}") }
}

fn lab(view: &View, dish: &Dish) -> Vec<Note> {
    let spent: Vec<Spent> = spent(view, dish, Timestamp::now()).into_iter().take(ROWS).collect();
    if spent.is_empty() {
        return ghosts(view, dish);
    }
    let most = spent.iter().filter_map(|run| run.units).map(|(units, _)| units).fold(0.01, f64::max);
    let note = |run: Spent| {
        let units = run.units.map_or("-".into(), |(units, sure)| {
            if run.on { format!("{}{units:.2}", if sure { "" } else { "~" }) } else { few(units, sure) }
        });
        let time = run.minutes.map_or("-".into(), |long| if long == 0 { "<1m".into() } else { span(long) });
        let share = 100.0 * run.units.map_or(0.0, |(units, _)| units) / most;
        let text = format!("{units:>6} units {time:>6}  {}", run.says);
        let bar = Bar { share, color: run.color, alive: run.on, open: true };
        Note { name: run.name, kind: run.gpu, bar: Some(bar), text, look: Look::Plain }
    };
    spent.into_iter().map(note).collect()
}

fn week(view: &View) -> String {
    let now = Timestamp::now();
    let mut runs = 0;
    let mut units = 0.0;
    for run in view.status.runs.iter().filter(|run| minutes(run.start, now) < WEEK) {
        let end = if run.end.is_none() && view.live(run) { now } else { run.end.unwrap_or(run.seen) };
        runs += 1;
        units +=
            view.rate(&run.gpu).map_or(0.0, |(rate, _)| rate * end.duration_since(run.start).as_secs_f64() / 3600.0);
    }
    let units = if units < 10.0 { format!("{units:.1}") } else { format!("{units:.0}") };
    match runs {
        0 => "no runs in the last 7 days".into(),
        1 => format!("1 run in the last 7 days, about {units} units"),
        _ => format!("{runs} runs in the last 7 days, about {units} units"),
    }
}

pub fn heading(view: &View, dish: &Dish) -> String {
    let units = dish.account.units.as_ref().filter(|_| dish.account.signed_in);
    if let Some(units) = units {
        let gpu = GPUS.iter().find(|gpu| gpu.name == view.gpu).unwrap_or(&GPUS[0]);
        let (rate, sure) = view.rate(gpu.name).unwrap_or((gpu.rate, false));
        let lasts = span((units.left / rate * 60.0) as i64);
        let about = if sure { "" } else { "about " };
        return format!("{:.0} units last {about}{lasts} on a {}, {} GB", units.left, gpu.name, gpu.memory);
    }
    match &dish.plate {
        Some(plate) if dish.state != State::Cook || plate.empty_in.is_none() => String::new(),
        _ if dish.state == State::Out => String::new(),
        _ => dish.why.clone(),
    }
}

pub fn twin<'a>(view: &'a View, account: &Account, tool: Tool) -> Option<&'a Account> {
    let email = account.email.as_ref()?;
    let mut all = view.all.iter().map(|dish| &dish.account);
    all.find(|other| other.tool == tool && other.email.as_ref() == Some(email))
}

pub fn notes(view: &View, dish: &Dish) -> Vec<Note> {
    if dish.account.units.is_some() && dish.account.signed_in {
        return lab(view, dish);
    }
    let mut notes = Vec::new();
    match (dish.state, &dish.plate) {
        (State::Cook, Some(plate)) => {
            notes.extend(pace(plate));
            notes.extend(bank(dish));
        }
        (State::Cooked, _) => {
            notes.extend(bank(dish));
            notes.extend(instead(view, dish));
        }
        (State::Out, _) => {
            notes.push(Note::enter("sign in", "opens your browser, your other logins stay as they are"));
            notes.push(Note::say(" Delete  hide", "its folder stays"));
            notes.extend(instead(view, dish).filter(|_| dish.account.tool != Tool::Colab));
            return notes;
        }
        (State::Unread, _) => notes.push(Note::say("run", "cook doctor, it says what is wrong")),
        _ => {}
    }
    notes.extend(pools(view, dish));
    if let Some(units) = twin(view, &dish.account, Tool::Colab).and_then(|other| other.units.as_ref())
        && dish.account.tool == Tool::Agy
    {
        notes.push(Note::say("colab", format!("{:.0} units on the same login", units.left)));
    }
    notes
}

pub fn ahead(view: &View, tool: Tool) -> Vec<(i64, Color)> {
    let mut marks: Vec<(i64, Color)> = view
        .all
        .iter()
        .filter(|dish| dish.account.tool == tool && dish.account.signed_in)
        .filter_map(|dish| match (&dish.plate, &dish.account.units) {
            (Some(plate), _) => Some((
                plate.minutes,
                match plate.deadline {
                    Deadline::Everyone => STEEL,
                    _ if plate.hurry => CRIMSON,
                    _ if dish.waste() >= 1.0 => LIGHT,
                    _ => STONE,
                },
            )),
            (None, Some(units)) => units.lasts().map(|at| (at, AMBER)),
            _ => None,
        })
        .filter(|(at, _)| *at <= WEEK)
        .collect();
    marks.sort_by_key(|(at, color)| ([STONE, LIGHT, CRIMSON].iter().position(|known| known == color), *at));
    marks
}
