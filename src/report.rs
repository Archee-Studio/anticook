use jiff::Timestamp;
use serde_json::{Map, Value};

use crate::{
    burn::{Dish, State},
    quota::{Tool, Units},
};

struct StampCache {
    buf: [u8; 32],
    last_ts: Timestamp,
    last_len: u8,
}

impl StampCache {
    #[inline]
    fn new() -> Self {
        Self { buf: [0u8; 32], last_ts: Timestamp::UNIX_EPOCH, last_len: 0 }
    }

    #[inline]
    fn format(&mut self, ts: Timestamp) -> String {
        if self.last_len != 0
            && ts == self.last_ts
            && let Ok(s) = std::str::from_utf8(&self.buf[..usize::from(self.last_len)])
        {
            return String::from(s);
        }
        match crate::quota::format_rfc3339_utc(ts, &mut self.buf) {
            Some(s) => {
                self.last_ts = ts;
                self.last_len = s.len() as u8;
                String::from(s)
            }
            None => ts.to_string(),
        }
    }
}

fn units_value(units: &Units) -> Value {
    let mut machines = Vec::with_capacity(units.machines.len());
    for machine in &units.machines {
        let mut item = Map::new();
        if let Some(doing) = &machine.doing {
            item.insert(String::from("doing"), Value::String(doing.clone()));
        }
        item.insert(String::from("id"), Value::String(machine.id.clone()));
        item.insert(String::from("kind"), Value::String(machine.kind.clone()));
        item.insert(String::from("name"), Value::from(machine.name.as_deref()));
        machines.push(Value::Object(item));
    }
    let mut map = Map::new();
    map.insert(String::from("left"), Value::from(units.left));
    map.insert(String::from("machines"), Value::Array(machines));
    map.insert(String::from("on"), Value::from(units.on));
    map.insert(String::from("rate"), Value::from(units.rate));
    Value::Object(map)
}

#[inline]
fn state(state: State) -> &'static str {
    match state {
        State::On => "on",
        State::Cook => "cook",
        State::Cooked => "cooked",
        State::Reading => "reading",
        State::Unread => "no data",
        State::Out => "signed out",
    }
}

fn account_row(dish: &Dish, (picked, gpu): (&str, &str), stamp: &mut StampCache) -> Value {
    let account = &dish.account;
    let plate = dish.plate.as_ref();
    let is_colab = account.tool == Tool::Colab;
    let is_picked = is_colab && account.name == picked;
    let mut row = Map::new();
    if is_picked {
        row.insert(String::from("gpu"), Value::String(String::from(gpu)));
    }
    row.insert(String::from("name"), Value::String(account.name.clone()));
    if is_colab {
        row.insert(String::from("picked"), Value::Bool(is_picked));
    }
    row.insert(String::from("plan"), Value::from(account.plan.as_deref()));
    if let Some(plate) = plate
        && plate.pool != "all"
    {
        row.insert(String::from("pool"), Value::String(plate.pool.clone()));
    }
    row.insert(String::from("read_at"), Value::String(stamp.format(account.read_at)));
    row.insert(String::from("state"), Value::String(String::from(state(dish.state))));
    row.insert(String::from("tool"), Value::String(String::from(account.tool.name())));
    row.insert(String::from("trouble"), Value::from(account.trouble.as_deref()));
    if let Some(units) = &account.units {
        row.insert(String::from("units"), units_value(units));
    }
    if let Some(plate) = plate {
        row.insert(String::from("until"), Value::String(stamp.format(plate.ends)));
        row.insert(String::from("used"), Value::from(plate.used));
        let wasted = plate.waste.filter(|_| dish.state == State::Cook).map(f64::round);
        row.insert(String::from("wasted"), Value::from(wasted));
    }
    row.insert(String::from("why"), Value::String(dish.why.clone()));
    Value::Object(row)
}

