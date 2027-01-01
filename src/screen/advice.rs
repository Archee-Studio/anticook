use jiff::{SignedDuration, Timestamp};
use ratatui::style::Color;

use super::{
    View,
    shade::{AMBER, BONE, CRIMSON, FAINT, LIGHT, STEEL, STONE},
    within,
};
use crate::{
    burn::{Deadline, Dish, HURRY_WITHIN, Plate, State},
    quota::{Account, Machine, Tool, WEEK, date, local, minutes, span},
    runs::Run,
};

const ROWS: usize = 5;
pub const RUN: &str = "cook colab run train.py";
pub const QUARTER: i64 = 90;

#[derive(Debug, Clone)]
pub struct Order {
    pub open: Option<Account>,
    pub does: String,
    pub hot: String,
    pub why: String,
    pub color: Color,
    pub renews: bool,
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
    pub cells: Option<[String; 4]>,
    pub look: Kind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Plain,
    Ghost,
    Button,
}

impl Note {
    fn say(name: impl Into<String>, text: impl Into<String>) -> Self {
        Self { name: name.into(), kind: String::new(), bar: None, text: text.into(), cells: None, look: Kind::Plain }
    }

    fn enter(does: &str, text: &str) -> Self {
        Self { look: Kind::Button, ..Self::say(format!("Enter  {does}"), text) }
    }

    fn bar(name: impl Into<String>, share: f64, color: Color, text: String) -> Self {
        Self { bar: Some(Bar { share, color, alive: color == CRIMSON, open: false }), ..Self::say(name, text) }
    }
}

pub fn orders(view: &View) -> Vec<Order> {
    let say =
        |why: String| Order { open: None, does: String::new(), hot: String::new(), why, color: BONE, renews: false };
    let open = |dish: &Dish, hot: &str, why: String, color: Color| Order {
        open: Some(dish.account.clone()),
        does: format!("open {}", dish.name()),
        hot: hot.into(),
        why,
        color,
        renews: false,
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
            (None, Some(dish)) => {
                let machine = dish.account.units.as_ref().and_then(|units| units.machines.first());
                let doing = machine.and_then(|machine| Some((machine.name.as_ref()?, machine.doing.as_ref()?)));
                say(doing.map_or_else(
                    || format!("{}: {}", dish.name(), dish.why),
                    |(name, file)| format!("{name} runs {file} on {}", dish.name()),
                ))
            }
            _ => say(format!("your agents use {} on {}", view.picked, view.one())),
        };
        return vec![line];
    }
    let mut lines = Vec::new();
    let hot = || view.coders().filter(|dish| dish.hurry);
    if let Some(dish) = hot().find(|dish| !dish.pinned).or_else(|| hot().next()) {
        let plate = dish.plate.as_ref();
        let (lost, at) = (dish.waste(), span(plate.map_or(0, |plate| plate.minutes)));
        let why = match plate.map(|plate| plate.deadline) {
            Some(Deadline::Banked) => format!("then use its banked reset, within {at}"),
            _ => format!("before the reset in {at}"),
        };
        lines.push(open(dish, &format!("burn {lost:.0}%"), why, CRIMSON));
    }
    if let Some((dish, bank)) =
        view.coders().find_map(|dish| dish.bank.filter(|bank| bank.now).map(|bank| (dish, bank)))
    {
        let until = bank.minutes.map_or("any time".into(), |at| format!("within {}", span(at)));
        lines.push(open(dish, "use its banked reset", until, STEEL));
    }
    if let Some(dish) = view.renews().filter(|_| lines.len() < 2) {
        let left = dish.account.login_until.map_or(0, |at| minutes(view.status.at, at));
        let order = open(dish, "sign in again", format!("its login expires in {}", brief(left)), AMBER);
        lines.push(Order { does: format!("renew {}", dish.name()), renews: true, ..order });
    }
    if !lines.is_empty() {
        return lines;
    }
    let first = view.coders().min_by_key(|dish| {
        (dish.state, dish.plate.as_ref().filter(|plate| plate.state == State::Cooked).map(|plate| plate.minutes))
    });
    vec![match first {
        Some(dish) if dish.state == State::Cook => {
            let soon = |dish: &Dish| dish.plate.as_ref().is_some_and(|plate| plate.minutes <= HURRY_WITHIN);
            let some = view.coders().any(|dish| dish.state == State::Cook && dish.waste() >= 1.0 && soon(dish));
            let much = if some { "little" } else { "nothing" };
            open(dish, "", format!("no hurry, {much} goes to waste soon"), BONE)
        }
        Some(dish) if dish.state == State::Cooked => {
            let back = dish.plate.as_ref().map_or(0, |plate| plate.minutes);
            say(format!("{} is first, back in {}", dish.name(), span(back)))
        }
        Some(dish) if dish.state == State::Reading => say("asking every account for its quota".into()),
        Some(dish) if dish.state == State::Out => open(dish, "sign in", String::new(), AMBER),
        Some(dish) => say(format!("{}: {}", dish.name(), dish.why)),
        None => say("install and sign in to Claude Code, Codex or Antigravity".into()),
    }]
}

