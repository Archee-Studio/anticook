use std::{
    borrow::Cow,
    cell::RefCell,
    collections::BTreeSet,
    fmt, fs,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};

use jiff::{
    Span, Timestamp, ToSpan, civil,
    tz::{TimeZone, TimeZoneDatabase},
};
use serde::{
    Deserialize, Deserializer,
    de::{DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor},
};
use serde_json::Value;

use super::{
    Home, Trouble,
    manual::{App, Manual},
    window,
};
use crate::{
    quota::{Account, Pool, Quota, WEEK, Window},
    shell::Shell,
    store::open_child,
};

#[inline]
fn add_pool(quota: &mut Quota, name: String, win: Window) {
    if let Some(pool) = quota.pools.iter_mut().find(|pool| pool.name == name) {
        pool.windows.push(win);
    } else {
        if quota.pools.is_empty() {
            quota.pools.reserve_exact(2);
        }
        let part_of = (name != "all").then(|| String::from("all"));
        let mut windows = Vec::with_capacity(2);
        windows.push(win);
        quota.pools.push(Pool { part_of, name, windows });
    }
}

pub const MANUAL: Manual = Manual {
    name: "claude",
    title: "claude",
    main: ".claude",
    folder: ".claude-",
    place: Some("CLAUDE_CONFIG_DIR"),
    fresh: "{}\n",
    signs: &[".claude.json"],
    used: &[],
    login: &["auth", "login"],
    auto: &["--permission-mode", "auto"],
    yolo: &["--dangerously-skip-permissions"],
    logins: &[".credentials.json"],
    private: &[".claude.json", "backups"],
    chats: Some("projects"),
    local: &[
        "projects",
        "file-history",
        "plans",
        "tasks",
        "paste-cache",
        "history.jsonl",
        "CLAUDE.md",
        "agents",
        "commands",
        "rules",
        "output-styles",
        "workflows",
        "agent-memory",
        "themes",
        "keybindings.json",
    ],
    over: &[
        ("ANTHROPIC_API_KEY", "Claude Code bills this key, not your plan"),
        ("ANTHROPIC_AUTH_TOKEN", "Claude Code uses this token, not your account"),
        ("CLAUDE_CODE_OAUTH_TOKEN", "every Claude account becomes this one"),
        ("ANTHROPIC_BASE_URL", "Claude Code talks to another server"),
        ("ANTHROPIC_PROFILE", "Claude Code uses this profile, not your account"),
        ("CLAUDE_CODE_USE_BEDROCK", "Claude Code uses Bedrock, not your plan"),
        ("CLAUDE_CODE_USE_VERTEX", "Claude Code uses Vertex, not your plan"),
        ("CLAUDE_CODE_USE_FOUNDRY", "Claude Code uses Foundry, not your plan"),
        ("CLAUDE_CODE_USE_ANTHROPIC_AWS", "Claude Code uses Claude Platform on AWS, not your plan"),
        ("CLAUDE_CODE_USE_MANTLE", "Claude Code uses Bedrock Mantle, not your plan"),
        ("CLAUDE_CONFIG_DIR", "typing claude may open another account than cook shows"),
    ],
    app: App {
        mac: &["Claude.app"],
        windows: &["AnthropicClaude/claude.exe"],
        program: Some("claude-desktop"),
        open: &["--desktop"],
        takes: &["--continue", "--resume", "--verbose", "--debug"],
    },
    words: &[
        "--no-session-persistence",
        "--setting-sources",
        "--strict-mcp-config",
        ".credentials.json",
        "apiKeyHelper",
        "bypassPermissions",
        "cleanupPeriodDays",
        "defaultMode",
        "enabledPlugins",
        "forceLoginMethod",
        "forceLoginOrgUUID",
        "get_usage",
        "mcpServers",
        "oauthAccount",
        "rate_limits",
        "skip_behaviors",
        "statusLine",
    ],
};

#[derive(Deserialize)]
struct Answer<'a> {
    #[serde(borrow)]
    result: Cow<'a, str>,
}

struct ResetCache<'a> {
    zone_name: &'a str,
    when: &'a str,
    ts: Timestamp,
}

struct ZoneEntry {
    name: String,
    zone: TimeZone,
    offset_secs: i64,
    safe_start: i64,
    safe_end: i64,
}

impl ZoneEntry {
    fn new(name: String, zone: TimeZone) -> Self {
        Self { name, zone, offset_secs: 0, safe_start: i64::MAX, safe_end: i64::MIN }
    }

    #[inline(always)]
    fn civil_to_timestamp_fast(&self, year: i16, month: i8, day: i8, hour: i8, minute: i8) -> Option<Timestamp> {
        if self.safe_start >= self.safe_end || !is_valid_date(year, month, day) {
            return None;
        }
        let days = days_from_civil(i64::from(year), i64::from(month), i64::from(day));
        let local_sec = days * 86_400 + i64::from(hour) * 3600 + i64::from(minute) * 60;
        let utc_sec = local_sec - self.offset_secs;
        if utc_sec > self.safe_start && utc_sec < self.safe_end { Timestamp::from_second(utc_sec).ok() } else { None }
    }

    #[cold]
    #[inline(never)]
    fn resolve_and_cache(&mut self, year: i16, month: i8, day: i8, hour: i8, minute: i8) -> Option<Timestamp> {
        let date = civil::Date::new(year, month, day).ok()?;
        let time = civil::Time::new(hour, minute, 0, 0).ok()?;
        let ts = self.zone.to_timestamp(date.to_datetime(time)).ok()?;
        self.cache_interval_around(ts);
        Some(ts)
    }

    #[cold]
    #[inline(never)]
    fn cache_interval_around(&mut self, ts: Timestamp) {
        const DST_MARGIN: i64 = 2 * 86_400;
        self.offset_secs = i64::from(self.zone.to_offset(ts).seconds());
        self.safe_start =
            self.zone.preceding(ts).next().map_or(i64::MIN, |t| t.timestamp().as_second().saturating_add(DST_MARGIN));
        self.safe_end =
            self.zone.following(ts).next().map_or(i64::MAX, |t| t.timestamp().as_second().saturating_sub(DST_MARGIN));
    }
}

