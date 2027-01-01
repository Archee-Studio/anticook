use std::{
    borrow::Cow,
    collections::HashMap,
    env, fmt, fs,
    io::Read,
    marker::PhantomData,
    path::{Path, PathBuf},
};

use jiff::{SignedDuration, Timestamp};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{self, Visitor},
};

use crate::{quota::Tool, store::Store, tools::Home};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub account: String,
    pub name: String,
    pub gpu: String,
    #[serde(serialize_with = "crate::quota::serialize_timestamp")]
    pub start: Timestamp,
    #[serde(serialize_with = "crate::quota::serialize_timestamp")]
    pub seen: Timestamp,
    #[serde(serialize_with = "crate::quota::serialize_opt_timestamp")]
    pub end: Option<Timestamp>,
    pub failed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Start {
    #[serde(serialize_with = "crate::quota::serialize_timestamp", deserialize_with = "deserialize_timestamp")]
    pub at: Timestamp,
    pub name: String,
    pub home: Option<PathBuf>,
}

struct CowStr<'a>(Cow<'a, str>);

impl<'de: 'a, 'a> Deserialize<'de> for CowStr<'a> {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct Text<'a>(PhantomData<&'a ()>);
        impl<'de: 'a, 'a> Visitor<'de> for Text<'a> {
            type Value = CowStr<'a>;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a string")
            }
            fn visit_borrowed_str<E: de::Error>(self, value: &'de str) -> Result<Self::Value, E> {
                Ok(CowStr(Cow::Borrowed(value)))
            }
            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                Ok(CowStr(Cow::Owned(value.to_owned())))
            }
            fn visit_string<E: de::Error>(self, value: String) -> Result<Self::Value, E> {
                Ok(CowStr(Cow::Owned(value)))
            }
        }
        de.deserialize_str(Text(PhantomData))
    }
}

#[derive(Deserialize)]
struct Event<'a> {
    #[serde(deserialize_with = "deserialize_timestamp")]
    timestamp: Timestamp,
    #[serde(borrow)]
    event_type: CowStr<'a>,
    #[serde(borrow)]
    accelerator: Option<CowStr<'a>>,
    #[serde(borrow)]
    reason: Option<CowStr<'a>>,
}

const GPU_CPU: u32 = 0;
const GPU_L4: u32 = 1;
const GPU_T4: u32 = 2;
const GPU_A100: u32 = 3;
const GPU_V100: u32 = 4;
const GPU_H100: u32 = 5;
const GPU_OTHER_BASE: u32 = 6;

#[derive(Default)]
struct GpuTable {
    other: Vec<Box<str>>,
}

impl GpuTable {
    #[inline]
    fn intern_opt(&mut self, raw: Option<&str>) -> u32 {
        match raw {
            None | Some("NONE" | "CPU") => GPU_CPU,
            Some("L4") => GPU_L4,
            Some("T4") => GPU_T4,
            Some("A100") => GPU_A100,
            Some("V100") => GPU_V100,
            Some("H100") => GPU_H100,
            Some(other) => self.intern_other(other),
        }
    }

    #[inline]
    fn intern_bytes(&mut self, raw: Option<&[u8]>) -> Option<u32> {
        match raw {
            None | Some(b"NONE" | b"CPU") => Some(GPU_CPU),
            Some(b"L4") => Some(GPU_L4),
            Some(b"T4") => Some(GPU_T4),
            Some(b"A100") => Some(GPU_A100),
            Some(b"V100") => Some(GPU_V100),
            Some(b"H100") => Some(GPU_H100),
            Some(other) => Some(self.intern_other(std::str::from_utf8(other).ok()?)),
        }
    }

    #[cold]
    #[inline(never)]
    fn intern_other(&mut self, other: &str) -> u32 {
        if let Some(pos) = self.other.iter().position(|item| item.as_ref() == other)
            && let Ok(idx) = u32::try_from(pos)
            && let Some(code) = idx.checked_add(GPU_OTHER_BASE)
        {
            return code;
        }
        let Ok(idx) = u32::try_from(self.other.len()) else { return GPU_CPU };
        let Some(code) = idx.checked_add(GPU_OTHER_BASE) else { return GPU_CPU };
        self.other.push(other.into());
        code
    }

    #[inline]
    fn to_string(&self, gpu: u32) -> String {
        match gpu {
            GPU_CPU => "CPU".to_owned(),
            GPU_L4 => "L4".to_owned(),
            GPU_T4 => "T4".to_owned(),
            GPU_A100 => "A100".to_owned(),
            GPU_V100 => "V100".to_owned(),
            GPU_H100 => "H100".to_owned(),
            code => {
                let idx = (code - GPU_OTHER_BASE) as usize;
                self.other.get(idx).map_or_else(String::new, |text| text.as_ref().to_owned())
            }
        }
    }
}

#[derive(Clone, Copy)]
struct RawRun {
    start: Timestamp,
    seen: Timestamp,
    end: Option<Timestamp>,
    name: u32,
    gpu: u32,
    failed: bool,
}

#[derive(Clone, Copy)]
enum FastLine {
    Created { at: Timestamp, gpu: u32 },
    Terminated { at: Timestamp, pruned: bool, failed: bool },
    Tick(Timestamp),
    Skip,
}

const KEPT: usize = 400;
const QUARTER: SignedDuration = SignedDuration::from_hours(90 * 24);
const START: SignedDuration = SignedDuration::from_mins(10);
const MAX_SKIP_DEPTH: u8 = 16;
const FRAC_SCALES: [i32; 9] = [100_000_000, 10_000_000, 1_000_000, 100_000, 10_000, 1_000, 100, 10, 1];

