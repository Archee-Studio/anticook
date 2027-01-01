use std::{cell::Cell, fmt::Write, sync::OnceLock};

use jiff::{SignedDuration, Timestamp, tz::TimeZone};
use ratatui::style::Color;

use super::{
    View,
    shade::{AMBER, BONE, CRIMSON, FAINT, LIGHT, STEEL, STONE},
    within,
};
use crate::{
    burn::{Deadline, Dish, HURRY_WITHIN, Plate, State},
    quota::{Account, GPUS, Machine, Tool, WEEK, minutes, push_i64, push_span},
    runs::Run,
};

const ROWS: usize = 5;
const QUARTER_MINS: usize = (QUARTER * 1440) as usize;
const QUARTER_MINS_U64: u64 = QUARTER_MINS as u64;
const QUARTER_SECS: i64 = QUARTER * 86_400;
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const TWO_STR: [&str; 60] = [
    "00", "01", "02", "03", "04", "05", "06", "07", "08", "09", "10", "11", "12", "13", "14", "15", "16", "17", "18",
    "19", "20", "21", "22", "23", "24", "25", "26", "27", "28", "29", "30", "31", "32", "33", "34", "35", "36", "37",
    "38", "39", "40", "41", "42", "43", "44", "45", "46", "47", "48", "49", "50", "51", "52", "53", "54", "55", "56",
    "57", "58", "59",
];
const DAY_STR: [&str; 32] = [
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16", "17", "18", "19", "20",
    "21", "22", "23", "24", "25", "26", "27", "28", "29", "30", "31",
];
const GPU_PER_SEC: [f64; 5] =
    [GPUS[0].rate / 3600.0, GPUS[1].rate / 3600.0, GPUS[2].rate / 3600.0, GPUS[3].rate / 3600.0, GPUS[4].rate / 3600.0];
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

#[derive(Debug, Clone, Copy)]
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

pub(crate) enum OrderAction<'a> {
    None,
    Open(&'a Account),
    Renew(&'a Account),
}

pub(crate) enum OrderHot {
    None,
    Burn(f64),
    BankedReset,
    SignInAgain,
    SignIn,
}

pub(crate) enum OrderWhy<'a> {
    Idle(&'a Dish),
    Machines { count: usize, rate: f64 },
    Doing { name: &'a str, file: &'a str, dish: &'a Dish },
    DishWhy(&'a Dish),
    Picked(&'a str, &'a str),
    BeforeReset(i64),
    BankedDeadline(i64),
    Within(Option<i64>),
    ExpiresIn(i64),
    NoHurry(bool),
    FirstBack(&'a Dish, i64),
    Reading,
    Empty,
    Install,
}

pub(crate) struct OrderRef<'a> {
    pub(crate) action: OrderAction<'a>,
    pub(crate) hot: OrderHot,
    pub(crate) why: OrderWhy<'a>,
    pub(crate) color: Color,
}

impl<'a> OrderRef<'a> {
    pub(crate) fn open(&self) -> Option<&'a Account> {
        match self.action {
            OrderAction::None => None,
            OrderAction::Open(account) | OrderAction::Renew(account) => Some(account),
        }
    }

    fn into_order(self) -> Order {
        let (open, does, renews) = match self.action {
            OrderAction::None => (None, String::new(), false),
            OrderAction::Open(account) => {
                let mut does = String::with_capacity(6 + account.tool.name().len() + account.name.len());
                does.push_str("open ");
                does.push_str(account.tool.name());
                does.push(' ');
                does.push_str(&account.name);
                (Some(account.clone()), does, false)
            }
            OrderAction::Renew(account) => {
                let mut does = String::with_capacity(7 + account.tool.name().len() + account.name.len());
                does.push_str("renew ");
                does.push_str(account.tool.name());
                does.push(' ');
                does.push_str(&account.name);
                (Some(account.clone()), does, true)
            }
        };
        let hot = match self.hot {
            OrderHot::None => String::new(),
            OrderHot::Burn(lost) => format!("burn {lost:.0}%"),
            OrderHot::BankedReset => "use its banked reset".into(),
            OrderHot::SignInAgain => "sign in again".into(),
            OrderHot::SignIn => "sign in".into(),
        };
        let why = match self.why {
            OrderWhy::Idle(dish) => {
                let tool = dish.account.tool.name();
                let mut out = String::with_capacity(tool.len() + 1 + dish.account.name.len() + 47);
                push_title(&mut out, &dish.account);
                out.push_str(": a machine is on and does nothing; Delete stops it");
                out
            }
            OrderWhy::Machines { count, rate } => format!("{count} machines on, {rate:.1} units an hour together"),
            OrderWhy::Doing { name, file, dish } => {
                let mut out = String::with_capacity(
                    name.len() + 6 + file.len() + 4 + dish.account.tool.name().len() + 1 + dish.account.name.len(),
                );
                out.push_str(name);
                out.push_str(" runs ");
                out.push_str(file);
                out.push_str(" on ");
                push_title(&mut out, &dish.account);
                out
            }
            OrderWhy::DishWhy(dish) => {
                let mut out = String::with_capacity(
                    dish.account.tool.name().len() + 3 + dish.account.name.len() + dish.why.len(),
                );
                push_title(&mut out, &dish.account);
                out.push_str(": ");
                out.push_str(&dish.why);
                out
            }
            OrderWhy::Picked(picked, gpu) => {
                let mut out = String::with_capacity(picked.len() + gpu.len() + 24);
                out.push_str("your agents use ");
                out.push_str(picked);
                out.push_str(" on ");
                out.push_str(if gpu.starts_with(['A', 'L', 'H']) { "an " } else { "a " });
                out.push_str(gpu);
                out
            }
            OrderWhy::BeforeReset(mins) => {
                let mut out = String::with_capacity(32);
                out.push_str("before the reset in ");
                push_span(&mut out, mins);
                out
            }
            OrderWhy::BankedDeadline(mins) => {
                let mut out = String::with_capacity(48);
                out.push_str("then use its banked reset, within ");
                push_span(&mut out, mins);
                out
            }
            OrderWhy::Within(None) => "any time".into(),
            OrderWhy::Within(Some(mins)) => {
                let mut out = String::with_capacity(20);
                out.push_str("within ");
                push_span(&mut out, mins);
                out
            }
            OrderWhy::ExpiresIn(left) => {
                let mut out = String::with_capacity(28);
                out.push_str("its login expires in ");
                push_brief(&mut out, left);
                out
            }
            OrderWhy::NoHurry(any_soon_waste) => {
                if any_soon_waste {
                    "no hurry, little goes to waste soon".into()
                } else {
                    "no hurry, nothing goes to waste soon".into()
                }
            }
            OrderWhy::FirstBack(dish, mins) => {
                let mut out = String::with_capacity(dish.account.tool.name().len() + dish.account.name.len() + 32);
                push_title(&mut out, &dish.account);
                out.push_str(" is first, back in ");
                push_span(&mut out, mins);
                out
            }
            OrderWhy::Reading => "asking every account for its quota".into(),
            OrderWhy::Empty => String::new(),
            OrderWhy::Install => "install and sign in to Claude Code, Codex or Antigravity".into(),
        };
        Order { open, does, hot, why, color: self.color, renews }
    }
}

pub(crate) struct StackBuf<'a> {
    bytes: &'a mut [u8],
    len: usize,
}

impl<'a> StackBuf<'a> {
    pub(crate) fn new(bytes: &'a mut [u8]) -> Self {
        Self { bytes, len: 0 }
    }

    pub(crate) fn push_bytes(&mut self, src: &[u8]) {
        let room = self.bytes.len().saturating_sub(self.len);
        let take = src.len().min(room);
        if let (Some(dst), Some(part)) = (self.bytes.get_mut(self.len..self.len + take), src.get(..take)) {
            dst.copy_from_slice(part);
            self.len += take;
        }
    }

    pub(crate) fn push_str_slice(&mut self, s: &str) {
        self.push_bytes(s.as_bytes());
    }

    pub(crate) fn push_byte(&mut self, b: u8) {
        if let Some(dst) = self.bytes.get_mut(self.len) {
            *dst = b;
            self.len += 1;
        }
    }

    pub(crate) fn push_i64(&mut self, value: i64) {
        if value < 0 {
            self.push_byte(b'-');
        }
        let mut n = value.unsigned_abs();
        let mut tmp = [0u8; 20];
        let mut i = tmp.len();
        loop {
            i -= 1;
            tmp[i] = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        self.push_bytes(&tmp[i..]);
    }

    pub(crate) fn push_span(&mut self, mins: i64) {
        let days = mins / 1440;
        let hours = mins % 1440 / 60;
        let rest = mins % 60;
        match (days, hours) {
            (0, 0) => {
                self.push_i64(rest);
                self.push_byte(b'm');
            }
            (0, _) if hours < 10 => {
                self.push_i64(hours);
                self.push_bytes(b"h ");
                if (0..10).contains(&rest) {
                    self.push_byte(b'0');
                }
                self.push_i64(rest);
                self.push_byte(b'm');
            }
            (0, _) => {
                self.push_i64(hours);
                self.push_byte(b'h');
            }
            _ => {
                self.push_i64(days);
                self.push_bytes(b"d ");
                self.push_i64(hours);
                self.push_byte(b'h');
            }
        }
    }

    pub(crate) fn push_brief(&mut self, mins: i64) {
        match mins {
            1440.. => {
                self.push_i64(mins / 1440);
                self.push_byte(b'd');
            }
            60.. => {
                self.push_i64(mins / 60);
                self.push_byte(b'h');
            }
            _ => {
                self.push_i64(mins);
                self.push_byte(b'm');
            }
        }
    }

    pub(crate) fn finish(self) -> &'a str {
        let len = self.len;
        std::str::from_utf8(&self.bytes[..len]).unwrap_or("")
    }
}

impl Write for StackBuf<'_> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.push_bytes(s.as_bytes());
        Ok(())
    }
}