#[inline(always)]
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[inline(always)]
fn is_valid_date(year: i16, month: i8, day: i8) -> bool {
    if !(1..=12).contains(&month) || day < 1 {
        return false;
    }
    let max_day = match month {
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    day <= max_day
}

thread_local! {
    static ZONE_CACHE: RefCell<[Option<ZoneEntry>; 4]> = const { RefCell::new([None, None, None, None]) };
}

fn with_zone<R>(zone_name: &str, f: impl FnOnce(&mut ZoneEntry) -> Option<R>) -> Option<R> {
    ZONE_CACHE.with_borrow_mut(|slots| {
        if let Some(pos) = slots.iter().position(|slot| slot.as_ref().is_some_and(|entry| entry.name == zone_name)) {
            if pos > 0 {
                slots.swap(0, pos);
            }
            return slots[0].as_mut().and_then(f);
        }
        let zone = TimeZone::get(zone_name).or_else(|_| TimeZoneDatabase::bundled().get(zone_name)).ok()?;
        let mut entry = ZoneEntry::new(zone_name.to_owned(), zone);
        let result = f(&mut entry);
        slots.rotate_right(1);
        slots[0] = Some(entry);
        result
    })
}

#[inline]
fn has_ctrl_quote_or_slash_swar(bytes: &[u8]) -> Option<usize> {
    const LO: u64 = 0x0101_0101_0101_0101;
    const HI: u64 = 0x8080_8080_8080_8080;
    const Q: u64 = (b'"' as u64) * LO;
    const S: u64 = (b'\\' as u64) * LO;
    let (chunks, rem) = bytes.as_chunks::<8>();
    let mut i = 0;
    for chunk in chunks {
        let word = u64::from_le_bytes(*chunk);
        let xq = word ^ Q;
        let xs = word ^ S;
        let ctrl = word.wrapping_sub(0x20 * LO) & !word & HI;
        let mask = (xq.wrapping_sub(LO) & !xq & HI) | (xs.wrapping_sub(LO) & !xs & HI) | ctrl;
        if mask != 0 {
            return Some(i + (mask.trailing_zeros() as usize) / 8);
        }
        i += 8;
    }
    rem.iter().position(|&b| b < 0x20 || b == b'"' || b == b'\\').map(|off| i + off)
}

#[inline(always)]
fn skip_ws_bytes(bytes: &[u8], i: usize) -> usize {
    let Some(&b) = bytes.get(i) else { return i };
    if b > b' ' {
        return i;
    }
    if b == b' ' {
        let next = i + 1;
        if bytes.get(next).is_some_and(|&c| c > b' ') {
            return next;
        }
        return skip_ws_slow(bytes, next);
    }
    skip_ws_slow(bytes, i)
}

#[cold]
#[inline(never)]
fn skip_ws_slow(bytes: &[u8], mut i: usize) -> usize {
    while let Some(&b) = bytes.get(i) {
        if matches!(b, b' ' | b'\t' | b'\n' | b'\r') {
            i += 1;
        } else {
            break;
        }
    }
    i
}

fn skip_json_string(bytes: &[u8], mut i: usize) -> Option<usize> {
    if bytes.get(i) != Some(&b'"') {
        return None;
    }
    i += 1;
    loop {
        let offset = has_ctrl_quote_or_slash_swar(&bytes[i..])?;
        i += offset;
        match bytes[i] {
            b'"' => return Some(i + 1),
            b'\\' => {
                let esc = *bytes.get(i + 1)?;
                if matches!(esc, b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') {
                    i += 2;
                } else {
                    return None;
                }
            }
            _ => return None,
        }
    }
}

#[inline(always)]
fn read_plain_string(bytes: &[u8], i: usize) -> Option<(&[u8], usize)> {
    let rest = bytes.get(i..)?;
    if *rest.first()? != b'"' {
        return None;
    }
    let inner = &rest[1..];
    let off = has_ctrl_quote_or_slash_swar(inner)?;
    if inner[off] == b'"' { Some((&inner[..off], i + off + 2)) } else { None }
}

#[inline(always)]
fn skip_plain_string(bytes: &[u8], i: usize) -> Option<usize> {
    let rest = bytes.get(i..)?;
    if *rest.first()? != b'"' {
        return None;
    }
    let inner = &rest[1..];
    let off = has_ctrl_quote_or_slash_swar(inner)?;
    if inner[off] == b'"' { Some(i + off + 2) } else { None }
}

const POW10: [f64; 16] = [
    1.0,
    10.0,
    100.0,
    1_000.0,
    10_000.0,
    100_000.0,
    1_000_000.0,
    10_000_000.0,
    100_000_000.0,
    1_000_000_000.0,
    10_000_000_000.0,
    100_000_000_000.0,
    1_000_000_000_000.0,
    10_000_000_000_000.0,
    100_000_000_000_000.0,
    1_000_000_000_000_000.0,
];

#[inline(always)]
fn read_i64(bytes: &[u8], i: usize) -> Option<(i64, usize)> {
    let rest = bytes.get(i..)?;
    let neg = *rest.first()? == b'-';
    let mut j = usize::from(neg);
    let mut val = 0i64;
    match *rest.get(j)? {
        b'0' => j += 1,
        b @ b'1'..=b'9' => {
            val = i64::from(b - b'0');
            let mut digits = 1usize;
            j += 1;
            while j < rest.len() {
                let d = rest[j].wrapping_sub(b'0');
                if d >= 10 {
                    break;
                }
                digits += 1;
                if digits > 18 {
                    return None;
                }
                val = val * 10 + i64::from(d);
                j += 1;
            }
        }
        _ => return None,
    }
    if j < rest.len() && matches!(rest[j], b'.' | b'e' | b'E') {
        return None;
    }
    Some((if neg { -val } else { val }, i + j))
}

#[inline(always)]
fn read_nonneg_f64(bytes: &[u8], i: usize) -> Option<(f64, usize)> {
    let rest = bytes.get(i..)?;
    let mut j;
    let mut mantissa = 0u64;
    let mut digits = 0usize;
    match *rest.first()? {
        b'0' => j = 1,
        b @ b'1'..=b'9' => {
            mantissa = u64::from(b - b'0');
            digits = 1;
            j = 1;
            while j < rest.len() {
                let d = rest[j].wrapping_sub(b'0');
                if d >= 10 {
                    break;
                }
                digits += 1;
                if digits > 15 {
                    return None;
                }
                mantissa = mantissa * 10 + u64::from(d);
                j += 1;
            }
        }
        _ => return None,
    }
    let mut frac_digits = 0usize;
    if j < rest.len() && rest[j] == b'.' {
        j += 1;
        while j < rest.len() {
            let d = rest[j].wrapping_sub(b'0');
            if d >= 10 {
                break;
            }
            frac_digits += 1;
            if digits > 0 || d != 0 {
                digits += 1;
                if digits > 15 {
                    return None;
                }
                mantissa = mantissa * 10 + u64::from(d);
            }
            j += 1;
        }
        if frac_digits == 0 || frac_digits >= POW10.len() {
            return None;
        }
    }
    if j < rest.len() && matches!(rest[j], b'e' | b'E') {
        return None;
    }
    Some(((mantissa as f64) / POW10[frac_digits], i + j))
}

#[inline(always)]
fn skip_json_value(bytes: &[u8], i: usize, depth: u8) -> Option<usize> {
    match *bytes.get(i)? {
        b'"' => skip_plain_string(bytes, i),
        b't' => (bytes.get(i..i + 4) == Some(b"true")).then_some(i + 4),
        b'f' => (bytes.get(i..i + 5) == Some(b"false")).then_some(i + 5),
        b'n' => (bytes.get(i..i + 4) == Some(b"null")).then_some(i + 4),
        b'-' | b'0'..=b'9' => skip_json_number(bytes, i),
        b'{' | b'[' => skip_json_compound(bytes, i, depth),
        _ => None,
    }
}

#[inline(never)]
fn skip_json_compound(bytes: &[u8], i: usize, depth: u8) -> Option<usize> {
    if depth == 0 {
        return None;
    }
    match *bytes.get(i)? {
        b'{' => {
            let mut j = skip_ws_bytes(bytes, i + 1);
            if bytes.get(j) == Some(&b'}') {
                return Some(j + 1);
            }
            loop {
                j = skip_plain_string(bytes, j)?;
                j = skip_ws_bytes(bytes, j);
                if bytes.get(j) != Some(&b':') {
                    return None;
                }
                j = skip_ws_bytes(bytes, j + 1);
                j = skip_json_value(bytes, j, depth - 1)?;
                j = skip_ws_bytes(bytes, j);
                match *bytes.get(j)? {
                    b',' => j = skip_ws_bytes(bytes, j + 1),
                    b'}' => return Some(j + 1),
                    _ => return None,
                }
            }
        }
        b'[' => {
            let mut j = skip_ws_bytes(bytes, i + 1);
            if bytes.get(j) == Some(&b']') {
                return Some(j + 1);
            }
            loop {
                j = skip_json_value(bytes, j, depth - 1)?;
                j = skip_ws_bytes(bytes, j);
                match *bytes.get(j)? {
                    b',' => j = skip_ws_bytes(bytes, j + 1),
                    b']' => return Some(j + 1),
                    _ => return None,
                }
            }
        }
        _ => None,
    }
}

#[inline(always)]
fn skip_json_number(bytes: &[u8], i: usize) -> Option<usize> {
    let rest = bytes.get(i..)?;
    let mut j = usize::from(*rest.first()? == b'-');
    match *rest.get(j)? {
        b'0' => j += 1,
        b'1'..=b'9' => {
            j += 1;
            while j < rest.len() && rest[j].wrapping_sub(b'0') < 10 {
                j += 1;
            }
        }
        _ => return None,
    }
    if j < rest.len() && rest[j] == b'.' {
        j += 1;
        if j >= rest.len() || rest[j].wrapping_sub(b'0') >= 10 {
            return None;
        }
        j += 1;
        while j < rest.len() && rest[j].wrapping_sub(b'0') < 10 {
            j += 1;
        }
    }
    if j < rest.len() && matches!(rest[j], b'e' | b'E') {
        return None;
    }
    Some(i + j)
}

fn parse_fast(answer: &str, now: Timestamp) -> Option<Quota> {
    let bytes = answer.as_bytes();
    let mut i = skip_ws_bytes(bytes, 0);
    if bytes.get(i) != Some(&b'{') {
        return None;
    }
    i = skip_ws_bytes(bytes, i + 1);
    if bytes.get(i) == Some(&b'}') {
        return None;
    }
    let mut quota = Quota::default();
    let mut seen_result = false;
    loop {
        let (key, after_key) = read_plain_string(bytes, i)?;
        i = skip_ws_bytes(bytes, after_key);
        if bytes.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws_bytes(bytes, i + 1);
        if key == b"result" {
            if seen_result || bytes.get(i) != Some(&b'"') {
                return None;
            }
            seen_result = true;
            i += 1;
            let mut cache: Option<ResetCache<'_>> = None;
            let mut line_start = i;
            let mut has_escape = false;
            loop {
                let offset = has_ctrl_quote_or_slash_swar(&bytes[i..])?;
                i += offset;
                match bytes[i] {
                    b'"' => {
                        if i - line_start >= 8 && &bytes[line_start..line_start + 8] == b"Current " {
                            if has_escape {
                                return None;
                            }
                            parse_current_line(&answer[line_start + 8..i], now, &mut quota, &mut cache)?;
                        }
                        i += 1;
                        break;
                    }
                    b'\\' => {
                        let esc = *bytes.get(i + 1)?;
                        if esc == b'n' {
                            if i - line_start >= 8 && &bytes[line_start..line_start + 8] == b"Current " {
                                if has_escape {
                                    return None;
                                }
                                parse_current_line(&answer[line_start + 8..i], now, &mut quota, &mut cache)?;
                            }
                            i += 2;
                            line_start = i;
                            has_escape = false;
                        } else if esc == b'r' && bytes.get(i + 2) == Some(&b'\\') && bytes.get(i + 3) == Some(&b'n') {
                            if i - line_start >= 8 && &bytes[line_start..line_start + 8] == b"Current " {
                                if has_escape {
                                    return None;
                                }
                                parse_current_line(&answer[line_start + 8..i], now, &mut quota, &mut cache)?;
                            }
                            i += 4;
                            line_start = i;
                            has_escape = false;
                        } else if matches!(esc, b'"' | b'\\' | b'/' | b'b' | b'f' | b'r' | b't') {
                            has_escape = true;
                            i += 2;
                        } else {
                            return None;
                        }
                    }
                    _ => return None,
                }
            }
        } else {
            i = match *bytes.get(i)? {
                b'"' => skip_json_string(bytes, i)?,
                b't' if bytes.get(i..i + 4) == Some(b"true") => i + 4,
                b'f' if bytes.get(i..i + 5) == Some(b"false") => i + 5,
                b'n' if bytes.get(i..i + 4) == Some(b"null") => i + 4,
                b'-' | b'0'..=b'9' => skip_json_number(bytes, i)?,
                _ => return None,
            };
        }
        i = skip_ws_bytes(bytes, i);
        match *bytes.get(i)? {
            b',' => i = skip_ws_bytes(bytes, i + 1),
            b'}' => {
                i = skip_ws_bytes(bytes, i + 1);
                return (i == bytes.len() && seen_result).then_some(quota);
            }
            _ => return None,
        }
    }
}

fn parse_current_line<'a>(
    after: &'a str,
    now: Timestamp,
    quota: &mut Quota,
    cache: &mut Option<ResetCache<'a>>,
) -> Option<()> {
    let Some(used_pos) = after.find("% used") else { return Some(()) };
    let (name, minutes, used, resets_at) = limit(after, used_pos, now, cache)?;
    let Some(window) = window(minutes, used, resets_at, now).ok()? else { return Some(()) };
    add_pool(quota, name, window);
    Some(())
}