#[derive(Clone, Copy)]
pub(crate) struct DateCache {
    ymd: [u8; 10],
    day_secs: i64,
}

impl DateCache {
    pub(crate) const fn new() -> Self {
        Self { ymd: [0; 10], day_secs: 0 }
    }
}

#[inline(always)]
fn nl_word(bytes: [u8; 8]) -> u64 {
    const LO: u64 = 0x0101_0101_0101_0101;
    const HI: u64 = 0x8080_8080_8080_8080;
    const MASK: u64 = 0x0a0a_0a0a_0a0a_0a0a;
    let word = u64::from_le_bytes(bytes) ^ MASK;
    word.wrapping_sub(LO) & !word & HI
}

#[inline]
pub(crate) fn find_newline(bytes: &[u8]) -> Option<usize> {
    let mut off = 0;
    let mut rest = bytes;
    while let Some((c0, r)) = rest.split_first_chunk::<8>()
        && let Some((c1, r)) = r.split_first_chunk::<8>()
        && let Some((c2, r)) = r.split_first_chunk::<8>()
        && let Some((c3, tail)) = r.split_first_chunk::<8>()
    {
        let h0 = nl_word(*c0);
        let h1 = nl_word(*c1);
        let h2 = nl_word(*c2);
        let h3 = nl_word(*c3);
        if (h0 | h1 | h2 | h3) != 0 {
            if h0 != 0 {
                return Some(off + (h0.trailing_zeros() / 8) as usize);
            }
            if h1 != 0 {
                return Some(off + 8 + (h1.trailing_zeros() / 8) as usize);
            }
            if h2 != 0 {
                return Some(off + 16 + (h2.trailing_zeros() / 8) as usize);
            }
            return Some(off + 24 + (h3.trailing_zeros() / 8) as usize);
        }
        off += 32;
        rest = tail;
    }
    while let Some((chunk, tail)) = rest.split_first_chunk::<8>() {
        let h = nl_word(*chunk);
        if h != 0 {
            return Some(off + (h.trailing_zeros() / 8) as usize);
        }
        off += 8;
        rest = tail;
    }
    rest.iter().position(|&b| b == b'\n').map(|idx| off + idx)
}

#[cfg(test)]
#[inline]
pub(crate) fn for_each_line<'a>(mut bytes: &'a [u8], mut f: impl FnMut(&'a [u8])) {
    while !bytes.is_empty() {
        if let Some(pos) = find_newline(bytes) {
            if pos > 0 {
                f(&bytes[..pos]);
            }
            bytes = &bytes[pos + 1..];
        } else {
            f(bytes);
            break;
        }
    }
}