fn speed(pace: f64, daily: bool) -> String {
    let (much, each) = if daily { (pace * 1440.0, "a day") } else { (pace * 60.0, "an hour") };
    if much < 9.95 { format!("{much:.1}% {each}") } else { format!("{much:.0}% {each}") }
}

fn need(plate: &Plate) -> f64 {
    plate.left / plate.minutes.max(1) as f64
}

fn daily(plate: &Plate) -> bool {
    let gone = plate.minutes as f64 * plate.time / (100.0 - plate.time).max(1.0);
    plate.minutes >= 2 * 1440 && (plate.pace.is_none() || gone >= 1440.0)
}

fn verdict(plate: &Plate) -> (String, Color) {
    let Some(pace) = plate.pace else { return (String::new(), STONE) };
    let hot = if plate.hurry { CRIMSON } else { LIGHT };
    let times = need(plate) / pace.max(f64::MIN_POSITIVE);
    let go = |times: f64, way: &str| match times {
        100.0.. => format!("go {way}"),
        9.95.. => format!("go {times:.0}x {way}"),
        _ => format!("go {times:.1}x {way}"),
    };
    match times {
        1.1.. => (go(times, "faster"), hot),
        0.9.. => ("keep going".into(), STONE),
        _ => (go(1.0 / times.max(f64::MIN_POSITIVE), "slower"), AMBER),
    }
}

fn pace(plate: &Plate) -> [Note; 2] {
    let (need, pace, daily) = (need(plate), plate.pace.unwrap_or(0.0), daily(plate));
    let most = need.max(pace).max(f64::MIN_POSITIVE);
    let mine = plate.pace.map_or(String::new(), |pace| speed(pace, daily));
    let hot = if plate.hurry { CRIMSON } else { LIGHT };
    [
        Note::bar("you use", 100.0 * pace / most, STONE, mine),
        Note::bar("you can use", 100.0 * need / most, hot, speed(need, daily)),
    ]
}

fn pools(view: &View, dish: &Dish) -> Vec<Note> {
    let shown = dish.plate.as_ref().map(|plate| plate.pool.as_str());
    let mut notes = Vec::new();
    for pool in &dish.account.quota.pools {
        for window in pool.windows.iter().filter(|window| window.resets_at > view.status.at) {
            let (long, mine) = (window.minutes >= WEEK, shown == Some(pool.name.as_str()));
            let name = match (pool.name.as_str(), long) {
                (_, true) if mine => continue,
                ("all", true) => "week".into(),
                ("all", false) => "5 hours".into(),
                (name, true) => name.to_owned(),
                (name, false) => format!("{name} 5 hours"),
            };
            let text = format!("{:.0}% left, resets {}", window.left(), local(window.resets_at));
            notes.push(Note::bar(name, window.used, FAINT, text));
        }
    }
    notes
}

fn bank(dish: &Dish) -> Option<Note> {
    let bank = dish.bank?;
    let ends = bank.minutes.map_or(String::new(), |at| format!(", gone in {}", span(at)));
    let does = match dish.state {
        _ if bank.now => "use one now",
        _ if bank.free => "keep it, a free reset comes first",
        State::Cooked => "keep it, the 5 hours end first",
        _ => "keep it until this is empty",
    };
    let count = format!("{} reset{}", bank.count, if bank.count == 1 { "" } else { "s" });
    Some(Note::say("bank", format!("{count}{ends}: {does}")))
}

