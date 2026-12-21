//! End-to-end MCP: the tool list carries a trust level for every operation, a `never` tool is
//! absent from it, a `confirm` call waits in the approval queue, and a mutating write replays
//! idempotently (ADR-0011, ADR-0014).

use std::sync::Arc;

use laravel::Application;
use laravel::testing::prelude::*;
use penny_pilot_adapters::model::Models;
use penny_pilot_core::agent;
use penny_pilot_core::approvals::Approval;
use penny_pilot_core::ports::SecretStore;
use penny_pilot_persistence::approvals::Approvals;
use penny_pilot_server::bootstrap::{AppConfig, configure_with};
use penny_pilot_test_support::FakeSecretStore;

const CONFIG: &str = r#"
[app]
bind = "127.0.0.1:8787"
database_path = "DATABASE_PATH"

[model]
provider = "none"
"#;

fn boot() -> Application {
    // Leaked on purpose: the application and its SQLite file outlive this call.
    let dir = tempfile::tempdir().expect("a temp dir").keep();
    let database = dir.join("penny-pilot.sqlite");
    let config_path = dir.join("config.toml");
    let toml = CONFIG.replace("DATABASE_PATH", &database.display().to_string());
    std::fs::write(&config_path, toml).expect("the config file");

    let config = AppConfig::load(Some(&config_path)).expect("the configuration loads");
    let secrets: Arc<dyn SecretStore> = FakeSecretStore::with("unused_api_key", "unused");

    configure_with(config, Models::default(), secrets, &dir)
        .expect("the application builds")
        .for_testing(&dir)
        .refresh_database()
        .create()
}

/// One JSON-RPC call against the MCP endpoint.
async fn rpc(app: &Application, method: &str, params: serde_json::Value) -> serde_json::Value {
    app.post("/api/mcp")
        .json(json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }))
        .await
        .assert_ok()
        .json()
}

async fn tools(app: &Application) -> Vec<serde_json::Value> {
    let response = rpc(app, "tools/list", json!({})).await;

    response["result"]["tools"]
        .as_array()
        .expect("a list of tools")
        .clone()
}

fn tool<'a>(tools: &'a [serde_json::Value], name: &str) -> Option<&'a serde_json::Value> {
    tools.iter().find(|tool| tool["name"] == name)
}

/// The id of the seeded `Food` category.
async fn food(app: &Application) -> i64 {
    app.get("/api/categories")
        .await
        .assert_ok()
        .json()
        .as_array()
        .expect("a list of categories")
        .iter()
        .find(|category| category["name"] == "Food")
        .expect("the seeded Food category")["id"]
        .as_i64()
        .expect("the category id")
}

async fn account(app: &Application, name: &str) -> i64 {
    app.post("/api/accounts")
        .json(json!({ "name": name, "type": "checking", "currency": "EUR" }))
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the created account id")
}

/// One `tools/call`, returning the tool result the protocol wraps.
async fn call(app: &Application, tool: &str, arguments: serde_json::Value) -> serde_json::Value {
    rpc(
        app,
        "tools/call",
        json!({ "name": tool, "arguments": arguments }),
    )
    .await["result"]
        .clone()
}

/// Closes one approval's window, so the test sees an expiry without waiting a day.
async fn expire_approval(app: &Application, id: i64) {
    app.scope(move || async move {
        laravel::db::query!("UPDATE pending_approval SET expires_at = 0 WHERE id = {id}")
            .statement()
            .await
            .expect("the window closes");
    })
    .await;
}