pub fn report(dishes: &[Dish], (picked, gpu): (&str, &str), at: Timestamp) -> Value {
    let mut stamp = StampCache::new();
    let mut accounts = Vec::with_capacity(dishes.len());
    for dish in dishes {
        accounts.push(account_row(dish, (picked, gpu), &mut stamp));
    }
    let mut root = Map::new();
    root.insert(String::from("accounts"), Value::Array(accounts));
    root.insert(String::from("at"), Value::String(stamp.format(at)));
    root.insert(String::from("version"), Value::from(1));
    Value::Object(root)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{burn::rank, mock::load};

    #[test]
    fn a_report_names_the_moment_of_the_reset_to_the_second() {
        let mut status =
            load("rush", Timestamp::constant(1_798_722_034, 0)).unwrap_or_else(|err| unreachable!("{err}"));
        status.accounts.retain(|account| account.title() == "claude work");
        let ends = Timestamp::constant(1_798_812_000, 0);
        status.accounts[0].quota.pools[0].windows[0].resets_at = ends;
        let said = report(&rank(&status), ("lab", "T4"), status.at);
        assert_eq!(said["accounts"][0]["until"], json!(ends));
        assert_eq!(said["accounts"][0]["used"], json!(34.0));
    }

    #[test]
    fn a_report_calls_nothing_wasted_on_an_account_that_waits() {
        let status = load("closed", Timestamp::now()).unwrap_or_else(|err| unreachable!("{err}"));
        let said = report(&rank(&status), ("lab", "T4"), status.at);
        let rows = said["accounts"].as_array().into_iter().flatten();
        let side = rows.filter(|row| row["name"] == "side" && row["tool"] == "claude").collect::<Vec<_>>();
        assert_eq!((&side[0]["state"], &side[0]["wasted"]), (&json!("cooked"), &json!(null)));
    }

    #[test]
    fn a_report_says_which_models_a_number_is_about() {
        let status = load("rush", Timestamp::now()).unwrap_or_else(|err| unreachable!("{err}"));
        let said = report(&rank(&status), ("lab", "T4"), status.at);
        let pool = |title: &str| {
            let rows = said["accounts"].as_array().into_iter().flatten();
            let mut row = rows.filter(|row| title == format!("{} {}", row["tool"], row["name"]).replace('"', ""));
            row.next().map(|row| row["pool"].clone())
        };
        assert_eq!(pool("agy home"), Some(json!("others")));
        assert_eq!(pool("agy studio"), Some(json!("gemini")));
        assert_eq!(pool("claude work"), Some(json!(null)));
    }

    #[test]
    fn a_report_has_every_account_and_no_email() {
        let now = Timestamp::now();
        let status = load("rush", now).unwrap_or_else(|err| unreachable!("{err}"));
        let said = report(&rank(&status), ("lab", "T4"), now);
        let rows = said["accounts"].as_array().map_or(0, Vec::len);
        assert_eq!(rows, status.accounts.len());
        assert!(!said.to_string().contains('@'));
        let picked = said["accounts"].as_array().into_iter().flatten().filter(|row| row["picked"] == true);
        assert_eq!(picked.map(|row| &row["name"]).collect::<Vec<_>>(), ["lab"]);
    }

    #[test]
    fn format_utc_matches_timestamp_to_string() {
        let samples = [
            Timestamp::UNIX_EPOCH,
            Timestamp::constant(0, 1),
            Timestamp::constant(0, 500_000_000),
            Timestamp::constant(0, 123_450_000),
            Timestamp::constant(1_798_722_034, 0),
            Timestamp::constant(1_798_722_034, 987_654_321),
            Timestamp::constant(-1, 0),
            Timestamp::constant(-1, -500_000_000),
            Timestamp::constant(-86_400, 0),
            Timestamp::constant(-2_208_988_800, 0),
            Timestamp::constant(946_684_800, 0),
            Timestamp::constant(951_782_400, 0),
            Timestamp::constant(-62_167_219_200, 0),
            Timestamp::constant(-62_167_219_201, 0),
            Timestamp::MIN,
            Timestamp::MAX,
            Timestamp::now(),
        ];
        let mut stamp = StampCache::new();
        for ts in samples {
            assert_eq!(stamp.format(ts), ts.to_string(), "{ts}");
            assert_eq!(stamp.format(ts), ts.to_string(), "{ts} cached");
        }
    }

    #[test]
    fn units_value_matches_serde_json() {
        use crate::quota::Machine;
        let units = Units {
            left: 12.5,
            rate: 1.9,
            on: 2,
            machines: vec![
                Machine { name: Some("a".into()), id: "1".into(), kind: "L4".into(), doing: Some("run".into()) },
                Machine { name: None, id: "2".into(), kind: "T4".into(), doing: None },
            ],
        };
        assert_eq!(units_value(&units), serde_json::to_value(&units).unwrap_or(Value::Null));
        let nan = Units { left: f64::NAN, rate: 1.0, on: 0, machines: Vec::new() };
        assert_eq!(units_value(&nan), serde_json::to_value(&nan).unwrap_or(Value::Null));
    }
}