fn system_zone() -> &'static TimeZone {
    static ZONE: OnceLock<TimeZone> = OnceLock::new();
    ZONE.get_or_init(TimeZone::system)
}

thread_local! {
    static OFFSET_CACHE: Cell<(i64, i64, i64)> = const { Cell::new((i64::MAX, i64::MIN, 0)) };
}

#[cold]
#[inline(never)]
fn offset_secs_slow(at: Timestamp) -> i64 {
    let zone = system_zone();
    let sec = at.as_second();
    let offset = i64::from(zone.to_offset(at).seconds());
    let next = zone.following(at).next().map_or(i64::MAX, |tr| tr.timestamp().as_second());
    let probe = at.checked_add(SignedDuration::from_secs(1)).unwrap_or(at);
    let start = match zone.preceding(probe).next() {
        None => i64::MIN,
        Some(tr) => {
            let ts = tr.timestamp();
            if ts.subsec_nanosecond() == 0 && ts.as_second() <= sec && i64::from(zone.to_offset(ts).seconds()) == offset
            {
                ts.as_second()
            } else {
                ts.as_second().saturating_add(1)
            }
        }
    };
    if sec >= start && sec < next {
        OFFSET_CACHE.with(|cell| cell.set((start, next, offset)));
    }
    offset
}

#[inline]
fn offset_secs(at: Timestamp) -> i64 {
    let sec = at.as_second();
    let (start, end, offset) = OFFSET_CACHE.with(Cell::get);
    if sec >= start && sec < end {
        return offset;
    }
    offset_secs_slow(at)
}

#[inline]
fn local_hm(at: Timestamp) -> (i64, u8, u8, u8) {
    let local_sec = at.as_second() + offset_secs(at);
    let (days, sod, weekday) = if local_sec >= 0 {
        let u = local_sec as u64;
        let days = u / 86_400;
        let sod = (u % 86_400) as u32;
        (days as i64, sod, ((days + 3) % 7) as u8)
    } else {
        let days = local_sec.div_euclid(86_400);
        let sod = local_sec.rem_euclid(86_400) as u32;
        (days, sod, (days + 3).rem_euclid(7) as u8)
    };
    let hour = (sod / 3_600) as u8;
    let minute = ((sod / 60) % 60) as u8;
    (days, weekday, hour, minute)
}

#[inline]
fn local_mdw(at: Timestamp) -> (u8, u8, u8) {
    let (days, weekday, _, _) = local_hm(at);
    let z = days + 719_468;
    let doe = if z >= 0 { ((z as u64) % 146_097) as u32 } else { z.rem_euclid(146_097) as u32 };
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
    (month, day, weekday)
}

#[inline]
fn short_day(weekday: u8) -> &'static str {
    WEEKDAYS.get(usize::from(weekday)).copied().unwrap_or("")
}

#[inline]
fn short_month(month: u8) -> &'static str {
    MONTHS.get(usize::from(month.wrapping_sub(1))).copied().unwrap_or("")
}

