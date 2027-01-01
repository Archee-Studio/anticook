use std::{
    borrow::Cow,
    fmt,
    io::{self, Read},
    path::Path,
};

use jiff::Timestamp;
use serde::{
    Deserialize, Deserializer,
    de::{DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor},
};

use super::manual::{App, Manual};
use super::{Home, Trouble, window};
use crate::{
    quota::{Account, Banked, Pool, Quota},
    shell::Shell,
    store::open_child,
};

pub const MANUAL: Manual = Manual {
    name: "codex",
    title: "codex",
    main: ".codex",
    folder: ".codex-",
    place: Some("CODEX_HOME"),
    fresh: "cli_auth_credentials_store = \"file\"\n",
    signs: &["config.toml", "auth.json"],
    used: &["auth.json"],
    login: &["login"],
    auto: &["--approve-for-me"],
    yolo: &["--dangerously-bypass-approvals-and-sandbox"],
    logins: &["auth.json"],
    private: &["state_5.sqlite"],
    chats: Some("sessions"),
    local: &[
        "sessions",
        "archived_sessions",
        "thread-writer-locks",
        "session_index.jsonl",
        "history.jsonl",
        "AGENTS.md",
        "agents",
        "themes",
        "prompts",
        "rules",
    ],
    over: &[
        ("CODEX_API_KEY", "codex exec may bill this key, not your plan"),
        ("CODEX_ACCESS_TOKEN", "every Codex account becomes this one"),
        ("CODEX_SQLITE_HOME", "every Codex account keeps its chat list in one place"),
        ("CODEX_HOME", "typing codex may open another account than cook shows"),
    ],
    app: App {
        mac: &["Codex.app", "ChatGPT.app"],
        windows: &["Microsoft/WindowsApps/ChatGPT.exe", "Microsoft/WindowsApps/Codex.exe"],
        program: None,
        open: &["app"],
        takes: &[],
    },
    words: &[
        "account/rateLimits/read",
        "account/read",
        "app-server",
        "cli_auth_credentials_store",
        "forced_login_method",
        "model_provider",
        "openai_base_url",
        "rateLimitResetCredits",
        "usedPercent",
    ],
};

struct Limit {
    used_percent: f64,
    window_duration_mins: i64,
    resets_at: Option<i64>,
}

struct Snapshot {
    primary: Option<Limit>,
    secondary: Option<Limit>,
}

enum LimitField {
    UsedPercent,
    WindowDurationMins,
    ResetsAt,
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
                    "usedPercent" => LimitField::UsedPercent,
                    "windowDurationMins" => LimitField::WindowDurationMins,
                    "resetsAt" => LimitField::ResetsAt,
                    _ => LimitField::Ignore,
                })
            }
        }

        deserializer.deserialize_str(FieldVisitor)
    }
}

impl<'de> Deserialize<'de> for Limit {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct LimitVisitor;

        impl<'de> Visitor<'de> for LimitVisitor {
            type Value = Limit;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("a limit object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut used_percent = None;
                let mut window_duration_mins = None;
                let mut resets_at = None;
                while let Some(field) = map.next_key_seed(LimitFieldSeed)? {
                    match field {
                        LimitField::UsedPercent => {
                            if used_percent.is_some() {
                                return Err(serde::de::Error::duplicate_field("usedPercent"));
                            }
                            used_percent = Some(map.next_value::<f64>()?);
                        }
                        LimitField::WindowDurationMins => {
                            if window_duration_mins.is_some() {
                                return Err(serde::de::Error::duplicate_field("windowDurationMins"));
                            }
                            window_duration_mins = Some(map.next_value::<i64>()?);
                        }
                        LimitField::ResetsAt => {
                            if resets_at.is_some() {
                                return Err(serde::de::Error::duplicate_field("resetsAt"));
                            }
                            resets_at = Some(map.next_value::<Option<i64>>()?);
                        }
                        LimitField::Ignore => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(Limit {
                    used_percent: used_percent.ok_or_else(|| serde::de::Error::missing_field("usedPercent"))?,
                    window_duration_mins: window_duration_mins
                        .ok_or_else(|| serde::de::Error::missing_field("windowDurationMins"))?,
                    resets_at: resets_at.flatten(),
                })
            }
        }

        deserializer.deserialize_map(LimitVisitor)
    }
}

enum SnapshotField {
    Primary,
    Secondary,
    Ignore,
}

struct SnapshotFieldSeed;

impl<'de> DeserializeSeed<'de> for SnapshotFieldSeed {
    type Value = SnapshotField;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        struct FieldVisitor;