#[inline]
pub(crate) fn stream_lines<const N: usize>(file: &mut fs::File, mut on_line: impl FnMut(&[u8])) -> std::io::Result<()> {
    let mut chunk = [0u8; N];
    let mut pending = 0usize;
    let mut overflow = Vec::new();
    loop {
        let n = match file.read(&mut chunk[pending..]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        let filled = pending + n;
        let mut slice = &chunk[..filled];
        if !overflow.is_empty() {
            if let Some(pos) = find_newline(slice) {
                overflow.extend_from_slice(&slice[..pos]);
                on_line(&overflow);
                overflow.clear();
                slice = &slice[pos + 1..];
            } else {
                overflow.extend_from_slice(slice);
                pending = 0;
                continue;
            }
        }
        let consumed = {
            let mut rest = slice;
            while let Some(pos) = find_newline(rest) {
                if pos > 0 {
                    on_line(&rest[..pos]);
                }
                rest = &rest[pos + 1..];
            }
            filled - rest.len()
        };
        let rem = filled - consumed;
        if rem == chunk.len() {
            overflow.extend_from_slice(&chunk[..rem]);
            pending = 0;
        } else {
            if rem > 0 {
                chunk.copy_within(consumed..filled, 0);
            }
            pending = rem;
        }
    }
    if !overflow.is_empty() {
        if pending > 0 {
            overflow.extend_from_slice(&chunk[..pending]);
        }
        on_line(&overflow);
    } else if pending > 0 {
        on_line(&chunk[..pending]);
    }
    Ok(())
}

#[inline(always)]
fn digits2(a: u8, b: u8) -> Option<u32> {
    let d0 = a.wrapping_sub(b'0');
    let d1 = b.wrapping_sub(b'0');
    (d0 < 10 && d1 < 10).then_some(u32::from(d0) * 10 + u32::from(d1))
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        2 if (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * i64::from(mp) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[inline(always)]
fn parse_fraction(bytes: &[u8]) -> Option<(i32, &[u8])> {
    let Some((&first, rest)) = bytes.split_first() else {
        return Some((0, bytes));
    };
    if first != b'.' {
        return Some((0, bytes));
    }
    if let &[f0, f1, f2, f3, f4, f5, ref tail @ ..] = rest
        && let Some(p0) = digits2(f0, f1)
        && let Some(p1) = digits2(f2, f3)
        && let Some(p2) = digits2(f4, f5)
        && !tail.first().is_some_and(u8::is_ascii_digit)
    {
        return Some(((p0 * 10_000 + p1 * 100 + p2) as i32 * 1_000, tail));
    }
    let mut nanos = 0i32;
    let mut idx = 0;
    while let Some(&b) = rest.get(idx) {
        let d = b.wrapping_sub(b'0');
        if d >= 10 {
            break;
        }
        let &scale = FRAC_SCALES.get(idx)?;
        nanos += i32::from(d) * scale;
        idx += 1;
    }
    if idx == 0 {
        return None;
    }
    Some((nanos, rest.get(idx..)?))
}

pub(crate) fn parse_rfc3339_fast(text: &str) -> Option<Timestamp> {
    parse_rfc3339_bytes(text.as_bytes())
}

#[inline]
pub(crate) fn parse_rfc3339_bytes_cached(bytes: &[u8], cache: &mut DateCache) -> Option<Timestamp> {
    let &[y0, y1, y2, y3, b'-', m0, m1, b'-', d0, d1, sep, h0, h1, b':', n0, n1, b':', s0, s1, ref rest @ ..] = bytes
    else {
        return None;
    };
    if !matches!(sep, b'T' | b't') {
        return None;
    }
    let ymd = [y0, y1, y2, y3, b'-', m0, m1, b'-', d0, d1];
    let day_secs = if ymd == cache.ymd {
        cache.day_secs
    } else {
        let year = digits2(y0, y1)? * 100 + digits2(y2, y3)?;
        let month = digits2(m0, m1)?;
        let day = digits2(d0, d1)?;
        if !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
            return None;
        }
        let secs = days_from_civil(i64::from(year), month, day) * 86_400;
        cache.ymd = ymd;
        cache.day_secs = secs;
        secs
    };
    let hour = digits2(h0, h1)?;
    let minute = digits2(n0, n1)?;
    let second = digits2(s0, s1)?;
    if hour >= 24 || minute >= 60 || second >= 60 {
        return None;
    }
    let (nanos, rest) = parse_fraction(rest)?;
    let offset = match rest {
        b"Z" | b"z" | b"+00:00" | b"-00:00" => 0i64,
        &[sign @ (b'+' | b'-'), oh0, oh1, b':', om0, om1] => {
            let oh = digits2(oh0, oh1)?;
            let om = digits2(om0, om1)?;
            if oh >= 24 || om >= 60 {
                return None;
            }
            let secs = i64::from(oh) * 3_600 + i64::from(om) * 60;
            if sign == b'+' { -secs } else { secs }
        }
        _ => return None,
    };
    let total = day_secs + i64::from(hour) * 3_600 + i64::from(minute) * 60 + i64::from(second) + offset;
    Timestamp::new(total, nanos).ok()
}

pub(crate) fn parse_rfc3339_bytes(bytes: &[u8]) -> Option<Timestamp> {
    let mut cache = DateCache::new();
    parse_rfc3339_bytes_cached(bytes, &mut cache)
}

pub(crate) fn parse_timestamp(text: &str) -> Option<Timestamp> {
    parse_rfc3339_fast(text).or_else(|| text.parse().ok())
}

pub(crate) fn deserialize_timestamp<'de, D>(de: D) -> Result<Timestamp, D::Error>
where
    D: Deserializer<'de>,
{
    struct Stamp;
    impl Visitor<'_> for Stamp {
        type Value = Timestamp;
        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a timestamp string")
        }
        fn visit_str<E: de::Error>(self, value: &str) -> Result<Timestamp, E> {
            parse_timestamp(value).ok_or_else(|| E::custom("invalid timestamp"))
        }
    }
    de.deserialize_str(Stamp)
}

#[inline(always)]
fn skip_ws(mut bytes: &[u8]) -> &[u8] {
    while let Some(&b) = bytes.first() {
        if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
            bytes = &bytes[1..];
        } else {
            break;
        }
    }
    bytes
}

#[inline(always)]
fn json_special_word(bytes: [u8; 8]) -> u64 {
    const LO: u64 = 0x0101_0101_0101_0101;
    const HI: u64 = 0x8080_8080_8080_8080;
    const Q: u64 = 0x2222_2222_2222_2222;
    const B: u64 = 0x5c5c_5c5c_5c5c_5c5c;
    const CTRL: u64 = 0x2020_2020_2020_2020;
    let w = u64::from_le_bytes(bytes);
    let q = w ^ Q;
    let b = w ^ B;
    let hq = q.wrapping_sub(LO) & !q;
    let hb = b.wrapping_sub(LO) & !b;
    let hc = w.wrapping_sub(CTRL) & !w;
    (hq | hb | hc) & HI
}

#[inline]
pub(crate) fn find_json_special(bytes: &[u8]) -> Option<usize> {
    let mut off = 0;
    let mut rest = bytes;
    while let Some((chunk, tail)) = rest.split_first_chunk::<8>() {
        let h = json_special_word(*chunk);
        if h != 0 {
            return Some(off + (h.trailing_zeros() / 8) as usize);
        }
        off += 8;
        rest = tail;
    }
    rest.iter().position(|&b| b == b'"' || b == b'\\' || b < 0x20).map(|idx| off + idx)
}

#[inline(always)]
fn read_simple_str_body(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let idx = find_json_special(bytes)?;
    if bytes[idx] == b'"' { Some((&bytes[..idx], &bytes[idx + 1..])) } else { None }
}

#[inline(always)]
fn read_ts_str_body(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    if bytes.len() > 32 && bytes[19] == b'.' && &bytes[26..33] == b"+00:00\"" {
        return Some((&bytes[..32], &bytes[33..]));
    }
    if bytes.len() > 27 && bytes[19] == b'.' && &bytes[26..28] == b"Z\"" {
        return Some((&bytes[..27], &bytes[28..]));
    }
    if bytes.len() > 20 && bytes[19] == b'Z' && bytes[20] == b'"' {
        return Some((&bytes[..20], &bytes[21..]));
    }
    read_simple_str_body(bytes)
}

