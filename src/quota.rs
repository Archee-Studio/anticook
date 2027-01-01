use std::{cell::Cell, path::PathBuf, sync::OnceLock};

use jiff::{Timestamp, tz::TimeZone};
use serde::{Deserialize, Serialize, Serializer};

use crate::runs::Run;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gpu {
    pub name: &'static str,
    pub rate: f64,
}

pub const GPUS: [Gpu; 5] = [
    Gpu { name: "T4", rate: 1.2 },
    Gpu { name: "L4", rate: 1.9 },
    Gpu { name: "A100", rate: 7.0 },
    Gpu { name: "G4", rate: 12.0 },
    Gpu { name: "H100", rate: 18.0 },
];

pub const WEEK: i64 = 7 * 24 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tool {
    Claude,
    Codex,
    Agy,
    Colab,
}

impl Tool {
    pub const ALL: [Tool; 4] = [Tool::Claude, Tool::Codex, Tool::Agy, Tool::Colab];
}

fn deserialize_opt_timestamp<'de, D>(de: D) -> Result<Option<Timestamp>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct OptStamp;

    impl<'de> serde::de::Visitor<'de> for OptStamp {
        type Value = Option<Timestamp>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a timestamp string or null")
        }

        fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_some<D: serde::Deserializer<'de>>(self, de: D) -> Result<Self::Value, D::Error> {
            crate::runs::deserialize_timestamp(de).map(Some)
        }
    }

    de.deserialize_option(OptStamp)
}

#[inline]
pub(crate) fn format_rfc3339_utc(ts: Timestamp, buf: &mut [u8; 32]) -> Option<&str> {
    let nanos = ts.subsec_nanosecond();
    if nanos < 0 {
        return None;
    }
    let secs = ts.as_second();
    let (days, sod) = if secs >= 0 {
        let u = secs as u64;
        ((u / 86_400) as i64, (u % 86_400) as u32)
    } else {
        (secs.div_euclid(86_400), secs.rem_euclid(86_400) as u32)
    };
    let z = days + 719_468;
    let (era, doe) = if z >= 0 {
        let uz = z as u64;
        ((uz / 146_097) as i64, (uz % 146_097) as u32)
    } else {
        let era = z.div_euclid(146_097);
        (era, (z - era * 146_097) as u32)
    };
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = i64::from(yoe) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as usize;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as usize;
    let year = y + i64::from(month <= 2);
    if !(0..=9999).contains(&year) {
        return None;
    }
    let year = year as usize;
    let hour = (sod / 3_600) as usize;
    let rem = sod % 3_600;
    let minute = (rem / 60) as usize;
    let second = (rem % 60) as usize;
    let put2 = |dst: &mut [u8; 32], at: usize, val: usize| {
        let i = val * 2;
        dst[at..at + 2].copy_from_slice(&TWO_BYTES[i..i + 2]);
    };
    put2(buf, 0, year / 100);
    put2(buf, 2, year % 100);
    buf[4] = b'-';
    put2(buf, 5, month);
    buf[7] = b'-';
    put2(buf, 8, day);
    buf[10] = b'T';
    put2(buf, 11, hour);
    buf[13] = b':';
    put2(buf, 14, minute);
    buf[16] = b':';
    put2(buf, 17, second);
    let len = if nanos == 0 {
        buf[19] = b'Z';
        20
    } else {
        buf[19] = b'.';
        let mut n = nanos as u32;
        let mut i = 29;
        while i > 20 {
            i -= 1;
            buf[i] = b'0' + (n % 10) as u8;
            n /= 10;
        }
        let mut end = 29;
        while end > 20 && buf[end - 1] == b'0' {
            end -= 1;
        }
        buf[end] = b'Z';
        end + 1
    };
    std::str::from_utf8(&buf[..len]).ok()
}

pub(crate) fn serialize_timestamp<S: Serializer>(ts: &Timestamp, s: S) -> Result<S::Ok, S::Error> {
    let mut buf = [0u8; 32];
    if let Some(text) = format_rfc3339_utc(*ts, &mut buf) { s.serialize_str(text) } else { ts.serialize(s) }
}