fn parse_line<'a>(
    line: &'a str,
    now: Timestamp,
    quota: &mut Quota,
    cache: &mut Option<ResetCache<'a>>,
) -> Result<(), Trouble> {
    let Some(after) = line.strip_prefix("Current ") else { return Ok(()) };
    let Some(used_pos) = after.find("% used") else { return Ok(()) };
    let (name, minutes, used, resets_at) =
        limit(after, used_pos, now, cache).ok_or_else(|| Trouble(format!("cannot read {line:?}")))?;
    let Some(window) = window(minutes, used, resets_at, now)? else { return Ok(()) };
    quota.add(name, window);
    Ok(())
}

pub fn parse(answer: &str, now: Timestamp) -> Result<Quota, Trouble> {
    if let Some(quota) = parse_fast(answer, now) {
        return Ok(quota);
    }
    parse_slow(answer, now)
}

#[cold]
#[inline(never)]
fn parse_slow(answer: &str, now: Timestamp) -> Result<Quota, Trouble> {
    let answer: Answer<'_> = serde_json::from_str(answer)?;
    let mut quota = Quota::default();
    let mut cache: Option<ResetCache<'_>> = None;
    for line in answer.result.lines() {
        parse_line(line, now, &mut quota, &mut cache)?;
    }
    Ok(quota)
}

fn limit<'a>(
    after: &'a str,
    used_pos: usize,
    now: Timestamp,
    cache: &mut Option<ResetCache<'a>>,
) -> Option<(String, i64, f64, Option<Timestamp>)> {
    let (before_used, from_used) = after.split_at(used_pos);
    let tail = &from_used[6..];
    let (title, used_part) = before_used.split_once(": ")?;
    let (kind, name) = match title.split_once(" (") {
        Some((kind, name)) => (kind, name.strip_suffix(')')?),
        None => (title, "all models"),
    };
    let minutes = match kind {
        "week" => WEEK,
        "session" => 5 * 60,
        _ => return None,
    };
    let used = parse_percent(used_part)?;
    let resets_at = match tail.split_once("resets ") {
        None => None,
        Some((_, reset)) => {
            let (when, zone_name) = reset.trim().strip_suffix(')')?.split_once(" (")?;
            let ts = match cache {
                Some(entry) if entry.zone_name == zone_name && entry.when == when => entry.ts,
                slot => {
                    let ts = with_zone(zone_name, |zone| moment(when, zone, now, minutes))?;
                    *slot = Some(ResetCache { zone_name, when, ts });
                    ts
                }
            };
            Some(ts)
        }
    };
    let name = if name == "all models" { "all".to_owned() } else { lowercase(Cow::Borrowed(name)) };
    Some((name, minutes, used, resets_at))
}

fn parse_percent(text: &str) -> Option<f64> {
    let trimmed = text.trim();
    match trimmed.as_bytes() {
        &[d] if d.is_ascii_digit() => Some(f64::from(d - b'0')),
        &[t, o] if t.is_ascii_digit() && o.is_ascii_digit() => Some(f64::from((t - b'0') * 10 + (o - b'0'))),
        b"100" => Some(100.0),
        _ => trimmed.parse().ok(),
    }
}

#[inline(always)]
fn two_digits(a: u8, b: u8) -> Option<i8> {
    let d1 = a.wrapping_sub(b'0');
    let d2 = b.wrapping_sub(b'0');
    if d1 < 10 && d2 < 10 { Some((d1 * 10 + d2) as i8) } else { None }
}

#[inline(always)]
fn parse_clock_hm(text: &str) -> Option<(i8, i8)> {
    let bytes = text.as_bytes();
    if bytes.len() < 3 {
        return None;
    }
    let (body, suffix) = bytes.split_at(bytes.len() - 2);
    let pm = if suffix.eq_ignore_ascii_case(b"am") {
        false
    } else if suffix.eq_ignore_ascii_case(b"pm") {
        true
    } else {
        return None;
    };
    let (hour_bytes, minute) = match body.iter().position(|&b| b == b':') {
        Some(idx) => {
            let min_bytes = &body[idx + 1..];
            let &[m1, m2] = min_bytes else { return None };
            (&body[..idx], two_digits(m1, m2)?)
        }
        None => (body, 0),
    };
    let raw_hour = match *hour_bytes {
        [d] if d.wrapping_sub(b'0') < 10 => (d - b'0') as i8,
        [t, o] => two_digits(t, o)?,
        _ => return None,
    };
    if !(1..=12).contains(&raw_hour) || !(0..=59).contains(&minute) {
        return None;
    }
    let hour = match (raw_hour, pm) {
        (12, false) => 0,
        (12, true) => 12,
        (hour, false) => hour,
        (hour, true) => hour + 12,
    };
    Some((hour, minute))
}

#[inline(always)]
fn parse_month_day(text: &str) -> Option<(i8, i8)> {
    let (month, day) = text.split_once(' ')?;
    let &[a, b, c] = month.as_bytes() else { return None };
    let month = match &[a | 0x20, b | 0x20, c | 0x20] {
        b"jan" => 1,
        b"feb" => 2,
        b"mar" => 3,
        b"apr" => 4,
        b"may" => 5,
        b"jun" => 6,
        b"jul" => 7,
        b"aug" => 8,
        b"sep" => 9,
        b"oct" => 10,
        b"nov" => 11,
        b"dec" => 12,
        _ => return None,
    };
    let day = day.trim_start_matches(' ');
    let day = match *day.as_bytes() {
        [d] if d.wrapping_sub(b'0') < 10 => (d - b'0') as i8,
        [t, o] => two_digits(t, o)?,
        _ => return None,
    };
    Some((month, day))
}

fn moment(when: &str, entry: &mut ZoneEntry, now: Timestamp, minutes: i64) -> Option<Timestamp> {
    if let Some((date, clock)) = when.split_once(" at ") {
        let (hour, minute) = parse_clock_hm(clock)?;
        if let Some((month_day, year_part)) = date.split_once(',') {
            let year_str = year_part.trim_start_matches(' ');
            if let &[a, b, c, d] = year_str.as_bytes()
                && a.wrapping_sub(b'0') < 10
                && b.wrapping_sub(b'0') < 10
                && c.wrapping_sub(b'0') < 10
                && d.wrapping_sub(b'0') < 10
                && let Some((month, day)) = parse_month_day(month_day)
            {
                let year = i16::from(a - b'0') * 1000
                    + i16::from(b - b'0') * 100
                    + i16::from(c - b'0') * 10
                    + i16::from(d - b'0');
                if let Some(ts) = entry.civil_to_timestamp_fast(year, month, day, hour, minute) {
                    return Some(ts);
                }
                return entry.resolve_and_cache(year, month, day, hour, minute);
            }
            return moment_strptime(date, hour, minute, &entry.zone);
        }
        let time = civil::Time::new(hour, minute, 0, 0).ok()?;
        let (month, day) = parse_month_day(date)?;
        let here = entry.zone.to_datetime(now);
        let date = civil::Date::new(here.year(), month, day).ok()?;
        return moment_near(date.to_datetime(time), 1.year(), &entry.zone, now, minutes);
    }
    let (hour, minute) = parse_clock_hm(when)?;
    let time = civil::Time::new(hour, minute, 0, 0).ok()?;
    let here = entry.zone.to_datetime(now);
    moment_near(here.date().to_datetime(time), 1.day(), &entry.zone, now, minutes)
}

#[cold]
#[inline(never)]
fn moment_strptime(date: &str, hour: i8, minute: i8, zone: &TimeZone) -> Option<Timestamp> {
    let time = civil::Time::new(hour, minute, 0, 0).ok()?;
    let parsed = civil::Date::strptime("%b %d, %Y", date).ok()?;
    zone.to_timestamp(parsed.to_datetime(time)).ok()
}

fn moment_near(time: civil::DateTime, turn: Span, zone: &TimeZone, now: Timestamp, minutes: i64) -> Option<Timestamp> {
    let at = |dt: civil::DateTime| zone.to_timestamp(dt).ok();
    let last = now.as_second() + minutes * 60;
    let turns = [time.checked_sub(turn).ok().and_then(at), at(time), time.checked_add(turn).ok().and_then(at)];
    let next = turns.into_iter().flatten().find(|time| *time >= now)?;
    let passed = turns.into_iter().flatten().find(|time| *time < now && now.as_second() - time.as_second() < 3600);
    passed.filter(|_| next.as_second() > last).or(Some(next))
}