        impl Visitor<'_> for FieldVisitor {
            type Value = SnapshotField;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("a rateLimits field name")
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
                Ok(match value {
                    "primary" => SnapshotField::Primary,
                    "secondary" => SnapshotField::Secondary,
                    _ => SnapshotField::Ignore,
                })
            }
        }

        deserializer.deserialize_str(FieldVisitor)
    }
}

impl<'de> Deserialize<'de> for Snapshot {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SnapshotVisitor;

        impl<'de> Visitor<'de> for SnapshotVisitor {
            type Value = Snapshot;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("a rateLimits object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut primary = None;
                let mut secondary = None;
                while let Some(field) = map.next_key_seed(SnapshotFieldSeed)? {
                    match field {
                        SnapshotField::Primary => {
                            if primary.is_some() {
                                return Err(serde::de::Error::duplicate_field("primary"));
                            }
                            primary = Some(map.next_value::<Option<Limit>>()?);
                        }
                        SnapshotField::Secondary => {
                            if secondary.is_some() {
                                return Err(serde::de::Error::duplicate_field("secondary"));
                            }
                            secondary = Some(map.next_value::<Option<Limit>>()?);
                        }
                        SnapshotField::Ignore => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(Snapshot { primary: primary.flatten(), secondary: secondary.flatten() })
            }
        }

        deserializer.deserialize_map(SnapshotVisitor)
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

struct CreditExpiresVisitor;

impl<'de> Visitor<'de> for CreditExpiresVisitor {
    type Value = Option<i64>;

    fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("a credit object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut expires_at = None;
        while let Some(matched) = map.next_key_seed(MatchKey("expiresAt"))? {
            if matched {
                if expires_at.is_some() {
                    return Err(serde::de::Error::duplicate_field("expiresAt"));
                }
                expires_at = Some(map.next_value::<Option<i64>>()?);
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(expires_at.flatten())
    }
}

struct CreditExpiresSeed;

impl<'de> DeserializeSeed<'de> for CreditExpiresSeed {
    type Value = Option<i64>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_map(CreditExpiresVisitor)
    }
}

struct CreditsSeqSeed<'a> {
    banked: &'a mut Vec<Banked>,
    credit_trouble: &'a mut Option<Trouble>,
}

impl<'de> DeserializeSeed<'de> for CreditsSeqSeed<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        struct SeqVisitor<'a> {
            banked: &'a mut Vec<Banked>,
            credit_trouble: &'a mut Option<Trouble>,
        }

        impl<'de> Visitor<'de> for SeqVisitor<'_> {
            type Value = ();

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("a sequence of credits")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
                while let Some(expires_at) = seq.next_element_seed(CreditExpiresSeed)? {
                    let ts = match expires_at {
                        Some(second) => match moment(second) {
                            Ok(ts) => Some(ts),
                            Err(err) => {
                                if self.credit_trouble.is_none() {
                                    *self.credit_trouble = Some(err);
                                }
                                None
                            }
                        },
                        None => None,
                    };
                    self.banked.push(Banked { expires_at: ts });
                }
                Ok(())
            }
        }

        deserializer.deserialize_seq(SeqVisitor { banked: self.banked, credit_trouble: self.credit_trouble })
    }
}