#[inline]
fn push_day_str(out: &mut String, day: u8) {
    out.push_str(DAY_STR[usize::from(day.min(31))]);
}

#[inline]
fn push_day_buf(buf: &mut StackBuf<'_>, day: u8) {
    buf.push_str_slice(DAY_STR[usize::from(day.min(31))]);
}

#[inline]
fn push_time_buf(buf: &mut StackBuf<'_>, hour: u8, minute: u8) {
    buf.push_str_slice(TWO_STR[usize::from(hour.min(23))]);
    buf.push_byte(b':');
    buf.push_str_slice(TWO_STR[usize::from(minute.min(59))]);
}

fn push_local_buf(buf: &mut StackBuf<'_>, at: Timestamp) {
    let (_, weekday, hour, minute) = local_hm(at);
    buf.push_str_slice(short_day(weekday));
    buf.push_byte(b' ');
    push_time_buf(buf, hour, minute);
}

pub(crate) fn stack_local(buf: &mut [u8], at: Timestamp) -> &str {
    let mut writer = StackBuf::new(buf);
    push_local_buf(&mut writer, at);
    writer.finish()
}

#[inline]
fn push_date_d_b(buf: &mut StackBuf<'_>, month: u8, day: u8) {
    push_day_buf(buf, day);
    buf.push_byte(b' ');
    buf.push_str_slice(short_month(month));
}

fn push_date_a_d_b_str(out: &mut String, at: Timestamp) {
    let (month, day, weekday) = local_mdw(at);
    out.push_str(short_day(weekday));
    out.push(' ');
    push_day_str(out, day);
    out.push(' ');
    out.push_str(short_month(month));
}

fn push_title(out: &mut String, account: &Account) {
    out.push_str(account.tool.name());
    out.push(' ');
    out.push_str(&account.name);
}

fn push_brief(out: &mut String, minutes: i64) {
    match minutes {
        1440.. => {
            push_i64(out, minutes / 1440);
            out.push('d');
        }
        60.. => {
            push_i64(out, minutes / 60);
            out.push('h');
        }
        _ => {
            push_i64(out, minutes);
            out.push('m');
        }
    }
}

#[inline]
fn known_gpu_index(gpu: &str) -> Option<usize> {
    let bytes = gpu.as_bytes();
    match bytes.first()? {
        b'T' if bytes == b"T4" => Some(0),
        b'L' if bytes == b"L4" => Some(1),
        b'A' if bytes == b"A100" => Some(2),
        b'G' if bytes == b"G4" => Some(3),
        b'H' if bytes == b"H100" => Some(4),
        _ => None,
    }
}

struct RateTable<'a> {
    view: &'a View,
    known: [Option<(f64, f64, bool)>; 5],
    empty: bool,
}

impl<'a> RateTable<'a> {
    fn new(view: &'a View) -> Self {
        let empty = view.rates.is_empty();
        let known = if empty {
            [None; 5]
        } else {
            GPUS.map(|gpu| view.rate(gpu.name).map(|(rate, sure)| (rate, rate / 3600.0, sure)))
        };
        Self { view, known, empty }
    }

    #[inline]
    fn get(&self, gpu: &str) -> Option<(f64, bool)> {
        if let Some(idx) = known_gpu_index(gpu) {
            return if self.empty {
                Some((GPUS[idx].rate, false))
            } else {
                self.known[idx].map(|(rate, _, sure)| (rate, sure))
            };
        }
        if self.empty { None } else { self.view.rate(gpu) }
    }

    #[inline]
    fn get_per_sec(&self, gpu: &str) -> Option<(f64, bool)> {
        if let Some(idx) = known_gpu_index(gpu) {
            return if self.empty {
                Some((GPU_PER_SEC[idx], false))
            } else {
                self.known[idx].map(|(_, per_sec, sure)| (per_sec, sure))
            };
        }
        if self.empty { None } else { self.view.rate(gpu).map(|(rate, sure)| (rate / 3600.0, sure)) }
    }
}

pub(crate) enum NoteName<'a> {
    Plain(&'a str),
    Enter(&'a str),
    PoolFive(&'a str),
}

impl NoteName<'_> {
    fn into_string(self) -> String {
        match self {
            NoteName::Plain(s) => s.to_owned(),
            NoteName::Enter(does) => {
                let mut out = String::with_capacity(7 + does.len());
                out.push_str("Enter  ");
                out.push_str(does);
                out
            }
            NoteName::PoolFive(name) => {
                let mut out = String::with_capacity(name.len() + 8);
                out.push_str(name);
                out.push_str(" 5 hours");
                out
            }
        }
    }
}

pub(crate) enum NoteText<'a> {
    Plain(&'a str),
    Instead(&'a Account, &'a str),
}

impl NoteText<'_> {
    fn into_string(self) -> String {
        match self {
            NoteText::Plain(s) => s.to_owned(),
            NoteText::Instead(account, why) => {
                let mut out = String::with_capacity(account.tool.name().len() + 3 + account.name.len() + why.len());
                push_title(&mut out, account);
                out.push_str(", ");
                out.push_str(why);
                out
            }
        }
    }
}

pub(crate) struct NoteRef<'a> {
    pub(crate) name: NoteName<'a>,
    pub(crate) kind: &'a str,
    pub(crate) bar: Option<Bar>,
    pub(crate) text: NoteText<'a>,
    pub(crate) cells: Option<[&'a str; 4]>,
    pub(crate) look: Kind,
}

impl NoteRef<'_> {
    fn into_note(self) -> Note {
        Note {
            name: self.name.into_string(),
            kind: self.kind.to_owned(),
            bar: self.bar,
            text: self.text.into_string(),
            cells: self.cells.map(|[a, b, c, d]| [a.to_owned(), b.to_owned(), c.to_owned(), d.to_owned()]),
            look: self.look,
        }
    }
}

