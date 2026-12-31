use ratatui::style::Color;

use super::{
    View,
    shade::{AMBER, BONE, CRIMSON, LIGHT, STEEL, STONE},
};
use crate::{
    burn::{Deadline, Dish, Plate, State},
    quota::{Account, GPUS, Gpu, Tool, Units, WEEK, local, minutes, span},
};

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
}

#[derive(Debug, Clone)]
pub struct Note {
    pub name: String,
    pub bar: Option<Bar>,
    pub text: String,
    pub gpu: Option<(usize, bool)>,
}

impl Note {
    fn say(name: impl Into<String>, text: impl Into<String>) -> Self {
        Self { name: name.into(), bar: None, text: text.into(), gpu: None }
    }

    fn bar(name: impl Into<String>, share: f64, color: Color, text: String) -> Self {
        Self { name: name.into(), bar: Some(Bar { share, color, alive: color == CRIMSON }), text, gpu: None }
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
        let on = view.labs().filter(|dish| dish.state == State::On);
        let lines: Vec<_> = on.take(2).map(|dish| say(format!("{}: {}", dish.name(), dish.why))).collect();
        let none = || vec![say(format!("cook colab run train.py gives your agents a {} on {}", view.gpu, view.picked))];
        return if lines.is_empty() { none() } else { lines };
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

fn lab(view: &View, units: &Units) -> Vec<Note> {
    let rate = |gpu: &Gpu| view.rates.get(gpu.name).copied().unwrap_or(gpu.rate);
    let most = GPUS.iter().map(|gpu| 1.0 / rate(gpu)).fold(0.0, f64::max);
    let note = |(at, gpu): (usize, &Gpu)| {
        let (each, picked) = (rate(gpu), gpu.name == view.gpu);
        let lasts = span((units.left / each * 60.0) as i64);
        let about = if view.rates.contains_key(gpu.name) { "" } else { "~" };
        let share = if units.left < 1.0 { 0.0 } else { 100.0 / each / most };
        let text = format!("{} GB  {lasts:>7}  {:>5}/h", gpu.memory, format!("{about}{each:.1}"));
        let color = if picked { AMBER } else { STONE };
        Note { gpu: Some((at, picked)), ..Note::bar(gpu.name, share, color, text) }
    };
    GPUS.iter().enumerate().map(note).collect()
}

pub fn heading(dish: &Dish) -> String {
    let units = dish.account.units.as_ref().filter(|_| dish.account.signed_in);
    match (units, &dish.plate) {
        (Some(units), _) if dish.state == State::On => {
            let named = units.machines.first().and_then(|machine| machine.name.as_ref());
            let named = named.map_or(String::new(), |name| format!(", named {name}"));
            format!("{} on{named}; Delete stops it", units.kinds())
        }
        (Some(units), _) if units.left >= 1.0 => format!("{:.0} units last this long on a", units.left),
        (Some(_), _) => "no units left".into(),
        (None, Some(plate)) if dish.state != State::Cook || plate.empty_in.is_none() => String::new(),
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
    if let Some(units) = dish.account.units.as_ref().filter(|_| dish.account.signed_in) {
        return lab(view, units);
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
            notes.push(Note::say("Enter", "signs in, your other logins stay as they are"));
            notes.push(Note::say("Delete", "hides it, its folder stays"));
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