struct OptCreditsSeqSeed<'a> {
    banked: &'a mut Vec<Banked>,
    credit_trouble: &'a mut Option<Trouble>,
}

impl<'de> DeserializeSeed<'de> for OptCreditsSeqSeed<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        struct OptVisitor<'a> {
            banked: &'a mut Vec<Banked>,
            credit_trouble: &'a mut Option<Trouble>,
        }

        impl<'de> Visitor<'de> for OptVisitor<'_> {
            type Value = ();

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("an optional sequence of credits")
            }

            fn visit_none<E>(self) -> Result<(), E> {
                Ok(())
            }

            fn visit_unit<E>(self) -> Result<(), E> {
                Ok(())
            }

            fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
                CreditsSeqSeed { banked: self.banked, credit_trouble: self.credit_trouble }.deserialize(deserializer)
            }
        }

        deserializer.deserialize_option(OptVisitor { banked: self.banked, credit_trouble: self.credit_trouble })
    }
}

enum CreditsField {
    AvailableCount,
    Credits,
    Ignore,
}

struct CreditsFieldSeed;

impl<'de> DeserializeSeed<'de> for CreditsFieldSeed {
    type Value = CreditsField;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        struct FieldVisitor;

        impl Visitor<'_> for FieldVisitor {
            type Value = CreditsField;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("a rateLimitResetCredits field name")
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
                Ok(match value {
                    "availableCount" => CreditsField::AvailableCount,
                    "credits" => CreditsField::Credits,
                    _ => CreditsField::Ignore,
                })
            }
        }

        deserializer.deserialize_str(FieldVisitor)
    }
}

struct OptResetCreditsSeed<'a> {
    banked: &'a mut Vec<Banked>,
    credit_trouble: &'a mut Option<Trouble>,
}

impl<'de> DeserializeSeed<'de> for OptResetCreditsSeed<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        struct OptVisitor<'a> {
            banked: &'a mut Vec<Banked>,
            credit_trouble: &'a mut Option<Trouble>,
        }

        impl<'de> Visitor<'de> for OptVisitor<'_> {
            type Value = ();

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("optional rateLimitResetCredits")
            }

            fn visit_none<E>(self) -> Result<(), E> {
                Ok(())
            }

            fn visit_unit<E>(self) -> Result<(), E> {
                Ok(())
            }

            fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
                struct CreditsVisitor<'a> {
                    banked: &'a mut Vec<Banked>,
                    credit_trouble: &'a mut Option<Trouble>,
                }

                impl<'de> Visitor<'de> for CreditsVisitor<'_> {
                    type Value = ();

                    fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                        out.write_str("a rateLimitResetCredits object")
                    }

                    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
                        let mut available_count = None;
                        let mut seen_credits = false;
                        while let Some(field) = map.next_key_seed(CreditsFieldSeed)? {
                            match field {
                                CreditsField::AvailableCount => {
                                    if available_count.is_some() {
                                        return Err(serde::de::Error::duplicate_field("availableCount"));
                                    }
                                    let count = map.next_value::<usize>()?;
                                    if count > self.banked.len() {
                                        self.banked.reserve_exact(count - self.banked.len());
                                    }
                                    available_count = Some(count);
                                }
                                CreditsField::Credits => {
                                    if seen_credits {
                                        return Err(serde::de::Error::duplicate_field("credits"));
                                    }
                                    seen_credits = true;
                                    map.next_value_seed(OptCreditsSeqSeed {
                                        banked: self.banked,
                                        credit_trouble: self.credit_trouble,
                                    })?;
                                }
                                CreditsField::Ignore => {
                                    map.next_value::<IgnoredAny>()?;
                                }
                            }
                        }
                        let available_count =
                            available_count.ok_or_else(|| serde::de::Error::missing_field("availableCount"))?;
                        if available_count > self.banked.len() {
                            self.banked.resize(available_count, Banked { expires_at: None });
                        }
                        Ok(())
                    }
                }

                deserializer
                    .deserialize_map(CreditsVisitor { banked: self.banked, credit_trouble: self.credit_trouble })
            }
        }

        deserializer.deserialize_option(OptVisitor { banked: self.banked, credit_trouble: self.credit_trouble })
    }
}

