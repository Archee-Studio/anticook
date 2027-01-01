use std::{borrow::Cow, env, ffi::OsString, fmt, path::Path, process, thread};

use jiff::Timestamp;
use serde::{
    Deserialize, Deserializer,
    de::{DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor},
};
use serde_json::json;

use super::manual::{App, Manual};
use super::{Home, Trouble, blame, window};
use crate::{
    quota::{Account, Pool, Quota, WEEK},
    shell::{Said, Shell},
};

pub const FORCED: &str = "AGY_CLI_FORCE_FILE_TOKEN_STORAGE";
pub const INSIDE: &str = "COOK_INSIDE_AGY";

pub const MANUAL: Manual = Manual {
    name: "agy",
    title: "antigravity",
    main: ".gemini",
    folder: ".gemini-",
    place: None,
    fresh: "",
    signs: &["antigravity-cli"],
    used: &["antigravity-cli/installation_id"],
    login: &["login"],
    auto: &["--mode", "auto"],
    yolo: &["--dangerously-skip-permissions"],
    logins: &[
        "antigravity-cli/antigravity-oauth-token",
        "antigravity-cli/antigravity-oauth-token-unified",
        "antigravity-cli/antigravity-oauth-token-unified-session",
    ],
    private: &[],
    chats: None,
    local: &["GEMINI.md"],
    over: &[
        ("GEMINI_API_KEY", "Antigravity may use this key, not your plan"),
        ("GOOGLE_API_KEY", "Antigravity may use this key, not your plan"),
        ("GEMINI_HOME", "Antigravity looks for its folder elsewhere"),
        (FORCED, "your main agy account can't find its login in the keychain"),
    ],
    app: App {
        mac: &["Antigravity.app"],
        windows: &["Programs/Antigravity/Antigravity.exe"],
        program: Some("antigravity"),
        open: &["--hub", "--hub-port", "0"],
        takes: &[],
    },
    words: &["antigravity-oauth-token", "installation_id", "gemini_dir", "remaining_fraction", "session/new"],
};

struct OptTimestamp(Option<Timestamp>);

impl<'de> Deserialize<'de> for OptTimestamp {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct OptVisitor;

        impl<'de> Visitor<'de> for OptVisitor {
            type Value = OptTimestamp;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("an optional timestamp string")
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(OptTimestamp(None))
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(OptTimestamp(None))
            }

            fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
                struct StampVisitor;

                impl Visitor<'_> for StampVisitor {
                    type Value = Timestamp;

                    fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                        out.write_str("a timestamp string")
                    }

                    fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Timestamp, E> {
                        crate::runs::parse_rfc3339_bytes(value.as_bytes())
                            .or_else(|| value.parse().ok())
                            .ok_or_else(|| E::custom("invalid timestamp"))
                    }
                }

                deserializer.deserialize_str(StampVisitor).map(|ts| OptTimestamp(Some(ts)))
            }
        }

        deserializer.deserialize_option(OptVisitor)
    }
}

enum BorrowedStr<'de> {
    Borrowed(&'de str),
    Owned(String),
}

impl BorrowedStr<'_> {
    fn as_str(&self) -> &str {
        match self {
            Self::Borrowed(s) => s,
            Self::Owned(s) => s.as_str(),
        }
    }
}

struct BorrowedStrVisitor;

impl<'de> Visitor<'de> for BorrowedStrVisitor {
    type Value = BorrowedStr<'de>;

    fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("a string")
    }

    fn visit_borrowed_str<E>(self, value: &'de str) -> Result<Self::Value, E> {
        Ok(BorrowedStr::Borrowed(value))
    }

    fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
        Ok(BorrowedStr::Owned(value.to_owned()))
    }

    fn visit_string<E>(self, value: String) -> Result<Self::Value, E> {
        Ok(BorrowedStr::Owned(value))
    }
}

impl<'de> Deserialize<'de> for BorrowedStr<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_str(BorrowedStrVisitor)
    }
}

struct ShortName(String);