fn instead(view: &View, dish: &Dish) -> Option<Note> {
    let others = || view.coders().filter(|other| other.state == State::Cook);
    let best = others().find(|other| other.account.tool == dish.account.tool).or_else(|| others().next())?;
    Some(Note::say("use instead", format!("{}, {}", best.name(), best.why)))
}

pub fn brief(minutes: i64) -> String {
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
    day: String,
    says: String,
    color: Color,
    on: bool,
}

fn hours(from: Timestamp, to: Timestamp) -> f64 {
    to.duration_since(from).as_secs_f64().max(0.0) / 3600.0
}

fn on(view: &View, runs: &[&Run], machine: &Machine) -> Spent {
    let run = runs.iter().find(|run| run.end.is_none() && Some(&run.name) == machine.name.as_ref());
    let long = run.map(|run| 60.0 * hours(run.start, view.now));
    let quiet = run.map_or(String::new(), |run| format!(" {}", brief(minutes(run.seen, view.now))));
    Spent {
        name: machine.name.clone().unwrap_or("elsewhere".into()),
        gpu: machine.kind.clone(),
        units: view.rate(&machine.kind).zip(long).map(|((rate, sure), long)| (rate * long / 60.0, sure)),
        minutes: long.map(|long| long as i64),
        day: "now".into(),
        says: match &machine.doing {
            Some(_) if machine.idle() => format!("idle{quiet}"),
            Some(file) => file.clone(),
            None => "on".into(),
        },
        color: if machine.idle() { CRIMSON } else { AMBER },
        on: true,
    }
}

fn past(view: &View, run: &Run) -> Spent {
    let end = run.end.unwrap_or(run.seen);
    let long = 60.0 * hours(run.start, end);
    Spent {
        name: run.name.clone(),
        gpu: run.gpu.clone(),
        units: view.rate(&run.gpu).map(|(rate, sure)| (rate * long / 60.0, sure)),
        minutes: Some(long as i64),
        day: date(run.start, "%-d %b"),
        says: if run.failed { "failed".into() } else { date(run.start, "%a") },
        color: STONE,
        on: false,
    }
}

fn runs<'a>(view: &'a View, dish: &Dish) -> impl Iterator<Item = &'a Run> {
    view.status.runs.iter().filter(|run| run.account == dish.account.name)
}

fn spent(view: &View, dish: &Dish) -> Vec<Spent> {
    let runs: Vec<&Run> = runs(view, dish).collect();
    let machines = dish.account.units.as_ref().map_or(&[][..], |units| &units.machines);
    let now = machines.iter().map(|machine| on(view, &runs, machine));
    now.chain(runs.iter().filter(|run| !view.live(run)).map(|run| past(view, run))).take(ROWS).collect()
}

fn ghosts(view: &View, dish: &Dish) -> Vec<Note> {
    let (rate, _) = view.rate(&view.gpu).unwrap_or_default();
    let ghost = |(name, hours): (&str, f64)| Note {
        name: name.into(),
        kind: view.gpu.clone(),
        bar: Some(Bar { share: 100.0 * hours / 24.0, color: FAINT, alive: true, open: true }),
        text: String::new(),
        cells: Some([few(rate * hours, false), String::new(), String::new(), String::new()]),
        look: Kind::Ghost,
    };
    let ready = if dish.account.name == view.picked { Note::enter("copy", RUN) } else { Note::enter("pick", "") };
    let ready = (dish.state != State::Cooked).then_some(ready);
    ready.into_iter().chain([("an hour", 1.0), ("a night", 8.0), ("a day", 24.0)].map(ghost)).collect()
}

fn few(units: f64, sure: bool) -> String {
    let about = if sure { "" } else { "~" };
    if units < 1.0 { format!("{about}{units:.2}") } else { format!("{about}{units:.1}") }
}