/// Moves every stored transaction back by `minutes`, so the 24-hour natural-key window misses
/// and a replay can only be answered by a client key or a source transaction id.
async fn age_transactions(app: &Application, minutes: i64) {
    let modifier = format!("{minutes} minutes");
    app.scope(move || async move {
        laravel::db::query!(r#"UPDATE "transaction" SET created_at = datetime('now', {modifier})"#)
            .statement()
            .await
            .expect("the rows age");
    })
    .await;
}

fn approval_id(result: &serde_json::Value) -> i64 {
    result["structuredContent"]["approval_id"]
        .as_i64()
        .unwrap_or_else(|| panic!("an approval id: {result}"))
}

async fn transactions(app: &Application) -> Vec<serde_json::Value> {
    app.get("/api/transactions")
        .await
        .assert_ok()
        .json()
        .as_array()
        .expect("a list of transactions")
        .clone()
}

/// The row one client key queued, read the way `propose` reads it before deciding what to answer.
async fn queued_approval(app: &Application, key: &str) -> Approval {
    let key = key.to_owned();

    app.scope(move || async move {
        Approvals
            .find_by_key("budgets.set", &key)
            .await
            .expect("the key's row reads")
            .expect("the key queued a row")
    })
    .await
}

#[laravel::test(app = boot)]
async fn every_listed_tool_carries_its_trust_level_and_never_tools_are_absent(app: Application) {
    let listed = tools(&app).await;
    let mut listed_names: Vec<_> = listed
        .iter()
        .map(|tool| tool["name"].as_str().expect("a tool name").to_owned())
        .collect();
    let mut exposed: Vec<_> = agent::exposed().map(|tool| tool.name.to_owned()).collect();
    listed_names.sort();
    exposed.sort();
    assert_eq!(listed_names, exposed, "every exposed tool is listed once");

    for tool in &listed {
        let trust = tool["annotations"]["penny_pilot/trust"]
            .as_str()
            .unwrap_or_else(|| panic!("{} announces a trust level", tool["name"]));
        assert!(
            ["autonomous", "confirm"].contains(&trust),
            "{} is callable, so its trust is not `never`",
            tool["name"]
        );
        assert!(
            tool["inputSchema"]["type"] == "object",
            "{} carries an input schema",
            tool["name"]
        );
    }

    assert!(
        tool(&listed, "transactions.create").is_some(),
        "recording a transaction is offered to an agent"
    );
    assert!(
        tool(&listed, "accounts.delete").is_none(),
        "deleting an account is `never`, so it is absent from the list"
    );
    assert_eq!(
        tool(&listed, "transfers.create").expect("the transfer tool")["annotations"]["penny_pilot/trust"],
        "confirm"
    );
}
#[laravel::test(app = boot)]
async fn a_confirm_operation_waits_for_a_human_and_runs_only_once_approved(app: Application) {
    let from = account(&app, "Everyday").await;
    let to = account(&app, "Savings").await;

    let proposed = call(
        &app,
        "transfers.create",
        json!({
            "occurred_at": "2026-12-19",
            "source_account_id": from,
            "dest_account_id": to,
            "source_amount_minor": 10_000
        }),
    )
    .await;

    assert_eq!(proposed["isError"], false);
    assert_eq!(proposed["structuredContent"]["status"], "needs_approval");
    let id = approval_id(&proposed);
    app.assert_database_count("transfer", 0).await;

    let queued = app.get("/api/approvals").await.assert_ok().json();
    let queued = queued.as_array().expect("the approval queue");
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0]["state"], "pending");
    assert_eq!(queued[0]["operation"], "transfers.create");
    assert_eq!(
        queued[0]["expires_at"].as_i64().expect("an expiry")
            - queued[0]["created_at"].as_i64().expect("a start"),
        86_400,
        "a pending approval expires after 24 hours"
    );

    app.post(format!("/api/approvals/{id}/approve"))
        .await
        .assert_ok()
        .assert_json(json!({ "id": id, "state": "approved" }));

    let ran = call(&app, "transfers.create", json!({ "approval_id": id })).await;
    assert_eq!(ran["isError"], false);
    let transfer = ran["structuredContent"]["id"]
        .as_i64()
        .expect("the transfer id");
    app.assert_database_count("transfer", 1).await;

    let again = call(&app, "transfers.create", json!({ "approval_id": id })).await;
    assert_eq!(again["structuredContent"]["id"], transfer);
    app.assert_database_count("transfer", 1).await;
}