impl<'de> Deserialize<'de> for ShortName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ShortNameVisitor;

        impl Visitor<'_> for ShortNameVisitor {
            type Value = ShortName;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("a group name")
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
                Ok(ShortName(short(value)))
            }
        }

        deserializer.deserialize_str(ShortNameVisitor)
    }
}

struct MatchKey(&'static str);

impl<'de> DeserializeSeed<'de> for MatchKey {
    type Value = bool;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<bool, D::Error> {
        struct MatchKeyVisitor(&'static str);

        impl Visitor<'_> for MatchKeyVisitor {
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

enum BucketField {
    Window,
    RemainingFraction,
    ResetTime,
    Disabled,
    Ignore,
}

struct BucketFieldSeed;

impl<'de> DeserializeSeed<'de> for BucketFieldSeed {
    type Value = BucketField;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        struct FieldVisitor;

        impl Visitor<'_> for FieldVisitor {
            type Value = BucketField;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("a bucket field name")
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
                Ok(match value {
                    "window" => BucketField::Window,
                    "remaining_fraction" => BucketField::RemainingFraction,
                    "reset_time" => BucketField::ResetTime,
                    "disabled" => BucketField::Disabled,
                    _ => BucketField::Ignore,
                })
            }
        }

        deserializer.deserialize_str(FieldVisitor)
    }
}

struct BucketData<'de> {
    window: BorrowedStr<'de>,
    remaining_fraction: f64,
    reset_time: Option<Timestamp>,
    disabled: bool,
}

impl<'de> Deserialize<'de> for BucketData<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct BucketVisitor;

        impl<'de> Visitor<'de> for BucketVisitor {
            type Value = BucketData<'de>;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("a bucket object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut window = None;
                let mut remaining_fraction = None;
                let mut reset_time = None;
                let mut disabled = None;
                while let Some(field) = map.next_key_seed(BucketFieldSeed)? {
                    match field {
                        BucketField::Window => {
                            if window.is_some() {
                                return Err(serde::de::Error::duplicate_field("window"));
                            }
                            window = Some(map.next_value::<BorrowedStr<'de>>()?);
                        }
                        BucketField::RemainingFraction => {
                            if remaining_fraction.is_some() {
                                return Err(serde::de::Error::duplicate_field("remaining_fraction"));
                            }
                            remaining_fraction = Some(map.next_value::<f64>()?);
                        }
                        BucketField::ResetTime => {
                            if reset_time.is_some() {
                                return Err(serde::de::Error::duplicate_field("reset_time"));
                            }
                            reset_time = Some(map.next_value::<OptTimestamp>()?.0);
                        }
                        BucketField::Disabled => {
                            if disabled.is_some() {
                                return Err(serde::de::Error::duplicate_field("disabled"));
                            }
                            disabled = Some(map.next_value::<bool>()?);
                        }
                        BucketField::Ignore => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(BucketData {
                    window: window.ok_or_else(|| serde::de::Error::missing_field("window"))?,
                    remaining_fraction: remaining_fraction
                        .ok_or_else(|| serde::de::Error::missing_field("remaining_fraction"))?,
                    reset_time: reset_time.flatten(),
                    disabled: disabled.unwrap_or(false),
                })
            }
        }

        deserializer.deserialize_map(BucketVisitor)
    }
}

struct BucketsSeed<'a> {
    now: Timestamp,
    windows: &'a mut Vec<crate::quota::Window>,
    trouble: &'a mut Option<Trouble>,
}