fn lowercase(text: Cow<'_, str>) -> String {
    if text.is_ascii() {
        let mut owned = text.into_owned();
        owned.make_ascii_lowercase();
        owned
    } else {
        text.to_lowercase()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Login<'a> {
    logged_in: bool,
    email: Option<String>,
    #[serde(borrow)]
    subscription_type: Option<Cow<'a, str>>,
    #[serde(borrow)]
    plan_tier: Option<Cow<'a, str>>,
    login_expires_at: Option<Value>,
}

pub fn login(answer: &str, account: &mut Account) -> Result<(), Trouble> {
    let login: Login<'_> = serde_json::from_str(answer)?;
    account.signed_in = login.logged_in;
    account.email = login.email;
    account.plan = login.plan_tier.or(login.subscription_type).map(|name| match name.as_ref() {
        "max_20x" => "Ultra".into(),
        name => super::title(name),
    });
    account.login_until = login.login_expires_at.and_then(|at| match at.as_i64() {
        Some(at) => Timestamp::from_millisecond(at).ok(),
        None => at.as_str()?.parse().ok(),
    });
    Ok(())
}

fn parse_timestamp(text: &str) -> Option<Timestamp> {
    crate::runs::parse_rfc3339_bytes(text.as_bytes()).or_else(|| text.parse().ok())
}

enum QuickStr<'de> {
    Borrowed(&'de str),
    Owned(String),
}

impl QuickStr<'_> {
    fn as_str(&self) -> &str {
        match self {
            Self::Borrowed(s) => s,
            Self::Owned(s) => s.as_str(),
        }
    }

    fn into_lowercase(self) -> String {
        match self {
            Self::Borrowed(s) => lowercase(Cow::Borrowed(s)),
            Self::Owned(mut s) => {
                if s.is_ascii() {
                    s.make_ascii_lowercase();
                    s
                } else {
                    s.to_lowercase()
                }
            }
        }
    }
}

struct QuickStrVisitor;

impl<'de> Visitor<'de> for QuickStrVisitor {
    type Value = QuickStr<'de>;

    fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("a string")
    }

    fn visit_borrowed_str<E>(self, value: &'de str) -> Result<Self::Value, E> {
        Ok(QuickStr::Borrowed(value))
    }

    fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
        Ok(QuickStr::Owned(value.to_owned()))
    }

    fn visit_string<E>(self, value: String) -> Result<Self::Value, E> {
        Ok(QuickStr::Owned(value))
    }
}

struct OptQuickStr<'de>(Option<QuickStr<'de>>);

impl<'de> Deserialize<'de> for OptQuickStr<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct OptVisitor;

        impl<'de> Visitor<'de> for OptVisitor {
            type Value = OptQuickStr<'de>;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("an optional string")
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(OptQuickStr(None))
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(OptQuickStr(None))
            }

            fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
                deserializer.deserialize_str(QuickStrVisitor).map(|s| OptQuickStr(Some(s)))
            }
        }

        deserializer.deserialize_option(OptVisitor)
    }
}

struct QuickStrSeed;

impl<'de> DeserializeSeed<'de> for QuickStrSeed {
    type Value = QuickStr<'de>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_str(QuickStrVisitor)
    }
}

struct QuickModel<'de>(QuickStr<'de>);

impl<'de> Deserialize<'de> for QuickModel<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        FieldSeed { field: "display_name", inner: QuickStrSeed }.deserialize(deserializer).map(QuickModel)
    }
}

struct OptQuickModel<'de>(Option<QuickStr<'de>>);

impl<'de> Deserialize<'de> for OptQuickModel<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct OptVisitor;

        impl<'de> Visitor<'de> for OptVisitor {
            type Value = OptQuickModel<'de>;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("an optional model")
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(OptQuickModel(None))
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(OptQuickModel(None))
            }

            fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
                QuickModel::deserialize(deserializer).map(|m| OptQuickModel(Some(m.0)))
            }
        }

        deserializer.deserialize_option(OptVisitor)
    }
}

struct OptQuickScope<'de>(Option<Option<QuickStr<'de>>>);

impl<'de> Deserialize<'de> for OptQuickScope<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct OptVisitor;

        impl<'de> Visitor<'de> for OptVisitor {
            type Value = OptQuickScope<'de>;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("an optional scope")
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(OptQuickScope(None))
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(OptQuickScope(None))
            }

            fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
                struct ScopeVisitor;

                impl<'de> Visitor<'de> for ScopeVisitor {
                    type Value = Option<QuickStr<'de>>;

                    fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                        out.write_str("a scope object")
                    }

                    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                        let mut model: Option<Option<QuickStr<'de>>> = None;
                        while let Some(matched) = map.next_key_seed(MatchKey("model"))? {
                            if matched {
                                if model.is_some() {
                                    return Err(serde::de::Error::duplicate_field("model"));
                                }
                                model = Some(map.next_value::<OptQuickModel<'de>>()?.0);
                            } else {
                                map.next_value::<IgnoredAny>()?;
                            }
                        }
                        Ok(model.flatten())
                    }
                }

                deserializer.deserialize_map(ScopeVisitor).map(|m| OptQuickScope(Some(m)))
            }
        }

        deserializer.deserialize_option(OptVisitor)
    }
}

enum LimitField {
    Group,
    Percent,
    ResetsAt,
    Scope,
    Ignore,
}

struct LimitFieldSeed;

impl<'de> DeserializeSeed<'de> for LimitFieldSeed {
    type Value = LimitField;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        struct FieldVisitor;

        impl Visitor<'_> for FieldVisitor {
            type Value = LimitField;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("a limit field name")
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
                Ok(match value {
                    "group" => LimitField::Group,
                    "percent" => LimitField::Percent,
                    "resets_at" => LimitField::ResetsAt,
                    "scope" => LimitField::Scope,
                    _ => LimitField::Ignore,
                })
            }
        }

        deserializer.deserialize_str(FieldVisitor)
    }
}

struct QuickLimit<'de> {
    group: QuickStr<'de>,
    percent: f64,
    resets_at: Option<QuickStr<'de>>,
    scope: Option<Option<QuickStr<'de>>>,
}

struct QuickLimitVisitor;

impl<'de> Visitor<'de> for QuickLimitVisitor {
    type Value = QuickLimit<'de>;

    fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("a limit object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut group = None;
        let mut percent = None;
        let mut resets_at = None;
        let mut scope = None;
        while let Some(field) = map.next_key_seed(LimitFieldSeed)? {
            match field {
                LimitField::Group => {
                    if group.is_some() {
                        return Err(serde::de::Error::duplicate_field("group"));
                    }
                    group = Some(map.next_value_seed(QuickStrSeed)?);
                }
                LimitField::Percent => {
                    if percent.is_some() {
                        return Err(serde::de::Error::duplicate_field("percent"));
                    }
                    percent = Some(map.next_value::<f64>()?);
                }
                LimitField::ResetsAt => {
                    if resets_at.is_some() {
                        return Err(serde::de::Error::duplicate_field("resets_at"));
                    }
                    resets_at = Some(map.next_value::<OptQuickStr<'de>>()?.0);
                }
                LimitField::Scope => {
                    if scope.is_some() {
                        return Err(serde::de::Error::duplicate_field("scope"));
                    }
                    scope = Some(map.next_value::<OptQuickScope<'de>>()?.0);
                }
                LimitField::Ignore => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(QuickLimit {
            group: group.ok_or_else(|| serde::de::Error::missing_field("group"))?,
            percent: percent.ok_or_else(|| serde::de::Error::missing_field("percent"))?,
            resets_at: resets_at.flatten(),
            scope: scope.flatten(),
        })
    }
}

impl<'de> Deserialize<'de> for QuickLimit<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(QuickLimitVisitor)
    }
}

struct MatchKey<'a>(&'a str);

impl<'de> DeserializeSeed<'de> for MatchKey<'_> {
    type Value = bool;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<bool, D::Error> {
        struct MatchKeyVisitor<'a>(&'a str);

        impl Visitor<'_> for MatchKeyVisitor<'_> {
            type Value = bool;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("a field name")
            }

            fn visit_str<E>(self, value: &str) -> Result<bool, E> {
                Ok(value == self.0)
            }
        }

        deserializer.deserialize_str(MatchKeyVisitor(self.0))
    }
}

struct FieldSeed<S> {
    field: &'static str,
    inner: S,
}

impl<'de, S: DeserializeSeed<'de>> DeserializeSeed<'de> for FieldSeed<S> {
    type Value = S::Value;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<S::Value, D::Error> {
        struct FieldVisitor<S> {
            field: &'static str,
            inner: S,
        }

        impl<'de, S: DeserializeSeed<'de>> Visitor<'de> for FieldVisitor<S> {
            type Value = S::Value;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(out, "an object with field `{}`", self.field)
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<S::Value, A::Error> {
                let mut result = None;
                let mut inner = Some(self.inner);
                while let Some(matched) = map.next_key_seed(MatchKey(self.field))? {
                    if matched {
                        let Some(seed) = inner.take() else {
                            return Err(serde::de::Error::duplicate_field(self.field));
                        };
                        result = Some(map.next_value_seed(seed)?);
                    } else {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
                result.ok_or_else(|| serde::de::Error::missing_field(self.field))
            }
        }

        deserializer.deserialize_map(FieldVisitor { field: self.field, inner: self.inner })
    }
}