enum ResultField {
    RateLimits,
    RateLimitResetCredits,
    Ignore,
}

struct ResultFieldSeed;

impl<'de> DeserializeSeed<'de> for ResultFieldSeed {
    type Value = ResultField;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        struct FieldVisitor;

        impl Visitor<'_> for FieldVisitor {
            type Value = ResultField;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("a result field name")
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
                Ok(match value {
                    "rateLimits" => ResultField::RateLimits,
                    "rateLimitResetCredits" => ResultField::RateLimitResetCredits,
                    _ => ResultField::Ignore,
                })
            }
        }

        deserializer.deserialize_str(FieldVisitor)
    }
}

struct ResultSeed<'a> {
    banked: &'a mut Vec<Banked>,
    credit_trouble: &'a mut Option<Trouble>,
}

impl<'de> DeserializeSeed<'de> for ResultSeed<'_> {
    type Value = Snapshot;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        struct ResultVisitor<'a> {
            banked: &'a mut Vec<Banked>,
            credit_trouble: &'a mut Option<Trouble>,
        }

        impl<'de> Visitor<'de> for ResultVisitor<'_> {
            type Value = Snapshot;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("a result object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut rate_limits = None;
                let mut seen_credits = false;
                while let Some(field) = map.next_key_seed(ResultFieldSeed)? {
                    match field {
                        ResultField::RateLimits => {
                            if rate_limits.is_some() {
                                return Err(serde::de::Error::duplicate_field("rateLimits"));
                            }
                            rate_limits = Some(map.next_value::<Snapshot>()?);
                        }
                        ResultField::RateLimitResetCredits => {
                            if seen_credits {
                                return Err(serde::de::Error::duplicate_field("rateLimitResetCredits"));
                            }
                            seen_credits = true;
                            map.next_value_seed(OptResetCreditsSeed {
                                banked: self.banked,
                                credit_trouble: self.credit_trouble,
                            })?;
                        }
                        ResultField::Ignore => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                rate_limits.ok_or_else(|| serde::de::Error::missing_field("rateLimits"))
            }
        }

        deserializer.deserialize_map(ResultVisitor { banked: self.banked, credit_trouble: self.credit_trouble })
    }
}

struct AnswerSeed<'a> {
    banked: &'a mut Vec<Banked>,
    credit_trouble: &'a mut Option<Trouble>,
}

impl<'de> DeserializeSeed<'de> for AnswerSeed<'_> {
    type Value = Snapshot;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        struct AnswerVisitor<'a> {
            banked: &'a mut Vec<Banked>,
            credit_trouble: &'a mut Option<Trouble>,
        }

        impl<'de> Visitor<'de> for AnswerVisitor<'_> {
            type Value = Snapshot;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("a response object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut result = None;
                let mut inner = Some(ResultSeed { banked: self.banked, credit_trouble: self.credit_trouble });
                while let Some(matched) = map.next_key_seed(MatchKey("result"))? {
                    if matched {
                        let Some(seed) = inner.take() else {
                            return Err(serde::de::Error::duplicate_field("result"));
                        };
                        result = Some(map.next_value_seed(seed)?);
                    } else {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
                result.ok_or_else(|| serde::de::Error::missing_field("result"))
            }
        }

        deserializer.deserialize_map(AnswerVisitor { banked: self.banked, credit_trouble: self.credit_trouble })
    }
}