#[inline(always)]
fn read_simple_str(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    read_simple_str_body(bytes.strip_prefix(b"\"")?)
}

#[inline]
fn skip_json_str(bytes: &[u8]) -> Option<&[u8]> {
    let mut rest = bytes.strip_prefix(b"\"")?;
    loop {
        let idx = find_json_special(rest)?;
        let b = *rest.get(idx)?;
        if b == b'"' {
            return rest.get(idx + 1..);
        }
        if b < 0x20 {
            return None;
        }
        let esc = *rest.get(idx + 1)?;
        let skip = match esc {
            b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => 2,
            b'u' => {
                let hex = rest.get(idx + 2..idx + 6)?;
                if !hex.iter().all(u8::is_ascii_hexdigit) {
                    return None;
                }
                6
            }
            _ => return None,
        };
        rest = rest.get(idx + skip..)?;
    }
}

fn skip_json_number(bytes: &[u8]) -> Option<&[u8]> {
    let mut rest = bytes.strip_prefix(b"-").unwrap_or(bytes);
    match *rest.first()? {
        b'0' => rest = rest.get(1..)?,
        b'1'..=b'9' => {
            rest = rest.get(1..)?;
            while rest.first().is_some_and(u8::is_ascii_digit) {
                rest = rest.get(1..)?;
            }
        }
        _ => return None,
    }
    if let Some(after) = rest.strip_prefix(b".") {
        if !after.first().is_some_and(u8::is_ascii_digit) {
            return None;
        }
        rest = after.get(1..)?;
        while rest.first().is_some_and(u8::is_ascii_digit) {
            rest = rest.get(1..)?;
        }
    }
    if let Some(after) = rest.strip_prefix(b"e").or_else(|| rest.strip_prefix(b"E")) {
        let after = after.strip_prefix(b"+").or_else(|| after.strip_prefix(b"-")).unwrap_or(after);
        if !after.first().is_some_and(u8::is_ascii_digit) {
            return None;
        }
        rest = after.get(1..)?;
        while rest.first().is_some_and(u8::is_ascii_digit) {
            rest = rest.get(1..)?;
        }
    }
    Some(rest)
}

fn skip_simple_value(bytes: &[u8], depth: u8) -> Option<&[u8]> {
    match *bytes.first()? {
        b'"' => skip_json_str(bytes),
        b'n' => bytes.strip_prefix(b"null"),
        b't' => bytes.strip_prefix(b"true"),
        b'f' => bytes.strip_prefix(b"false"),
        b'-' | b'0'..=b'9' => skip_json_number(bytes),
        b'[' => {
            if depth == 0 {
                return None;
            }
            let mut rest = skip_ws(bytes.get(1..)?);
            if let Some(after) = rest.strip_prefix(b"]") {
                return Some(after);
            }
            loop {
                rest = skip_ws(skip_simple_value(rest, depth - 1)?);
                match *rest.first()? {
                    b']' => return rest.get(1..),
                    b',' => rest = skip_ws(rest.get(1..)?),
                    _ => return None,
                }
            }
        }
        b'{' => {
            if depth == 0 {
                return None;
            }
            let mut rest = skip_ws(bytes.get(1..)?);
            if let Some(after) = rest.strip_prefix(b"}") {
                return Some(after);
            }
            loop {
                rest = skip_ws(skip_json_str(rest)?).strip_prefix(b":")?;
                rest = skip_ws(skip_simple_value(skip_ws(rest), depth - 1)?);
                match *rest.first()? {
                    b'}' => return rest.get(1..),
                    b',' => rest = skip_ws(rest.get(1..)?),
                    _ => return None,
                }
            }
        }
        _ => None,
    }
}

#[inline(always)]
fn parse_tail_field<'a>(mut rest: &'a [u8], want: &[u8]) -> Option<Option<&'a [u8]>> {
    let mut value = None;
    let mut seen = false;
    loop {
        rest = match rest.first()? {
            b',' | b'}' => rest,
            _ => skip_ws(rest),
        };
        match *rest.first()? {
            b'}' => return (rest.len() == 1).then_some(value),
            b',' => {
                let after_comma = rest.get(1..)?;
                let (key, after_key) = if let Some(after) = after_comma.strip_prefix(b" \"") {
                    read_simple_str_body(after)?
                } else {
                    read_simple_str(skip_ws(after_comma))?
                };
                rest = if let Some(after) = after_key.strip_prefix(b": ") {
                    after
                } else {
                    skip_ws(skip_ws(after_key).strip_prefix(b":")?)
                };
                if key == b"timestamp" || key == b"event_type" {
                    return None;
                }
                if key == want {
                    if seen {
                        return None;
                    }
                    seen = true;
                    if let Some(after) = rest.strip_prefix(b"null") {
                        rest = after;
                    } else {
                        let (val, after) = read_simple_str(rest)?;
                        value = Some(val);
                        rest = after;
                    }
                } else {
                    rest = skip_simple_value(rest, MAX_SKIP_DEPTH)?;
                }
            }
            _ => return None,
        }
    }
}

