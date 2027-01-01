use std::fmt::Write;

use jiff::Timestamp;

use crate::quota::{Account, Pool, Status, Tool, Units, minutes, push_i64, push_span};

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

#[derive(Debug)]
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

impl Clone for Plate {
    fn clone(&self) -> Self {
        Self {
            used: self.used,
            left: self.left,
            time: self.time,
            waste: self.waste,
            ends: self.ends,
            minutes: self.minutes,
            fresh: self.fresh,
            deadline: self.deadline,
            state: self.state,
            hurry: self.hurry,
            score: self.score,
            empty_in: self.empty_in,
            pace: self.pace,
            pool: self.pool.clone(),
        }
    }

    fn clone_from(&mut self, source: &Self) {
        self.used = source.used;
        self.left = source.left;
        self.time = source.time;
        self.waste = source.waste;
        self.ends = source.ends;
        self.minutes = source.minutes;
        self.fresh = source.fresh;
        self.deadline = source.deadline;
        self.state = source.state;
        self.hurry = source.hurry;
        self.score = source.score;
        self.empty_in = source.empty_in;
        self.pace = source.pace;
        self.pool.clone_from(&source.pool);
    }
}

#[derive(Debug)]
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

impl Clone for Dish {
    fn clone(&self) -> Self {
        Self {
            account: self.account.clone(),
            plate: self.plate.clone(),
            spare: self.spare,
            state: self.state,
            hurry: self.hurry,
            pinned: self.pinned,
            bank: self.bank,
            why: self.why.clone(),
        }
    }

    fn clone_from(&mut self, source: &Self) {
        self.account.clone_from(&source.account);
        self.plate.clone_from(&source.plate);
        self.spare = source.spare;
        self.state = source.state;
        self.hurry = source.hurry;
        self.pinned = source.pinned;
        self.bank = source.bank;
        self.why.clone_from(&source.why);
    }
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

    #[cfg(test)]
    #[inline]
    fn score(&self) -> f64 {
        match &self.plate {
            Some(plate) => plate.score,
            None => self.account.units.as_ref().map_or(0.0, |units| units.left),
        }
    }

    #[cfg(test)]
    #[inline]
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

#[inline]
fn tool_index(tool: Tool) -> usize {
    match tool {
        Tool::Claude => 0,
        Tool::Codex => 1,
        Tool::Agy => 2,
        Tool::Colab => 3,
    }
}

#[inline]
fn banked_info(account: &Account, now: Timestamp) -> (usize, Option<Timestamp>) {
    if account.quota.banked.is_empty() {
        return (0, None);
    }
    let mut count = 0usize;
    let mut earliest: Option<Timestamp> = None;
    for bank in &account.quota.banked {
        match bank.expires_at {
            None => count += 1,
            Some(at) if at > now => {
                count += 1;
                if earliest.is_none_or(|best| at < best) {
                    earliest = Some(at);
                }
            }
            Some(_) => {}
        }
    }
    (count, earliest)
}

#[derive(Clone, Copy)]
struct PlateDraft {
    used: f64,
    left: f64,
    time: f64,
    waste: Option<f64>,
    ends: Timestamp,
    minutes: i64,
    fresh: i64,
    deadline: Deadline,
    state: State,
    hurry: bool,
    score: f64,
    empty_in: Option<i64>,
    pace: Option<f64>,
}

impl PlateDraft {
    fn into_plate(self, pool: String) -> Plate {
        Plate {
            used: self.used,
            left: self.left,
            time: self.time,
            waste: self.waste,
            ends: self.ends,
            minutes: self.minutes,
            fresh: self.fresh,
            deadline: self.deadline,
            state: self.state,
            hurry: self.hurry,
            score: self.score,
            empty_in: self.empty_in,
            pace: self.pace,
            pool,
        }
    }

