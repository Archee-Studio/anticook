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

pub fn load(name: &str, now: Timestamp) -> Result<Status, String> {
    let (_, text) = SCENES.iter().find(|(known, _)| *known == name).ok_or_else(|| {
        format!("no scene {name:?}; try {}", SCENES.iter().map(|(known, _)| *known).collect::<Vec<_>>().join(", "))
    })?;
    let mut status: Status = serde_json::from_str(text).map_err(|err| format!("scene {name}: {err}"))?;
    let shift = now.duration_since(status.at);
    move_to_now(&mut status, shift);
    Ok(status)
}

fn move_to_now(status: &mut Status, shift: SignedDuration) {
    status.at += shift;
    for reset in &mut status.news.resets {
        reset.at += shift;
    }
    for past in &mut status.news.past {
        past.last += shift;
    }
    for run in &mut status.runs {
        run.start += shift;
        run.seen += shift;
        run.end = run.end.map(|at| at + shift);
    }
    for account in &mut status.accounts {
        account.read_at += shift;
        account.login_until = account.login_until.map(|at| at + shift);
        for banked in &mut account.quota.banked {
            banked.expires_at = banked.expires_at.map(|at| at + shift);
        }
        for window in account.quota.pools.iter_mut().flat_map(|pool| &mut pool.windows) {
            window.resets_at += shift;
        }
    }
}
