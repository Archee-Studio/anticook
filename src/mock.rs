use std::sync::OnceLock;

use jiff::{SignedDuration, Timestamp};

use crate::quota::Status;

pub const SCENES: [(&str, &str); 6] = [
    ("rush", include_str!("../mock/rush.json")),
    ("storm", include_str!("../mock/storm.json")),
    ("last-call", include_str!("../mock/last-call.json")),
    ("closed", include_str!("../mock/closed.json")),
    ("morning", include_str!("../mock/morning.json")),
    ("smoke", include_str!("../mock/smoke.json")),
];

static CACHE: [OnceLock<Status>; 6] = [const { OnceLock::new() }; 6];

fn scene_index(name: &str) -> Option<usize> {
    match name {
        "rush" => Some(0),
        "storm" => Some(1),
        "last-call" => Some(2),
        "closed" => Some(3),
        "morning" => Some(4),
        "smoke" => Some(5),
        _ => None,
    }
}

#[cold]
fn unknown_scene(name: &str) -> String {
    format!("no scene {name:?}; try {}", SCENES.iter().map(|(known, _)| *known).collect::<Vec<_>>().join(", "))
}

pub fn load(name: &str, now: Timestamp) -> Result<Status, String> {
    let idx = scene_index(name).ok_or_else(|| unknown_scene(name))?;
    let base = match CACHE[idx].get() {
        Some(status) => status,
        None => {
            let status: Status = serde_json::from_str(SCENES[idx].1).map_err(|err| format!("scene {name}: {err}"))?;
            CACHE[idx].get_or_init(|| status)
        }
    };
    let mut status = base.clone();
    let shift = now.duration_since(status.at);
    move_to_now(&mut status, shift);
    Ok(status)
}

#[inline]
fn shift_ts(at: &mut Timestamp, shift: SignedDuration) {
    *at += shift;
}

#[inline]
fn move_to_now(status: &mut Status, shift: SignedDuration) {
    if shift == SignedDuration::ZERO {
        return;
    }
    shift_ts(&mut status.at, shift);
    for reset in &mut status.news.resets {
        shift_ts(&mut reset.at, shift);
    }
    for run in &mut status.runs {
        shift_ts(&mut run.start, shift);
        shift_ts(&mut run.seen, shift);
        if let Some(end) = &mut run.end {
            shift_ts(end, shift);
        }
    }
    for account in &mut status.accounts {
        shift_ts(&mut account.read_at, shift);
        if let Some(until) = &mut account.login_until {
            shift_ts(until, shift);
        }
        for banked in &mut account.quota.banked {
            if let Some(expires_at) = &mut banked.expires_at {
                shift_ts(expires_at, shift);
            }
        }
        for pool in &mut account.quota.pools {
            for window in &mut pool.windows {
                shift_ts(&mut window.resets_at, shift);
            }
        }
    }
}