#[inline(always)]
fn parse_fast_line(line: &[u8], has_open: bool, cache: &mut DateCache, gpus: &mut GpuTable) -> Option<FastLine> {
    if let Some(after) = line.strip_prefix(b"{\"timestamp\": \"") {
        let (ts_bytes, after_ts) = read_ts_str_body(after)?;
        let after_ev = after_ts.strip_prefix(b", \"event_type\": \"")?;
        if let Some(after_ev_val) = after_ev.strip_prefix(b"execution\"") {
            let rest = match after_ev_val.first() {
                Some(b',' | b'}') => after_ev_val,
                _ => skip_ws(after_ev_val),
            };
            if !matches!(rest.first(), Some(b',' | b'}')) {
                return None;
            }
            if !has_open {
                return Some(FastLine::Skip);
            }
            let at = parse_rfc3339_bytes_cached(ts_bytes, cache)?;
            return Some(FastLine::Tick(at));
        }
        if let Some(after_ev_val) = after_ev.strip_prefix(b"session_created\"") {
            let rest = match after_ev_val.first() {
                Some(b',' | b'}') => after_ev_val,
                _ => skip_ws(after_ev_val),
            };
            if !matches!(rest.first(), Some(b',' | b'}')) {
                return None;
            }
            let at = parse_rfc3339_bytes_cached(ts_bytes, cache)?;
            let acc = parse_tail_field(rest, b"accelerator")?;
            let gpu = gpus.intern_bytes(acc)?;
            return Some(FastLine::Created { at, gpu });
        }
        if let Some(after_ev_val) = after_ev.strip_prefix(b"session_terminated\"") {
            let rest = match after_ev_val.first() {
                Some(b',' | b'}') => after_ev_val,
                _ => skip_ws(after_ev_val),
            };
            if !matches!(rest.first(), Some(b',' | b'}')) {
                return None;
            }
            if !has_open {
                return Some(FastLine::Skip);
            }
            let at = parse_rfc3339_bytes_cached(ts_bytes, cache)?;
            let reason = parse_tail_field(rest, b"reason")?;
            return Some(FastLine::Terminated {
                at,
                pruned: reason == Some(b"pruned"),
                failed: reason == Some(b"run_failed"),
            });
        }
        let (_, after_ev_val) = read_simple_str_body(after_ev)?;
        let rest = match after_ev_val.first() {
            Some(b',' | b'}') => after_ev_val,
            _ => skip_ws(after_ev_val),
        };
        if !matches!(rest.first(), Some(b',' | b'}')) {
            return None;
        }
        if !has_open {
            return Some(FastLine::Skip);
        }
        let at = parse_rfc3339_bytes_cached(ts_bytes, cache)?;
        return Some(FastLine::Tick(at));
    }
    parse_fast_line_loose(line, has_open, cache, gpus)
}

#[cold]
#[inline(never)]
fn parse_fast_line_loose(line: &[u8], has_open: bool, cache: &mut DateCache, gpus: &mut GpuTable) -> Option<FastLine> {
    let rest = line.strip_prefix(b"{")?;
    let rest = skip_ws(rest).strip_prefix(b"\"timestamp\"")?;
    let rest = skip_ws(rest).strip_prefix(b":")?;
    let (ts_bytes, rest) = read_simple_str(skip_ws(rest))?;
    let rest = skip_ws(rest).strip_prefix(b",")?;
    let rest = skip_ws(rest).strip_prefix(b"\"event_type\"")?;
    let rest = skip_ws(rest).strip_prefix(b":")?;
    let (ev_bytes, rest) = read_simple_str(skip_ws(rest))?;
    let rest = skip_ws(rest);
    if !matches!(rest.first(), Some(b',' | b'}')) {
        return None;
    }
    if ev_bytes == b"session_created" {
        let at = parse_rfc3339_bytes_cached(ts_bytes, cache)?;
        let acc = parse_tail_field(rest, b"accelerator")?;
        let gpu = gpus.intern_bytes(acc)?;
        return Some(FastLine::Created { at, gpu });
    }
    if ev_bytes == b"session_terminated" {
        if !has_open {
            return Some(FastLine::Skip);
        }
        let at = parse_rfc3339_bytes_cached(ts_bytes, cache)?;
        let reason = parse_tail_field(rest, b"reason")?;
        return Some(FastLine::Terminated {
            at,
            pruned: reason == Some(b"pruned"),
            failed: reason == Some(b"run_failed"),
        });
    }
    if !has_open {
        return Some(FastLine::Skip);
    }
    let at = parse_rfc3339_bytes_cached(ts_bytes, cache)?;
    Some(FastLine::Tick(at))
}

#[inline(always)]
fn last_open(raws: &mut [RawRun]) -> Option<&mut RawRun> {
    raws.last_mut().filter(|run| run.end.is_none())
}

#[inline(always)]
fn push_created(name: u32, gpu: u32, at: Timestamp, start: usize, old: Option<Timestamp>, raws: &mut Vec<RawRun>) {
    if let Some(last) = last_open(&mut raws[start..]) {
        if old.is_some_and(|cutoff| last.seen < cutoff) {
            *last = RawRun { start: at, seen: at, end: None, name, gpu, failed: false };
            return;
        }
        last.end = Some(last.seen);
    }
    raws.push(RawRun { start: at, seen: at, end: None, name, gpu, failed: false });
}

#[inline(always)]
fn close_run(start: usize, old: Option<Timestamp>, raws: &mut Vec<RawRun>, pruned: bool, failed: bool, at: Timestamp) {
    let Some(run) = last_open(&mut raws[start..]) else { return };
    if old.is_some_and(|cutoff| run.seen < cutoff) {
        raws.pop();
        return;
    }
    run.end = Some(if pruned { run.seen } else { at });
    run.failed = failed;
}