pub(crate) fn orders_ref(view: &View) -> (usize, [Option<OrderRef<'_>>; 2]) {
    fn open<'a>(dish: &'a Dish, hot: OrderHot, why: OrderWhy<'a>, color: Color) -> OrderRef<'a> {
        OrderRef { action: OrderAction::Open(&dish.account), hot, why, color }
    }
    let say = |why, color| OrderRef { action: OrderAction::None, hot: OrderHot::None, why, color };
    if view.filter == Some(Tool::Colab) {
        let (mut first, mut idle, mut machines, mut rate) = (None, None, 0usize, 0.0f64);
        for dish in view.labs() {
            if first.is_none() && dish.state == State::On {
                first = Some(dish);
            }
            if let Some(units) = dish.account.units.as_ref() {
                if idle.is_none() && units.machines.iter().any(Machine::idle) {
                    idle = Some(dish);
                }
                machines += units.on;
                rate += units.rate;
            }
        }
        let line = match (idle, first) {
            (Some(dish), _) => say(OrderWhy::Idle(dish), CRIMSON),
            (None, Some(_)) if machines > 1 => say(OrderWhy::Machines { count: machines, rate }, BONE),
            (None, Some(dish)) => {
                let machine = dish.account.units.as_ref().and_then(|units| units.machines.first());
                let doing = machine.and_then(|machine| Some((machine.name.as_deref()?, machine.doing.as_deref()?)));
                match doing {
                    Some((name, file)) => say(OrderWhy::Doing { name, file, dish }, BONE),
                    None => say(OrderWhy::DishWhy(dish), BONE),
                }
            }
            _ => say(OrderWhy::Picked(&view.picked, &view.gpu), BONE),
        };
        return (1, [Some(line), None]);
    }
    let (mut hot_unpinned, mut hot_pinned, mut bank_now, mut renew) = (None, None, None, None);
    let mut first: Option<(&Dish, (State, Option<i64>))> = None;
    let mut any_soon_waste = false;
    let now = view.status.at;
    let renew_cutoff = now.as_second().saturating_add(7 * 1440 * 60 + 59);
    for dish in view.coders() {
        if hot_unpinned.is_none() && dish.hurry {
            if !dish.pinned {
                hot_unpinned = Some(dish);
                if bank_now.is_some() {
                    break;
                }
            } else if hot_pinned.is_none() {
                hot_pinned = Some(dish);
            }
        }
        if bank_now.is_none()
            && let Some(bank) = dish.bank.filter(|bank| bank.now)
        {
            bank_now = Some((dish, bank));
            if hot_unpinned.is_some() {
                break;
            }
        }
        if renew.is_none()
            && dish.state != State::Out
            && dish.account.login_until.is_some_and(|at| at.as_second() <= renew_cutoff)
        {
            renew = Some(dish);
        }
        if hot_pinned.is_none() && hot_unpinned.is_none() && bank_now.is_none() && renew.is_none() {
            let key = (
                dish.state,
                dish.plate.as_ref().filter(|plate| plate.state == State::Cooked).map(|plate| plate.minutes),
            );
            if first.as_ref().is_none_or(|(_, best)| key < *best) {
                first = Some((dish, key));
            }
            if !any_soon_waste
                && dish.state == State::Cook
                && dish.plate.as_ref().is_some_and(|plate| plate.minutes <= HURRY_WITHIN)
                && dish.waste() >= 1.0
            {
                any_soon_waste = true;
            }
        }
    }
    let mut out = [None, None];
    let mut len = 0usize;
    if let Some(dish) = hot_unpinned.or(hot_pinned) {
        let plate = dish.plate.as_ref();
        let mins = plate.map_or(0, |plate| plate.minutes);
        let why = match plate.map(|plate| plate.deadline) {
            Some(Deadline::Banked) => OrderWhy::BankedDeadline(mins),
            _ => OrderWhy::BeforeReset(mins),
        };
        out[len] = Some(open(dish, OrderHot::Burn(dish.waste()), why, CRIMSON));
        len += 1;
    }
    if let Some((dish, bank)) = bank_now {
        out[len] = Some(open(dish, OrderHot::BankedReset, OrderWhy::Within(bank.minutes), STEEL));
        len += 1;
    }
    if let Some(dish) = renew.filter(|_| len < 2) {
        let left = dish.account.login_until.map_or(0, |at| minutes(now, at));
        out[len] = Some(OrderRef {
            action: OrderAction::Renew(&dish.account),
            hot: OrderHot::SignInAgain,
            why: OrderWhy::ExpiresIn(left),
            color: AMBER,
        });
        len += 1;
    }
    if len > 0 {
        return (len, out);
    }
    let line = match first.map(|(dish, _)| dish) {
        Some(dish) if dish.state == State::Cook => open(dish, OrderHot::None, OrderWhy::NoHurry(any_soon_waste), BONE),
        Some(dish) if dish.state == State::Cooked => {
            let back = dish.plate.as_ref().map_or(0, |plate| plate.minutes);
            say(OrderWhy::FirstBack(dish, back), BONE)
        }
        Some(dish) if dish.state == State::Reading => say(OrderWhy::Reading, BONE),
        Some(dish) if dish.state == State::Out => open(dish, OrderHot::SignIn, OrderWhy::Empty, AMBER),
        Some(dish) => say(OrderWhy::DishWhy(dish), BONE),
        None => say(OrderWhy::Install, BONE),
    };
    (1, [Some(line), None])
}

pub fn orders(view: &View) -> Vec<Order> {
    let (len, items) = orders_ref(view);
    let mut lines = Vec::with_capacity(len);
    for item in items.into_iter().take(len).flatten() {
        lines.push(item.into_order());
    }
    lines
}

fn push_speed(buf: &mut StackBuf<'_>, pace: f64, daily: bool) {
    let (much, each) = if daily { (pace * 1440.0, " a day") } else { (pace * 60.0, " an hour") };
    if much < 9.95 {
        let _ = write!(buf, "{much:.1}%{each}");
    } else {
        let _ = write!(buf, "{much:.0}%{each}");
    }
}

fn need(plate: &Plate) -> f64 {
    plate.left / plate.minutes.max(1) as f64
}

fn daily(plate: &Plate) -> bool {
    let gone = plate.minutes as f64 * plate.time / (100.0 - plate.time).max(1.0);
    plate.minutes >= 2 * 1440 && (plate.pace.is_none() || gone >= 1440.0)
}

fn format_verdict<'a>(plate: &Plate, buf: &'a mut [u8]) -> (&'a str, Color) {
    let Some(pace) = plate.pace else { return ("", STONE) };
    let hot = if plate.hurry { CRIMSON } else { LIGHT };
    let times = need(plate) / pace.max(f64::MIN_POSITIVE);
    let mut writer = StackBuf::new(buf);
    match times {
        1.1.. => {
            if times >= 100.0 {
                writer.push_bytes(b"go faster");
            } else if times >= 9.95 {
                let _ = write!(writer, "go {times:.0}x faster");
            } else {
                let _ = write!(writer, "go {times:.1}x faster");
            }
            (writer.finish(), hot)
        }
        0.9.. => ("keep going", STONE),
        _ => {
            let inv = 1.0 / times.max(f64::MIN_POSITIVE);
            if inv >= 100.0 {
                writer.push_bytes(b"go slower");
            } else if inv >= 9.95 {
                let _ = write!(writer, "go {inv:.0}x slower");
            } else {
                let _ = write!(writer, "go {inv:.1}x slower");
            }
            (writer.finish(), AMBER)
        }
    }
}