pub(crate) fn serialize_opt_timestamp<S: Serializer>(ts: &Option<Timestamp>, s: S) -> Result<S::Ok, S::Error> {
    match ts {
        Some(ts) => {
            let mut buf = [0u8; 32];
            if let Some(text) = format_rfc3339_utc(*ts, &mut buf) {
                s.serialize_some(text)
            } else {
                s.serialize_some(ts)
            }
        }
        None => s.serialize_none(),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Window {
    pub minutes: i64,
    pub used: f64,
    #[serde(serialize_with = "serialize_timestamp", deserialize_with = "crate::runs::deserialize_timestamp")]
    pub resets_at: Timestamp,
}

impl Window {
    #[inline]
    pub fn left(&self) -> f64 {
        (100.0 - self.used).clamp(0.0, 100.0)
    }
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Pool {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part_of: Option<String>,
    pub windows: Vec<Window>,
}

impl Clone for Pool {
    fn clone(&self) -> Self {
        Self { name: self.name.clone(), part_of: self.part_of.clone(), windows: self.windows.clone() }
    }

    fn clone_from(&mut self, source: &Self) {
        self.name.clone_from(&source.name);
        self.part_of.clone_from(&source.part_of);
        self.windows.clone_from(&source.windows);
    }
}

impl Pool {
    #[inline]
    pub fn long(&self) -> Option<&Window> {
        self.windows.iter().max_by_key(|window| window.minutes)
    }

    #[inline]
    pub fn short(&self) -> Option<&Window> {
        self.windows.iter().min_by_key(|window| window.minutes).filter(|_| self.windows.len() > 1)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Banked {
    #[serde(serialize_with = "serialize_opt_timestamp", deserialize_with = "deserialize_opt_timestamp")]
    pub expires_at: Option<Timestamp>,
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Quota {
    pub pools: Vec<Pool>,
    pub banked: Vec<Banked>,
}

impl Clone for Quota {
    fn clone(&self) -> Self {
        Self { pools: self.pools.clone(), banked: self.banked.clone() }
    }

    fn clone_from(&mut self, source: &Self) {
        self.pools.clone_from(&source.pools);
        self.banked.clone_from(&source.banked);
    }
}

impl Quota {
    #[inline]
    pub fn add(&mut self, name: String, window: Window) {
        if let Some(pool) = self.pools.iter_mut().find(|pool| pool.name == name) {
            pool.windows.push(window);
        } else {
            if self.pools.is_empty() {
                self.pools.reserve(4);
            }
            let part_of = (name != "all").then(|| String::from("all"));
            let mut windows = Vec::with_capacity(2);
            windows.push(window);
            self.pools.push(Pool { part_of, name, windows });
        }
    }
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Machine {
    pub name: Option<String>,
    pub id: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doing: Option<String>,
}

impl Clone for Machine {
    fn clone(&self) -> Self {
        Self { name: self.name.clone(), id: self.id.clone(), kind: self.kind.clone(), doing: self.doing.clone() }
    }

    fn clone_from(&mut self, source: &Self) {
        self.name.clone_from(&source.name);
        self.id.clone_from(&source.id);
        self.kind.clone_from(&source.kind);
        self.doing.clone_from(&source.doing);
    }
}

impl Machine {
    #[inline]
    pub fn idle(&self) -> bool {
        self.doing.as_ref().is_some_and(String::is_empty)
    }
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Units {
    pub left: f64,
    pub rate: f64,
    pub on: usize,
    #[serde(default)]
    pub machines: Vec<Machine>,
}

impl Clone for Units {
    fn clone(&self) -> Self {
        Self { left: self.left, rate: self.rate, on: self.on, machines: self.machines.clone() }
    }

    fn clone_from(&mut self, source: &Self) {
        self.left = source.left;
        self.rate = source.rate;
        self.on = source.on;
        self.machines.clone_from(&source.machines);
    }
}

impl Units {
    #[inline]
    pub fn lasts(&self) -> Option<i64> {
        (self.rate > 0.0).then_some((self.left / self.rate * 60.0) as i64)
    }

    #[inline]
    pub(crate) fn push_kinds(&self, out: &mut String) {
        match &self.machines[..] {
            [] => {
                push_i64(out, self.on as i64);
                out.push_str(if self.on == 1 { " machine" } else { " machines" });
            }
            [first, rest @ ..] => {
                out.push_str(&first.kind);
                for machine in rest {
                    out.push_str(", ");
                    out.push_str(&machine.kind);
                }
            }
        }
    }

    pub fn kinds(&self) -> String {
        match &self.machines[..] {
            [] => {
                let mut out = String::with_capacity(12);
                self.push_kinds(&mut out);
                out
            }
            [only] => only.kind.clone(),
            [first, rest @ ..] => {
                let cap = first.kind.len() + rest.iter().map(|machine| 2 + machine.kind.len()).sum::<usize>();
                let mut out = String::with_capacity(cap);
                out.push_str(&first.kind);
                for machine in rest {
                    out.push_str(", ");
                    out.push_str(&machine.kind);
                }
                out
            }
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Account {
    pub tool: Tool,
    pub name: String,
    pub email: Option<String>,
    pub plan: Option<String>,
    pub signed_in: bool,
    #[serde(serialize_with = "serialize_opt_timestamp", deserialize_with = "deserialize_opt_timestamp")]
    pub login_until: Option<Timestamp>,
    pub last: bool,
    #[serde(serialize_with = "serialize_timestamp", deserialize_with = "crate::runs::deserialize_timestamp")]
    pub read_at: Timestamp,
    pub trouble: Option<String>,
    #[serde(default)]
    pub home: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub units: Option<Units>,
    #[serde(skip)]
    pub hidden: bool,
    #[serde(skip)]
    pub reading: bool,
    #[serde(flatten)]
    pub quota: Quota,
}

impl Clone for Account {
    fn clone(&self) -> Self {
        Self {
            tool: self.tool,
            name: self.name.clone(),
            email: self.email.clone(),
            plan: self.plan.clone(),
            signed_in: self.signed_in,
            login_until: self.login_until,
            last: self.last,
            read_at: self.read_at,
            trouble: self.trouble.clone(),
            home: self.home.clone(),
            units: self.units.clone(),
            hidden: self.hidden,
            reading: self.reading,
            quota: self.quota.clone(),
        }
    }

    fn clone_from(&mut self, source: &Self) {
        self.tool = source.tool;
        self.name.clone_from(&source.name);
        self.email.clone_from(&source.email);
        self.plan.clone_from(&source.plan);
        self.signed_in = source.signed_in;
        self.login_until = source.login_until;
        self.last = source.last;
        self.read_at = source.read_at;
        self.trouble.clone_from(&source.trouble);
        self.home.clone_from(&source.home);
        self.units.clone_from(&source.units);
        self.hidden = source.hidden;
        self.reading = source.reading;
        self.quota.clone_from(&source.quota);
    }
}

impl Account {
    pub fn blank(tool: Tool, name: String, home: Option<PathBuf>) -> Self {
        Self {
            tool,
            name,
            email: None,
            plan: None,
            signed_in: true,
            login_until: None,
            last: false,
            read_at: Timestamp::UNIX_EPOCH,
            trouble: None,
            home,
            units: None,
            hidden: false,
            reading: true,
            quota: Quota::default(),
        }
    }

    pub fn title(&self) -> String {
        format!("{} {}", self.tool.name(), self.name)
    }

    #[inline]
    pub fn same(&self, other: &Self) -> bool {
        self.tool == other.tool && self.name == other.name
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Reset {
    pub tool: Tool,
    #[serde(serialize_with = "serialize_timestamp", deserialize_with = "crate::runs::deserialize_timestamp")]
    pub at: Timestamp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Odds {
    pub tool: Tool,
    pub day: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct News {
    #[serde(default, serialize_with = "serialize_opt_timestamp", deserialize_with = "deserialize_opt_timestamp")]
    pub read_at: Option<Timestamp>,
    pub offline: bool,
    pub resets: Vec<Reset>,
    pub odds: Vec<Odds>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Status {
    pub version: u32,
    #[serde(serialize_with = "serialize_timestamp", deserialize_with = "crate::runs::deserialize_timestamp")]
    pub at: Timestamp,
    pub news: News,
    #[serde(default)]
    pub runs: Vec<Run>,
    pub accounts: Vec<Account>,
}

#[inline]
pub fn masked(email: &str, hide: char) -> String {
    let bytes = email.as_bytes();
    let (name, place) = match bytes.iter().position(|&b| b == b'@') {
        Some(at) => (&email[..at], &email[at + 1..]),
        None => (email, ""),
    };
    let nb = name.as_bytes();
    let pb = place.as_bytes();
    let n0 = nb.first().copied().unwrap_or(0);
    let nl = nb.last().copied().unwrap_or(0);
    let p0 = pb.first().copied().unwrap_or(0);
    let p1 = pb.get(1).copied().unwrap_or(0);
    let mut hbuf = [0u8; 8];
    let hh = match hide {
        '•' => "••",
        '*' => "**",
        _ => {
            let len = hide.encode_utf8(&mut hbuf[..4]).len();
            hbuf.copy_within(..len, len);
            std::str::from_utf8(&hbuf[..len * 2]).unwrap_or("")
        }
    };
    if (n0 | nl | p0 | p1) < 0x80 {
        let p_show = pb.len().min(2);
        let n_edges = usize::from(!nb.is_empty()) + usize::from(nb.len() > 1);
        let mut out = String::with_capacity(n_edges + 1 + p_show + hh.len() * 2);
        if !nb.is_empty() {
            out.push(n0 as char);
        }
        out.push_str(hh);
        if nb.len() > 1 {
            out.push(nl as char);
        }
        out.push('@');
        if p_show >= 1 {
            out.push(p0 as char);
            if p_show == 2 {
                out.push(p1 as char);
            }
        }
        out.push_str(hh);
        return out;
    }
    let mut out = String::with_capacity(17 + 2 * hh.len());
    let mut name_chars = name.chars();
    if let Some(first) = name_chars.next() {
        out.push(first);
    }
    out.push_str(hh);
    if let Some(last) = name_chars.next_back() {
        out.push(last);
    }
    out.push('@');
    let mut place_chars = place.chars();
    if let Some(first) = place_chars.next() {
        out.push(first);
        if let Some(second) = place_chars.next() {
            out.push(second);
        }
    }
    out.push_str(hh);
    out
}

#[inline]
pub fn minutes(from: Timestamp, to: Timestamp) -> i64 {
    (to.as_second() - from.as_second()).max(0) / 60
}

const TWO_BYTES: &[u8; 200] = b"00010203040506070809101112131415161718192021222324252627282930313233343536373839404142434445464748495051525354555657585960616263646566676869707172737475767778798081828384858687888990919293949596979899";

const ONE_STR: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];

pub(crate) const TWO_STR: [&str; 100] = [
    "00", "01", "02", "03", "04", "05", "06", "07", "08", "09", "10", "11", "12", "13", "14", "15", "16", "17", "18",
    "19", "20", "21", "22", "23", "24", "25", "26", "27", "28", "29", "30", "31", "32", "33", "34", "35", "36", "37",
    "38", "39", "40", "41", "42", "43", "44", "45", "46", "47", "48", "49", "50", "51", "52", "53", "54", "55", "56",
    "57", "58", "59", "60", "61", "62", "63", "64", "65", "66", "67", "68", "69", "70", "71", "72", "73", "74", "75",
    "76", "77", "78", "79", "80", "81", "82", "83", "84", "85", "86", "87", "88", "89", "90", "91", "92", "93", "94",
    "95", "96", "97", "98", "99",
];

const DAY_STR: [&str; 32] = [
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16", "17", "18", "19", "20",
    "21", "22", "23", "24", "25", "26", "27", "28", "29", "30", "31",
];

const SMALL_STR: [&str; 100] = [
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16", "17", "18", "19", "20",
    "21", "22", "23", "24", "25", "26", "27", "28", "29", "30", "31", "32", "33", "34", "35", "36", "37", "38", "39",
    "40", "41", "42", "43", "44", "45", "46", "47", "48", "49", "50", "51", "52", "53", "54", "55", "56", "57", "58",
    "59", "60", "61", "62", "63", "64", "65", "66", "67", "68", "69", "70", "71", "72", "73", "74", "75", "76", "77",
    "78", "79", "80", "81", "82", "83", "84", "85", "86", "87", "88", "89", "90", "91", "92", "93", "94", "95", "96",
    "97", "98", "99",
];

#[inline]
pub(crate) fn push_two(out: &mut String, value: u8) {
    out.push_str(TWO_STR[usize::from(value.min(99))]);
}

#[cold]
#[inline(never)]
fn push_i64_slow(out: &mut String, value: i64) {
    if value < 0 {
        out.push('-');
    }
    let mut n = value.unsigned_abs();
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    while n >= 100 {
        let pair = TWO_STR[(n % 100) as usize].as_bytes();
        n /= 100;
        i -= 2;
        buf[i] = pair[0];
        buf[i + 1] = pair[1];
    }
    if n >= 10 {
        let pair = TWO_STR[n as usize].as_bytes();
        i -= 2;
        buf[i] = pair[0];
        buf[i + 1] = pair[1];
    } else {
        i -= 1;
        buf[i] = b'0' + n as u8;
    }
    if let Ok(digits) = std::str::from_utf8(&buf[i..]) {
        out.push_str(digits);
    }
}

#[inline]
pub(crate) fn push_i64(out: &mut String, value: i64) {
    if (0..100).contains(&value) {
        out.push_str(SMALL_STR[value as usize]);
        return;
    }
    if (100..10_000).contains(&value) {
        let v = value as usize;
        out.push_str(SMALL_STR[v / 100]);
        out.push_str(TWO_STR[v % 100]);
        return;
    }
    push_i64_slow(out, value);
}

#[cold]
#[inline(never)]
fn push_span_neg(out: &mut String, minutes: i64) {
    let days = minutes / 1440;
    let hours = minutes % 1440 / 60;
    let rest = minutes % 60;
    match (days, hours) {
        (0, 0) => {
            push_i64(out, rest);
            out.push('m');
        }
        (0, _) if hours < 10 => {
            push_i64(out, hours);
            out.push_str("h ");
            if (0..10).contains(&rest) {
                out.push('0');
            }
            push_i64(out, rest);
            out.push('m');
        }
        (0, _) => {
            push_i64(out, hours);
            out.push('h');
        }
        _ => {
            push_i64(out, days);
            out.push_str("d ");
            push_i64(out, hours);
            out.push('h');
        }
    }
}

#[inline]
pub(crate) fn push_span(out: &mut String, minutes: i64) {
    if minutes >= 0 {
        let m = minutes as u64;
        if m < 60 {
            out.push_str(SMALL_STR[m as usize]);
            out.push('m');
            return;
        }
        if m < 1440 {
            let hours = m / 60;
            if hours < 10 {
                let rest = m - hours * 60;
                out.push_str(ONE_STR[hours as usize]);
                out.push_str("h ");
                out.push_str(TWO_STR[rest as usize]);
                out.push('m');
            } else {
                out.push_str(TWO_STR[hours as usize]);
                out.push('h');
            }
            return;
        }
        let days = m / 1440;
        let hours = (m - days * 1440) / 60;
        if days < 100 {
            out.push_str(SMALL_STR[days as usize]);
        } else {
            push_i64(out, days as i64);
        }
        out.push_str("d ");
        out.push_str(SMALL_STR[hours as usize]);
        out.push('h');
        return;
    }
    push_span_neg(out, minutes);
}

#[inline]
pub fn span(minutes: i64) -> String {
    let cap = if (0..1_440_000).contains(&minutes) { 8 } else { 12 };
    let mut out = String::with_capacity(cap);
    push_span(&mut out, minutes);
    out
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
    let probe = at.checked_add(jiff::SignedDuration::from_secs(1)).unwrap_or(at);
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

struct LocalParts {
    year: i16,
    month: u8,
    day: u8,
    weekday: u8,
    hour: u8,
    minute: u8,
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
fn local_parts(at: Timestamp) -> LocalParts {
    let (days, weekday, hour, minute) = local_hm(at);
    let z = days + 719_468;
    let (era, doe) = if z >= 0 {
        let uz = z as u64;
        ((uz / 146_097) as i64, (uz % 146_097) as u32)
    } else {
        let era = z.div_euclid(146_097);
        (era, (z - era * 146_097) as u32)
    };
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = i64::from(yoe) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
    let year = (y + i64::from(month <= 2)) as i16;
    LocalParts { year, month, day, weekday, hour, minute }
}

const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

#[inline]
fn short_day(weekday: u8) -> &'static str {
    WEEKDAYS.get(usize::from(weekday)).copied().unwrap_or("")
}

#[inline]
fn short_month(month: u8) -> &'static str {
    MONTHS.get(usize::from(month.wrapping_sub(1))).copied().unwrap_or("")
}

#[inline]
fn push_day(out: &mut String, day: u8) {
    out.push_str(DAY_STR[usize::from(day.min(31))]);
}

#[inline]
fn push_time(out: &mut String, hour: u8, minute: u8) {
    out.push_str(TWO_STR[usize::from(hour.min(23))]);
    out.push(':');
    out.push_str(TWO_STR[usize::from(minute.min(59))]);
}

#[inline]
pub fn local(at: Timestamp) -> String {
    let (_, weekday, hour, minute) = local_hm(at);
    let mut out = String::with_capacity(9);
    out.push_str(short_day(weekday));
    out.push(' ');
    push_time(&mut out, hour, minute);
    out
}

#[inline]
pub fn date(at: Timestamp, shape: &str) -> String {
    match shape {
        "%a %H:%M" => local(at),
        "%a" => {
            let (_, weekday, _, _) = local_hm(at);
            String::from(short_day(weekday))
        }
        "%H:%M" => {
            let (_, _, hour, minute) = local_hm(at);
            let mut out = String::with_capacity(5);
            push_time(&mut out, hour, minute);
            out
        }
        "%a %-d %b %H:%M" => {
            let dt = local_parts(at);
            let mut out = String::with_capacity(16);
            out.push_str(short_day(dt.weekday));
            out.push(' ');
            push_day(&mut out, dt.day);
            out.push(' ');
            out.push_str(short_month(dt.month));
            out.push(' ');
            push_time(&mut out, dt.hour, dt.minute);
            out
        }
        "%-d %b %Y, %a" => {
            let dt = local_parts(at);
            if !(0..=9999).contains(&dt.year) {
                return at.to_zoned_datetime(system_zone().clone()).strftime(shape).to_string();
            }
            let y = dt.year as u16;
            let mut out = String::with_capacity(16);
            push_day(&mut out, dt.day);
            out.push(' ');
            out.push_str(short_month(dt.month));
            out.push(' ');
            push_two(&mut out, (y / 100) as u8);
            push_two(&mut out, (y % 100) as u8);
            out.push_str(", ");
            out.push_str(short_day(dt.weekday));
            out
        }
        "%a %-d %b" => {
            let dt = local_parts(at);
            let mut out = String::with_capacity(10);
            out.push_str(short_day(dt.weekday));
            out.push(' ');
            push_day(&mut out, dt.day);
            out.push(' ');
            out.push_str(short_month(dt.month));
            out
        }
        "%-d %b" => {
            let dt = local_parts(at);
            let mut out = String::with_capacity(6);
            push_day(&mut out, dt.day);
            out.push(' ');
            out.push_str(short_month(dt.month));
            out
        }
        "%b %-d %H:%M" => {
            let dt = local_parts(at);
            let mut out = String::with_capacity(12);
            out.push_str(short_month(dt.month));
            out.push(' ');
            push_day(&mut out, dt.day);
            out.push(' ');
            push_time(&mut out, dt.hour, dt.minute);
            out
        }
        "%b %-d" => {
            let dt = local_parts(at);
            let mut out = String::with_capacity(6);
            out.push_str(short_month(dt.month));
            out.push(' ');
            push_day(&mut out, dt.day);
            out
        }
        _ => at.to_zoned_datetime(system_zone().clone()).strftime(shape).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_masked_email_shows_its_ends_only() {
        assert_eq!(masked("chef@example.com", '•'), "c••f@ex••");
        assert_eq!(masked("c@example.com", '*'), "c**@ex**");
        assert_eq!(masked("chef", '•'), "c••f@••");
        assert_eq!(masked("", '*'), "**@**");
        assert_eq!(masked("@example.com", '*'), "**@ex**");
        assert_eq!(masked("ab@c", '•'), "a••b@c••");
        assert_eq!(masked("éàü@ök.de", '•'), "é••ü@ök••");
    }

    #[test]
    fn span_formats_all_ranges_and_signs() {
        for value in [0, 5, 59, 60, 65, 560, 599, 600, 1439, 1440, 1500, 10_080, -5, -65, -120, -1500, i64::MIN] {
            let (days, hours, rest) = (value / 1440, value % 1440 / 60, value % 60);
            let expected = match (days, hours) {
                (0, 0) => format!("{rest}m"),
                (0, _) if hours < 10 => format!("{hours}h {rest:02}m"),
                (0, _) => format!("{hours}h"),
                _ => format!("{days}d {hours}h"),
            };
            assert_eq!(span(value), expected, "{value}");
        }
    }

    #[test]
    fn date_fast_paths_match_strftime() {
        let shapes = [
            "%a %H:%M",
            "%a %-d %b %H:%M",
            "%-d %b %Y, %a",
            "%a %-d %b",
            "%-d %b",
            "%b %-d %H:%M",
            "%b %-d",
            "%a",
            "%H:%M",
            "%Y-%m-%d",
        ];
        let base = Timestamp::constant(1_767_225_600, 0);
        let zone = TimeZone::system();
        for step in 0..37 {
            let at = base + jiff::SignedDuration::from_secs(step * (31 * 86_400 / 3 + 3_720));
            let zoned = at.to_zoned_datetime(zone.clone());
            for shape in shapes {
                assert_eq!(date(at, shape), zoned.strftime(shape).to_string(), "{shape} @ {at}");
            }
            assert_eq!(local(at), zoned.strftime("%a %H:%M").to_string());
        }
    }

    #[test]
    fn serialize_timestamp_matches_jiff_json() {
        #[derive(Serialize)]
        struct Boxed {
            #[serde(serialize_with = "serialize_timestamp")]
            ts: Timestamp,
            #[serde(serialize_with = "serialize_opt_timestamp")]
            opt: Option<Timestamp>,
        }
        #[derive(Serialize)]
        struct Plain {
            ts: Timestamp,
            opt: Option<Timestamp>,
        }
        let samples = [
            Timestamp::UNIX_EPOCH,
            Timestamp::new(1_797_569_191, 120_000_000).unwrap_or(Timestamp::UNIX_EPOCH),
            Timestamp::new(1_797_569_191, 1).unwrap_or(Timestamp::UNIX_EPOCH),
            Timestamp::new(1_797_569_191, 999_999_999).unwrap_or(Timestamp::UNIX_EPOCH),
            Timestamp::new(1_797_569_191, 500_000_000).unwrap_or(Timestamp::UNIX_EPOCH),
            Timestamp::new(-1, 0).unwrap_or(Timestamp::UNIX_EPOCH),
            Timestamp::new(-1, -500_000_000).unwrap_or(Timestamp::UNIX_EPOCH),
            Timestamp::new(-86_400 * 365 * 2000, 0).unwrap_or(Timestamp::UNIX_EPOCH),
            Timestamp::new(86_400 * 365 * 10_000, 0).unwrap_or(Timestamp::UNIX_EPOCH),
            Timestamp::now(),
        ];
        for ts in samples {
            for opt in [None, Some(ts)] {
                let fast = serde_json::to_string(&Boxed { ts, opt }).unwrap_or_default();
                let plain = serde_json::to_string(&Plain { ts, opt }).unwrap_or_default();
                assert_eq!(fast, plain, "{ts} {opt:?}");
            }
        }
    }
}