#[laravel::test(app = boot)]
async fn an_approval_nobody_decided_expires_after_24_hours(app: Application) {
    let food = food(&app).await;

    let proposed = call(
        &app,
        "budgets.set",
        json!({
            "category_id": food,
            "period": "2026-12",
            "amount_minor": 50_000,
            "currency": "EUR"
        }),
    )
    .await;
    let id = approval_id(&proposed);

    // The window is 24 hours, so a test cannot wait it out: the stored expiry moves instead.
    app.scope(|| async {
        laravel::db::query!("UPDATE pending_approval SET expires_at = 0")
            .statement()
            .await
            .expect("the expiry moves into the past");
    })
    .await;

    assert_eq!(
        app.get("/api/approvals").await.assert_ok().json()[0]["state"],
        "expired"
    );
    app.post(format!("/api/approvals/{id}/approve"))
        .await
        .assert_status(422);

    let refused = call(&app, "budgets.set", json!({ "approval_id": id })).await;
    assert_eq!(refused["isError"], true);
    assert!(
        refused["content"][0]["text"]
            .as_str()
            .expect("the refusal text")
            .contains("expired"),
        "{refused}"
    );
    app.assert_database_count("budget", 0).await;
}

#[laravel::test(app = boot)]
async fn a_denied_operation_never_runs(app: Application) {
    let food = food(&app).await;

    let proposed = call(
        &app,
        "budgets.set",
        json!({
            "category_id": food,
            "period": "2026-12",
            "amount_minor": 50_000,
            "currency": "EUR"
        }),
    )
    .await;
    let id = approval_id(&proposed);

    app.post(format!("/api/approvals/{id}/deny"))
        .await
        .assert_ok()
        .assert_json(json!({ "id": id, "state": "denied" }));

    let refused = call(&app, "budgets.set", json!({ "approval_id": id })).await;
    assert_eq!(refused["isError"], true);
    app.assert_database_count("budget", 0).await;
}

#[laravel::test(app = boot)]
async fn a_denied_key_stays_refused_and_a_fresh_key_queues_its_own_proposal(app: Application) {
    let food = food(&app).await;
    let arguments = json!({
        "category_id": food,
        "period": "2026-12",
        "amount_minor": 50_000,
        "currency": "EUR",
        "idempotency_key": "budget-2026-12"
    });

    let proposed = call(&app, "budgets.set", arguments.clone()).await;
    let id = approval_id(&proposed);
    app.post(format!("/api/approvals/{id}/deny"))
        .await
        .assert_ok();

    let mut larger = arguments.clone();
    larger["amount_minor"] = json!(999_999);
    let again = call(&app, "budgets.set", larger).await;

    assert_eq!(
        again["isError"], true,
        "a denied key stays refused: {again}"
    );
    let queued = app.get("/api/approvals").await.assert_ok().json();
    let queued = queued.as_array().expect("the approval queue");
    assert_eq!(queued.len(), 1, "the denied key queues no second approval");
    assert_eq!(queued[0]["id"], id);
    assert_eq!(queued[0]["state"], "denied");
    assert_eq!(
        queued[0]["parameters"]["amount_minor"], 50_000,
        "the human's refusal is not rewritten with the caller's new amount"
    );

    // A fresh key is how the agent asks again, and it lands as a separate proposal.
    let mut fresh = arguments.clone();
    fresh["amount_minor"] = json!(60_000);
    fresh["idempotency_key"] = json!("budget-2026-12-again");
    let third = call(&app, "budgets.set", fresh).await;
    let fresh_id = approval_id(&third);

    assert_ne!(fresh_id, id, "a fresh key queues its own row");
    assert_eq!(
        app.get("/api/approvals")
            .await
            .assert_ok()
            .json()
            .as_array()
            .expect("the approval queue")
            .len(),
        2
    );
    app.assert_database_count("budget", 0).await;
}