struct LimitsSeed<'a> {
    now: Timestamp,
    quota: &'a mut Quota,
    trouble: &'a mut Option<Trouble>,
}

impl<'de> DeserializeSeed<'de> for LimitsSeed<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        struct LimitsVisitor<'a> {
            now: Timestamp,
            quota: &'a mut Quota,
            trouble: &'a mut Option<Trouble>,
        }

        impl<'de> Visitor<'de> for LimitsVisitor<'_> {
            type Value = ();

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("a sequence of limits")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
                let mut last_reset: Option<(&'de str, Timestamp)> = None;
                while let Some(limit) = seq.next_element::<QuickLimit<'de>>()? {
                    let minutes = match limit.group.as_str() {
                        "weekly" => WEEK,
                        "session" => 5 * 60,
                        other => {
                            *self.trouble = Some(Trouble(format!("a window we don't know: {other}")));
                            return Err(serde::de::Error::custom(""));
                        }
                    };
                    let model = match limit.scope {
                        None => None,
                        Some(Some(model)) => Some(model),
                        Some(None) => {
                            *self.trouble = Some(Trouble("a limit without a model".into()));
                            return Err(serde::de::Error::custom(""));
                        }
                    };
                    let resets_at = match limit.resets_at {
                        None => None,
                        Some(QuickStr::Borrowed(text)) => match last_reset {
                            Some((cached, ts)) if cached == text => Some(ts),
                            _ => {
                                let ts = parse_timestamp(text)
                                    .ok_or_else(|| serde::de::Error::custom("invalid timestamp"))?;
                                last_reset = Some((text, ts));
                                Some(ts)
                            }
                        },
                        Some(QuickStr::Owned(text)) => {
                            let ts =
                                parse_timestamp(&text).ok_or_else(|| serde::de::Error::custom("invalid timestamp"))?;
                            Some(ts)
                        }
                    };
                    let window = match window(minutes, limit.percent, resets_at, self.now) {
                        Ok(Some(window)) => window,
                        Ok(None) => continue,
                        Err(err) => {
                            *self.trouble = Some(err);
                            return Err(serde::de::Error::custom(""));
                        }
                    };
                    let name = match model {
                        None => "all".to_owned(),
                        Some(model) => model.into_lowercase(),
                    };
                    add_pool(self.quota, name, window);
                }
                Ok(())
            }
        }

        deserializer.deserialize_seq(LimitsVisitor { now: self.now, quota: self.quota, trouble: self.trouble })
    }
}

fn parse_quick_model(bytes: &[u8], mut i: usize) -> Option<(&[u8], usize)> {
    if bytes.get(i) != Some(&b'{') {
        return None;
    }
    i = skip_ws_bytes(bytes, i + 1);
    if bytes.get(i) == Some(&b'}') {
        return None;
    }
    let mut name = None;
    loop {
        let (key, after_key) = read_plain_string(bytes, i)?;
        i = skip_ws_bytes(bytes, after_key);
        if bytes.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws_bytes(bytes, i + 1);
        if key == b"display_name" {
            if name.is_some() {
                return None;
            }
            let (val, next) = read_plain_string(bytes, i)?;
            name = Some(val);
            i = next;
        } else {
            i = skip_json_value(bytes, i, 4)?;
        }
        i = skip_ws_bytes(bytes, i);
        match *bytes.get(i)? {
            b',' => i = skip_ws_bytes(bytes, i + 1),
            b'}' => return Some((name?, i + 1)),
            _ => return None,
        }
    }
}

fn parse_quick_scope(bytes: &[u8], mut i: usize) -> Option<(&[u8], usize)> {
    if bytes.get(i) != Some(&b'{') {
        return None;
    }
    i = skip_ws_bytes(bytes, i + 1);
    if bytes.get(i) == Some(&b'}') {
        return None;
    }
    let mut model = None;
    loop {
        let (key, after_key) = read_plain_string(bytes, i)?;
        i = skip_ws_bytes(bytes, after_key);
        if bytes.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws_bytes(bytes, i + 1);
        if key == b"model" {
            if model.is_some() {
                return None;
            }
            let (val, next) = parse_quick_model(bytes, i)?;
            model = Some(val);
            i = next;
        } else {
            i = skip_json_value(bytes, i, 4)?;
        }
        i = skip_ws_bytes(bytes, i);
        match *bytes.get(i)? {
            b',' => i = skip_ws_bytes(bytes, i + 1),
            b'}' => return Some((model?, i + 1)),
            _ => return None,
        }
    }
}

fn parse_quick_limits(bytes: &[u8], mut i: usize, now: Timestamp) -> Option<(Quota, usize)> {
    if bytes.get(i) != Some(&b'[') {
        return None;
    }
    i = skip_ws_bytes(bytes, i + 1);
    let mut quota = Quota::default();
    if bytes.get(i) == Some(&b']') {
        return Some((quota, i + 1));
    }
    let mut last_reset: Option<(&[u8], Timestamp)> = None;
    loop {
        if bytes.get(i) != Some(&b'{') {
            return None;
        }
        i = skip_ws_bytes(bytes, i + 1);
        if bytes.get(i) == Some(&b'}') {
            return None;
        }
        let mut minutes = None;
        let mut percent = None;
        let mut seen_resets = false;
        let mut resets_raw = None;
        let mut seen_scope = false;
        let mut model_raw = None;
        loop {
            let (key, after_key) = read_plain_string(bytes, i)?;
            i = skip_ws_bytes(bytes, after_key);
            if bytes.get(i) != Some(&b':') {
                return None;
            }
            i = skip_ws_bytes(bytes, i + 1);
            match key {
                b"group" => {
                    if minutes.is_some() {
                        return None;
                    }
                    let (val, next) = read_plain_string(bytes, i)?;
                    minutes = Some(match val {
                        b"weekly" => WEEK,
                        b"session" => 5 * 60,
                        _ => return None,
                    });
                    i = next;
                }
                b"percent" => {
                    if percent.is_some() {
                        return None;
                    }
                    let (val, next) = read_nonneg_f64(bytes, i)?;
                    percent = Some(val);
                    i = next;
                }
                b"resets_at" => {
                    if seen_resets {
                        return None;
                    }
                    seen_resets = true;
                    if bytes.get(i..i + 4) == Some(b"null") {
                        i += 4;
                    } else {
                        let (val, next) = read_plain_string(bytes, i)?;
                        resets_raw = Some(val);
                        i = next;
                    }
                }
                b"scope" => {
                    if seen_scope {
                        return None;
                    }
                    seen_scope = true;
                    if bytes.get(i..i + 4) == Some(b"null") {
                        i += 4;
                    } else {
                        let (val, next) = parse_quick_scope(bytes, i)?;
                        model_raw = Some(val);
                        i = next;
                    }
                }
                _ => i = skip_json_value(bytes, i, 6)?,
            }
            i = skip_ws_bytes(bytes, i);
            match *bytes.get(i)? {
                b',' => i = skip_ws_bytes(bytes, i + 1),
                b'}' => {
                    i += 1;
                    break;
                }
                _ => return None,
            }
        }
        let minutes = minutes?;
        let percent = percent?;
        let resets_at = match resets_raw {
            None => None,
            Some(raw) => match last_reset {
                Some((cached, ts)) if cached == raw => Some(ts),
                _ => {
                    let ts = crate::runs::parse_rfc3339_bytes(raw)?;
                    last_reset = Some((raw, ts));
                    Some(ts)
                }
            },
        };
        if let Some(win) = window(minutes, percent, resets_at, now).ok()? {
            let name = match model_raw {
                None => "all".to_owned(),
                Some(raw) => lowercase(Cow::Borrowed(std::str::from_utf8(raw).ok()?)),
            };
            add_pool(&mut quota, name, win);
        }
        i = skip_ws_bytes(bytes, i);
        match *bytes.get(i)? {
            b',' => i = skip_ws_bytes(bytes, i + 1),
            b']' => return Some((quota, i + 1)),
            _ => return None,
        }
    }
}

fn parse_quick_rate_limits(bytes: &[u8], mut i: usize, now: Timestamp) -> Option<(Quota, usize)> {
    if bytes.get(i) != Some(&b'{') {
        return None;
    }
    i = skip_ws_bytes(bytes, i + 1);
    if bytes.get(i) == Some(&b'}') {
        return None;
    }
    let mut quota = None;
    loop {
        let (key, after_key) = read_plain_string(bytes, i)?;
        i = skip_ws_bytes(bytes, after_key);
        if bytes.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws_bytes(bytes, i + 1);
        if key == b"limits" {
            if quota.is_some() {
                return None;
            }
            let (val, next) = parse_quick_limits(bytes, i, now)?;
            quota = Some(val);
            i = next;
        } else {
            i = skip_json_value(bytes, i, 8)?;
        }
        i = skip_ws_bytes(bytes, i);
        match *bytes.get(i)? {
            b',' => i = skip_ws_bytes(bytes, i + 1),
            b'}' => return Some((quota?, i + 1)),
            _ => return None,
        }
    }
}

