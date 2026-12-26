//! The summary the account service gives for display, read from the samples of its published contract.

use codepuppy_contracts::primitives::{CurrencyCode, MoneyMinor};

use crate::claims::ClaimsError;
use crate::overview::{AccountOverview, ActivePlan, QuotaWindow};

/// A sample of `packages/codepuppy-contracts-consumer/vendor/alpha-web/contracts/web-account`.
macro_rules! sample {
    ($file:literal) => {
        include_str!(concat!(
            "../../../../../packages/codepuppy-contracts-consumer/vendor/alpha-web/contracts/web-account/",
            $file
        ))
    };
}

fn read(json: &str) -> Result<AccountOverview, ClaimsError> {
    AccountOverview::decode(json.as_bytes())
}

fn fen(amount: i64) -> MoneyMinor {
    MoneyMinor::new(amount, CurrencyCode::parse("CNY").unwrap())
}

#[test]
fn a_running_plan_is_told_with_its_name_its_week_and_the_days_before() {
    let pro = AccountOverview {
        balance: fen(18650),
        plan: Some(ActivePlan {
            name: String::from("Pro"),
            week: QuotaWindow { used: 10400, limit: 16000, resets_in_min: 5520 },
        }),
        today_tokens: 1_900_000,
        daily_tokens: vec![5_300_000, 1_900_000],
    };
    assert_eq!(read(sample!("testvectors/account-summary.active.valid.json")), Ok(pro.clone()));
    assert_eq!(pro.plan.unwrap().week.left(), 5600);
    assert_eq!(QuotaWindow { used: 9, limit: 5, resets_in_min: 0 }.left(), 0, "never less than nothing");
}

#[test]
fn without_a_plan_there_is_the_balance_and_debt_stays_debt() {
    for (json, balance) in [
        (sample!("testvectors/account-summary.none.valid.json"), 0),
        (sample!("testvectors/account-summary.small-credit.valid.json"), 100),
        (sample!("testvectors/account-summary.in-debt.valid.json"), -50),
    ] {
        let read = read(json).unwrap();
        assert_eq!((read.balance, read.plan, read.daily_tokens), (fen(balance), None, Vec::new()));
    }
}

/// The released client reads it so (#631): what the service adds is no failure.
#[test]
fn what_is_added_to_the_answer_is_ignored() {
    let known = read(sample!("testvectors/account-summary.active.valid.json"));
    for json in [
        sample!("testvectors/account-summary.unknown-key.json"),
        sample!("testvectors/account-summary.nested-unknown-key.json"),
    ] {
        assert_eq!(read(json), known);
    }
}

#[test]
fn an_answer_that_breaks_its_contract_is_none() {
    for json in [
        sample!("testvectors/account-summary.bad-date.json"),
        sample!("testvectors/account-summary.dev-bypass-status.json"),
        sample!("testvectors/account-summary.fractional-balance.json"),
        sample!("testvectors/account-summary.fractional-usage.json"),
        sample!("testvectors/account-summary.null-balance.json"),
        sample!("testvectors/account-summary.null-renews-at.json"),
        sample!("testvectors/account-summary.status-mismatch.json"),
        sample!("testvectors/account-summary.string-balance.json"),
        "",
        "[]",
    ] {
        assert_eq!(read(json), Err(ClaimsError::Schema), "{json}");
    }
    for json in [
        sample!("testvectors/account-summary.future-version.json"),
        sample!("testvectors/account-summary.wrong-schema-id.json"),
    ] {
        assert_eq!(read(json), Err(ClaimsError::UnsupportedVersion), "{json}");
    }
    let active = sample!("testvectors/account-summary.active.valid.json");
    let unnamed = active.replace("\"name\": \"Pro\",", "");
    assert_ne!(unnamed, active);
    assert_eq!(read(&unnamed), Err(ClaimsError::Schema), "a plan that runs has a name");
    let inexact = active.replace("18650", "9007199254740993");
    assert_eq!(read(&inexact), Err(ClaimsError::Schema), "no reader of the contract holds this number exactly");
}