#[laravel::test(app = boot)]
async fn an_expired_proposal_is_proposed_again_by_the_same_client_key(app: Application) {
    let food = food(&app).await;
    let arguments = json!({
        "category_id": food,
        "period": "2026-12",
        "amount_minor": 50_000,
        "currency": "EUR",
        "idempotency_key": "budget-2026-12"
    });

    let first = call(&app, "budgets.set", arguments.clone()).await;
    let id = approval_id(&first);
    expire_approval(&app, id).await;

    let mut resumed = arguments.clone();
    resumed["amount_minor"] = json!(60_000);
    let second = call(&app, "budgets.set", resumed).await;

    assert_eq!(
        approval_id(&second),
        id,
        "the key's row is the one reopened"
    );
    let queued = app.get("/api/approvals").await.assert_ok().json();
    let queued = queued.as_array().expect("the approval queue");
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0]["state"], "pending");
    assert_eq!(
        queued[0]["parameters"]["amount_minor"], 60_000,
        "the reopened row takes the parameters the caller retried with"
    );
    assert_eq!(
        queued[0]["expires_at"].as_i64().expect("an expiry")
            - queued[0]["created_at"].as_i64().expect("a start"),
        86_400,
        "a reopened approval waits a fresh day"
    );
}

#[laravel::test(app = boot)]
async fn a_denied_approval_whose_window_closed_is_not_reopened_by_its_client_key(app: Application) {
    let food = food(&app).await;
    let arguments = json!({
        "category_id": food,
        "period": "2026-12",
        "amount_minor": 50_000,
        "currency": "EUR",
        "idempotency_key": "budget-2026-12"
    });

    let proposed = call(&app, "budgets.set", arguments.clone()).await;
    let id = approval_id(&proposed);
    app.post(format!("/api/approvals/{id}/deny"))
        .await
        .assert_ok();
    expire_approval(&app, id).await;

    let mut larger = arguments.clone();
    larger["amount_minor"] = json!(999_999);
    let again = call(&app, "budgets.set", larger).await;

    assert_eq!(
        again["isError"], true,
        "the decision outranks the closed window: {again}"
    );
    let queued = app.get("/api/approvals").await.assert_ok().json();
    let queued = queued.as_array().expect("the approval queue");
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0]["state"], "denied");
    assert_eq!(
        queued[0]["parameters"]["amount_minor"], 50_000,
        "the refusal is not rewritten with the caller's new amount"
    );
    assert_eq!(
        queued[0]["expires_at"], 0,
        "the closed window is not moved by the retry"
    );
    app.assert_database_count("budget", 0).await;
}

/// A decision can land between the `find_by_key` read that calls the row expired and the `reopen`
/// that would put it back in the queue. HTTP cannot open that gap, so the test makes the two calls
/// the tool makes and decides the row in between.
#[laravel::test(app = boot)]
async fn a_decision_landing_after_the_key_read_is_not_overwritten_by_the_reopen(app: Application) {
    let food = food(&app).await;
    let arguments = json!({
        "category_id": food,
        "period": "2026-12",
        "amount_minor": 50_000,
        "currency": "EUR",
        "idempotency_key": "budget-2026-12"
    });

    let proposed = call(&app, "budgets.set", arguments.clone()).await;
    let id = approval_id(&proposed);
    expire_approval(&app, id).await;

    let expired = queued_approval(&app, "budget-2026-12").await;
    assert_eq!(expired.expires_at, 0, "the row the caller reads is expired");

    app.scope(move || async move {
        laravel::db::query!(
            "UPDATE pending_approval SET decision = 'denied', expires_at = 0 WHERE id = {id}"
        )
        .statement()
        .await
        .expect("a human denies the row and its window closes");
    })
    .await;

    let now = expired.created_at + 86_400;
    let reopening = expired.clone();
    let reopened = app
        .scope(move || async move {
            Approvals
                .reopen(
                    &reopening,
                    None,
                    r#"{"amount_minor":999999}"#,
                    now,
                    now + 86_400,
                )
                .await
                .expect("the reopen is attempted")
        })
        .await;

    assert!(!reopened, "a decided row is not reopened");
    let queued = app.get("/api/approvals").await.assert_ok().json();
    let queued = queued.as_array().expect("the approval queue");
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0]["state"], "denied");
    assert_eq!(
        queued[0]["parameters"]["amount_minor"], 50_000,
        "the parameters the human decided stand"
    );
    assert_eq!(queued[0]["expires_at"], 0, "the closed window is not moved");
    app.assert_database_count("budget", 0).await;
}

