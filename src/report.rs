use jiff::Timestamp;
use serde_json::{Value, json};

use crate::{
    burn::{Dish, State},
    quota::Tool,
};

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

pub fn report(dishes: &[Dish], (picked, gpu): (&str, &str), at: Timestamp) -> Value {
    let accounts: Vec<Value> = dishes
        .iter()
        .map(|dish| {
            let account = &dish.account;
            let mut row = json!({
                "tool": account.tool,
                "name": account.name,
                "plan": account.plan,
                "state": state(dish.state),
                "why": dish.why,
                "read_at": account.read_at,
                "trouble": account.trouble,
            });
            if let Some(plate) = &dish.plate {
                row["used"] = json!(plate.used);
                row["wasted"] = json!(plate.waste.filter(|_| dish.state == State::Cook).map(f64::round));
                row["until"] = json!(plate.ends);
                if plate.pool != "all" {
                    row["pool"] = json!(plate.pool);
                }
            }
            if let Some(units) = &account.units {
                row["units"] = json!(units);
            }
            if account.tool == Tool::Colab {
                row["picked"] = json!(account.name == picked);
                if account.name == picked {
                    row["gpu"] = json!(gpu);
                }
            }
            row
        })
        .collect();
    json!({ "version": 1, "at": at, "accounts": accounts })
}

#[cfg(test)]
mod tests {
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
}