impl<'de> DeserializeSeed<'de> for BucketsSeed<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        struct BucketsVisitor<'a> {
            now: Timestamp,
            windows: &'a mut Vec<crate::quota::Window>,
            trouble: &'a mut Option<Trouble>,
        }

        impl<'de> Visitor<'de> for BucketsVisitor<'_> {
            type Value = ();

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("a sequence of buckets")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
                while let Some(bucket) = seq.next_element::<BucketData<'de>>()? {
                    if bucket.disabled {
                        continue;
                    }
                    let minutes = match bucket.window.as_str() {
                        "weekly" => WEEK,
                        "5h" => 5 * 60,
                        other => {
                            *self.trouble = Some(Trouble(format!("a window we don't know: {other}")));
                            return Err(serde::de::Error::custom(""));
                        }
                    };
                    let used = (1000.0 * (1.0 - bucket.remaining_fraction)).round() / 10.0;
                    match window(minutes, used, bucket.reset_time, self.now) {
                        Ok(Some(item)) => self.windows.push(item),
                        Ok(None) => {}
                        Err(err) => {
                            *self.trouble = Some(err);
                            return Err(serde::de::Error::custom(""));
                        }
                    }
                }
                Ok(())
            }
        }

        deserializer.deserialize_seq(BucketsVisitor { now: self.now, windows: self.windows, trouble: self.trouble })
    }
}

enum GroupField {
    Name,
    Buckets,
    Ignore,
}

struct GroupFieldSeed;

impl<'de> DeserializeSeed<'de> for GroupFieldSeed {
    type Value = GroupField;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        struct FieldVisitor;

        impl Visitor<'_> for FieldVisitor {
            type Value = GroupField;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("a group field name")
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
                Ok(match value {
                    "name" => GroupField::Name,
                    "buckets" => GroupField::Buckets,
                    _ => GroupField::Ignore,
                })
            }
        }

        deserializer.deserialize_str(FieldVisitor)
    }
}

struct GroupSeed<'a> {
    now: Timestamp,
    trouble: &'a mut Option<Trouble>,
}

impl<'de> DeserializeSeed<'de> for GroupSeed<'_> {
    type Value = Pool;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Pool, D::Error> {
        struct GroupVisitor<'a> {
            now: Timestamp,
            trouble: &'a mut Option<Trouble>,
        }

        impl<'de> Visitor<'de> for GroupVisitor<'_> {
            type Value = Pool;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("a group object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Pool, A::Error> {
                let mut name = None;
                let mut windows = Vec::with_capacity(2);
                let mut seen_buckets = false;
                while let Some(field) = map.next_key_seed(GroupFieldSeed)? {
                    match field {
                        GroupField::Name => {
                            if name.is_some() {
                                return Err(serde::de::Error::duplicate_field("name"));
                            }
                            name = Some(map.next_value::<ShortName>()?.0);
                        }
                        GroupField::Buckets => {
                            if seen_buckets {
                                return Err(serde::de::Error::duplicate_field("buckets"));
                            }
                            seen_buckets = true;
                            map.next_value_seed(BucketsSeed {
                                now: self.now,
                                windows: &mut windows,
                                trouble: self.trouble,
                            })?;
                        }
                        GroupField::Ignore => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                let name = name.ok_or_else(|| serde::de::Error::missing_field("name"))?;
                if !seen_buckets {
                    return Err(serde::de::Error::missing_field("buckets"));
                }
                Ok(Pool { name, part_of: None, windows })
            }
        }

        deserializer.deserialize_map(GroupVisitor { now: self.now, trouble: self.trouble })
    }
}

struct GroupsSeed<'a> {
    now: Timestamp,
    quota: &'a mut Quota,
    trouble: &'a mut Option<Trouble>,
}

impl<'de> DeserializeSeed<'de> for GroupsSeed<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        struct GroupsVisitor<'a> {
            now: Timestamp,
            quota: &'a mut Quota,
            trouble: &'a mut Option<Trouble>,
        }

        impl<'de> Visitor<'de> for GroupsVisitor<'_> {
            type Value = ();

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("a sequence of groups")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
                if self.quota.pools.capacity() == 0 {
                    self.quota.pools.reserve_exact(2);
                }
                while let Some(pool) = seq.next_element_seed(GroupSeed { now: self.now, trouble: self.trouble })? {
                    self.quota.pools.push(pool);
                }
                Ok(())
            }
        }

        deserializer.deserialize_seq(GroupsVisitor { now: self.now, quota: self.quota, trouble: self.trouble })
    }
}