    fn apply_to(self, plate: &mut Plate, pool: &str) {
        plate.used = self.used;
        plate.left = self.left;
        plate.time = self.time;
        plate.waste = self.waste;
        plate.ends = self.ends;
        plate.minutes = self.minutes;
        plate.fresh = self.fresh;
        plate.deadline = self.deadline;
        plate.state = self.state;
        plate.hurry = self.hurry;
        plate.score = self.score;
        plate.empty_in = self.empty_in;
        plate.pace = self.pace;
        plate.pool.clear();
        plate.pool.push_str(pool);
    }
}

#[inline]
fn long_and_short(pool: &Pool) -> Option<(&crate::quota::Window, Option<&crate::quota::Window>)> {
    match &pool.windows[..] {
        [] => None,
        [only] => Some((only, None)),
        [a, b] => {
            if a.minutes > b.minutes {
                Some((a, Some(b)))
            } else {
                Some((b, Some(a)))
            }
        }
        _ => Some((pool.long()?, pool.short())),
    }
}

fn eval_pool(
    pool: &Pool,
    now: Timestamp,
    public: Option<Timestamp>,
    banked: Option<Timestamp>,
    luck: f64,
) -> Option<PlateDraft> {
    let (week, short_window) = long_and_short(pool)?;
    if week.resets_at <= now {
        return None;
    }
    let own = week.resets_at;
    let own_min = minutes(now, own);
    let gone = (week.minutes - own_min).max(0) as f64;
    let left = week.left();
    let short = short_window.filter(|five| five.resets_at > now);
    let empty = left <= 1.0;
    let five = short.filter(|five| five.used >= 99.0).map(|five| five.resets_at);
    let blocked = five.max(empty.then_some(own));
    let state = if blocked.is_some() { State::Cooked } else { State::Cook };
    let mut first = own;
    let mut deadline = Deadline::Own;
    if let Some(at) = public
        && at < first
    {
        first = at;
        deadline = Deadline::Everyone;
    }
    if !empty
        && let Some(at) = banked
        && at < first
    {
        first = at;
        deadline = Deadline::Banked;
    }
    let until = if first == own { own_min } else { minutes(now, first) };
    let known = gone >= week.minutes as f64 * NOISE;
    let pace = if known { week.used / gone } else { 0.0 };
    let waste = known.then(|| (left - pace * until as f64).max(0.0));
    let empty_in = (known && pace > 0.0).then_some((left / pace) as i64).filter(|at| *at < until);
    let waste = waste.or((until <= HURRY_WITHIN).then_some(left));
    let hurry = state == State::Cook && until <= HURRY_WITHIN && waste.unwrap_or(left) >= HURRY_WASTE;
    let (ends, deadline) = match (blocked, public) {
        (Some(own), Some(public)) if public < own => (public, Deadline::Everyone),
        (Some(own), _) => (own, Deadline::Own),
        (None, _) => (first, deadline),
    };
    let ends_min = if ends == first {
        until
    } else if ends == own {
        own_min
    } else {
        minutes(now, ends)
    };
    let fresh = match public {
        Some(at) if at < own => {
            if at == first {
                until
            } else {
                minutes(now, at)
            }
        }
        _ => own_min,
    };
    Some(PlateDraft {
        used: week.used,
        left,
        time: 100.0 * gone / (gone + until.max(1) as f64),
        waste,
        ends,
        minutes: ends_min,
        fresh,
        deadline,
        state,
        hurry,
        score: waste.unwrap_or(left / 2.0) * near(until) * (1.0 + 0.2 * luck),
        empty_in,
        pace: known.then_some(pace),
    })
}

#[inline]
fn bank(
    public: Option<Timestamp>,
    count: usize,
    earliest: Option<Timestamp>,
    plate: Option<&Plate>,
    now: Timestamp,
) -> Option<Bank> {
    if count == 0 {
        return None;
    }
    let left = earliest.map(|at| minutes(now, at));
    let free = plate.map(|plate| plate.fresh).or_else(|| public.map(|at| minutes(now, at)));
    let free_first = free.is_some_and(|free| left.is_none_or(|left| free < left) && free <= BANK_WITHIN);
    let empty = plate.is_some_and(|plate| plate.left <= 5.0);
    let last_call = left.is_some_and(|left| left <= 6 * 60);
    let due = empty || last_call;
    Some(Bank { count, minutes: left, now: due && !free_first, free: due && free_first })
}

fn lab(units: &Units) -> State {
    match units {
        Units { on: 1.., .. } => State::On,
        Units { left, .. } if *left < 1.0 => State::Cooked,
        _ => State::Cook,
    }
}

#[inline]
fn push_rounded_0(out: &mut String, value: f64) {
    let rounded = value.round_ties_even();
    if rounded.is_finite() && (-9_007_199_254_740_992.0..=9_007_199_254_740_992.0).contains(&rounded) {
        if rounded == 0.0 && rounded.is_sign_negative() {
            out.push('-');
        }
        push_i64(out, rounded as i64);
    } else {
        let _ = write!(out, "{value:.0}");
    }
}

#[inline]
fn push_rounded_1(out: &mut String, value: f64) {
    if value.is_finite() {
        let scaled = value * 10.0;
        if (-1_000_000_000.0..=1_000_000_000.0).contains(&scaled) {
            let rounded = scaled.round_ties_even();
            if (scaled - rounded).abs() < 0.4999 {
                let tenths = rounded as i64;
                if tenths < 0 || (tenths == 0 && rounded.is_sign_negative()) {
                    out.push('-');
                }
                let abs = tenths.unsigned_abs();
                push_i64(out, (abs / 10) as i64);
                out.push('.');
                out.push((b'0' + (abs % 10) as u8) as char);
                return;
            }
        }
    }
    let _ = write!(out, "{value:.1}");
}

fn why_into(account: &Account, state: State, plate: Option<&Plate>, out: &mut String) {
    if let Some(units) = account.units.as_ref().filter(|_| account.signed_in) {
        match state {
            State::On => {
                out.reserve(48);
                units.push_kinds(out);
                match units.lasts() {
                    None => out.push_str(" on, free"),
                    Some(at) => {
                        out.push_str(" on, ");
                        push_rounded_1(out, units.rate);
                        out.push_str(" units an hour, empty in ");
                        push_span(out, at);
                    }
                }
            }
            State::Cooked => out.push_str("no units left"),
            _ => {
                out.reserve(40);
                push_rounded_0(out, units.left);
                out.push_str(" units, nothing is on");
            }
        }
        return;
    }
    let Some(plate) = plate.filter(|_| account.signed_in) else {
        match state {
            State::Out => out.push_str("signed out"),
            State::Reading => out.push_str("asking for its quota"),
            _ => out.push_str(account.trouble.as_deref().unwrap_or("no number yet")),
        }
        return;
    };
    out.reserve(if plate.deadline == Deadline::Banked { 56 } else { 40 });
    if state == State::Cooked {
        out.push_str("empty, back in ");
        push_span(out, plate.minutes);
        return;
    }
    let ends = if plate.deadline == Deadline::Banked { "a banked reset expires" } else { "resets" };
    match (plate.deadline, plate.waste, plate.empty_in) {
        (Deadline::Everyone, ..) if plate.hurry => {
            out.push_str("burn ");
            push_rounded_0(out, plate.waste.unwrap_or(plate.left));
            out.push_str("% before the reset in ");
        }
        (Deadline::Banked, ..) if plate.hurry => {
            out.push_str("burn ");
            push_rounded_0(out, plate.waste.unwrap_or(plate.left));
            out.push_str("%, then use the banked reset within ");
        }
        (_, _, Some(empty)) => {
            out.push_str("runs out in ");
            push_span(out, empty);
            out.push_str(", ");
            out.push_str(ends);
            out.push_str(" in ");
        }
        (_, None, _) => {
            out.push_str("new week, ");
            out.push_str(ends);
            out.push_str(" in ");
        }
        (_, Some(waste), _) if waste >= 1.0 => {
            push_rounded_0(out, waste);
            out.push_str("% goes to waste in ");
        }
        _ => {
            out.push_str("on pace, ");
            out.push_str(ends);
            out.push_str(" in ");
        }
    }
    push_span(out, plate.minutes);
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct SortKey {
    primary: u32,
    secondary: u64,
    idx: u32,
}

#[inline]
fn desc_f64_key(value: f64) -> u64 {
    let bits = value.to_bits();
    if (bits >> 63) != 0 { bits } else { !(bits ^ (1u64 << 63)) }
}

#[inline]
fn make_sort_key(
    tool: Tool,
    pinned: bool,
    state: State,
    hurry: bool,
    bank_now: bool,
    (back, score): (i64, f64),
    idx: usize,
) -> SortKey {
    let cooked = state == State::Cooked;
    let primary = (u32::from(tool == Tool::Colab) << 6)
        | (u32::from(!pinned) << 5)
        | ((state as u32) << 2)
        | (u32::from(!hurry) << 1)
        | u32::from(cooked && !bank_now);
    let secondary = if cooked { (back as u64) ^ (1u64 << 63) } else { desc_f64_key(score) };
    SortKey { primary, secondary, idx: idx as u32 }
}

#[inline]
fn apply_permutation(out: &mut [Dish], keys: &mut [SortKey]) {
    let len = keys.len();
    if out.len() != len {
        return;
    }
    for start in 0..len {
        let mut cur = start;
        let mut next = keys[cur].idx as usize;
        if next == start {
            continue;
        }
        while next != start {
            out.swap(cur, next);
            keys[cur].idx = cur as u32;
            cur = next;
            next = keys[cur].idx as usize;
        }
        keys[cur].idx = cur as u32;
    }
}

#[cfg(test)]
#[inline]
fn cmp_dish(a: &Dish, b: &Dish) -> std::cmp::Ordering {
    let a_colab = a.account.tool == Tool::Colab;
    let b_colab = b.account.tool == Tool::Colab;
    if a_colab != b_colab {
        return a_colab.cmp(&b_colab);
    }
    if a.pinned != b.pinned {
        return b.pinned.cmp(&a.pinned);
    }
    if a.state != b.state {
        return a.state.cmp(&b.state);
    }
    if a.hurry != b.hurry {
        return b.hurry.cmp(&a.hurry);
    }
    if a.state == State::Cooked {
        let a_now = a.bank.is_some_and(|bank| bank.now);
        let b_now = b.bank.is_some_and(|bank| bank.now);
        if a_now != b_now {
            return b_now.cmp(&a_now);
        }
        a.back().cmp(&b.back())
    } else {
        b.score().total_cmp(&a.score())
    }
}

#[inline]
fn pick_state(account: &Account, plate_state: Option<State>) -> State {
    if !account.signed_in && !account.reading {
        State::Out
    } else if let Some(state) = plate_state {
        state
    } else if let Some(units) = &account.units {
        lab(units)
    } else if account.reading {
        State::Reading
    } else {
        State::Unread
    }
}

fn populate_dishes(status: &Status, out: &mut Vec<Dish>, mut record: impl FnMut(usize, SortKey)) -> usize {
    let mut public_resets = [None::<Timestamp>; 4];
    for reset in &status.news.resets {
        if reset.at > status.at {
            let slot = &mut public_resets[tool_index(reset.tool)];
            if slot.is_none_or(|best| reset.at < best) {
                *slot = Some(reset.at);
            }
        }
    }
    let mut luck_by_tool = [0.0f64; 4];
    let mut luck_set = 0u8;
    for odds in &status.news.odds {
        let idx = tool_index(odds.tool);
        let bit = 1u8 << idx;
        if luck_set & bit == 0 {
            luck_set |= bit;
            luck_by_tool[idx] = odds.day.clamp(0.0, 1.0);
        }
    }
    out.reserve(status.accounts.len().saturating_sub(out.len()));
    let mut len = 0usize;
    for account in &status.accounts {
        if account.hidden {
            continue;
        }
        let tool = tool_index(account.tool);
        let public = public_resets[tool];
        let luck = luck_by_tool[tool];
        let (banked_count, banked_at) = banked_info(account, status.at);
        let mut first_whole: Option<&str> = None;
        let mut best: Option<(&str, PlateDraft)> = None;
        for pool in &account.quota.pools {
            if pool.part_of.is_some() {
                continue;
            }
            if first_whole.is_none() {
                first_whole = Some(pool.name.as_str());
            }
            let Some(draft) = eval_pool(pool, status.at, public, banked_at, luck) else {
                continue;
            };
            if draft.state == State::Cook {
                best = Some((pool.name.as_str(), draft));
                break;
            }
            if best.is_none_or(|(_, current)| draft.minutes < current.minutes) {
                best = Some((pool.name.as_str(), draft));
            }
        }
        let (plate_state, plate_hurry, back, score) = match &best {
            Some((_, draft)) => (Some(draft.state), draft.hurry, draft.minutes, draft.score),
            None => (None, false, i64::MAX, account.units.as_ref().map_or(0.0, |units| units.left)),
        };
        let state = pick_state(account, plate_state);
        let hurry = state == State::Cook && plate_hurry;
        let pinned = account.last && state == State::Cook;
        let bank_val = if let Some(slot) = out.get_mut(len) {
            let spare = match (&best, &mut slot.plate) {
                (Some((name, draft)), Some(plate)) => {
                    draft.apply_to(plate, name);
                    first_whole.is_some_and(|first| first != *name)
                }
                (Some((name, draft)), dst @ None) => {
                    *dst = Some(draft.into_plate((*name).to_owned()));
                    first_whole.is_some_and(|first| first != *name)
                }
                (None, dst) => {
                    *dst = None;
                    false
                }
            };
            slot.why.clear();
            why_into(account, state, slot.plate.as_ref(), &mut slot.why);
            let bank_val = if banked_count == 0 {
                None
            } else {
                bank(public, banked_count, banked_at, slot.plate.as_ref(), status.at)
            };
            slot.hurry = hurry;
            slot.pinned = pinned;
            slot.bank = bank_val;
            slot.account.clone_from(account);
            slot.spare = spare;
            slot.state = state;
            bank_val
        } else {
            let (spare, plate) = match best {
                Some((name, draft)) => {
                    (first_whole.is_some_and(|first| first != name), Some(draft.into_plate(name.to_owned())))
                }
                None => (false, None),
            };
            let mut why = String::new();
            why_into(account, state, plate.as_ref(), &mut why);
            let bank_val =
                if banked_count == 0 { None } else { bank(public, banked_count, banked_at, plate.as_ref(), status.at) };
            out.push(Dish { why, hurry, pinned, bank: bank_val, account: account.clone(), spare, plate, state });
            bank_val
        };
        let key = make_sort_key(
            account.tool,
            pinned,
            state,
            hurry,
            bank_val.is_some_and(|bank| bank.now),
            (back, score),
            len,
        );
        record(len, key);
        len += 1;
    }
    out.truncate(len);
    len
}

pub(crate) fn rank_into(status: &Status, out: &mut Vec<Dish>) {
    const STACK_KEYS: usize = 32;
    let cap = status.accounts.len();
    if cap > STACK_KEYS {
        let mut keys = Vec::with_capacity(cap);
        let len = populate_dishes(status, out, |_, key| keys.push(key));
        if len > 1 {
            keys.sort_unstable();
            apply_permutation(out, &mut keys);
        }
    } else {
        let mut keys = [SortKey { primary: 0, secondary: 0, idx: 0 }; STACK_KEYS];
        let len = populate_dishes(status, out, |idx, key| {
            if let Some(slot) = keys.get_mut(idx) {
                *slot = key;
            }
        });
        if len > 1 {
            let slice = &mut keys[..len];
            slice.sort_unstable();
            apply_permutation(out, slice);
        }
    }
}

pub fn rank(status: &Status) -> Vec<Dish> {
    let mut dishes = Vec::with_capacity(status.accounts.len());
    rank_into(status, &mut dishes);
    dishes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        mock::load,
        quota::{Banked, News, Reset, WEEK, Window},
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
    fn rounded_helpers_match_format() {
        let samples = [
            -1e18,
            -1234.5,
            -99.96,
            -99.95,
            -3.5,
            -2.5,
            -1.35,
            -1.25,
            -1.2,
            -1.15,
            -1.05,
            -0.5,
            -0.4,
            -0.05,
            -0.04,
            -0.0,
            0.0,
            0.04,
            0.05,
            0.4,
            0.5,
            1.05,
            1.15,
            1.2,
            1.25,
            1.35,
            2.5,
            3.5,
            11.77,
            99.95,
            99.96,
            1234.5,
            1e18,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ];
        let mut out = String::new();
        for value in samples {
            out.clear();
            push_rounded_0(&mut out, value);
            assert_eq!(out, format!("{value:.0}"), "{value}");
            out.clear();
            push_rounded_1(&mut out, value);
            assert_eq!(out, format!("{value:.1}"), "{value}");
        }
    }

    #[test]
    fn an_unread_number_stays_unknown() {
        assert_eq!(find("smoke", "claude side").state, State::Unread);
        assert_eq!(find("smoke", "codex side").state, State::Out);
    }

    #[test]
    fn sort_key_matches_cmp_dish_on_all_edges() {
        assert_eq!(std::mem::size_of::<SortKey>(), 16);
        let at = Timestamp::UNIX_EPOCH;
        let scores = [
            f64::from_bits(0xFFFF_FFFF_FFFF_FFFF),
            f64::NEG_INFINITY,
            -1e10,
            -1.0,
            -0.0,
            0.0,
            0.5,
            1.0,
            1e10,
            f64::INFINITY,
            f64::from_bits(0x7FF8_0000_0000_0001),
            f64::from_bits(0x7FFF_FFFF_FFFF_FFFF),
        ];
        for (i, &a) in scores.iter().enumerate() {
            for (j, &b) in scores.iter().enumerate() {
                assert_eq!(
                    desc_f64_key(a).cmp(&desc_f64_key(b)),
                    b.total_cmp(&a),
                    "score {i} ({a:x}) vs {j} ({b:x})",
                    a = a.to_bits(),
                    b = b.to_bits()
                );
            }
        }
        let mut dishes = Vec::new();
        for tool in [Tool::Claude, Tool::Colab] {
            for pinned in [false, true] {
                for state in [State::On, State::Cook, State::Cooked, State::Reading, State::Unread, State::Out] {
                    for hurry in [false, true] {
                        for bank_now in [false, true] {
                            let (back, score) = match state {
                                State::Cooked => {
                                    let back = match (hurry, pinned) {
                                        (false, false) => i64::MIN,
                                        (false, true) => -1,
                                        (true, false) => 0,
                                        (true, true) => i64::MAX,
                                    };
                                    (back, 0.0)
                                }
                                _ => {
                                    let score = match (hurry, pinned) {
                                        (false, false) => -0.0,
                                        (false, true) => 0.0,
                                        (true, false) => 12.5,
                                        (true, true) => f64::INFINITY,
                                    };
                                    (0, score)
                                }
                            };
                            let account = Account::blank(tool, format!("{state:?}"), None);
                            let plate = Some(Plate {
                                used: 0.0,
                                left: 0.0,
                                time: 0.0,
                                waste: None,
                                ends: at,
                                minutes: back,
                                fresh: 0,
                                deadline: Deadline::Own,
                                state,
                                hurry,
                                score,
                                empty_in: None,
                                pace: None,
                                pool: String::new(),
                            });
                            let bank = bank_now.then_some(Bank { count: 1, minutes: None, now: true, free: false });
                            dishes.push(Dish {
                                account,
                                plate,
                                spare: false,
                                state,
                                hurry,
                                pinned,
                                bank,
                                why: String::new(),
                            });
                        }
                    }
                }
            }
        }
        for (i, a) in dishes.iter().enumerate() {
            let ka = make_sort_key(
                a.account.tool,
                a.pinned,
                a.state,
                a.hurry,
                a.bank.is_some_and(|bank| bank.now),
                (a.back(), a.score()),
                i,
            );
            for (j, b) in dishes.iter().enumerate() {
                let kb = make_sort_key(
                    b.account.tool,
                    b.pinned,
                    b.state,
                    b.hurry,
                    b.bank.is_some_and(|bank| bank.now),
                    (b.back(), b.score()),
                    j,
                );
                let expected = cmp_dish(a, b).then_with(|| i.cmp(&j));
                assert_eq!(ka.cmp(&kb), expected, "{i} vs {j}");
            }
        }
    }
}