fn moment(second: i64) -> Result<Timestamp, Trouble> {
    Timestamp::from_second(second).map_err(|err| Trouble(format!("a date that cannot be: {err}")))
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

fn parse_limit_fast(bytes: &[u8], mut i: usize) -> Option<(Limit, usize)> {
    if bytes.get(i) != Some(&b'{') {
        return None;
    }
    i = skip_ws_bytes(bytes, i + 1);
    if bytes.get(i) == Some(&b'}') {
        return None;
    }
    let mut used_percent = None;
    let mut window_duration_mins = None;
    let mut seen_resets = false;
    let mut resets_at = None;
    loop {
        let (key, after_key) = read_plain_string(bytes, i)?;
        i = skip_ws_bytes(bytes, after_key);
        if bytes.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws_bytes(bytes, i + 1);
        match key {
            b"usedPercent" => {
                if used_percent.is_some() {
                    return None;
                }
                let (val, next) = read_nonneg_f64(bytes, i)?;
                used_percent = Some(val);
                i = next;
            }
            b"windowDurationMins" => {
                if window_duration_mins.is_some() {
                    return None;
                }
                let (val, next) = read_i64(bytes, i)?;
                window_duration_mins = Some(val);
                i = next;
            }
            b"resetsAt" => {
                if seen_resets {
                    return None;
                }
                seen_resets = true;
                if bytes.get(i..i + 4) == Some(b"null") {
                    i += 4;
                } else {
                    let (val, next) = read_i64(bytes, i)?;
                    resets_at = Some(val);
                    i = next;
                }
            }
            _ => i = skip_json_value(bytes, i, 4)?,
        }
        i = skip_ws_bytes(bytes, i);
        match *bytes.get(i)? {
            b',' => i = skip_ws_bytes(bytes, i + 1),
            b'}' => {
                return Some((
                    Limit { used_percent: used_percent?, window_duration_mins: window_duration_mins?, resets_at },
                    i + 1,
                ));
            }
            _ => return None,
        }
    }
}

fn parse_snapshot_fast(bytes: &[u8], mut i: usize) -> Option<(Snapshot, usize)> {
    if bytes.get(i) != Some(&b'{') {
        return None;
    }
    i = skip_ws_bytes(bytes, i + 1);
    let mut primary = None;
    let mut secondary = None;
    let mut seen_primary = false;
    let mut seen_secondary = false;
    if bytes.get(i) == Some(&b'}') {
        return Some((Snapshot { primary, secondary }, i + 1));
    }
    loop {
        let (key, after_key) = read_plain_string(bytes, i)?;
        i = skip_ws_bytes(bytes, after_key);
        if bytes.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws_bytes(bytes, i + 1);
        match key {
            b"primary" => {
                if seen_primary {
                    return None;
                }
                seen_primary = true;
                if bytes.get(i..i + 4) == Some(b"null") {
                    i += 4;
                } else {
                    let (val, next) = parse_limit_fast(bytes, i)?;
                    primary = Some(val);
                    i = next;
                }
            }
            b"secondary" => {
                if seen_secondary {
                    return None;
                }
                seen_secondary = true;
                if bytes.get(i..i + 4) == Some(b"null") {
                    i += 4;
                } else {
                    let (val, next) = parse_limit_fast(bytes, i)?;
                    secondary = Some(val);
                    i = next;
                }
            }
            _ => i = skip_json_value(bytes, i, 6)?,
        }
        i = skip_ws_bytes(bytes, i);
        match *bytes.get(i)? {
            b',' => i = skip_ws_bytes(bytes, i + 1),
            b'}' => return Some((Snapshot { primary, secondary }, i + 1)),
            _ => return None,
        }
    }
}

fn parse_credits_seq_fast(bytes: &[u8], mut i: usize, banked: &mut Vec<Banked>) -> Option<usize> {
    if bytes.get(i) != Some(&b'[') {
        return None;
    }
    i = skip_ws_bytes(bytes, i + 1);
    if bytes.get(i) == Some(&b']') {
        return Some(i + 1);
    }
    loop {
        if bytes.get(i) != Some(&b'{') {
            return None;
        }
        i = skip_ws_bytes(bytes, i + 1);
        let mut seen_expires = false;
        let mut expires_at = None;
        if bytes.get(i) != Some(&b'}') {
            loop {
                let (key, after_key) = read_plain_string(bytes, i)?;
                i = skip_ws_bytes(bytes, after_key);
                if bytes.get(i) != Some(&b':') {
                    return None;
                }
                i = skip_ws_bytes(bytes, i + 1);
                if key == b"expiresAt" {
                    if seen_expires {
                        return None;
                    }
                    seen_expires = true;
                    if bytes.get(i..i + 4) == Some(b"null") {
                        i += 4;
                    } else {
                        let (val, next) = read_i64(bytes, i)?;
                        expires_at = Some(moment(val).ok()?);
                        i = next;
                    }
                } else {
                    i = skip_json_value(bytes, i, 4)?;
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
        } else {
            i += 1;
        }
        banked.push(Banked { expires_at });
        i = skip_ws_bytes(bytes, i);
        match *bytes.get(i)? {
            b',' => i = skip_ws_bytes(bytes, i + 1),
            b']' => return Some(i + 1),
            _ => return None,
        }
    }
}

fn parse_reset_credits_fast(bytes: &[u8], mut i: usize, banked: &mut Vec<Banked>) -> Option<usize> {
    if bytes.get(i) != Some(&b'{') {
        return None;
    }
    i = skip_ws_bytes(bytes, i + 1);
    if bytes.get(i) == Some(&b'}') {
        return None;
    }
    let mut available_count = None;
    let mut seen_credits = false;
    loop {
        let (key, after_key) = read_plain_string(bytes, i)?;
        i = skip_ws_bytes(bytes, after_key);
        if bytes.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws_bytes(bytes, i + 1);
        match key {
            b"availableCount" => {
                if available_count.is_some() {
                    return None;
                }
                let (val, next) = read_i64(bytes, i)?;
                let count = usize::try_from(val).ok()?;
                if count > 1024 {
                    return None;
                }
                if count > banked.len() {
                    banked.reserve_exact(count - banked.len());
                }
                available_count = Some(count);
                i = next;
            }
            b"credits" => {
                if seen_credits {
                    return None;
                }
                seen_credits = true;
                if bytes.get(i..i + 4) == Some(b"null") {
                    i += 4;
                } else {
                    i = parse_credits_seq_fast(bytes, i, banked)?;
                }
            }
            _ => i = skip_json_value(bytes, i, 6)?,
        }
        i = skip_ws_bytes(bytes, i);
        match *bytes.get(i)? {
            b',' => i = skip_ws_bytes(bytes, i + 1),
            b'}' => {
                let count = available_count?;
                if count > banked.len() {
                    banked.resize(count, Banked { expires_at: None });
                }
                return Some(i + 1);
            }
            _ => return None,
        }
    }
}

fn parse_result_fast(bytes: &[u8], mut i: usize, banked: &mut Vec<Banked>) -> Option<(Snapshot, usize)> {
    if bytes.get(i) != Some(&b'{') {
        return None;
    }
    i = skip_ws_bytes(bytes, i + 1);
    if bytes.get(i) == Some(&b'}') {
        return None;
    }
    let mut snapshot = None;
    let mut seen_credits = false;
    loop {
        let (key, after_key) = read_plain_string(bytes, i)?;
        i = skip_ws_bytes(bytes, after_key);
        if bytes.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws_bytes(bytes, i + 1);
        match key {
            b"rateLimits" => {
                if snapshot.is_some() {
                    return None;
                }
                let (val, next) = parse_snapshot_fast(bytes, i)?;
                snapshot = Some(val);
                i = next;
            }
            b"rateLimitResetCredits" => {
                if seen_credits {
                    return None;
                }
                seen_credits = true;
                if bytes.get(i..i + 4) == Some(b"null") {
                    i += 4;
                } else {
                    i = parse_reset_credits_fast(bytes, i, banked)?;
                }
            }
            _ => i = skip_json_value(bytes, i, 8)?,
        }
        i = skip_ws_bytes(bytes, i);
        match *bytes.get(i)? {
            b',' => i = skip_ws_bytes(bytes, i + 1),
            b'}' => return Some((snapshot?, i + 1)),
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
    let mut banked = Vec::new();
    let mut snapshot = None;
    loop {
        let (key, after_key) = read_plain_string(bytes, i)?;
        i = skip_ws_bytes(bytes, after_key);
        if bytes.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws_bytes(bytes, i + 1);
        if key == b"result" {
            if snapshot.is_some() {
                return None;
            }
            let (val, next) = parse_result_fast(bytes, i, &mut banked)?;
            snapshot = Some(val);
            i = next;
        } else {
            i = skip_json_value(bytes, i, 8)?;
        }
        i = skip_ws_bytes(bytes, i);
        match *bytes.get(i)? {
            b',' => i = skip_ws_bytes(bytes, i + 1),
            b'}' => {
                i = skip_ws_bytes(bytes, i + 1);
                if i != bytes.len() {
                    return None;
                }
                let snapshot = snapshot?;
                let count = usize::from(snapshot.primary.is_some()) + usize::from(snapshot.secondary.is_some());
                let mut windows = Vec::with_capacity(count);
                for limit in [snapshot.primary, snapshot.secondary].into_iter().flatten() {
                    let resets_at = match limit.resets_at {
                        Some(sec) => Some(moment(sec).ok()?),
                        None => None,
                    };
                    if let Some(item) = window(limit.window_duration_mins, limit.used_percent, resets_at, now).ok()? {
                        windows.push(item);
                    }
                }
                return Some(Quota { pools: vec![Pool { name: "all".into(), part_of: None, windows }], banked });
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
    let mut banked = Vec::new();
    let mut credit_trouble = None;
    let mut de = serde_json::Deserializer::from_str(answer);
    let snapshot = AnswerSeed { banked: &mut banked, credit_trouble: &mut credit_trouble }
        .deserialize(&mut de)
        .and_then(|snapshot| de.end().map(|()| snapshot))?;
    let count = usize::from(snapshot.primary.is_some()) + usize::from(snapshot.secondary.is_some());
    let mut windows = Vec::with_capacity(count);
    for limit in [snapshot.primary, snapshot.secondary].into_iter().flatten() {
        let resets_at = limit.resets_at.map(moment).transpose()?;
        if let Some(item) = window(limit.window_duration_mins, limit.used_percent, resets_at, now)? {
            windows.push(item);
        }
    }
    if let Some(err) = credit_trouble {
        return Err(err);
    }
    Ok(Quota { pools: vec![Pool { name: "all".into(), part_of: None, windows }], banked })
}

fn plan(name: &str) -> Option<String> {
    Some(match name {
        "unknown" => return None,
        "prolite" | "promax" => "Pro".into(),
        "team" => "Business".into(),
        name if name.starts_with("self_serve_business") => "Business".into(),
        name if name.starts_with("enterprise") => "Enterprise".into(),
        name => super::title(name),
    })
}

#[derive(Deserialize)]
struct Who<'a> {
    #[serde(borrow)]
    result: Holder<'a>,
}

#[derive(Deserialize)]
struct Holder<'a> {
    #[serde(borrow)]
    account: Option<Person<'a>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Person<'a> {
    #[serde(borrow)]
    email: Option<Cow<'a, str>>,
    #[serde(borrow)]
    plan_type: Option<Cow<'a, str>>,
}

pub fn login(answer: &str, account: &mut Account) -> Result<(), Trouble> {
    let person = serde_json::from_str::<Who>(answer)?.result.account;
    account.signed_in = person.is_some();
    if let Some(person) = person {
        account.email = person.email.map(Cow::into_owned);
        account.plan = person.plan_type.as_deref().and_then(plan);
    }
    Ok(())
}

pub struct Config {
    pub elsewhere: bool,
    pub forced: bool,
    pub filed: bool,
    pub keyring: bool,
}

fn plain(value: &str) -> &str {
    let value = value.trim();
    match value.as_bytes().first() {
        Some(b'"') => value[1..].split('"').next().unwrap_or_default(),
        Some(b'\'') => value[1..].split('\'').next().unwrap_or_default(),
        _ => value.split('#').next().unwrap_or_default().trim(),
    }
}

pub fn config(folder: &Path) -> Config {
    let empty = Config { elsewhere: false, forced: false, filed: false, keyring: false };
    let Some(mut file) = open_child(folder, "config.toml") else {
        return empty;
    };
    let mut buf = [0u8; 4096];
    let mut len = 0;
    while len < buf.len() {
        match file.read(&mut buf[len..]) {
            Ok(0) => break,
            Ok(n) => len += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return empty,
        }
    }
    let mut overflow;
    let bytes = if len == buf.len() {
        overflow = buf.to_vec();
        if file.read_to_end(&mut overflow).is_err() {
            return empty;
        }
        overflow.as_slice()
    } else {
        &buf[..len]
    };
    let Ok(text) = std::str::from_utf8(bytes) else {
        return empty;
    };
    let mut store = None;
    let mut provider = None;
    let mut base_url = None;
    let mut forced = None;
    for line in text.lines() {
        if line.trim_start().starts_with('[') {
            break;
        }
        let Some((name, value)) = line.split_once('=') else { continue };
        match name.trim() {
            "cli_auth_credentials_store" if store.is_none() => store = Some(plain(value)),
            "model_provider" if provider.is_none() => provider = Some(plain(value)),
            "openai_base_url" if base_url.is_none() => base_url = Some(plain(value)),
            "forced_login_method" if forced.is_none() => forced = Some(plain(value)),
            _ => {}
        }
        if store.is_some() && provider.is_some() && base_url.is_some() && forced.is_some() {
            break;
        }
    }
    Config {
        elsewhere: provider.is_some_and(|name| name != "openai") || base_url.is_some(),
        forced: forced.is_some(),
        filed: store == Some("file"),
        keyring: store == Some("keyring"),
    }
}

const ASK: &str = concat!(
    r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"clientInfo":{"name":"anticook","version":""#,
    env!("CARGO_PKG_VERSION"),
    r#""}}}"#,
    "\n",
    r#"{"jsonrpc":"2.0","method":"initialized"}"#,
    "\n",
    r#"{"jsonrpc":"2.0","id":1,"method":"account/read","params":{"refreshToken":false}}"#,
    "\n",
    r#"{"jsonrpc":"2.0","id":2,"method":"account/rateLimits/read"}"#,
    "\n"
);

#[derive(Deserialize)]
struct IdOnly {
    id: Option<i64>,
}

pub fn read(home: &Home, shell: &Shell, account: &mut Account) -> Result<Quota, Trouble> {
    let said = shell.ask(home.command()?.arg("app-server"), ASK, 3)?;
    let mut one = None;
    let mut two = None;
    for line in said.out.lines() {
        if !line.trim_start().starts_with('{') {
            continue;
        }
        let Ok(head) = serde_json::from_str::<IdOnly>(line) else { continue };
        match head.id {
            Some(1) if one.is_none() => one = Some(line),
            Some(2) if two.is_none() => two = Some(line),
            _ => {}
        }
        if one.is_some() && two.is_some() {
            break;
        }
    }
    let missing = || Trouble("codex did not answer".into());
    login(one.ok_or_else(missing)?, account)?;
    if account.signed_in { parse(two.ok_or_else(missing)?, Timestamp::now()) } else { Ok(Quota::default()) }
}