/// The same gap the other way round: a retry reopens the row before an older read of it gets to.
/// The stale read must not overwrite the parameters and the window the first reopen wrote.
#[laravel::test(app = boot)]
async fn a_stale_reopen_leaves_the_row_a_concurrent_retry_already_reopened(app: Application) {
    let food = food(&app).await;
    let proposed = call(
        &app,
        "budgets.set",
        json!({
            "category_id": food,
            "period": "2026-12",
            "amount_minor": 50_000,
            "currency": "EUR",
            "idempotency_key": "budget-2026-12"
        }),
    )
    .await;
    let id = approval_id(&proposed);
    expire_approval(&app, id).await;

    let stale = queued_approval(&app, "budget-2026-12").await;
    assert_eq!(stale.expires_at, 0, "the row the caller reads is expired");

    let now = stale.created_at + 86_400;
    let first = stale.clone();
    let reopened = app
        .scope(move || async move {
            Approvals
                .reopen(&first, None, r#"{"amount_minor":60000}"#, now, now + 86_400)
                .await
                .expect("the first reopen lands")
        })
        .await;
    assert!(reopened, "an expired row nobody decided reopens");

    let second = stale.clone();
    let reopened = app
        .scope(move || async move {
            Approvals
                .reopen(
                    &second,
                    None,
                    r#"{"amount_minor":70000}"#,
                    now,
                    now + 86_400,
                )
                .await
                .expect("the second reopen is attempted")
        })
        .await;

    assert!(!reopened, "a row a retry already reopened is left alone");
    let queued = app.get("/api/approvals").await.assert_ok().json();
    let queued = queued.as_array().expect("the approval queue");
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0]["state"], "pending");
    assert_eq!(
        queued[0]["parameters"]["amount_minor"], 60_000,
        "the parameters the first reopen wrote stand"
    );
    assert_eq!(queued[0]["expires_at"], now + 86_400);
}

/// A row whose window is still open is left to the human looking at it, however the caller reads it.
#[laravel::test(app = boot)]
async fn a_pending_approval_is_not_reopened(app: Application) {
    let food = food(&app).await;
    let proposed = call(
        &app,
        "budgets.set",
        json!({
            "category_id": food,
            "period": "2026-12",
            "amount_minor": 50_000,
            "currency": "EUR",
            "idempotency_key": "budget-2026-12"
        }),
    )
    .await;
    approval_id(&proposed);

    let pending = queued_approval(&app, "budget-2026-12").await;
    let now = pending.created_at + 3_600;
    let reopening = pending.clone();
    let reopened = app
        .scope(move || async move {
            Approvals
                .reopen(
                    &reopening,
                    None,
                    r#"{"amount_minor":999999}"#,
                    now,
                    now + 86_400,
                )
                .await
                .expect("the reopen is attempted")
        })
        .await;

    assert!(!reopened, "a row still waiting for a human is not reopened");
    let queued = app.get("/api/approvals").await.assert_ok().json();
    let queued = queued.as_array().expect("the approval queue");
    assert_eq!(queued[0]["state"], "pending");
    assert_eq!(queued[0]["parameters"]["amount_minor"], 50_000);
    assert_eq!(queued[0]["created_at"], pending.created_at);
    assert_eq!(queued[0]["expires_at"], pending.expires_at);
}

