use jiff::Timestamp;

use crate::quota::{Account, Banked, News, Pool, Status, Tool, Units, minutes, span};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    On,
    Cook,
    Cooked,
    Reading,
    Unread,
    Out,
}

impl State {
    pub fn text(self) -> &'static str {
        match self {
            State::On => "ON",
            State::Cook => "COOK",
            State::Cooked => "COOKED",
            State::Reading => "reading",
            State::Unread => "no data",
            State::Out => "sign in",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Deadline {
    Own,
    Everyone,
    Banked,
}

#[derive(Debug, Clone)]
pub struct Plate {
    pub used: f64,
    pub left: f64,
    pub time: f64,
    pub waste: Option<f64>,
    pub minutes: i64,
    pub deadline: Deadline,
    pub state: State,
    pub hurry: bool,
    pub score: f64,
    pub empty_in: Option<i64>,
    pub pace: Option<f64>,
    pub pool: String,
}

#[derive(Debug, Clone)]
pub struct Dish {
    pub account: Account,
    pub plate: Option<Plate>,
    pub spare: bool,
    pub state: State,
    pub hurry: bool,
    pub pinned: bool,
    pub bank: Option<Bank>,
    pub why: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bank {
    pub count: usize,
    pub minutes: Option<i64>,
    pub now: bool,
}

impl Dish {
    pub fn name(&self) -> String {
        self.account.title()
    }

    pub fn waste(&self) -> f64 {
        self.plate.as_ref().and_then(|plate| plate.waste).unwrap_or(0.0)
    }

    fn score(&self) -> f64 {
        let units = self.account.units.as_ref().map_or(0.0, |units| units.left);
        self.plate.as_ref().map_or(units, |plate| plate.score)
    }

    fn back(&self) -> i64 {
        self.plate.as_ref().map_or(i64::MAX, |plate| plate.minutes)
    }
}

const NOISE: f64 = 0.05;
const HURRY_WASTE: f64 = 25.0;
const HURRY_WITHIN: i64 = 48 * 60;
const BANK_WITHIN: i64 = 24 * 60;

fn near(minutes: i64) -> f64 {
    24.0 / (24.0 + minutes as f64 / 60.0)
}

fn everyone(news: &News, account: &Account, now: Timestamp) -> Option<i64> {
    let ahead = news.resets.iter().filter(|reset| reset.tool == account.tool && reset.at > now);
    ahead.map(|reset| minutes(now, reset.at)).min()
}

fn held(account: &Account, now: Timestamp) -> impl Iterator<Item = &Banked> {
    account.quota.banked.iter().filter(move |bank| bank.expires_at.is_none_or(|at| at > now))
}

fn plate(news: &News, account: &Account, pool: &Pool, now: Timestamp) -> Option<Plate> {
    let week = pool.long()?;
    let own = minutes(now, week.resets_at);
    if own == 0 {
        return None;
    }
    let gone = (week.minutes - own).max(0) as f64;
    let public = everyone(news, account, now);
    let banked = held(account, now).filter_map(|bank| bank.expires_at).map(|at| minutes(now, at)).min();
    let left = week.left();
    let short = pool.short();
    let empty = left <= 1.0;
    let state = if empty || short.is_some_and(|five| five.used >= 99.0) { State::Cooked } else { State::Cook };
    let (until, deadline) = [
        Some((own, Deadline::Own)),
        public.map(|at| (at, Deadline::Everyone)),
        banked.filter(|_| !empty).map(|at| (at, Deadline::Banked)),
    ]
    .into_iter()
    .flatten()
    .min_by_key(|(at, _)| *at)?;
    let known = gone >= week.minutes as f64 * NOISE;
    let pace = if known { week.used / gone } else { 0.0 };
    let waste = known.then(|| (left - pace * until as f64).max(0.0));
    let empty_in = (known && pace > 0.0).then_some((left / pace) as i64).filter(|at| *at < until);
    let hurry = state == State::Cook && until <= HURRY_WITHIN && waste.unwrap_or(left) >= HURRY_WASTE;
    let waste = waste.or(hurry.then_some(left));
    let luck = news.odds.iter().find(|odds| odds.tool == account.tool).map_or(0.0, |odds| odds.day.clamp(0.0, 1.0));
    let back = match short {
        Some(five) if state == State::Cooked && !empty => minutes(now, five.resets_at).min(until),
        _ => until,
    };
    Some(Plate {
        used: week.used,
        left,
        time: 100.0 * gone / (gone + until.max(1) as f64),
        waste,
        minutes: back,
        deadline,
        state,
        hurry,
        score: waste.unwrap_or(left / 2.0) * near(until) * (1.0 + 0.2 * luck),
        empty_in,
        pace: known.then_some(pace),
        pool: pool.name.clone(),
    })
}

fn bank(news: &News, account: &Account, plate: Option<&Plate>, now: Timestamp) -> Option<Bank> {
    let count = held(account, now).count();
    let left = held(account, now).filter_map(|bank| bank.expires_at).map(|at| minutes(now, at)).min();
    let free = everyone(news, account, now).into_iter().chain(plate.map(|plate| plate.minutes)).min();
    let free_first = free.is_some_and(|free| left.is_none_or(|left| free < left) && free <= BANK_WITHIN);
    let empty = plate.is_some_and(|plate| plate.left <= 5.0);
    let last_call = left.is_some_and(|left| left <= 6 * 60);
    (count > 0).then_some(Bank { count, minutes: left, now: !free_first && (empty || last_call) })
}

fn lab(units: &Units) -> State {
    match units {
        Units { on: 1.., .. } => State::On,
        Units { left, .. } if *left < 1.0 => State::Cooked,
        _ => State::Cook,
    }
}

fn why(account: &Account, state: State, plate: Option<&Plate>) -> String {
    if let Some(units) = account.units.as_ref().filter(|_| account.signed_in) {
        let ends =
            units.lasts().map_or("free".into(), |at| format!("{:.1} units an hour, empty in {}", units.rate, span(at)));
        return match state {
            State::On => format!("{} on, {ends}", units.kinds()),
            State::Cooked => "no units left".into(),
            _ => format!("{:.0} units, nothing is on", units.left),
        };
    }
    let Some(plate) = plate.filter(|_| account.signed_in) else {
        return match state {
            State::Out => "signed out".into(),
            State::Reading => "asking for its quota".into(),
            _ => account.trouble.clone().unwrap_or_else(|| "no number yet".into()),
        };
    };
    let at = span(plate.minutes);
    if state == State::Cooked {
        return format!("empty, back in {at}");
    }
    let lost = plate.waste.unwrap_or(plate.left);
    match (plate.deadline, plate.waste, plate.empty_in) {
        (Deadline::Everyone, ..) if plate.hurry => format!("burn {lost:.0}% before the reset in {at}"),
        (Deadline::Banked, ..) if plate.hurry => format!("burn {lost:.0}%, then use the banked reset by {at}"),
        (_, _, Some(empty)) => format!("runs out in {}, resets in {at}", span(empty)),
        (_, None, _) => format!("new week, resets in {at}"),
        (_, Some(waste), _) if waste >= 1.0 => format!("{waste:.0}% goes to waste in {at}"),
        _ => format!("on pace, resets in {at}"),
    }
}

pub fn rank(status: &Status) -> Vec<Dish> {
    let mut dishes: Vec<Dish> = status
        .accounts
        .iter()
        .filter(|account| account.signed_in || !account.hidden)
        .map(|account| {
            let whole = account.quota.pools.iter().filter(|pool| pool.part_of.is_none());
            let mut plates: Vec<Plate> =
                whole.filter_map(|pool| plate(&status.news, account, pool, status.at)).collect();
            let cooks = |plate: &Plate| plate.state == State::Cook;
            let at = plates.iter().position(cooks).unwrap_or(0);
            let plate = (!plates.is_empty()).then(|| plates.swap_remove(at));
            let state = match &plate {
                _ if !account.signed_in && !account.reading => State::Out,
                None if account.units.is_some() => account.units.as_ref().map_or(State::Unread, lab),
                None if account.reading => State::Reading,
                None => State::Unread,
                Some(plate) => plate.state,
            };
            Dish {
                why: why(account, state, plate.as_ref()),
                hurry: state == State::Cook && plate.as_ref().is_some_and(|plate| plate.hurry),
                pinned: account.last && state == State::Cook,
                bank: bank(&status.news, account, plate.as_ref(), status.at),
                account: account.clone(),
                spare: at > 0,
                plate,
                state,
            }
        })
        .collect();
    dishes.sort_by(|a, b| {
        let class = |dish: &Dish| (dish.account.tool == Tool::Colab, !dish.pinned, dish.state, !dish.hurry);
        class(a).cmp(&class(b)).then_with(|| match a.state {
            State::Cooked => {
                let now = |dish: &Dish| !dish.bank.is_some_and(|bank| bank.now);
                (now(a), a.back()).cmp(&(now(b), b.back()))
            }
            _ => b.score().total_cmp(&a.score()),
        })
    });
    dishes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::{SCENES, load};

    fn dishes(scene: &str) -> Vec<Dish> {
        rank(&load(scene, Timestamp::now()).unwrap_or_else(|err| unreachable!("{err}")))
    }

    fn find(scene: &str, name: &str) -> Dish {
        dishes(scene).into_iter().find(|dish| dish.name() == name).unwrap_or_else(|| unreachable!("{name}"))
    }

    #[test]
    fn every_scene_reads() {
        for (name, _) in SCENES {
            assert!(!dishes(name).is_empty(), "{name}");
        }
    }

    #[test]
    fn the_last_account_comes_first_and_the_most_wasted_next() {
        let rows = dishes("rush");
        assert_eq!(rows[0].name(), "claude work");
        assert_eq!((rows[1].name(), rows[1].hurry), ("codex lab".into(), true));
        let mut agents = rows.iter().filter(|row| row.account.tool != Tool::Colab);
        assert_eq!(agents.next_back().map(|row| row.state), Some(State::Out));
        let labs = rows[rows.len() - 3..].iter().map(|row| (row.account.tool, row.state)).collect::<Vec<_>>();
        assert_eq!(labs, [State::On, State::Cook, State::Cooked].map(|state| (Tool::Colab, state)));
    }

    #[test]
    fn a_used_up_last_account_is_not_pinned() {
        assert!(dishes("closed").iter().all(|dish| dish.state == State::Cooked && !dish.pinned));
    }

    #[test]
    fn a_banked_reset_never_changes_the_state() {
        assert_eq!(find("rush", "codex main").state, State::Cook);
        let night = find("rush", "claude night");
        assert_eq!((night.state, night.bank.map(|bank| (bank.count, bank.now))), (State::Cooked, Some((2, true))));
    }

    #[test]
    fn a_free_reset_comes_before_a_banked_one() {
        let lab = find("last-call", "codex lab");
        assert_eq!((lab.state, lab.bank.map(|bank| bank.now)), (State::Cooked, Some(false)));
    }

    #[test]
    fn other_models_step_in_when_gemini_is_out() {
        let home = find("rush", "agy home");
        assert_eq!((home.state, home.spare), (State::Cook, true));
        assert!(home.spare && home.plate.is_some());
        assert!(!find("rush", "agy studio").spare);
        assert!(!find("closed", "agy home").spare);
    }

    #[test]
    fn a_reset_that_has_passed_counts_for_nothing() {
        let mut status = load("rush", Timestamp::now()).unwrap_or_else(|err| unreachable!("{err}"));
        let past = status.at - jiff::SignedDuration::from_mins(1);
        for reset in &mut status.news.resets {
            reset.at = past;
        }
        for bank in status.accounts.iter_mut().flat_map(|account| &mut account.quota.banked) {
            bank.expires_at = Some(past);
        }
        let rows = rank(&status);
        assert!(rows.iter().all(|dish| dish.bank.is_none()));
        assert!(rows.iter().filter_map(|dish| dish.plate.as_ref()).all(|plate| plate.deadline == Deadline::Own));
    }

    #[test]
    fn a_new_week_has_no_waste_number() {
        assert!(dishes("morning").iter().filter_map(|dish| dish.plate.as_ref()).all(|plate| plate.waste.is_none()));
    }

    #[test]
    fn an_unread_number_stays_unknown() {
        assert_eq!(find("smoke", "claude side").state, State::Unread);
        assert_eq!(find("smoke", "codex side").state, State::Out);
    }
}