fn parse_quick_inner(bytes: &[u8], mut i: usize, now: Timestamp) -> Option<(Quota, usize)> {
    if bytes.get(i) != Some(&b'{') {
        return None;
    }
    i = skip_ws_bytes(bytes, i + 1);
    if bytes.get(i) == Some(&b'}') {
        return None;
    }
    let mut quota = None;
    loop {
        let (key, after_key) = read_plain_string(bytes, i)?;
        i = skip_ws_bytes(bytes, after_key);
        if bytes.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws_bytes(bytes, i + 1);
        match key {
            b"rate_limits_available" => {
                if bytes.get(i..i + 4) != Some(b"true") {
                    return None;
                }
                i += 4;
            }
            b"rate_limits" => {
                if quota.is_some() {
                    return None;
                }
                let (val, next) = parse_quick_rate_limits(bytes, i, now)?;
                quota = Some(val);
                i = next;
            }
            _ => i = skip_json_value(bytes, i, 8)?,
        }
        i = skip_ws_bytes(bytes, i);
        match *bytes.get(i)? {
            b',' => i = skip_ws_bytes(bytes, i + 1),
            b'}' => return Some((quota?, i + 1)),
            _ => return None,
        }
    }
}

fn parse_quick_response(bytes: &[u8], mut i: usize, now: Timestamp) -> Option<(Quota, usize)> {
    if bytes.get(i) != Some(&b'{') {
        return None;
    }
    i = skip_ws_bytes(bytes, i + 1);
    if bytes.get(i) == Some(&b'}') {
        return None;
    }
    let mut quota = None;
    loop {
        let (key, after_key) = read_plain_string(bytes, i)?;
        i = skip_ws_bytes(bytes, after_key);
        if bytes.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws_bytes(bytes, i + 1);
        match key {
            b"subtype" => {
                let (val, next) = read_plain_string(bytes, i)?;
                if val != b"success" {
                    return None;
                }
                i = next;
            }
            b"response" => {
                if quota.is_some() {
                    return None;
                }
                let (val, next) = parse_quick_inner(bytes, i, now)?;
                quota = Some(val);
                i = next;
            }
            _ => i = skip_json_value(bytes, i, 8)?,
        }
        i = skip_ws_bytes(bytes, i);
        match *bytes.get(i)? {
            b',' => i = skip_ws_bytes(bytes, i + 1),
            b'}' => return Some((quota?, i + 1)),
            _ => return None,
        }
    }
}

fn quick_fast(answer: &str, now: Timestamp) -> Option<Quota> {
    let bytes = answer.as_bytes();
    let mut i = skip_ws_bytes(bytes, 0);
    if bytes.get(i) != Some(&b'{') {
        return None;
    }
    i = skip_ws_bytes(bytes, i + 1);
    if bytes.get(i) == Some(&b'}') {
        return None;
    }
    let mut quota = None;
    loop {
        let (key, after_key) = read_plain_string(bytes, i)?;
        i = skip_ws_bytes(bytes, after_key);
        if bytes.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws_bytes(bytes, i + 1);
        match key {
            b"type" => {
                let (val, next) = read_plain_string(bytes, i)?;
                if val != b"control_response" {
                    return None;
                }
                i = next;
            }
            b"response" => {
                if quota.is_some() {
                    return None;
                }
                let (val, next) = parse_quick_response(bytes, i, now)?;
                quota = Some(val);
                i = next;
            }
            _ => i = skip_json_value(bytes, i, 8)?,
        }
        i = skip_ws_bytes(bytes, i);
        match *bytes.get(i)? {
            b',' => i = skip_ws_bytes(bytes, i + 1),
            b'}' => {
                i = skip_ws_bytes(bytes, i + 1);
                return (i == bytes.len()).then_some(quota?);
            }
            _ => return None,
        }
    }
}

pub fn quick(answer: &str, now: Timestamp) -> Result<Quota, Trouble> {
    if let Some(quota) = quick_fast(answer, now) {
        return Ok(quota);
    }
    quick_slow(answer, now)
}

#[cold]
#[inline(never)]
fn quick_slow(answer: &str, now: Timestamp) -> Result<Quota, Trouble> {
    let mut quota = Quota::default();
    let mut trouble = None;
    let seed = FieldSeed {
        field: "response",
        inner: FieldSeed {
            field: "response",
            inner: FieldSeed {
                field: "rate_limits",
                inner: FieldSeed {
                    field: "limits",
                    inner: LimitsSeed { now, quota: &mut quota, trouble: &mut trouble },
                },
            },
        },
    };
    let mut de = serde_json::Deserializer::from_str(answer);
    match seed.deserialize(&mut de).and_then(|()| de.end()) {
        Ok(()) => Ok(quota),
        Err(err) => Err(trouble.unwrap_or_else(|| Trouble::from(err))),
    }
}