#[laravel::test(app = boot)]
async fn an_approved_proposal_retried_with_its_client_key_runs(app: Application) {
    let food = food(&app).await;
    let arguments = json!({
        "category_id": food,
        "period": "2026-12",
        "amount_minor": 50_000,
        "currency": "EUR",
        "idempotency_key": "budget-2026-12"
    });

    let proposed = call(&app, "budgets.set", arguments.clone()).await;
    let id = approval_id(&proposed);
    app.post(format!("/api/approvals/{id}/approve"))
        .await
        .assert_ok();

    let ran = call(&app, "budgets.set", arguments).await;

    assert_eq!(ran["isError"], false);
    assert_eq!(ran["structuredContent"]["amount_minor"], 50_000);
    app.assert_database_count("budget", 1).await;
}

#[laravel::test(app = boot)]
async fn a_replayed_write_with_the_same_client_key_answers_the_first_result(app: Application) {
    let everyday = account(&app, "Everyday").await;
    let arguments = json!({
        "type": "expense",
        "amount_minor": 4_999,
        "occurred_at": "2026-12-19",
        "account_id": everyday,
        "note": "Lunch",
        "idempotency_key": "mail-1"
    });

    let first = call(&app, "transactions.create", arguments.clone()).await;
    assert_eq!(first["isError"], false);
    age_transactions(&app, -2 * 24 * 60).await;

    let second = call(&app, "transactions.create", arguments).await;

    assert_eq!(
        first["structuredContent"]["id"], second["structuredContent"]["id"],
        "the client key answers the first result whatever the window"
    );
    app.assert_database_count("transaction", 1).await;
    app.assert_database_count("idempotency_key", 1).await;
}

#[laravel::test(app = boot)]
async fn a_replayed_write_without_a_key_matches_the_natural_key_for_a_day(app: Application) {
    let everyday = account(&app, "Everyday").await;
    let merchant = app
        .post("/api/merchants")
        .json(json!({ "name": "Starbucks" }))
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the merchant id");
    let arguments = json!({
        "type": "expense",
        "amount_minor": 4_999,
        "occurred_at": "2026-12-19",
        "account_id": everyday,
        "merchant_id": merchant
    });

    let first = call(&app, "transactions.create", arguments.clone()).await;
    let second = call(&app, "transactions.create", arguments).await;

    assert_eq!(
        first["structuredContent"]["id"],
        second["structuredContent"]["id"]
    );
    assert_eq!(transactions(&app).await.len(), 1);

    // A different amount is a different write.
    let other = call(
        &app,
        "transactions.create",
        json!({
            "type": "expense",
            "amount_minor": 5_000,
            "occurred_at": "2026-12-19",
            "account_id": everyday,
            "merchant_id": merchant
        }),
    )
    .await;
    assert_ne!(
        other["structuredContent"]["id"],
        first["structuredContent"]["id"]
    );
    assert_eq!(transactions(&app).await.len(), 2);
}

#[laravel::test(app = boot)]
async fn a_purchase_on_another_day_at_the_same_merchant_is_recorded(app: Application) {
    let everyday = account(&app, "Everyday").await;
    let merchant = app
        .post("/api/merchants")
        .json(json!({ "name": "Starbucks" }))
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the merchant id");

    let first = call(
        &app,
        "transactions.create",
        json!({
            "type": "expense",
            "amount_minor": 4_999,
            "occurred_at": "2026-12-14",
            "account_id": everyday,
            "merchant_id": merchant,
            "note": "week one"
        }),
    )
    .await;
    let second = call(
        &app,
        "transactions.create",
        json!({
            "type": "expense",
            "amount_minor": 4_999,
            "occurred_at": "2026-12-19",
            "account_id": everyday,
            "merchant_id": merchant,
            "note": "week two"
        }),
    )
    .await;

    assert_eq!(first["isError"], false);
    assert_ne!(
        second["structuredContent"]["id"], first["structuredContent"]["id"],
        "a purchase on another day is not the replay of the first"
    );
    let recorded = transactions(&app).await;
    let days: Vec<_> = recorded
        .iter()
        .map(|row| row["occurred_at"].clone())
        .collect();
    assert_eq!(days, [json!("2026-12-14"), json!("2026-12-19")]);
}