#[cold]
#[inline(never)]
fn feed_fallback(
    name: u32,
    line: &[u8],
    start: usize,
    old: Option<Timestamp>,
    raws: &mut Vec<RawRun>,
    gpus: &mut GpuTable,
) {
    let Ok(event) = serde_json::from_slice::<Event>(line) else { return };
    let at = event.timestamp;
    if event.event_type.0 == "session_created" {
        let gpu = gpus.intern_opt(event.accelerator.as_ref().map(|kind| kind.0.as_ref()));
        push_created(name, gpu, at, start, old, raws);
        return;
    }
    let Some(run) = last_open(&mut raws[start..]) else { return };
    if event.event_type.0 == "session_terminated" {
        let reason = event.reason.as_ref().map(|text| text.0.as_ref());
        close_run(start, old, raws, reason == Some("pruned"), reason == Some("run_failed"), at);
    } else {
        run.seen = at;
    }
}

#[inline(always)]
fn feed(
    name: u32,
    line: &[u8],
    start: usize,
    old: Option<Timestamp>,
    raws: &mut Vec<RawRun>,
    gpus: &mut GpuTable,
    cache: &mut DateCache,
) {
    let line = if line.first() == Some(&b'{') && line.last() == Some(&b'}') {
        line
    } else {
        let trimmed = line.trim_ascii();
        if trimmed.first() != Some(&b'{') || trimmed.last() != Some(&b'}') {
            return;
        }
        trimmed
    };
    let has_open = raws.len() > start && raws.last().is_some_and(|run| run.end.is_none());
    if let Some(fast) = parse_fast_line(line, has_open, cache, gpus) {
        match fast {
            FastLine::Created { at, gpu } => push_created(name, gpu, at, start, old, raws),
            FastLine::Terminated { at, pruned, failed } => close_run(start, old, raws, pruned, failed, at),
            FastLine::Tick(at) => {
                if let Some(run) = last_open(&mut raws[start..]) {
                    run.seen = at;
                }
            }
            FastLine::Skip => {}
        }
        return;
    }
    feed_fallback(name, line, start, old, raws, gpus);
}

#[cfg(test)]
fn parse_events(name: u32, bytes: &[u8], old: Option<Timestamp>, raws: &mut Vec<RawRun>, gpus: &mut GpuTable) {
    if bytes.is_empty() {
        return;
    }
    let start = raws.len();
    raws.reserve((bytes.len() / 768).clamp(8, 1024));
    let mut cache = DateCache::new();
    for_each_line(bytes, |line| {
        feed(name, line, start, old, raws, gpus, &mut cache);
    });
    if let Some(cutoff) = old
        && raws.len() > start
        && raws.last().is_some_and(|run| run.end.is_some() && run.seen < cutoff)
    {
        raws.pop();
    }
}

fn stream_events(
    name: u32,
    file: &mut fs::File,
    old: Option<Timestamp>,
    raws: &mut Vec<RawRun>,
    gpus: &mut GpuTable,
) -> std::io::Result<()> {
    let start = raws.len();
    if raws.capacity() == 0 {
        raws.reserve(64);
    }
    let mut cache = DateCache::new();
    stream_lines::<65_536>(file, |line| {
        feed(name, line, start, old, raws, gpus, &mut cache);
    })?;
    if let Some(cutoff) = old
        && raws.len() > start
        && raws.last().is_some_and(|run| run.end.is_some() && run.seen < cutoff)
    {
        raws.pop();
    }
    Ok(())
}

#[cfg(test)]
fn events(name: &str, bytes: &[u8], runs: &mut Vec<Run>) {
    if bytes.is_empty() {
        return;
    }
    let mut raws = Vec::new();
    let mut gpus = GpuTable::default();
    parse_events(0, bytes, None, &mut raws, &mut gpus);
    runs.reserve(raws.len());
    for raw in raws {
        runs.push(Run {
            account: String::new(),
            name: name.to_owned(),
            gpu: gpus.to_string(raw.gpu),
            start: raw.start,
            seen: raw.seen,
            end: raw.end,
            failed: raw.failed,
        });
    }
}

#[cfg(test)]
fn whose(run: &Run, starts: &[Start], homes: &[Home]) -> String {
    let low = run.start.checked_sub(START).ok().unwrap_or(Timestamp::MIN);
    let start = starts.iter().filter(|start| low <= start.at && start.at <= run.start && start.name == run.name);
    let path = start.max_by_key(|start| start.at).and_then(|start| start.home.as_deref());
    let home = homes.iter().find(|home| home.tool == Tool::Colab && home.path.as_deref() == path);
    home.map(|home| home.name.clone()).unwrap_or_default()
}

fn lookup_home<'a>(colab_homes: &[(Option<&'a Path>, &'a str)], path: Option<&Path>) -> &'a str {
    colab_homes.iter().find(|(home_path, _)| *home_path == path).map_or("", |(_, name)| *name)
}