fn short(name: &str) -> String {
    match name {
        "Claude and GPT models" => "others".into(),
        "Gemini Models" => "gemini".into(),
        _ => {
            let lower = if name.is_ascii() {
                let mut owned = name.to_owned();
                owned.make_ascii_lowercase();
                owned
            } else {
                name.to_lowercase()
            };
            if lower.contains(" models") { lower.replace(" models", "") } else { lower }
        }
    }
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

fn parse_buckets_fast(bytes: &[u8], mut i: usize, now: Timestamp) -> Option<(Vec<crate::quota::Window>, usize)> {
    if bytes.get(i) != Some(&b'[') {
        return None;
    }
    i = skip_ws_bytes(bytes, i + 1);
    let mut windows = Vec::new();
    if bytes.get(i) == Some(&b']') {
        return Some((windows, i + 1));
    }
    loop {
        if bytes.get(i) != Some(&b'{') {
            return None;
        }
        i = skip_ws_bytes(bytes, i + 1);
        if bytes.get(i) == Some(&b'}') {
            return None;
        }
        let mut window_raw = None;
        let mut remaining_fraction = None;
        let mut seen_reset = false;
        let mut reset_time = None;
        let mut seen_disabled = false;
        let mut disabled = false;
        loop {
            let (key, after_key) = read_plain_string(bytes, i)?;
            i = skip_ws_bytes(bytes, after_key);
            if bytes.get(i) != Some(&b':') {
                return None;
            }
            i = skip_ws_bytes(bytes, i + 1);
            match key {
                b"window" => {
                    if window_raw.is_some() {
                        return None;
                    }
                    let (val, next) = read_plain_string(bytes, i)?;
                    window_raw = Some(val);
                    i = next;
                }
                b"remaining_fraction" => {
                    if remaining_fraction.is_some() {
                        return None;
                    }
                    let (val, next) = read_nonneg_f64(bytes, i)?;
                    remaining_fraction = Some(val);
                    i = next;
                }
                b"reset_time" => {
                    if seen_reset {
                        return None;
                    }
                    seen_reset = true;
                    if bytes.get(i..i + 4) == Some(b"null") {
                        i += 4;
                    } else {
                        let (val, next) = read_plain_string(bytes, i)?;
                        reset_time = Some(crate::runs::parse_rfc3339_bytes(val)?);
                        i = next;
                    }
                }
                b"disabled" => {
                    if seen_disabled {
                        return None;
                    }
                    seen_disabled = true;
                    if bytes.get(i..i + 4) == Some(b"true") {
                        disabled = true;
                        i += 4;
                    } else if bytes.get(i..i + 5) == Some(b"false") {
                        disabled = false;
                        i += 5;
                    } else {
                        return None;
                    }
                }
                _ => i = skip_json_value(bytes, i, 4)?,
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
        let window_raw = window_raw?;
        let remaining_fraction = remaining_fraction?;
        if !disabled {
            let minutes = match window_raw {
                b"weekly" => WEEK,
                b"5h" => 5 * 60,
                _ => return None,
            };
            let used = (1000.0 * (1.0 - remaining_fraction)).round() / 10.0;
            if let Some(item) = window(minutes, used, reset_time, now).ok()? {
                if windows.is_empty() {
                    windows.reserve_exact(2);
                }
                windows.push(item);
            }
        }
        i = skip_ws_bytes(bytes, i);
        match *bytes.get(i)? {
            b',' => i = skip_ws_bytes(bytes, i + 1),
            b']' => return Some((windows, i + 1)),
            _ => return None,
        }
    }
}

fn parse_groups_fast(bytes: &[u8], mut i: usize, now: Timestamp) -> Option<(Quota, usize)> {
    if bytes.get(i) != Some(&b'[') {
        return None;
    }
    i = skip_ws_bytes(bytes, i + 1);
    let mut pools = Vec::new();
    if bytes.get(i) == Some(&b']') {
        return Some((Quota { pools, banked: Vec::new() }, i + 1));
    }
    loop {
        if bytes.get(i) != Some(&b'{') {
            return None;
        }
        i = skip_ws_bytes(bytes, i + 1);
        if bytes.get(i) == Some(&b'}') {
            return None;
        }
        let mut name_raw = None;
        let mut windows = None;
        loop {
            let (key, after_key) = read_plain_string(bytes, i)?;
            i = skip_ws_bytes(bytes, after_key);
            if bytes.get(i) != Some(&b':') {
                return None;
            }
            i = skip_ws_bytes(bytes, i + 1);
            match key {
                b"name" => {
                    if name_raw.is_some() {
                        return None;
                    }
                    let (val, next) = read_plain_string(bytes, i)?;
                    name_raw = Some(val);
                    i = next;
                }
                b"buckets" => {
                    if windows.is_some() {
                        return None;
                    }
                    let (val, next) = parse_buckets_fast(bytes, i, now)?;
                    windows = Some(val);
                    i = next;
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
        let name = match name_raw? {
            b"Claude and GPT models" => "others".into(),
            b"Gemini Models" => "gemini".into(),
            other => short(std::str::from_utf8(other).ok()?),
        };
        if pools.is_empty() {
            pools.reserve_exact(2);
        }
        pools.push(Pool { name, part_of: None, windows: windows? });
        i = skip_ws_bytes(bytes, i);
        match *bytes.get(i)? {
            b',' => i = skip_ws_bytes(bytes, i + 1),
            b']' => return Some((Quota { pools, banked: Vec::new() }, i + 1)),
            _ => return None,
        }
    }
}

fn parse_data_fast(bytes: &[u8], mut i: usize, now: Timestamp) -> Option<(Quota, usize)> {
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
        if key == b"groups" {
            if quota.is_some() {
                return None;
            }
            let (val, next) = parse_groups_fast(bytes, i, now)?;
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

fn parse_command_fast(bytes: &[u8], mut i: usize, now: Timestamp) -> Option<(Quota, usize)> {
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
        if key == b"data" {
            if quota.is_some() {
                return None;
            }
            let (val, next) = parse_data_fast(bytes, i, now)?;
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
    let mut quota = None;
    loop {
        let (key, after_key) = read_plain_string(bytes, i)?;
        i = skip_ws_bytes(bytes, after_key);
        if bytes.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws_bytes(bytes, i + 1);
        if key == b"command" {
            if quota.is_some() {
                return None;
            }
            let (val, next) = parse_command_fast(bytes, i, now)?;
            quota = Some(val);
            i = next;
        } else {
            i = skip_json_value(bytes, i, 8)?;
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

pub fn parse(answer: &str, now: Timestamp) -> Result<Quota, Trouble> {
    if let Some(quota) = parse_fast(answer, now) {
        return Ok(quota);
    }
    parse_slow(answer, now)
}

#[cold]
#[inline(never)]
fn parse_slow(answer: &str, now: Timestamp) -> Result<Quota, Trouble> {
    let mut quota = Quota::default();
    let mut trouble = None;
    let seed = FieldSeed {
        field: "command",
        inner: FieldSeed {
            field: "data",
            inner: FieldSeed { field: "groups", inner: GroupsSeed { now, quota: &mut quota, trouble: &mut trouble } },
        },
    };
    let mut de = serde_json::Deserializer::from_str(answer);
    match seed.deserialize(&mut de).and_then(|()| de.end()) {
        Ok(()) => Ok(quota),
        Err(err) => Err(trouble.unwrap_or_else(|| Trouble::from(err))),
    }
}

#[derive(Deserialize)]
struct Opened<'a> {
    #[serde(borrow)]
    result: Session<'a>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Session<'a> {
    #[serde(borrow)]
    session_id: Cow<'a, str>,
    #[serde(rename = "_meta", borrow)]
    meta: Meta<'a>,
}

#[derive(Deserialize)]
struct Meta<'a> {
    #[serde(borrow)]
    antigravity: About<'a>,
}

#[derive(Deserialize)]
struct About<'a> {
    #[serde(borrow)]
    tier: Tier<'a>,
}

#[derive(Deserialize)]
struct Tier<'a> {
    #[serde(borrow)]
    id: Cow<'a, str>,
    #[serde(borrow)]
    name: Cow<'a, str>,
}

pub fn email(answer: &str) -> Option<String> {
    let word = answer.split_whitespace().find(|word| word.contains('@'))?;
    Some(word.trim_matches(['(', ')', ',', '.']).into())
}

pub fn tier(answer: &str) -> Option<(String, String)> {
    let opened = answer
        .lines()
        .filter(|line| line.trim_start().starts_with('{'))
        .find_map(|line| serde_json::from_str::<Opened<'_>>(line).ok())?
        .result;
    let tier = opened.meta.antigravity.tier;
    let word = tier.id.trim_start_matches("g1-").trim_end_matches("-tier");
    let word = if word.is_empty() { tier.name.as_ref() } else { word };
    Some((super::title(word), opened.session_id.into_owned()))
}

fn status(home: &Home, shell: &Shell) -> Option<Said> {
    shell.ask(home.command().ok()?.args(["login", "--status"]), "", 0).ok()
}

pub fn place(command: &mut process::Command, path: Option<&Path>) {
    if let Some(path) = path {
        let mut folder = OsString::from("--gemini_dir=");
        folder.push(path);
        command.arg(folder).env(FORCED, "1");
        if env::var_os(FORCED).is_none() {
            command.env(INSIDE, "1");
        }
    } else if env::var_os(INSIDE).is_some() {
        command.env_remove(FORCED).env_remove(INSIDE);
    }
}

pub fn who(home: &Home, shell: &Shell) -> Option<String> {
    email(&status(home, shell)?.out)
}

fn has(text: &str, needle: &str) -> bool {
    let needle = needle.as_bytes();
    text.as_bytes().windows(needle.len()).any(|chunk| chunk.eq_ignore_ascii_case(needle))
}

pub fn still(home: &Home, shell: &Shell, before: &str) -> Option<bool> {
    let said = status(home, shell)?;
    if let Some(now) = email(&said.out) {
        return Some(now == before);
    }
    let out = ["not signed in", "not logged in", "not authenticated"]
        .iter()
        .any(|word| has(&said.out, word) || has(&said.err, word));
    out.then_some(false)
}

fn plan(home: &Home, shell: &Shell) -> Option<String> {
    let hello = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": 1, "clientCapabilities": {}}});
    let open = json!({"jsonrpc": "2.0", "id": 1, "method": "session/new", "params": {"cwd": env::temp_dir(), "mcpServers": []}});
    let said = shell.ask(home.command().ok()?.arg("acp"), &format!("{hello}\n{open}\n"), 2).ok()?;
    let (plan, session) = tier(&said.out)?;
    if session.len() == 36 && session.chars().all(|letter| letter.is_ascii_hexdigit() || letter == '-') {
        let _ = Shell::default().ask(home.command().ok()?.args(["conversations", "clean", "--yes", &session]), "", 1);
    }
    Some(plan)
}

const OUT: [&str; 5] = ["sign in", "log in", "login", "logged in", "not authenticated"];

pub fn read(home: &Home, shell: &Shell, account: &mut Account) -> Result<Quota, Trouble> {
    let mut usage = home.command()?;
    let said = thread::scope(|scope| {
        scope.spawn(|| {
            account.email = who(home, shell);
            let known = home.known.as_ref().filter(|(email, _)| Some(email) == account.email.as_ref());
            account.plan = match known {
                Some((_, plan)) => plan.clone(),
                None => account.email.as_ref().and_then(|_| plan(home, shell)),
            };
        });
        shell.ask(usage.args(["usage", "--json"]), "", 1)
    })?;
    let quota = parse(&said.out, Timestamp::now());
    if quota.is_err() && OUT.iter().any(|word| has(&said.out, word) || has(&said.err, word)) {
        account.signed_in = false;
        return Ok(Quota::default());
    }
    quota.map_err(|trouble| blame(&said, trouble))
}
