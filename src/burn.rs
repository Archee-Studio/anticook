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
    pub ends: Timestamp,
    pub minutes: i64,
    pub fresh: i64,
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
    pub free: bool,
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
pub const HURRY_WITHIN: i64 = 48 * 60;
const BANK_WITHIN: i64 = 24 * 60;

fn near(minutes: i64) -> f64 {
    24.0 / (24.0 + minutes as f64 / 60.0)
}

fn everyone(news: &News, account: &Account, now: Timestamp) -> Option<Timestamp> {
    news.resets.iter().filter(|reset| reset.tool == account.tool && reset.at > now).map(|reset| reset.at).min()
}

fn held(account: &Account, now: Timestamp) -> impl Iterator<Item = &Banked> {
    account.quota.banked.iter().filter(move |bank| bank.expires_at.is_none_or(|at| at > now))
}

fn plate(news: &News, account: &Account, pool: &Pool, now: Timestamp) -> Option<Plate> {
    let week = pool.long().filter(|week| week.resets_at > now)?;
    let own = week.resets_at;
    let gone = (week.minutes - minutes(now, own)).max(0) as f64;
    let public = everyone(news, account, now);
    let banked = held(account, now).filter_map(|bank| bank.expires_at).min();
    let left = week.left();
    let short = pool.short().filter(|five| five.resets_at > now);
    let empty = left <= 1.0;
    let five = short.filter(|five| five.used >= 99.0).map(|five| five.resets_at);
    let blocked = five.max(empty.then_some(own));
    let state = if blocked.is_some() { State::Cooked } else { State::Cook };
    let (first, deadline) = [
        Some((own, Deadline::Own)),
        public.map(|at| (at, Deadline::Everyone)),
        banked.filter(|_| !empty).map(|at| (at, Deadline::Banked)),
    ]
    .into_iter()
    .flatten()
    .min_by_key(|(at, _)| *at)?;
    let until = minutes(now, first);
    let known = gone >= week.minutes as f64 * NOISE;
    let pace = if known { week.used / gone } else { 0.0 };
    let waste = known.then(|| (left - pace * until as f64).max(0.0));
    let empty_in = (known && pace > 0.0).then_some((left / pace) as i64).filter(|at| *at < until);
    let waste = waste.or((until <= HURRY_WITHIN).then_some(left));
    let hurry = state == State::Cook && until <= HURRY_WITHIN && waste.unwrap_or(left) >= HURRY_WASTE;
    let luck = news.odds.iter().find(|odds| odds.tool == account.tool).map_or(0.0, |odds| odds.day.clamp(0.0, 1.0));
    let (ends, deadline) = match (blocked, public) {
        (Some(own), Some(public)) if public < own => (public, Deadline::Everyone),
        (Some(own), _) => (own, Deadline::Own),
        (None, _) => (first, deadline),
    };
    Some(Plate {
        used: week.used,
        left,
        time: 100.0 * gone / (gone + until.max(1) as f64),
        waste,
        ends,
        minutes: minutes(now, ends),
        fresh: minutes(now, public.map_or(own, |public| public.min(own))),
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
    let free = plate.map(|plate| plate.fresh).or_else(|| everyone(news, account, now).map(|at| minutes(now, at)));
    let free_first = free.is_some_and(|free| left.is_none_or(|left| free < left) && free <= BANK_WITHIN);
    let empty = plate.is_some_and(|plate| plate.left <= 5.0);
    let last_call = left.is_some_and(|left| left <= 6 * 60);
    let due = empty || last_call;
    (count > 0).then_some(Bank { count, minutes: left, now: due && !free_first, free: due && free_first })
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
    let ends = if plate.deadline == Deadline::Banked { "a banked reset expires" } else { "resets" };
    match (plate.deadline, plate.waste, plate.empty_in) {
        (Deadline::Everyone, ..) if plate.hurry => format!("burn {lost:.0}% before the reset in {at}"),
        (Deadline::Banked, ..) if plate.hurry => format!("burn {lost:.0}%, then use the banked reset within {at}"),
        (_, _, Some(empty)) => format!("runs out in {}, {ends} in {at}", span(empty)),
        (_, None, _) => format!("new week, {ends} in {at}"),
        (_, Some(waste), _) if waste >= 1.0 => format!("{waste:.0}% goes to waste in {at}"),
        _ => format!("on pace, {ends} in {at}"),
    }
}

pub fn rank(status: &Status) -> Vec<Dish> {
    let mut dishes: Vec<Dish> = status
        .accounts
        .iter()
        .filter(|account| !account.hidden)
        .map(|account| {
            let whole = || account.quota.pools.iter().filter(|pool| pool.part_of.is_none());
            let mut plates: Vec<Plate> =
                whole().filter_map(|pool| plate(&status.news, account, pool, status.at)).collect();
            let cooks = |plate: &Plate| plate.state == State::Cook;
            let first = || (0..plates.len()).min_by_key(|at| plates[*at].minutes);
            let at = plates.iter().position(cooks).or_else(first).unwrap_or(0);
            let plate = (!plates.is_empty()).then(|| plates.swap_remove(at));
            let state = match (&plate, &account.units) {
                _ if !account.signed_in && !account.reading => State::Out,
                (Some(plate), _) => plate.state,
                (None, Some(units)) => lab(units),
                (None, None) if account.reading => State::Reading,
                (None, None) => State::Unread,
            };
            Dish {
                why: why(account, state, plate.as_ref()),
                hurry: state == State::Cook && plate.as_ref().is_some_and(|plate| plate.hurry),
                pinned: account.last && state == State::Cook,
                bank: bank(&status.news, account, plate.as_ref(), status.at),
                account: account.clone(),
                spare: plate.as_ref().is_some_and(|plate| whole().next().is_some_and(|pool| pool.name != plate.pool)),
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
    use crate::{
        mock::load,
        quota::{Reset, WEEK, Window},
    };

    fn dishes(scene: &str) -> Vec<Dish> {
        rank(&load(scene, Timestamp::now()).unwrap_or_else(|err| unreachable!("{err}")))
    }

    fn find(scene: &str, name: &str) -> Dish {
        dishes(scene).into_iter().find(|dish| dish.name() == name).unwrap_or_else(|| unreachable!("{name}"))
    }

    fn one(windows: &[(i64, f64, i64)], banked: &[i64], public: Option<i64>) -> Dish {
        let at = Timestamp::constant(1_798_722_000, 0);
        let after = |seconds: i64| at + jiff::SignedDuration::from_secs(seconds);
        let windows = windows.iter().map(|(minutes, used, ends)| Window {
            minutes: *minutes,
            used: *used,
            resets_at: after(*ends),
        });
        let mut account = Account { reading: false, ..Account::blank(Tool::Codex, "one".into(), None) };
        account.quota.pools = vec![Pool { name: "all".into(), part_of: None, windows: windows.collect() }];
        account.quota.banked = banked.iter().map(|ends| Banked { expires_at: Some(after(*ends)) }).collect();
        let resets = public.map(|ends| Reset { tool: Tool::Codex, at: after(ends) }).into_iter().collect();
        let news = News { resets, ..News::default() };
        rank(&Status { version: 1, at, news, runs: Vec::new(), accounts: vec![account] }).remove(0)
    }

    const HOUR: i64 = 3600;
    const DAY: i64 = 24 * HOUR;

    #[test]
    fn when_both_pools_are_empty_the_one_that_is_back_first_shows() {
        let at = Timestamp::constant(1_798_722_000, 0);
        let pool = |name: &str, hours: i64| Pool {
            name: name.into(),
            part_of: None,
            windows: vec![Window {
                minutes: WEEK,
                used: 100.0,
                resets_at: at + jiff::SignedDuration::from_hours(hours),
            }],
        };
        let mut account = Account { reading: false, ..Account::blank(Tool::Agy, "one".into(), None) };
        account.quota.pools = vec![pool("gemini", 120), pool("others", 20)];
        let status = Status { version: 1, at, news: News::default(), runs: Vec::new(), accounts: vec![account] };
        let dish = rank(&status).remove(0);
        assert_eq!((dish.state, dish.plate.map(|plate| plate.pool)), (State::Cooked, Some("others".into())));
    }

    #[test]
    fn five_hours_that_are_over_no_longer_block() {
        let dish = one(&[(WEEK, 40.0, 3 * DAY), (300, 100.0, -60)], &[], None);
        assert_eq!((dish.state, dish.plate.map(|plate| plate.minutes)), (State::Cook, Some(3 * 1440)));
    }

    #[test]
    fn the_last_minute_of_a_week_still_has_its_number() {
        let dish = one(&[(WEEK, 40.0, 30)], &[], None);
        assert_eq!((dish.state, dish.plate.map(|plate| plate.left)), (State::Cook, Some(60.0)));
        assert_eq!(one(&[(WEEK, 40.0, 0)], &[], None).state, State::Unread);
    }

    #[test]
    fn an_empty_account_is_back_when_every_limit_on_it_is_gone() {
        let back = |windows: &[(i64, f64, i64)], banked: &[i64], public: Option<i64>| {
            one(windows, banked, public).plate.map(|plate| (plate.state, plate.minutes / 60, plate.deadline))
        };
        let (five, own) = ((300, 100.0, 3 * HOUR), Deadline::Own);
        let half = (WEEK, 50.0, 3 * DAY);
        assert_eq!(back(&[half, five], &[], None), Some((State::Cooked, 3, own)));
        assert_eq!(back(&[half, five], &[HOUR], None), Some((State::Cooked, 3, own)));
        assert_eq!(back(&[(WEEK, 50.0, HOUR), five], &[], None), Some((State::Cooked, 3, own)));
        assert_eq!(back(&[(WEEK, 100.0, HOUR), five], &[], None), Some((State::Cooked, 3, own)));
        assert_eq!(back(&[(WEEK, 100.0, 3 * DAY), five], &[], None), Some((State::Cooked, 72, own)));
        assert_eq!(back(&[half, five], &[], Some(19 * HOUR)), Some((State::Cooked, 3, own)));
        assert_eq!(back(&[half, five], &[], Some(HOUR)), Some((State::Cooked, 1, Deadline::Everyone)));
    }

    #[test]
    fn five_hours_are_no_free_reset() {
        let now = |used: f64, ends: i64, banked: i64| {
            let dish = one(&[(WEEK, used, ends), (300, 100.0, 2 * HOUR)], &[banked], None);
            dish.bank.map(|bank| bank.now)
        };
        assert_eq!(now(60.0, 3 * DAY, 5 * HOUR), Some(true));
        assert_eq!(now(97.0, 3 * DAY, 9 * DAY), Some(true));
        assert_eq!(now(97.0, 20 * HOUR, 9 * DAY), Some(false));
        assert_eq!(now(60.0, 3 * DAY, 9 * DAY), Some(false));
    }

    #[test]
    fn the_other_models_are_named_when_gemini_has_no_number() {
        let mut status = load("rush", Timestamp::now()).unwrap_or_else(|err| unreachable!("{err}"));
        let past = status.at - jiff::SignedDuration::from_mins(1);
        for pool in status.accounts.iter_mut().flat_map(|account| &mut account.quota.pools) {
            if pool.name == "gemini" {
                pool.windows.iter_mut().for_each(|window| window.resets_at = past);
            }
        }
        let rows = rank(&status);
        let shown = rows.iter().filter_map(|dish| Some((dish.plate.as_ref()?.pool.as_str(), dish.spare)));
        let others: Vec<_> = shown.filter(|(pool, _)| *pool == "others").collect();
        assert_eq!(others, [("others", true); 2]);
    }

    #[test]
    fn the_limits_are_where_the_docs_put_them() {
        let half = 84 * HOUR;
        let state = |week: f64, five: f64| one(&[(WEEK, week, half), (300, five, HOUR)], &[], None).state;
        assert_eq!(
            (state(98.9, 98.9), state(99.0, 0.0), state(0.0, 99.0)),
            (State::Cook, State::Cooked, State::Cooked)
        );
        let hurry = |waste: f64, public: i64| {
            let used = (100.0 - waste) / (1.0 + public as f64 / half as f64);
            let dish = one(&[(WEEK, used, half)], &[], Some(public));
            assert!((dish.waste() - waste).abs() < 0.01, "{}", dish.waste());
            dish.hurry
        };
        assert_eq!((hurry(25.1, 48 * HOUR), hurry(24.9, 48 * HOUR), hurry(25.1, 49 * HOUR)), (true, false, false));
        let call = |used: f64, ends: i64| one(&[(WEEK, used, half)], &[ends], None).bank.map(|bank| bank.now);
        assert_eq!((call(50.0, 6 * HOUR), call(50.0, 7 * HOUR)), (Some(true), Some(false)));
        assert_eq!((call(95.0, 7 * HOUR), call(94.0, 7 * HOUR)), (Some(true), Some(false)));
    }

    #[test]
    fn a_reset_within_two_days_wastes_whatever_a_new_week_has_left() {
        let early = |used: f64, public: i64| {
            let dish = one(&[(WEEK, used, 6 * DAY + 20 * HOUR)], &[], Some(public));
            (dish.plate.and_then(|plate| plate.waste), dish.hurry)
        };
        assert_eq!(early(80.0, 48 * HOUR), (Some(20.0), false));
        assert_eq!(early(70.0, 48 * HOUR), (Some(30.0), true));
        assert_eq!(early(80.0, 49 * HOUR), (None, false));
    }

    #[test]
    fn a_banked_reset_that_expires_is_not_called_a_reset() {
        let why = |used: f64, left: i64| one(&[(WEEK, used, left)], &[12 * HOUR], None).why;
        assert_eq!(why(80.0, 84 * HOUR), "9% goes to waste in 12h");
        assert_eq!(why(90.0, 84 * HOUR), "runs out in 9h 20m, a banked reset expires in 12h");
        assert_eq!(why(87.0, 84 * HOUR), "on pace, a banked reset expires in 12h");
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