pub struct Settings {
    pub env: Vec<(String, String)>,
    pub pays: Vec<&'static str>,
    pub yolo: bool,
    pub plugins_gone: bool,
    pub days: i64,
    pub runs: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSettings {
    #[serde(default)]
    env: Option<Value>,
    #[serde(default)]
    api_key_helper: Option<IgnoredAny>,
    #[serde(default)]
    force_login_method: Option<IgnoredAny>,
    #[serde(default, rename = "forceLoginOrgUUID")]
    force_login_org_uuid: Option<IgnoredAny>,
    #[serde(default)]
    permissions: Option<Value>,
    #[serde(default)]
    enabled_plugins: Option<Value>,
    #[serde(default)]
    cleanup_period_days: Option<Value>,
    #[serde(default)]
    hooks: Option<Value>,
    #[serde(default)]
    status_line: Option<Value>,
}

#[inline(always)]
fn default_settings() -> Settings {
    Settings { env: Vec::new(), pays: Vec::new(), yolo: false, plugins_gone: false, days: 30, runs: Vec::new() }
}

fn parse_permissions_yolo(bytes: &[u8], mut i: usize) -> Option<(bool, usize)> {
    if bytes.get(i) != Some(&b'{') {
        return None;
    }
    i = skip_ws_bytes(bytes, i + 1);
    if bytes.get(i) == Some(&b'}') {
        return Some((false, i + 1));
    }
    let mut yolo = false;
    let mut seen_mode = false;
    loop {
        let (key, after_key) = read_plain_string(bytes, i)?;
        i = skip_ws_bytes(bytes, after_key);
        if bytes.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws_bytes(bytes, i + 1);
        if key == b"defaultMode" {
            if seen_mode {
                return None;
            }
            seen_mode = true;
            let (val, next) = read_plain_string(bytes, i)?;
            yolo = val == b"bypassPermissions";
            i = next;
        } else {
            i = skip_json_value(bytes, i, 6)?;
        }
        i = skip_ws_bytes(bytes, i);
        match *bytes.get(i)? {
            b',' => i = skip_ws_bytes(bytes, i + 1),
            b'}' => return Some((yolo, i + 1)),
            _ => return None,
        }
    }
}

fn settings_fast(bytes: &[u8]) -> Option<Settings> {
    let mut i = skip_ws_bytes(bytes, 0);
    if i == bytes.len() {
        return Some(default_settings());
    }
    match *bytes.get(i)? {
        b'n' if bytes.get(i..i + 4) == Some(b"null") => {
            i = skip_ws_bytes(bytes, i + 4);
            return (i == bytes.len()).then(default_settings);
        }
        b'{' => {}
        _ => return None,
    }
    i = skip_ws_bytes(bytes, i + 1);
    if bytes.get(i) == Some(&b'}') {
        i = skip_ws_bytes(bytes, i + 1);
        return (i == bytes.len()).then(default_settings);
    }
    let mut days = 30i64;
    let mut yolo = false;
    let mut seen_days = false;
    let mut seen_permissions = false;
    loop {
        let (key, after_key) = read_plain_string(bytes, i)?;
        i = skip_ws_bytes(bytes, after_key);
        if bytes.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws_bytes(bytes, i + 1);
        match key {
            b"cleanupPeriodDays" => {
                if seen_days {
                    return None;
                }
                seen_days = true;
                let (val, next) = read_i64(bytes, i)?;
                days = val;
                i = next;
            }
            b"permissions" => {
                if seen_permissions {
                    return None;
                }
                seen_permissions = true;
                let (val, next) = parse_permissions_yolo(bytes, i)?;
                yolo = val;
                i = next;
            }
            b"env" | b"apiKeyHelper" | b"forceLoginMethod" | b"forceLoginOrgUUID" | b"hooks" | b"statusLine"
            | b"enabledPlugins" => return None,
            _ => i = skip_json_value(bytes, i, 6)?,
        }
        i = skip_ws_bytes(bytes, i);
        match *bytes.get(i)? {
            b',' => i = skip_ws_bytes(bytes, i + 1),
            b'}' => {
                i = skip_ws_bytes(bytes, i + 1);
                if i != bytes.len() {
                    return None;
                }
                return Some(Settings {
                    env: Vec::new(),
                    pays: Vec::new(),
                    yolo,
                    plugins_gone: false,
                    days,
                    runs: Vec::new(),
                });
            }
            _ => return None,
        }
    }
}

#[cold]
#[inline(never)]
fn settings_slow(text: &str, folder: &Path) -> Result<Settings, Trouble> {
    if text.trim().is_empty() {
        return Ok(default_settings());
    }
    let all = serde_json::from_str::<Option<RawSettings>>(text)?.unwrap_or_default();
    let env = match all.env {
        Some(Value::Object(map)) => map
            .into_iter()
            .filter_map(|(name, value)| match value {
                Value::String(value) => Some((name, value)),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    let mut pays = Vec::new();
    if all.api_key_helper.is_some() {
        pays.push("apiKeyHelper");
    }
    if all.force_login_method.is_some() {
        pays.push("forceLoginMethod");
    }
    if all.force_login_org_uuid.is_some() {
        pays.push("forceLoginOrgUUID");
    }
    let yolo =
        all.permissions.as_ref().and_then(|value| value.get("defaultMode")).is_some_and(|v| v == "bypassPermissions");
    let plugins_gone =
        all.enabled_plugins.as_ref().and_then(Value::as_object).is_some_and(|map| map.values().any(|on| *on != false))
            && !folder.join("plugins").exists();
    let days = all.cleanup_period_days.as_ref().and_then(Value::as_i64).unwrap_or(30);
    let mut runs = Vec::new();
    let mut todo = Vec::new();
    if let Some(hooks) = all.hooks {
        todo.push(hooks);
    }
    if let Some(status_line) = all.status_line {
        todo.push(status_line);
    }
    while let Some(value) = todo.pop() {
        match value {
            Value::Array(items) => todo.extend(items),
            Value::Object(mut map) => {
                if let Some(Value::String(command)) = map.remove("command") {
                    runs.push(command);
                }
                todo.extend(map.into_values());
            }
            _ => {}
        }
    }
    Ok(Settings { env, pays, yolo, plugins_gone, days, runs })
}

pub fn settings(folder: &Path) -> Result<Settings, Trouble> {
    let Some(mut file) = open_child(folder, "settings.json") else {
        return Ok(default_settings());
    };
    let mut buf = [0u8; 4096];
    let mut len = 0;
    while len < buf.len() {
        match file.read(&mut buf[len..]) {
            Ok(0) => break,
            Ok(n) => len += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Ok(default_settings()),
        }
    }
    let mut overflow;
    let bytes = if len == buf.len() {
        overflow = buf.to_vec();
        if file.read_to_end(&mut overflow).is_err() {
            return Ok(default_settings());
        }
        overflow.as_slice()
    } else {
        &buf[..len]
    };
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Ok(default_settings());
    };
    if let Some(parsed) = settings_fast(text.as_bytes()) {
        return Ok(parsed);
    }
    settings_slow(text, folder)
}

#[inline]
fn find_byte_swar(bytes: &[u8], needle: u8) -> Option<usize> {
    const LO: u64 = 0x0101_0101_0101_0101;
    const HI: u64 = 0x8080_8080_8080_8080;
    let target = u64::from(needle) * LO;
    let mut i = 0;
    let (chunks, rem) = bytes.as_chunks::<8>();
    for chunk in chunks {
        let word = u64::from_le_bytes(*chunk);
        let x = word ^ target;
        let mask = x.wrapping_sub(LO) & !x & HI;
        if mask != 0 {
            return Some(i + (mask.trailing_zeros() as usize) / 8);
        }
        i += 8;
    }
    rem.iter().position(|&b| b == needle).map(|off| i + off)
}

#[inline]
fn find_quote_or_slash_swar(bytes: &[u8]) -> Option<usize> {
    const LO: u64 = 0x0101_0101_0101_0101;
    const HI: u64 = 0x8080_8080_8080_8080;
    const Q: u64 = (b'"' as u64) * LO;
    const S: u64 = (b'\\' as u64) * LO;
    let mut i = 0;
    let (chunks, rem) = bytes.as_chunks::<8>();
    for chunk in chunks {
        let word = u64::from_le_bytes(*chunk);
        let xq = word ^ Q;
        let xs = word ^ S;
        let mask = (xq.wrapping_sub(LO) & !xq & HI) | (xs.wrapping_sub(LO) & !xs & HI);
        if mask != 0 {
            return Some(i + (mask.trailing_zeros() as usize) / 8);
        }
        i += 8;
    }
    rem.iter().position(|&b| b == b'"' || b == b'\\').map(|off| i + off)
}

#[cold]
#[inline(never)]
fn decode_json_string(quoted: &[u8]) -> Option<String> {
    serde_json::from_slice(quoted).ok()
}

struct JsonReader {
    file: fs::File,
    buf: [u8; 8_192],
    pos: usize,
    len: usize,
    eof: bool,
}

impl JsonReader {
    fn new(file: fs::File) -> Self {
        Self { file, buf: [0u8; 8_192], pos: 0, len: 0, eof: false }
    }

    fn refill(&mut self) -> bool {
        if self.eof {
            return false;
        }
        loop {
            match self.file.read(&mut self.buf) {
                Ok(0) => {
                    self.eof = true;
                    self.pos = 0;
                    self.len = 0;
                    return false;
                }
                Ok(n) => {
                    self.pos = 0;
                    self.len = n;
                    return true;
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    self.eof = true;
                    self.pos = 0;
                    self.len = 0;
                    return false;
                }
            }
        }
    }

    #[inline]
    fn peek(&mut self) -> Option<u8> {
        if self.pos < self.len || self.refill() { Some(self.buf[self.pos]) } else { None }
    }

    #[inline]
    fn next_byte(&mut self) -> Option<u8> {
        if self.pos < self.len || self.refill() {
            let b = self.buf[self.pos];
            self.pos += 1;
            Some(b)
        } else {
            None
        }
    }

    #[inline(always)]
    fn skip_ws(&mut self) {
        if self.pos < self.len && self.buf[self.pos] > b' ' {
            return;
        }
        loop {
            let slice = &self.buf[self.pos..self.len];
            match slice.iter().position(|&b| !matches!(b, b' ' | b'\t' | b'\n' | b'\r')) {
                Some(offset) => {
                    self.pos += offset;
                    return;
                }
                None => {
                    self.pos = self.len;
                    if !self.refill() {
                        return;
                    }
                }
            }
        }
    }

    #[inline]
    fn expect_bytes(&mut self, expected: &[u8]) -> Option<()> {
        for &want in expected {
            if self.next_byte()? != want {
                return None;
            }
        }
        Some(())
    }

    #[inline]
    fn skip_string(&mut self) -> Option<()> {
        let mut escaped = false;
        loop {
            if self.pos >= self.len && !self.refill() {
                return None;
            }
            if escaped {
                self.pos += 1;
                escaped = false;
                continue;
            }
            let slice = &self.buf[self.pos..self.len];
            let Some(offset) = find_quote_or_slash_swar(slice) else {
                self.pos = self.len;
                continue;
            };
            let hit = slice[offset];
            self.pos += offset + 1;
            if hit == b'"' {
                return Some(());
            }
            if self.pos < self.len {
                self.pos += 1;
            } else {
                escaped = true;
            }
        }
    }

    fn skip_number(&mut self) -> Option<()> {
        loop {
            let slice = &self.buf[self.pos..self.len];
            match slice.iter().position(|&b| !matches!(b, b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-')) {
                Some(offset) => {
                    self.pos += offset;
                    return Some(());
                }
                None => {
                    self.pos = self.len;
                    if !self.refill() {
                        return Some(());
                    }
                }
            }
        }
    }

    fn skip_compound(&mut self) -> Option<()> {
        const STRUCT: [u8; 256] = {
            let mut table = [0u8; 256];
            table[b'"' as usize] = 1;
            table[b'{' as usize] = 2;
            table[b'[' as usize] = 2;
            table[b'}' as usize] = 3;
            table[b']' as usize] = 3;
            table
        };
        let mut depth: usize = 1;
        let mut in_string = false;
        let mut escaped = false;
        loop {
            if self.pos >= self.len && !self.refill() {
                return None;
            }
            let mut pos = self.pos;
            let len = self.len;
            let buf = &self.buf[..len];
            while pos < len {
                if in_string {
                    if escaped {
                        pos += 1;
                        escaped = false;
                        continue;
                    }
                    let slice = &buf[pos..];
                    let Some(offset) = find_quote_or_slash_swar(slice) else {
                        pos = len;
                        break;
                    };
                    let hit = slice[offset];
                    pos += offset + 1;
                    if hit == b'"' {
                        in_string = false;
                    } else if pos < len {
                        pos += 1;
                    } else {
                        escaped = true;
                    }
                } else {
                    let mut hit = 0u8;
                    while pos < len {
                        let c = STRUCT[buf[pos] as usize];
                        pos += 1;
                        if c != 0 {
                            hit = c;
                            break;
                        }
                    }
                    match hit {
                        1 => in_string = true,
                        2 => depth += 1,
                        3 => {
                            depth -= 1;
                            if depth == 0 {
                                self.pos = pos;
                                return Some(());
                            }
                        }
                        _ => break,
                    }
                }
            }
            self.pos = pos;
        }
    }

    #[inline]
    fn skip_value(&mut self) -> Option<()> {
        match self.next_byte()? {
            b'"' => self.skip_string(),
            b'{' | b'[' => self.skip_compound(),
            b't' => self.expect_bytes(b"rue"),
            b'f' => self.expect_bytes(b"alse"),
            b'n' => self.expect_bytes(b"ull"),
            b'-' | b'0'..=b'9' => self.skip_number(),
            _ => None,
        }
    }

    fn read_key_is_mcp_servers(&mut self) -> Option<bool> {
        const TARGET: &[u8] = b"mcpServers";
        const MAX_ENCODED: usize = TARGET.len() * 6 + 2;
        if self.next_byte()? != b'"' {
            return None;
        }
        let slice = &self.buf[self.pos..self.len];
        if let Some(offset) = has_ctrl_quote_or_slash_swar(slice)
            && slice[offset] == b'"'
        {
            let raw = &slice[..offset];
            self.pos += offset + 1;
            return Some(raw == TARGET);
        }
        let mut quoted = Vec::with_capacity(MAX_ENCODED);
        quoted.push(b'"');
        let mut has_escape = false;
        let mut escaped = false;
        loop {
            if self.pos >= self.len && !self.refill() {
                return None;
            }
            if escaped {
                let b = self.buf[self.pos];
                self.pos += 1;
                quoted.push(b);
                escaped = false;
                if quoted.len() > MAX_ENCODED {
                    self.skip_string()?;
                    return Some(false);
                }
                continue;
            }
            let slice = &self.buf[self.pos..self.len];
            let Some(offset) = slice.iter().position(|&b| b == b'"' || b == b'\\') else {
                if quoted.len() + slice.len() > MAX_ENCODED {
                    self.pos = self.len;
                    self.skip_string()?;
                    return Some(false);
                }
                quoted.extend_from_slice(slice);
                self.pos = self.len;
                continue;
            };
            let hit = slice[offset];
            if quoted.len() + offset + 1 > MAX_ENCODED {
                self.pos += offset + 1;
                if hit == b'\\' {
                    self.next_byte()?;
                    self.skip_string()?;
                }
                return Some(false);
            }
            quoted.extend_from_slice(&slice[..offset + 1]);
            self.pos += offset + 1;
            if hit == b'"' {
                if !has_escape {
                    let raw = &quoted[1..quoted.len() - 1];
                    if raw.iter().any(|&b| b < 0x20) {
                        return None;
                    }
                    return Some(raw == TARGET);
                }
                let decoded = decode_json_string(&quoted)?;
                return Some(decoded.as_bytes() == TARGET);
            }
            has_escape = true;
            escaped = true;
        }
    }

    fn read_owned_key(&mut self) -> Option<String> {
        if self.next_byte()? != b'"' {
            return None;
        }
        let slice = &self.buf[self.pos..self.len];
        if let Some(offset) = has_ctrl_quote_or_slash_swar(slice)
            && slice[offset] == b'"'
        {
            let raw = &slice[..offset];
            self.pos += offset + 1;
            return std::str::from_utf8(raw).ok().map(str::to_owned);
        }
        let mut quoted = Vec::with_capacity(32);
        quoted.push(b'"');
        let mut escaped = false;
        loop {
            if self.pos >= self.len && !self.refill() {
                return None;
            }
            if escaped {
                let b = self.buf[self.pos];
                self.pos += 1;
                quoted.push(b);
                escaped = false;
                continue;
            }
            let slice = &self.buf[self.pos..self.len];
            let Some(offset) = slice.iter().position(|&b| b == b'"' || b == b'\\') else {
                quoted.extend_from_slice(slice);
                self.pos = self.len;
                continue;
            };
            let hit = slice[offset];
            quoted.extend_from_slice(&slice[..offset + 1]);
            self.pos += offset + 1;
            if hit == b'"' {
                return decode_json_string(&quoted);
            }
            escaped = true;
        }
    }

    fn read_object_keys(&mut self) -> Option<BTreeSet<String>> {
        if self.next_byte()? != b'{' {
            return None;
        }
        let mut keys = BTreeSet::new();
        let mut first = true;
        loop {
            self.skip_ws();
            if self.peek()? == b'}' {
                self.pos += 1;
                return Some(keys);
            }
            if !first {
                if self.next_byte()? != b',' {
                    return None;
                }
                self.skip_ws();
            }
            let key = self.read_owned_key()?;
            self.skip_ws();
            if self.next_byte()? != b':' {
                return None;
            }
            self.skip_ws();
            self.skip_value()?;
            keys.insert(key);
            first = false;
        }
    }
}

pub fn servers(home: &Home, base: &Path) -> Option<BTreeSet<String>> {
    let file = open_child(home.path.as_deref().unwrap_or(base), ".claude.json")?;
    let mut reader = JsonReader::new(file);
    reader.skip_ws();
    if reader.next_byte()? != b'{' {
        return None;
    }
    let mut first = true;
    loop {
        reader.skip_ws();
        if reader.peek()? == b'}' {
            return None;
        }
        if !first {
            if reader.next_byte()? != b',' {
                return None;
            }
            reader.skip_ws();
        }
        let is_mcp = reader.read_key_is_mcp_servers()?;
        reader.skip_ws();
        if reader.next_byte()? != b':' {
            return None;
        }
        reader.skip_ws();
        if is_mcp {
            return if reader.peek()? == b'{' { reader.read_object_keys() } else { None };
        }
        reader.skip_value()?;
        first = false;
    }
}

fn has_oauth_account(haystack: &[u8]) -> bool {
    const NEEDLE: &[u8; 14] = b"\"oauthAccount\"";
    const ANCHOR_OFFSET: usize = 6;
    const ANCHOR: u8 = NEEDLE[ANCHOR_OFFSET];
    if haystack.len() < NEEDLE.len() {
        return false;
    }
    let end = haystack.len() - (NEEDLE.len() - ANCHOR_OFFSET - 1);
    let mut offset = ANCHOR_OFFSET;
    while offset < end {
        let Some(pos) = find_byte_swar(&haystack[offset..end], ANCHOR) else {
            return false;
        };
        let start = offset + pos - ANCHOR_OFFSET;
        if &haystack[start..start + NEEDLE.len()] == NEEDLE {
            return true;
        }
        offset = offset + pos + 1;
    }
    false
}

#[cold]
fn scan_middle(file: &mut fs::File, mid_start: u64, mid_end: u64) -> bool {
    const CHUNK: usize = 65_536;
    const OVERLAP: usize = 13;
    if file.seek(SeekFrom::Start(mid_start)).is_err() {
        return false;
    }
    let mut buf = [0u8; CHUNK];
    let mut remaining = mid_end - mid_start;
    let mut carry = 0;
    while remaining > 0 {
        let want = (CHUNK - carry).min(remaining as usize);
        let read = match file.read(&mut buf[carry..carry + want]) {
            Ok(0) => return false,
            Ok(read) => read,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return false,
        };
        let filled = carry + read;
        if has_oauth_account(&buf[..filled]) {
            return true;
        }
        remaining -= read as u64;
        carry = filled.min(OVERLAP);
        buf.copy_within(filled - carry..filled, 0);
    }
    false
}

#[cold]
fn scan_stream(file: &mut fs::File, tail: &[u8]) -> bool {
    const CHUNK: usize = 65_536;
    const OVERLAP: usize = 13;
    let mut buf = [0u8; CHUNK];
    let mut carry = tail.len();
    buf[..carry].copy_from_slice(tail);
    loop {
        let read = match file.read(&mut buf[carry..]) {
            Ok(0) => return false,
            Ok(read) => read,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return false,
        };
        let filled = carry + read;
        if has_oauth_account(&buf[..filled]) {
            return true;
        }
        carry = filled.min(OVERLAP);
        buf.copy_within(filled - carry..filled, 0);
    }
}

pub fn used(path: &Path) -> bool {
    const EDGE: usize = 8_192;
    const OVERLAP: usize = 13;
    let Some(mut file) = open_child(path, ".claude.json") else { return false };
    let mut buf = [0u8; EDGE];
    let mut head_len = 0;
    while head_len < EDGE {
        match file.read(&mut buf[head_len..]) {
            Ok(0) => return has_oauth_account(&buf[..head_len]),
            Ok(read) => head_len += read,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return false,
        }
    }
    if has_oauth_account(&buf[..head_len]) {
        return true;
    }
    let file_len = match file.metadata() {
        Ok(meta) => meta.len(),
        Err(_) => return false,
    };
    if file_len <= EDGE as u64 {
        return false;
    }
    let tail_start = (file_len - EDGE as u64).max((EDGE - OVERLAP) as u64);
    if file.seek(SeekFrom::Start(tail_start)).is_ok() {
        let mut tail_len = 0;
        while tail_len < EDGE {
            match file.read(&mut buf[tail_len..]) {
                Ok(0) => break,
                Ok(read) => tail_len += read,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return false,
            }
        }
        if has_oauth_account(&buf[..tail_len]) {
            return true;
        }
        if tail_start <= (EDGE - OVERLAP) as u64 {
            return false;
        }
        let mid_start = (EDGE - OVERLAP) as u64;
        let mid_end = (tail_start + OVERLAP as u64).min(file_len);
        return scan_middle(&mut file, mid_start, mid_end);
    }
    scan_stream(&mut file, &buf[head_len - OVERLAP..head_len])
}

const ASK: &str = concat!(
    r#"{"type":"control_request","request_id":"1","request":{"subtype":"get_usage","skip_behaviors":true}}"#,
    "\n"
);
const QUIET: [&str; 4] = ["--no-session-persistence", "--strict-mcp-config", "--setting-sources", ""];

pub fn read(home: &Home, shell: &Shell, account: &mut Account) -> Result<Quota, Trouble> {
    login(&shell.ask(home.command()?.args(["auth", "status", "--json"]), "", 0)?.out, account)?;
    if !account.signed_in {
        return Ok(Quota::default());
    }
    let stream = ["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose"];
    let said = shell.ask(home.command()?.args(stream).args(QUIET), ASK, 1)?;
    let quota = quick(&said.out, Timestamp::now()).and_then(super::sound);
    if quota.is_ok() {
        return quota;
    }
    let slow = ["-p", "/usage", "--output-format", "json"];
    parse(&shell.ask(home.command()?.args(slow).args(QUIET), "", 0)?.out, Timestamp::now())
}