#[laravel::test(app = boot)]
async fn a_replay_past_the_window_is_recorded_again(app: Application) {
    let everyday = account(&app, "Everyday").await;
    let merchant = app
        .post("/api/merchants")
        .json(json!({ "name": "Starbucks" }))
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the merchant id");
    let arguments = json!({
        "type": "expense",
        "amount_minor": 4_999,
        "occurred_at": "2026-12-19",
        "account_id": everyday,
        "merchant_id": merchant
    });

    let first = call(&app, "transactions.create", arguments.clone()).await;
    age_transactions(&app, -(24 * 60 + 4)).await;
    let second = call(&app, "transactions.create", arguments).await;

    assert_ne!(
        second["structuredContent"]["id"], first["structuredContent"]["id"],
        "24h 04m after the first write is past the window"
    );
    assert_eq!(transactions(&app).await.len(), 2);
}

#[laravel::test(app = boot)]
async fn a_different_type_or_a_write_without_a_merchant_is_recorded_on_its_own(app: Application) {
    let everyday = account(&app, "Everyday").await;
    let merchant = app
        .post("/api/merchants")
        .json(json!({ "name": "Starbucks" }))
        .await
        .assert_created()
        .json()["id"]
        .as_i64()
        .expect("the merchant id");

    let expense = call(
        &app,
        "transactions.create",
        json!({
            "type": "expense",
            "amount_minor": 4_999,
            "occurred_at": "2026-12-19",
            "account_id": everyday,
            "merchant_id": merchant
        }),
    )
    .await;
    let income = call(
        &app,
        "transactions.create",
        json!({
            "type": "income",
            "amount_minor": 4_999,
            "occurred_at": "2026-12-19",
            "account_id": everyday,
            "merchant_id": merchant
        }),
    )
    .await;
    assert_eq!(income["isError"], false);
    assert_ne!(
        income["structuredContent"]["id"], expense["structuredContent"]["id"],
        "a refund is not the purchase it refunds"
    );

    let cash = json!({
        "type": "expense",
        "amount_minor": 5_000,
        "occurred_at": "2026-12-19",
        "account_id": everyday
    });
    let first = call(&app, "transactions.create", cash.clone()).await;
    let second = call(&app, "transactions.create", cash).await;
    assert_ne!(
        second["structuredContent"]["id"], first["structuredContent"]["id"],
        "a second cash withdrawal without a merchant is recorded"
    );
    assert_eq!(transactions(&app).await.len(), 4);
}

#[laravel::test(app = boot)]
async fn a_replayed_source_transaction_id_answers_its_row(app: Application) {
    let everyday = account(&app, "Everyday").await;
    let arguments = json!({
        "type": "expense",
        "amount_minor": 4_999,
        "occurred_at": "2026-12-19",
        "account_id": everyday,
        "source": { "source_transaction_id": "bank-777", "name": "STARBUCKS" }
    });

    let first = call(&app, "transactions.create", arguments.clone()).await;
    assert_eq!(first["isError"], false);
    age_transactions(&app, -2 * 24 * 60).await;

    let second = call(&app, "transactions.create", arguments).await;

    assert_eq!(
        first["structuredContent"]["id"], second["structuredContent"]["id"],
        "a source transaction id answers its row past the window"
    );
    assert_eq!(transactions(&app).await.len(), 1);
}

#[laravel::test(app = boot)]
async fn a_never_tool_cannot_be_called(app: Application) {
    let everyday = account(&app, "Everyday").await;

    let refused = call(&app, "accounts.delete", json!({ "id": everyday })).await;

    assert_eq!(refused["isError"], true);
    app.assert_database_count("account", 1).await;
}
