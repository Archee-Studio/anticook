use jiff::{SignedDuration, Timestamp};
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
                row["wasted"] = json!(plate.waste.map(f64::round));
                row["until"] = json!(at + SignedDuration::from_mins(plate.minutes));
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