#[cfg(test)]
fn verdict(plate: &Plate) -> (String, Color) {
    let mut buf = [0u8; 32];
    let (text, color) = format_verdict(plate, &mut buf);
    (text.to_owned(), color)
}

fn visit_pace(plate: &Plate, visit: &mut impl FnMut(NoteRef<'_>)) {
    let (need_v, pace_v, is_daily) = (need(plate), plate.pace.unwrap_or(0.0), daily(plate));
    let most = need_v.max(pace_v).max(f64::MIN_POSITIVE);
    let hot = if plate.hurry { CRIMSON } else { LIGHT };
    let mut mine_buf = [0u8; 24];
    let mine = match plate.pace {
        Some(p) => {
            let mut w = StackBuf::new(&mut mine_buf);
            push_speed(&mut w, p, is_daily);
            w.finish()
        }
        None => "",
    };
    let mut can_buf = [0u8; 24];
    let mut w = StackBuf::new(&mut can_buf);
    push_speed(&mut w, need_v, is_daily);
    let can = w.finish();
    visit(NoteRef {
        name: NoteName::Plain("you use"),
        kind: "",
        bar: Some(Bar { share: 100.0 * pace_v / most, color: STONE, alive: false, open: false }),
        text: NoteText::Plain(mine),
        cells: None,
        look: Kind::Plain,
    });
    visit(NoteRef {
        name: NoteName::Plain("you can use"),
        kind: "",
        bar: Some(Bar { share: 100.0 * need_v / most, color: hot, alive: hot == CRIMSON, open: false }),
        text: NoteText::Plain(can),
        cells: None,
        look: Kind::Plain,
    });
}

fn visit_pools(view: &View, dish: &Dish, visit: &mut impl FnMut(NoteRef<'_>)) {
    let shown = dish.plate.as_ref().map(|plate| plate.pool.as_str());
    let mut text_buf = [0u8; 40];
    for pool in &dish.account.quota.pools {
        for window in pool.windows.iter().filter(|window| window.resets_at > view.status.at) {
            let (long, mine) = (window.minutes >= WEEK, shown == Some(pool.name.as_str()));
            let name = match (pool.name.as_str(), long) {
                (_, true) if mine => continue,
                ("all", true) => NoteName::Plain("week"),
                ("all", false) => NoteName::Plain("5 hours"),
                (name, true) => NoteName::Plain(name),
                (name, false) => NoteName::PoolFive(name),
            };
            let mut w = StackBuf::new(&mut text_buf);
            let _ = write!(w, "{:.0}% left, resets ", window.left());
            push_local_buf(&mut w, window.resets_at);
            visit(NoteRef {
                name,
                kind: "",
                bar: Some(Bar { share: window.used, color: FAINT, alive: false, open: false }),
                text: NoteText::Plain(w.finish()),
                cells: None,
                look: Kind::Plain,
            });
        }
    }
}

fn visit_bank(dish: &Dish, visit: &mut impl FnMut(NoteRef<'_>)) {
    let Some(bank) = dish.bank else { return };
    let does = match dish.state {
        _ if bank.now => "use one now",
        _ if bank.free => "keep it, a free reset comes first",
        State::Cooked => "keep it, the 5 hours end first",
        _ => "keep it until this is empty",
    };
    let mut buf = [0u8; 96];
    let mut w = StackBuf::new(&mut buf);
    w.push_i64(bank.count as i64);
    w.push_str_slice(if bank.count == 1 { " reset" } else { " resets" });
    if let Some(at) = bank.minutes {
        w.push_str_slice(", gone in ");
        w.push_span(at);
    }
    w.push_str_slice(": ");
    w.push_str_slice(does);
    visit(NoteRef {
        name: NoteName::Plain("bank"),
        kind: "",
        bar: None,
        text: NoteText::Plain(w.finish()),
        cells: None,
        look: Kind::Plain,
    });
}

fn visit_instead(view: &View, dish: &Dish, visit: &mut impl FnMut(NoteRef<'_>)) {
    let (mut same, mut first) = (None, None);
    for other in view.coders().filter(|other| other.state == State::Cook) {
        if other.account.tool == dish.account.tool {
            same = Some(other);
            break;
        }
        if first.is_none() {
            first = Some(other);
        }
    }
    if let Some(best) = same.or(first) {
        visit(NoteRef {
            name: NoteName::Plain("use instead"),
            kind: "",
            bar: None,
            text: NoteText::Instead(&best.account, &best.why),
            cells: None,
            look: Kind::Plain,
        });
    }
}

pub fn brief(minutes: i64) -> String {
    let mut out = String::with_capacity(8);
    push_brief(&mut out, minutes);
    out
}

#[inline]
fn secs_fast(from: Timestamp, to: Timestamp) -> f64 {
    let secs = to.as_second() - from.as_second();
    if secs < 0 {
        return 0.0;
    }
    let nanos = to.subsec_nanosecond() - from.subsec_nanosecond();
    (secs as f64 + f64::from(nanos) * 1e-9).max(0.0)
}

fn is_active(view: &View, account: &str, name: &str) -> bool {
    view.labs()
        .filter(|dish| dish.account.name == account)
        .filter_map(|dish| dish.account.units.as_ref())
        .any(|units| units.machines.iter().any(|machine| machine.name.as_deref() == Some(name)))
}

fn push_few_buf(buf: &mut StackBuf<'_>, units: f64, sure: bool) {
    if !sure {
        buf.push_byte(b'~');
    }
    if units < 1.0 {
        let _ = write!(buf, "{units:.2}");
    } else {
        let _ = write!(buf, "{units:.1}");
    }
}

fn visit_run_note<'a>(
    name: &'a str,
    kind: &'a str,
    units: Option<(f64, bool)>,
    day: &'a str,
    says: &'a str,
    (mins, color, on): (Option<i64>, Color, bool),
    visit: &mut impl FnMut(NoteRef<'_>),
) {
    let mut units_buf = [0u8; 24];
    let units_str = match units {
        None => "-",
        Some((u, sure)) => {
            let mut w = StackBuf::new(&mut units_buf);
            if on {
                if !sure {
                    w.push_byte(b'~');
                }
                let _ = write!(w, "{u:.2}");
            } else {
                push_few_buf(&mut w, u, sure);
            }
            w.finish()
        }
    };
    let mut time_buf = [0u8; 20];
    let time_str = match mins {
        None => "-",
        Some(0) => "<1m",
        Some(long) => {
            let mut w = StackBuf::new(&mut time_buf);
            w.push_span(long);
            w.finish()
        }
    };
    let share = (100.0 * mins.unwrap_or(0) as f64 / 1440.0).clamp(0.0, 100.0);
    let bar = Bar { share, color, alive: on, open: true };
    visit(NoteRef {
        name: NoteName::Plain(name),
        kind,
        bar: Some(bar),
        text: NoteText::Plain(""),
        cells: Some([units_str, time_str, day, says]),
        look: Kind::Plain,
    });
}

fn visit_on_note(
    view: &View,
    rates: &RateTable<'_>,
    machine: &Machine,
    run: Option<&Run>,
    visit: &mut impl FnMut(NoteRef<'_>),
) {
    let secs = run.map(|run| secs_fast(run.start, view.now));
    let long = secs.map(|secs| secs / 60.0);
    let idle = machine.idle();
    let mut says_buf = [0u8; 20];
    let says = match &machine.doing {
        Some(_) if idle => match run {
            Some(run) => {
                let mut w = StackBuf::new(&mut says_buf);
                w.push_bytes(b"idle ");
                w.push_brief(minutes(run.seen, view.now));
                w.finish()
            }
            None => "idle",
        },
        Some(file) => file.as_str(),
        None => "on",
    };
    let name = machine.name.as_deref().unwrap_or("elsewhere");
    let units = rates.get_per_sec(&machine.kind).zip(secs).map(|((rate_ps, sure), secs)| (rate_ps * secs, sure));
    visit_run_note(
        name,
        &machine.kind,
        units,
        "now",
        says,
        (long.map(|long| long as i64), if idle { CRIMSON } else { AMBER }, true),
        visit,
    );
}

fn visit_past_note(rates: &RateTable<'_>, run: &Run, visit: &mut impl FnMut(NoteRef<'_>)) {
    let end = run.end.unwrap_or(run.seen);
    let secs = secs_fast(run.start, end);
    let long = secs / 60.0;
    let (month, day_num, weekday) = local_mdw(run.start);
    let mut day_buf = [0u8; 12];
    let mut day_w = StackBuf::new(&mut day_buf);
    push_date_d_b(&mut day_w, month, day_num);
    let day = day_w.finish();
    let says = if run.failed { "failed" } else { short_day(weekday) };
    let units = rates.get_per_sec(&run.gpu).map(|(rate_ps, sure)| (rate_ps * secs, sure));
    visit_run_note(&run.name, &run.gpu, units, day, says, (Some(long as i64), STONE, false), visit);
}

fn visit_ghosts(view: &View, dish: &Dish, rates: &RateTable<'_>, visit: &mut impl FnMut(NoteRef<'_>)) {
    let (rate, _) = rates.get(&view.gpu).unwrap_or_default();
    if dish.state != State::Cooked {
        let (does, text) = if dish.account.name == view.picked { ("copy", RUN) } else { ("pick", "") };
        visit(NoteRef {
            name: NoteName::Enter(does),
            kind: "",
            bar: None,
            text: NoteText::Plain(text),
            cells: None,
            look: Kind::Button,
        });
    }
    let mut units_buf = [0u8; 24];
    for (name, hours) in [("an hour", 1.0), ("a night", 8.0), ("a day", 24.0)] {
        let mut w = StackBuf::new(&mut units_buf);
        push_few_buf(&mut w, rate * hours, false);
        let units = w.finish();
        visit(NoteRef {
            name: NoteName::Plain(name),
            kind: &view.gpu,
            bar: Some(Bar { share: 100.0 * hours / 24.0, color: FAINT, alive: true, open: true }),
            text: NoteText::Plain(""),
            cells: Some([units, "", "", ""]),
            look: Kind::Ghost,
        });
    }
}

fn visit_lab(view: &View, dish: &Dish, visit: &mut impl FnMut(NoteRef<'_>)) {
    let machines = dish.account.units.as_ref().map_or(&[][..], |units| &units.machines);
    let shown_machines = machines.len().min(ROWS);
    let need_past = ROWS - shown_machines;
    let mut matched: [Option<&Run>; ROWS] = [None; ROWS];
    let mut past: [Option<&Run>; ROWS] = [None; ROWS];
    let mut past_len = 0usize;
    let mut any_run = false;
    let mut unmatched = machines[..shown_machines].iter().filter(|machine| machine.name.is_some()).count();
    let account = dish.account.name.as_str();
    let mut may_have_active: Option<bool> = (!machines.is_empty()).then_some(true);
    for run in &view.status.runs {
        if run.account != account {
            continue;
        }
        any_run = true;
        if run.end.is_none() {
            if unmatched > 0 {
                for (i, machine) in machines[..shown_machines].iter().enumerate() {
                    if matched[i].is_none() && machine.name.as_deref() == Some(run.name.as_str()) {
                        matched[i] = Some(run);
                        unmatched -= 1;
                    }
                }
            }
            if past_len < need_past {
                let active = *may_have_active.get_or_insert_with(|| {
                    view.labs().any(|d| {
                        d.account.name == account && d.account.units.as_ref().is_some_and(|u| !u.machines.is_empty())
                    })
                });
                if !active || !is_active(view, account, &run.name) {
                    past[past_len] = Some(run);
                    past_len += 1;
                }
            }
            if past_len == need_past && unmatched == 0 {
                break;
            }
        } else if past_len < need_past {
            past[past_len] = Some(run);
            past_len += 1;
            if past_len == need_past && unmatched == 0 {
                break;
            }
        }
    }
    let rates = RateTable::new(view);
    if shown_machines == 0 && !any_run {
        visit_ghosts(view, dish, &rates, visit);
        return;
    }
    let mut emitted = 0usize;
    for (i, machine) in machines[..shown_machines].iter().enumerate() {
        visit_on_note(view, &rates, machine, matched[i], visit);
        emitted += 1;
    }
    for run in past[..past_len].iter().copied().flatten() {
        visit_past_note(&rates, run, visit);
        emitted += 1;
    }
    if emitted == 0 {
        visit_ghosts(view, dish, &rates, visit);
    }
}

pub(crate) fn usage_into(view: &View, dish: &Dish, cells: &mut [f64], count_quarter: bool) -> (usize, usize, f64) {
    let len = cells.len();
    if !count_quarter && len == 0 {
        return (0, 0, 0.0);
    }
    let rates = RateTable::new(view);
    let account = dish.account.name.as_str();
    let now_sec = view.now.as_second();
    let window_start = now_sec.saturating_sub(QUARTER_SECS);
    let len_u64 = len as u64;
    let mut may_have_active: Option<bool> =
        dish.account.units.as_ref().is_some_and(|u| !u.machines.is_empty()).then_some(true);
    let (mut known, mut other, mut units) = (0usize, 0usize, 0.0f64);
    for run in &view.status.runs {
        if run.account != account {
            continue;
        }
        let start_sec = run.start.as_second();
        let in_window = len > 0 && start_sec > window_start;
        if !count_quarter && !in_window {
            continue;
        }
        let cell_idx = if !in_window {
            None
        } else if start_sec >= now_sec {
            Some(len - 1)
        } else {
            let mins = ((now_sec - start_sec) as u64) / 60;
            let ago = ((mins * len_u64) / QUARTER_MINS_U64) as usize;
            len.checked_sub(ago + 1)
        };
        let rate_ps = if rates.empty {
            known_gpu_index(&run.gpu).map(|idx| GPU_PER_SEC[idx])
        } else {
            rates.get_per_sec(&run.gpu).map(|(rate, _)| rate)
        };
        if let Some(rate_ps) = rate_ps {
            let end = match run.end {
                Some(end) => end,
                None => {
                    let active = *may_have_active.get_or_insert_with(|| {
                        view.labs().any(|d| {
                            d.account.name == account
                                && d.account.units.as_ref().is_some_and(|u| !u.machines.is_empty())
                        })
                    });
                    if active && is_active(view, account, &run.name) { view.now } else { run.seen }
                }
            };
            let cost = rate_ps * secs_fast(run.start, end);
            if count_quarter {
                known += 1;
                units += cost;
            }
            if let Some(at) = cell_idx
                && let Some(cell) = cells.get_mut(at)
            {
                *cell += cost.max(0.01);
            }
        } else {
            if count_quarter {
                other += 1;
            }
            if let Some(at) = cell_idx
                && let Some(cell) = cells.get_mut(at)
            {
                *cell += 0.01;
            }
        }
    }
    (known, other, units)
}

pub fn days(view: &View, dish: &Dish, cells: usize) -> Vec<f64> {
    if cells == 0 {
        return Vec::new();
    }
    let mut all = vec![0.0; cells];
    usage_into(view, dish, &mut all, false);
    all
}

pub(crate) fn stack_quarter_sum(known: usize, other: usize, units: f64, buf: &mut [u8]) -> Option<&str> {
    match (known, other) {
        (0, 0) => None,
        (0, _) => Some("-"),
        _ => {
            let mut w = StackBuf::new(buf);
            if units < 10.0 {
                let _ = write!(w, "{units:.1}");
            } else {
                let _ = write!(w, "{units:.0}");
            }
            Some(w.finish())
        }
    }
}

pub(crate) fn quarter_says(known: usize, other: usize) -> String {
    match (known, other) {
        (0, 0) => String::new(),
        (0, 1) => "1 run in 90 days, its units are not known".into(),
        (0, other) => {
            let mut out = String::with_capacity(48);
            push_i64(&mut out, other as i64);
            out.push_str(" runs in 90 days, their units are not known");
            out
        }
        (known, 0) => {
            let mut out = String::with_capacity(32);
            out.push_str("units of ");
            push_i64(&mut out, known as i64);
            out.push_str(if known == 1 { " run in 90 days" } else { " runs in 90 days" });
            out
        }
        (known, other) => {
            let mut out = String::with_capacity(56);
            out.push_str("units of ");
            push_i64(&mut out, known as i64);
            out.push_str(if known == 1 {
                " run in 90 days, not known for "
            } else {
                " runs in 90 days, not known for "
            });
            push_i64(&mut out, other as i64);
            out.push_str(" more");
            out
        }
    }
}

pub fn quarter(view: &View, dish: &Dish) -> Option<(String, String)> {
    let (known, other, units) = usage_into(view, dish, &mut [], true);
    let mut sum_buf = [0u8; 24];
    let sum = stack_quarter_sum(known, other, units, &mut sum_buf)?;
    Some((sum.to_owned(), quarter_says(known, other)))
}

pub(crate) fn plan_ref<'a>(view: &'a View, account: &'a Account) -> Option<&'a str> {
    account.plan.as_deref().or_else(|| twin(view, account, Tool::Agy)?.plan.as_deref())
}

pub fn plan(view: &View, account: &Account) -> Option<String> {
    plan_ref(view, account).map(str::to_owned)
}

pub(crate) fn heading_ref<'a>(dish: &'a Dish, verdict_buf: &'a mut [u8]) -> (&'static str, &'a str, Color) {
    if dish.account.units.is_some() && dish.account.signed_in {
        return ("USAGE", "", BONE);
    }
    match (dish.state, &dish.plate) {
        (State::Cook, Some(plate)) => {
            let (text, color) = format_verdict(plate, verdict_buf);
            ("PACE", text, color)
        }
        (State::Out, _) => ("SIGNED OUT", "", BONE),
        (_, Some(_)) => ("LIMITS", "", BONE),
        _ => ("LIMITS", &dish.why, BONE),
    }
}

pub fn heading(dish: &Dish) -> (&'static str, String, Color) {
    let mut buf = [0u8; 32];
    let (title, text, color) = heading_ref(dish, &mut buf);
    (title, text.to_owned(), color)
}

fn twin<'a>(view: &'a View, account: &Account, tool: Tool) -> Option<&'a Account> {
    let email = account.email.as_ref()?;
    let mut all = view.all.iter().map(|dish| &dish.account);
    all.find(|other| other.tool == tool && other.email.as_ref() == Some(email))
}

pub(crate) fn visit_notes(view: &View, dish: &Dish, mut visit: impl FnMut(NoteRef<'_>)) {
    if dish.account.units.is_some() && dish.account.signed_in {
        visit_lab(view, dish, &mut visit);
        return;
    }
    match (dish.state, &dish.plate) {
        (State::Cook, Some(plate)) => {
            visit_pace(plate, &mut visit);
            visit_bank(dish, &mut visit);
        }
        (State::Cooked, _) => {
            visit_bank(dish, &mut visit);
            visit_instead(view, dish, &mut visit);
        }
        (State::Out, _) => {
            visit(NoteRef {
                name: NoteName::Enter("sign in"),
                kind: "",
                bar: None,
                text: NoteText::Plain("opens your browser, your other logins stay as they are"),
                cells: None,
                look: Kind::Button,
            });
            visit(NoteRef {
                name: NoteName::Plain(" Delete  hide"),
                kind: "",
                bar: None,
                text: NoteText::Plain("its folder stays"),
                cells: None,
                look: Kind::Plain,
            });
            if dish.account.tool != Tool::Colab {
                visit_instead(view, dish, &mut visit);
            }
            return;
        }
        (State::Unread, _) => visit(NoteRef {
            name: NoteName::Plain("run"),
            kind: "",
            bar: None,
            text: NoteText::Plain("cook doctor, it says what is wrong"),
            cells: None,
            look: Kind::Plain,
        }),
        _ => {}
    }
    visit_pools(view, dish, &mut visit);
}

pub fn notes(view: &View, dish: &Dish) -> Vec<Note> {
    let cap = if dish.account.units.is_some() && dish.account.signed_in {
        6
    } else {
        6.max(3 + dish.account.quota.pools.iter().map(|pool| pool.windows.len()).sum::<usize>())
    };
    let mut out = Vec::with_capacity(cap);
    visit_notes(view, dish, |note| out.push(note.into_note()));
    out
}

fn under(dish: &Dish, tab: Option<Tool>) -> bool {
    dish.account.signed_in && within(tab, dish.account.tool)
}

pub fn week(view: &View, tab: Option<Tool>, from: i64, to: i64) -> String {
    let after = |minutes: i64| view.status.at + SignedDuration::from_mins(minutes);
    let ends = |dish: &Dish| match (&dish.plate, &dish.account.units) {
        (Some(plate), _) => (from..to).contains(&plate.minutes).then_some(plate.ends),
        (None, units) => units.as_ref()?.lasts().filter(|at| (from..to).contains(at)).map(after),
    };
    let mut resets: Vec<(Timestamp, &Dish)> =
        view.all.iter().filter(|dish| under(dish, tab)).filter_map(|dish| Some((ends(dish)?, dish))).collect();
    resets.sort_by(|(a_at, a_dish), (b_at, b_dish)| {
        a_at.cmp(b_at).then_with(|| {
            if tab.is_none() {
                a_dish
                    .account
                    .tool
                    .name()
                    .cmp(b_dish.account.tool.name())
                    .then_with(|| a_dish.account.name.cmp(&b_dish.account.name))
            } else {
                a_dish.account.name.cmp(&b_dish.account.name)
            }
        })
    });
    if resets.is_empty() {
        let mut out = String::with_capacity(12);
        push_date_a_d_b_str(&mut out, after((from + to) / 2));
        return out;
    }
    let mut days: Vec<(String, Vec<&Dish>)> = Vec::new();
    let mut day_buf = String::with_capacity(12);
    for (at, dish) in resets {
        day_buf.clear();
        push_date_a_d_b_str(&mut day_buf, at);
        match days.last_mut().filter(|(last, _)| last == &day_buf) {
            Some((_, names)) => names.push(dish),
            None => days.push((day_buf.clone(), vec![dish])),
        }
    }
    let colab = tab == Some(Tool::Colab);
    let mut out = String::with_capacity(days.len() * 40);
    for (i, (day, dishes)) in days.iter().enumerate() {
        if i > 0 {
            out.push_str("; ");
        }
        out.push_str(day);
        out.push_str(", ");
        for (j, dish) in dishes.iter().enumerate() {
            if j > 0 {
                out.push_str(" and ");
            }
            if tab.is_none() {
                push_title(&mut out, &dish.account);
            } else {
                out.push_str(&dish.account.name);
            }
        }
        out.push(' ');
        out.push_str(match (colab, dishes.len() > 1) {
            (true, true) => "run dry",
            (true, false) => "runs dry",
            (false, true) => "start fresh",
            (false, false) => "starts fresh",
        });
    }
    out
}

fn ahead_mark(dish: &Dish, tab: Option<Tool>) -> Option<(i64, Color)> {
    let mark = match (&dish.plate, &dish.account.units) {
        (Some(plate), _) => (
            plate.minutes,
            match plate.deadline {
                _ if plate.hurry && tab.is_none() => CRIMSON,
                Deadline::Everyone => STEEL,
                _ if plate.hurry => CRIMSON,
                _ if dish.waste() >= 1.0 => LIGHT,
                _ => STONE,
            },
        ),
        (None, Some(units)) => (units.lasts()?, AMBER),
        _ => return None,
    };
    (mark.0 <= WEEK).then_some(mark)
}

fn sort_marks(marks: &mut [(i64, Color)]) {
    if marks.len() > 1 {
        marks.sort_by_key(|(at, color)| {
            let rank = match *color {
                STONE => 1u8,
                LIGHT => 2,
                CRIMSON => 3,
                _ => 0,
            };
            (rank, *at)
        });
    }
}

pub fn ahead(view: &View, tab: Option<Tool>) -> Vec<(i64, Color)> {
    let mut marks: Vec<(i64, Color)> =
        view.all.iter().filter(|dish| under(dish, tab)).filter_map(|dish| ahead_mark(dish, tab)).collect();
    sort_marks(&mut marks);
    marks
}

pub fn aheads(view: &View, stops: &[Option<Tool>]) -> Vec<Vec<(i64, Color)>> {
    let mut groups = vec![Vec::new(); stops.len()];
    for dish in view.all.iter().filter(|dish| dish.account.signed_in) {
        for (stop, marks) in stops.iter().zip(&mut groups) {
            if within(*stop, dish.account.tool)
                && let Some(mark) = ahead_mark(dish, *stop)
            {
                marks.push(mark);
            }
        }
    }
    for marks in &mut groups {
        sort_marks(marks);
    }
    groups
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
        let day = |hours: i64| crate::quota::date(view.status.at + SignedDuration::from_hours(hours), "%a %-d %b");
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
            let mut out = String::new();
            visit_bank(&view.all[0], &mut |note| out = note.text.into_string());
            out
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