fn lab(view: &View, dish: &Dish) -> Vec<Note> {
    let spent = spent(view, dish);
    if spent.is_empty() {
        return ghosts(view, dish);
    }
    let note = |run: Spent| {
        let units = run.units.map_or("-".into(), |(units, sure)| {
            if run.on { format!("{}{units:.2}", if sure { "" } else { "~" }) } else { few(units, sure) }
        });
        let time = run.minutes.map_or("-".into(), |long| if long == 0 { "<1m".into() } else { span(long) });
        let share = (100.0 * run.minutes.unwrap_or(0) as f64 / 1440.0).clamp(0.0, 100.0);
        let cells = Some([units, time, run.day, run.says]);
        let bar = Bar { share, color: run.color, alive: run.on, open: true };
        Note { name: run.name, kind: run.gpu, bar: Some(bar), text: String::new(), cells, look: Kind::Plain }
    };
    spent.into_iter().map(note).collect()
}

fn cost(view: &View, run: &Run) -> f64 {
    let end = if view.live(run) { view.now } else { run.end.unwrap_or(run.seen) };
    view.rate(&run.gpu).map_or(0.0, |(rate, _)| rate * hours(run.start, end))
}

pub fn days(view: &View, dish: &Dish, cells: usize) -> Vec<f64> {
    let mut all = vec![0.0; cells];
    for run in runs(view, dish) {
        let ago = minutes(run.start, view.now) as usize * cells / (QUARTER * 1440) as usize;
        if let Some(cell) = cells.checked_sub(ago + 1).and_then(|at| all.get_mut(at)) {
            *cell += cost(view, run).max(0.01);
        }
    }
    all
}

pub fn quarter(view: &View, dish: &Dish) -> Option<(String, String)> {
    let (known, other): (Vec<_>, Vec<_>) = runs(view, dish).partition(|run| view.rate(&run.gpu).is_some());
    let units: f64 = known.iter().map(|run| cost(view, run)).sum();
    let sum = if units < 10.0 { format!("{units:.1}") } else { format!("{units:.0}") };
    let many = |count: usize| if count == 1 { "1 run".into() } else { format!("{count} runs") };
    match (known.len(), other.len()) {
        (0, 0) => None,
        (0, 1) => Some(("-".into(), "1 run in 90 days, its units are not known".into())),
        (0, other) => Some(("-".into(), format!("{other} runs in 90 days, their units are not known"))),
        (known, 0) => Some((sum, format!("units of {} in 90 days", many(known)))),
        (known, other) => Some((sum, format!("units of {} in 90 days, not known for {other} more", many(known)))),
    }
}

pub fn plan(view: &View, account: &Account) -> Option<String> {
    account.plan.clone().or_else(|| twin(view, account, Tool::Agy)?.plan.clone())
}

pub fn heading(dish: &Dish) -> (&'static str, String, Color) {
    if dish.account.units.is_some() && dish.account.signed_in {
        return ("USAGE", String::new(), BONE);
    }
    match (dish.state, &dish.plate) {
        (State::Cook, Some(plate)) => {
            let (text, color) = verdict(plate);
            ("PACE", text, color)
        }
        (State::Out, _) => ("SIGNED OUT", String::new(), BONE),
        (_, Some(_)) => ("LIMITS", String::new(), BONE),
        _ => ("LIMITS", dish.why.clone(), BONE),
    }
}

fn twin<'a>(view: &'a View, account: &Account, tool: Tool) -> Option<&'a Account> {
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
    notes
}

fn under(dish: &Dish, tab: Option<Tool>) -> bool {
    dish.account.signed_in && within(tab, dish.account.tool)
}

pub fn week(view: &View, tab: Option<Tool>, from: i64, to: i64) -> String {
    let after = |minutes: i64| view.status.at + SignedDuration::from_mins(minutes);
    let day = |at: Timestamp| date(at, "%a %-d %b");
    let name = |dish: &Dish| if tab.is_none() { dish.name() } else { dish.account.name.clone() };
    let ends = |dish: &Dish| match (&dish.plate, &dish.account.units) {
        (Some(plate), _) => (from..to).contains(&plate.minutes).then_some(plate.ends),
        (None, units) => units.as_ref()?.lasts().filter(|at| (from..to).contains(at)).map(after),
    };
    let mut resets: Vec<_> =
        view.all.iter().filter(|dish| under(dish, tab)).filter_map(|dish| Some((ends(dish)?, name(dish)))).collect();
    resets.sort();
    let mut days: Vec<(String, Vec<String>)> = Vec::new();
    for (at, name) in resets {
        match days.last_mut().filter(|(last, _)| *last == day(at)) {
            Some((_, names)) => names.push(name),
            None => days.push((day(at), vec![name])),
        }
    }
    if days.is_empty() {
        return day(after((from + to) / 2));
    }
    let does = |many: bool| match (tab == Some(Tool::Colab), many) {
        (true, true) => "run dry",
        (true, false) => "runs dry",
        (false, true) => "start fresh",
        (false, false) => "starts fresh",
    };
    let says = days.iter().map(|(day, names)| format!("{day}, {} {}", names.join(" and "), does(names.len() > 1)));
    says.collect::<Vec<_>>().join("; ")
}