pub fn read(homes: &[Home]) -> Vec<Run> {
    let Some(base) = env::home_dir() else { return Vec::new() };
    let old = Timestamp::now() - QUARTER;
    let mut raws = Vec::new();
    let mut gpus = GpuTable::default();
    let mut names = Vec::new();
    for file in fs::read_dir(base.join(".config/colab-cli/history")).into_iter().flatten().flatten() {
        let path = file.path();
        if path.extension().is_none_or(|end| end != "jsonl") {
            continue;
        }
        let Some(name) = path.file_stem().and_then(|name| name.to_str()) else {
            continue;
        };
        let Ok(name_idx) = u32::try_from(names.len()) else {
            continue;
        };
        let Ok(mut opened) = fs::File::open(&path) else {
            continue;
        };
        let hint = opened.metadata().ok().map_or(64, |meta| (meta.len() / 768).clamp(32, 1024) as usize);
        if raws.capacity() - raws.len() < hint {
            raws.reserve(hint);
        }
        let before = raws.len();
        let other_before = gpus.other.len();
        if stream_events(name_idx, &mut opened, Some(old), &mut raws, &mut gpus).is_err() {
            raws.truncate(before);
            gpus.other.truncate(other_before);
            continue;
        }
        if raws.len() > before {
            names.push(name.to_owned());
        }
    }
    raws.retain(|run| run.seen >= old);
    if raws.is_empty() {
        return Vec::new();
    }
    if raws.len() > 1 {
        if raws.windows(2).all(|pair| pair[0].start < pair[1].start) {
            raws.reverse();
        } else if !raws.windows(2).all(|pair| pair[0].start >= pair[1].start) {
            raws.sort_by_key(|run| std::cmp::Reverse(run.start));
        }
    }
    raws.truncate(KEPT);
    let colab_homes: Vec<(Option<&Path>, &str)> = homes
        .iter()
        .filter(|home| home.tool == Tool::Colab)
        .map(|home| (home.path.as_deref(), home.name.as_str()))
        .collect();
    let starts = if colab_homes.is_empty() {
        Vec::new()
    } else if let [only] = names.as_slice() {
        Store::here().starts_matching(&[only.as_str()])
    } else {
        let match_names: Vec<&str> = names.iter().map(String::as_str).collect();
        Store::here().starts_matching(&match_names)
    };
    let default = if colab_homes.is_empty() { "" } else { lookup_home(&colab_homes, None) };
    let mut runs = Vec::with_capacity(raws.len());
    if starts.is_empty() {
        for raw in raws {
            let name = names.get(raw.name as usize).cloned().unwrap_or_default();
            let account = if default.is_empty() { String::new() } else { default.to_owned() };
            runs.push(Run {
                account,
                name,
                gpu: gpus.to_string(raw.gpu),
                start: raw.start,
                seen: raw.seen,
                end: raw.end,
                failed: raw.failed,
            });
        }
        return runs;
    }
    let mut buckets: Vec<Vec<(Timestamp, Option<&Path>)>> = (0..names.len()).map(|_| Vec::new()).collect();
    if names.len() == 1 {
        if let Some(only) = names.first() {
            for start in &starts {
                if start.name == *only
                    && let Some(bucket) = buckets.first_mut()
                {
                    bucket.push((start.at, start.home.as_deref()));
                }
            }
        }
    } else {
        let name_map: HashMap<&str, usize> = names.iter().enumerate().map(|(idx, name)| (name.as_str(), idx)).collect();
        for start in &starts {
            if let Some(&idx) = name_map.get(start.name.as_str())
                && let Some(bucket) = buckets.get_mut(idx)
            {
                bucket.push((start.at, start.home.as_deref()));
            }
        }
    }
    for bucket in &mut buckets {
        if !bucket.is_sorted_by_key(|entry| entry.0) {
            bucket.sort_by_key(|entry| entry.0);
        }
    }
    for raw in raws {
        let low = raw.start.checked_sub(START).ok().unwrap_or(Timestamp::MIN);
        let path = buckets.get(raw.name as usize).and_then(|bucket| {
            let idx = bucket.partition_point(|entry| entry.0 <= raw.start);
            bucket.get(idx.checked_sub(1)?).filter(|entry| entry.0 >= low).and_then(|entry| entry.1)
        });
        let account = lookup_home(&colab_homes, path);
        let name = names.get(raw.name as usize).cloned().unwrap_or_default();
        runs.push(Run {
            account: if account.is_empty() { String::new() } else { account.to_owned() },
            name,
            gpu: gpus.to_string(raw.gpu),
            start: raw.start,
            seen: raw.seen,
            end: raw.end,
            failed: raw.failed,
        });
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runs() -> Vec<Run> {
        let mut runs = Vec::new();
        events("work", include_str!("../answers/colab-0.8.1-history.jsonl").as_bytes(), &mut runs);
        runs
    }

    #[test]
    fn a_history_becomes_runs() {
        let runs = runs();
        let said: Vec<_> = runs.iter().map(|run| (run.gpu.as_str(), run.failed, run.end.is_some())).collect();
        assert_eq!(said, [("L4", false, true), ("T4", true, true), ("CPU", false, true), ("A100", false, false)]);
        assert_eq!(runs[2].end, Some(runs[2].seen));
        assert!(runs[3].seen > runs[3].start);
    }

    #[test]
    fn a_run_without_an_end_ends_when_the_next_one_starts() {
        let line = |hour: u8, kind: &str| {
            format!(r#"{{"timestamp":"2027-01-01T{hour:02}:00:00Z","event_type":"{kind}","accelerator":"A100"}}"#)
        };
        let lines = [line(1, "session_created"), line(2, "execution"), line(9, "session_created")].join("\n");
        let mut runs = Vec::new();
        events("work", lines.as_bytes(), &mut runs);
        let ends: Vec<_> = runs.into_iter().map(|run| (run.end, run.seen)).collect();
        assert_eq!(ends[0].0, Some(ends[0].1));
        assert_eq!((ends[0].1.to_string().as_str(), ends[1].0), ("2027-01-01T02:00:00Z", None));
    }

    #[cfg(unix)]
    #[test]
    fn a_line_that_is_not_text_hides_no_later_run() -> std::io::Result<()> {
        let test = "runs::tests::a_line_that_is_not_text_hides_no_later_run";
        let Some(base) = crate::shell::tests::den(test, &[])? else { return Ok(()) };
        let folder = base.join(".config/colab-cli/history");
        fs::create_dir_all(&folder)?;
        let start = format!(r#"{{"timestamp":"{}","event_type":"session_created"}}"#, Timestamp::now());
        fs::write(folder.join("work.jsonl"), [b"\xff\xfe\n", start.as_bytes()].concat())?;
        assert_eq!(read(&[]).len(), 1);
        Ok(())
    }

    #[test]
    fn a_run_belongs_to_the_account_cook_started_it_on() {
        let home = |name: &str, path: Option<&str>| Home {
            tool: Tool::Colab,
            name: name.into(),
            path: path.map(Into::into),
            known: None,
        };
        let homes = [home("main", None), home("work", Some("/w"))];
        let run = &runs()[0];
        let start = |mins: i64, path: Option<&str>| Start {
            at: run.start - SignedDuration::from_mins(mins),
            name: "work".into(),
            home: path.map(Into::into),
        };
        assert_eq!(whose(run, &[], &homes), "main");
        assert_eq!(whose(run, &[start(1, Some("/w"))], &homes), "work");
        assert_eq!(whose(run, &[start(3, Some("/w")), start(1, None)], &homes), "main");
        assert_eq!(whose(run, &[start(30, Some("/w"))], &homes), "main");
        assert_eq!(whose(run, &[start(1, Some("/gone"))], &homes), "");
        let other = Start { name: "other".into(), ..start(0, None) };
        assert_eq!(whose(run, &[start(1, Some("/w")), other], &homes), "work");
    }

    #[test]
    fn fast_timestamp_matches_jiff_across_formats() {
        let samples = [
            "1970-01-01T00:00:00Z",
            "2000-02-29T23:59:59.999999999Z",
            "2026-12-18T04:46:31.120000+00:00",
            "2027-01-01T09:30:15.5+07:00",
            "2027-01-01T09:30:15.123456789-05:30",
            "2027-01-01t02:00:00z",
        ];
        for sample in samples {
            let expected: Timestamp = sample.parse().unwrap_or_else(|err| unreachable!("{err}"));
            assert_eq!(parse_rfc3339_fast(sample), Some(expected), "{sample}");
        }
        for bad in ["", "2027-02-29T00:00:00Z", "2027-13-01T00:00:00Z", "2027-01-01T24:00:00Z", "2027-01-01T00:00:00.Z"]
        {
            assert_eq!(parse_rfc3339_fast(bad), None, "{bad}");
        }
    }

    #[test]
    fn fast_line_covers_every_colab_history_line_and_nested_values() {
        let mut cache = DateCache::new();
        let mut gpus = GpuTable::default();
        for_each_line(include_str!("../answers/colab-0.8.1-history.jsonl").as_bytes(), |line| {
            let line = line.trim_ascii();
            assert!(
                parse_fast_line(line, true, &mut cache, &mut gpus).is_some(),
                "{:?}",
                String::from_utf8_lossy(line)
            );
        });
        let created = br#"{"timestamp": "2026-12-18T04:46:31.120000+00:00", "event_type": "session_created", "tags": ["a", "b\n\"c\""], "meta": {"ok": true, "n": -1.5e+2, "empty": {}, "list": []}, "accelerator": "H100"}"#;
        assert!(matches!(
            parse_fast_line(created, false, &mut cache, &mut gpus),
            Some(FastLine::Created { gpu: GPU_H100, .. })
        ));
        let terminated = br#"{"timestamp": "2026-12-18T05:00:00.000000+00:00", "event_type": "session_terminated", "details": [{"code": 0}], "reason": "run_failed"}"#;
        assert!(matches!(
            parse_fast_line(terminated, true, &mut cache, &mut gpus),
            Some(FastLine::Terminated { pruned: false, failed: true, .. })
        ));
    }

    #[test]
    fn stream_events_handles_chunk_boundaries_and_long_lines() -> std::io::Result<()> {
        let dir = env::temp_dir().join(format!("cook-stream-{}", std::process::id()));
        let mut data = Vec::new();
        let pad = "a".repeat(32_700);
        data.extend_from_slice(
            format!(r#"{{"timestamp": "2027-01-01T00:00:00.120000+00:00", "event_type": "session_created", "accelerator": "T4", "pad": "{pad}"}}"#).as_bytes(),
        );
        data.push(b'\n');
        let giant = "b".repeat(40_000);
        data.extend_from_slice(
            format!(
                r#"{{"timestamp": "2027-01-01T00:05:00.120000+00:00", "event_type": "execution", "code": "{giant}"}}"#
            )
            .as_bytes(),
        );
        data.push(b'\n');
        data.extend_from_slice(
            br#"{"timestamp": "2027-01-01T00:10:00.120000+00:00", "event_type": "session_terminated", "reason": "run_failed"}"#,
        );
        fs::write(&dir, &data)?;
        let mut file = fs::File::open(&dir)?;
        let mut raws = Vec::new();
        let mut gpus = GpuTable::default();
        stream_events(0, &mut file, None, &mut raws, &mut gpus)?;
        let _ = fs::remove_file(&dir);
        assert_eq!(raws.len(), 1);
        assert!(raws[0].failed);
        assert_eq!(raws[0].start.to_string(), "2027-01-01T00:00:00.12Z");
        assert_eq!(raws[0].seen.to_string(), "2027-01-01T00:05:00.12Z");
        assert_eq!(raws[0].end.map(|at| at.to_string()).as_deref(), Some("2027-01-01T00:10:00.12Z"));
        Ok(())
    }
}