pub fn ahead(view: &View, tab: Option<Tool>) -> Vec<(i64, Color)> {
    let mut marks: Vec<(i64, Color)> = view
        .all
        .iter()
        .filter(|dish| under(dish, tab))
        .filter_map(|dish| match (&dish.plate, &dish.account.units) {
            (Some(plate), _) => Some((
                plate.minutes,
                match plate.deadline {
                    _ if plate.hurry && tab.is_none() => CRIMSON,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn view(scene: &str) -> View {
        View::demo_at(scene, Timestamp::constant(1_798_722_000, 0)).unwrap_or_else(|err| unreachable!("{err}"))
    }

    fn only(view: &mut View, names: &[&str]) {
        view.status.accounts.retain(|account| names.contains(&account.title().as_str()));
        view.all = crate::burn::rank(&view.status);
    }

    #[test]
    fn a_limit_that_is_over_is_not_listed() {
        let mut view = view("rush");
        only(&mut view, &["claude work"]);
        let five = |view: &View| notes(view, &view.all[0]).iter().any(|note| note.name == "5 hours");
        assert!(five(&view));
        for window in &mut view.status.accounts[0].quota.pools[0].windows {
            if window.minutes < WEEK {
                window.resets_at = view.status.at - SignedDuration::from_mins(1);
            }
        }
        view.all = crate::burn::rank(&view.status);
        assert!(!five(&view));
    }

    #[test]
    fn the_week_names_the_day_of_the_reset() {
        let mut view = view("rush");
        only(&mut view, &["claude client", "claude side"]);
        let day = |hours: i64| date(view.status.at + SignedDuration::from_hours(hours), "%a %-d %b");
        let said = week(&view, None, 0, 22 * 60);
        assert_eq!(said, format!("{}, claude client starts fresh", day(21)));
        let said = week(&view, None, 0, 40 * 60);
        assert_eq!(said, format!("{}, claude client starts fresh; {}, claude side starts fresh", day(21), day(38)));
        assert_eq!(week(&view, None, -600, 600), day(0));
    }

    #[test]
    fn the_inbox_speaks_of_an_empty_account_only_when_all_are() {
        let mut shut = view("closed");
        assert_eq!(orders(&shut)[0].why, "claude side is first, back in 1h 12m");
        shut.all.reverse();
        assert_eq!(orders(&shut)[0].why, "claude side is first, back in 1h 12m");
        let mut open = view("morning");
        open.all.insert(0, shut.all.remove(0));
        assert_eq!(orders(&open)[0].does, "open claude main");
    }

    #[test]
    fn the_inbox_never_denies_the_waste_a_row_shows() {
        let mut view = view("rush");
        only(&mut view, &["claude client"]);
        view.status.accounts[0].quota.pools[0].windows[0].used = 70.0;
        view.all = crate::burn::rank(&view.status);
        let dish = &view.all[0];
        assert!(!dish.hurry && dish.waste() > 15.0, "{}", dish.waste());
        assert_eq!(orders(&view)[0].why, "no hurry, little goes to waste soon");
        view.status.accounts[0].quota.pools[0].windows[0].used = 90.0;
        view.all = crate::burn::rank(&view.status);
        assert_eq!(orders(&view)[0].why, "no hurry, nothing goes to waste soon");
    }

    fn ran(name: &str, gpu: &str, from: i64, to: i64) -> Run {
        let at = |minutes: i64| Timestamp::constant(1_798_722_000, 0) + SignedDuration::from_mins(minutes);
        let (start, seen) = (at(from), at(to));
        Run { account: "home".into(), name: name.into(), gpu: gpu.into(), start, seen, end: Some(seen), failed: false }
    }

    fn home(view: &View) -> &Dish {
        view.labs().find(|dish| dish.account.name == "home").unwrap_or_else(|| unreachable!())
    }

    #[test]
    fn a_clock_that_went_back_takes_no_units_away() {
        let mut view = view("rush");
        view.status.runs = vec![ran("back", "T4", -60, -120), ran("fine", "T4", -120, -60)];
        assert_eq!(quarter(&view, home(&view)).map(|(sum, _)| sum), Some("1.2".into()));
        let cells = notes(&view, home(&view))[0].cells.clone().unwrap_or_default();
        assert_eq!((cells[0].as_str(), cells[1].as_str()), ("~0.00", "<1m"));
    }

    #[test]
    fn a_run_costs_until_now_only_while_its_machine_is_on() {
        let mut view = view("rush");
        let lab = |view: &View| {
            let dish = view.labs().find(|dish| dish.account.name == "lab").and_then(|dish| quarter(view, dish));
            dish.map(|(sum, _)| sum)
        };
        view.status.runs = vec![Run { account: "lab".into(), end: None, ..ran("cook", "T4", -120, -60) }];
        assert_eq!(lab(&view), Some("2.4".into()));
        view.status.runs[0].name = "other".into();
        assert_eq!(lab(&view), Some("1.2".into()));
    }

    #[test]
    fn a_sum_leaves_out_what_it_cannot_know_and_says_so() {
        let mut view = view("rush");
        view.status.runs = vec![ran("one", "V6E1", -120, -60)];
        assert_eq!(quarter(&view, home(&view)), Some(("-".into(), "1 run in 90 days, its units are not known".into())));
        view.status.runs.push(ran("two", "T4", -120, -60));
        let said = "units of 1 run in 90 days, not known for 1 more";
        assert_eq!(quarter(&view, home(&view)), Some(("1.2".into(), said.into())));
    }

    #[test]
    fn a_kept_reset_waits_for_what_really_comes_first() {
        let mut view = view("last-call");
        only(&mut view, &["claude work"]);
        let mut says = |used: f64, five: f64, ends: i64| {
            let at = view.status.at;
            let quota = &mut view.status.accounts[0].quota;
            quota.banked[0].expires_at = Some(at + SignedDuration::from_hours(9 * 24));
            for window in &mut quota.pools[0].windows {
                window.used = if window.minutes < WEEK { five } else { used };
                if window.minutes >= WEEK {
                    window.resets_at = at + SignedDuration::from_hours(ends);
                }
            }
            view.all = crate::burn::rank(&view.status);
            bank(&view.all[0]).map(|note| note.text).unwrap_or_default()
        };
        assert_eq!(says(50.0, 100.0, 72), "1 reset, gone in 9d 0h: keep it, the 5 hours end first");
        assert_eq!(says(100.0, 0.0, 20), "1 reset, gone in 9d 0h: keep it, a free reset comes first");
        assert_eq!(says(97.0, 0.0, 20), "1 reset, gone in 9d 0h: keep it, a free reset comes first");
        assert_eq!(says(50.0, 0.0, 72), "1 reset, gone in 9d 0h: keep it until this is empty");
        assert_eq!(says(100.0, 0.0, 72), "1 reset, gone in 9d 0h: use one now");
    }

    #[test]
    fn the_verdict_is_faster_slower_or_keep_going() {
        let rows =
            crate::burn::rank(&crate::mock::load("rush", Timestamp::now()).unwrap_or_else(|err| unreachable!("{err}")));
        let mut plate = rows.into_iter().find_map(|dish| dish.plate).unwrap_or_else(|| unreachable!());
        (plate.left, plate.minutes) = (50.0, 100);
        let mut say = |pace: f64| {
            plate.pace = Some(pace);
            verdict(&plate).0
        };
        assert_eq!(
            [0.44, 0.46, 0.55, 0.56].map(&mut say),
            ["go 1.1x faster", "keep going", "keep going", "go 1.1x slower"]
        );
        assert_eq!(
            [0.1, 0.5, 5.0, 0.01, 0.0].map(&mut say),
            ["go 5.0x faster", "keep going", "go 10x slower", "go 50x faster", "go faster"]
        );
    }
}
