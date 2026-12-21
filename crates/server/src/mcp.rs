//! The MCP surface (ADR-0004, ADR-0011): JSON-RPC 2.0 over `POST /api/mcp`, one tool per API
//! operation, each carrying the trust level [`core::agent`](penny_pilot_core::agent) classifies it
//! with. An `autonomous` tool runs at once; a `confirm` tool lands in the approval queue and runs
//! on the retry that names its approval id; a `never` tool is not in the list at all.
//!
//! A mutating write replays idempotently: a client `idempotency_key` answers what the first call
//! answered, a natural-key match on account, amount, merchant, type and `occurred_at` day against
//! a row written inside 24 hours returns the row the first call recorded, and a
//! `source_transaction_id` returns its row whatever the window.
//!
//! limit: the transport is hand-written JSON-RPC (one POST, one JSON body, no SSE stream) rather
//! than the `rmcp` SDK spec #25 first named, because no tool sends a server-initiated message, so
//! the SDK's stream and session would serve no client; a notification such as
//! `notifications/initialized` still gets an error answer and `initialize` returns no session id.
//! Revisit when a client needs streaming.

use chrono::{Duration, NaiveDate, Utc};
use laravel::container::Inject;
use laravel::prelude::*;
use penny_pilot_core::Violation;
use penny_pilot_core::agent::{self, Tool, Trust};
use penny_pilot_core::approvals::{self, Approval, ApprovalState};
use penny_pilot_core::budgets::Period;
use penny_pilot_core::transactions::SourceFields;
use penny_pilot_persistence::approvals::Approvals;
use penny_pilot_persistence::idempotency::Idempotency;
use penny_pilot_persistence::transactions::Transactions;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::accounts;
use crate::approvals::service as queue;
use crate::bootstrap::AppConfig;
use crate::budgets::{self, BudgetInput};
use crate::categories;
use crate::config;
use crate::error::{ApiError, read_currency};
use crate::insights;
use crate::merchants;
use crate::onboarding::{self, BackupInput};
use crate::transactions::{self, TransactionInput};
use crate::transfers::{self, FillInput, TransferInput};
use crate::webhooks;

/// Answers one JSON-RPC message. Every call, including a refused one, answers 200 with the
/// protocol's own envelope.
pub async fn handle(config: Inject<AppConfig>, request: Request) -> laravel::Result<Json<Value>> {
    let body: Value = request.parse()?;

    Ok(Json(answer(&config, body).await))
}

async fn answer(config: &AppConfig, body: Value) -> Value {
    let id = body.get("id").cloned().unwrap_or(Value::Null);

    let Some(method) = body.get("method").and_then(Value::as_str) else {
        return protocol_error(id, -32600, "A JSON-RPC request names a method.");
    };

    match method {
        "initialize" => answered(id, handshake()),
        "ping" => answered(id, json!({})),
        "tools/list" => answered(id, json!({ "tools": tools() })),
        "tools/call" => {
            let params = body.get("params").cloned().unwrap_or(Value::Null);
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return protocol_error(id, -32602, "A tool call names the tool it calls.");
            };
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            answered(id, call(config, name, arguments).await)
        }
        other => protocol_error(
            id,
            -32601,
            format!("`{other}` is not an MCP method this server answers."),
        ),
    }
}

/// What an MCP client reads first: the protocol version, the tools capability and who answers.
fn handshake() -> Value {
    json!({
        "protocolVersion": "2025-06-18",
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": { "name": "penny-pilot", "version": env!("CARGO_PKG_VERSION") },
    })
}

/// Every tool an agent may call: the `never` tools are absent (ADR-0011). The trust level rides
/// the standard annotations beside a custom one, so a plain MCP client still reads the safety
/// hints.
fn tools() -> Vec<Value> {
    agent::exposed()
        .map(|tool| {
            json!({
                "name": tool.name,
                "description": tool.description,
                "inputSchema": schema(tool.name),
                "annotations": {
                    "readOnlyHint": tool.read_only,
                    "penny_pilot/trust": tool.trust.as_str(),
                },
            })
        })
        .collect()
}

/// Calls one tool. The two control arguments — `idempotency_key` and `approval_id` — are read
/// here and never reach the operation.
async fn call(config: &AppConfig, name: &str, arguments: Value) -> Value {
    let Some(tool) = agent::find(name) else {
        return refused(format!("No tool is named `{name}`."));
    };

    if tool.trust == Trust::Never {
        return refused(format!(
            "`{name}` is classified `never`, so it is not offered to an agent."
        ));
    }

    let mut arguments = arguments.as_object().cloned().unwrap_or_default();
    let approval_id = arguments
        .remove("approval_id")
        .and_then(|value| value.as_i64());
    let client_key = arguments
        .remove("idempotency_key")
        .and_then(|value| value.as_str().map(str::to_owned));
    let arguments = Value::Object(arguments);

    if let Some(id) = approval_id
        && tool.trust == Trust::Confirm
    {
        return retry(config, tool, id).await;
    }

    if !tool.read_only
        && let Some(key) = client_key.as_deref()
    {
        match Idempotency.find(tool.name, key).await {
            Ok(Some(stored)) => return answered_value(queue::parse(&stored)),
            Ok(None) => {}
            Err(error) => return refused(error.to_string()),
        }
    }

    if tool.trust == Trust::Confirm {
        return propose(config, tool, client_key.as_deref(), arguments).await;
    }

    match execute(tool, arguments, config).await {
        Ok(value) => {
            if !tool.read_only
                && let Some(key) = client_key.as_deref()
                && let Err(error) = Idempotency
                    .save(tool.name, key, &value.to_string(), now())
                    .await
            {
                return refused(error.to_string());
            }

            answered_value(value)
        }
        Err(refusal) => refused(refusal.0),
    }
}

/// Stores a `confirm` operation in the approval queue and answers the id the agent retries with.
/// The same client key reuses the approval it already queued, so a duplicate request does not ask
/// the human twice; an approval somebody already released runs, and one whose window closed is
/// proposed again rather than leaving the key stuck behind a dead row. A denied key stays refused:
/// asking again needs a fresh key, which lands as a proposal of its own.
async fn propose(
    config: &AppConfig,
    tool: &Tool,
    client_key: Option<&str>,
    arguments: Value,
) -> Value {
    let entity_id = arguments.get("id").and_then(Value::as_i64);
    let created_at = now();
    let expires_at = approvals::expires_at(created_at);

    if let Some(key) = client_key {
        let queued = match Approvals.find_by_key(tool.name, key).await {
            Ok(queued) => queued,
            Err(error) => return refused(error.to_string()),
        };

        if let Some(approval) = queued {
            return match approval.state(created_at) {
                ApprovalState::Approved => retry(config, tool, approval.id).await,
                ApprovalState::Pending => waiting(&approval, created_at),
                ApprovalState::Denied => refused(format!(
                    "Approval {} was denied, so `{}` did not run. Call it again with a new \
                     idempotency key to propose it as its own approval.",
                    approval.id, tool.name
                )),
                ApprovalState::Expired => match Approvals
                    .reopen(approval.id, entity_id, &arguments.to_string(), created_at)
                    .await
                {
                    Ok(true) => needs_approval(approval.id, expires_at),
                    // Another request moved the row on: a decision landed, or a concurrent retry
                    // reopened it first. Answer what the row says now rather than overwriting it.
                    Ok(false) => retry(config, tool, approval.id).await,
                    Err(error) => refused(error.to_string()),
                },
            };
        }
    }

    match Approvals
        .insert(
            tool.name,
            entity_id,
            &arguments.to_string(),
            client_key,
            created_at,
            expires_at,
        )
        .await
    {
        Ok(id) => needs_approval(id, expires_at),
        Err(error) => refused(error.to_string()),
    }
}

/// Runs an approved operation from the parameters it was proposed with, so a retry cannot swap in
/// different ones. What the run answered is stored on the approval, so a second retry reads it.
///
/// limit: two retries that arrive at once both find no result and both run, as no claim is taken;
/// revisit if an MCP client retries in parallel rather than after a timeout.
async fn retry(config: &AppConfig, tool: &Tool, id: i64) -> Value {
    let approval = match Approvals.find(id).await {
        Ok(Some(approval)) => approval,
        Ok(None) => return refused(format!("No approval has id {id}.")),
        Err(error) => return refused(error.to_string()),
    };

    if approval.operation != tool.name {
        return refused(format!(
            "Approval {id} is for `{}`, not `{}`.",
            approval.operation, tool.name
        ));
    }

    if let Some(result) = approval.result.as_deref() {
        return answered_value(queue::parse(result));
    }

    match approval.state(now()) {
        ApprovalState::Pending => needs_approval(id, approval.expires_at),
        ApprovalState::Denied => refused(format!(
            "Approval {id} was denied, so `{}` did not run.",
            tool.name
        )),
        ApprovalState::Expired => refused(format!(
            "Approval {id} expired before anybody decided it; call `{}` again to propose it.",
            tool.name
        )),
        ApprovalState::Approved => {
            match execute(tool, queue::parse(&approval.parameters), config).await {
                Ok(value) => {
                    if let Err(error) = Approvals.save_result(id, &value.to_string()).await {
                        return refused(error.to_string());
                    }

                    answered_value(value)
                }
                Err(refusal) => refused(refusal.0),
            }
        }
    }
}

/// What an approval waiting for a human answers, or what it answered once it ran.
fn waiting(approval: &Approval, now: i64) -> Value {
    match approval.result.as_deref() {
        Some(result) => answered_value(queue::parse(result)),
        None => match approval.state(now) {
            ApprovalState::Pending => needs_approval(approval.id, approval.expires_at),
            ApprovalState::Denied => refused(format!("Approval {} was denied.", approval.id)),
            ApprovalState::Expired => refused(format!(
                "Approval {} expired before anybody decided it.",
                approval.id
            )),
            ApprovalState::Approved => needs_approval(approval.id, approval.expires_at),
        },
    }
}

fn needs_approval(id: i64, expires_at: i64) -> Value {
    let payload = json!({
        "status": "needs_approval",
        "approval_id": id,
        "expires_at": expires_at,
    });

    json!({
        "content": [{
            "type": "text",
            "text": format!(
                "Needs approval: operation {id} waits in the app's approval queue until {expires_at} \
                 (Unix seconds). Call the same tool again with `approval_id` {id} once it is approved."
            ),
        }],
        "structuredContent": payload,
        "isError": false,
    })
}

/// Why a tool call did not run. MCP has no HTTP status, so the message is what the agent reads.
struct Refused(String);

impl From<ApiError> for Refused {
    fn from(error: ApiError) -> Self {
        Self(match error {
            ApiError::Invalid(input) => input.to_string(),
            ApiError::Missing => "No live row has this id.".to_owned(),
            ApiError::Database(error) => error.to_string(),
            ApiError::Model(error) => error.to_string(),
        })
    }
}

impl From<laravel::Error> for Refused {
    fn from(error: laravel::Error) -> Self {
        Self(error.to_string())
    }
}

impl From<serde_json::Error> for Refused {
    fn from(error: serde_json::Error) -> Self {
        Self(format!("The arguments do not fit this tool: {error}"))
    }
}

impl Refused {
    fn argument(field: &str, message: impl Into<String>) -> Self {
        Self(format!("`{field}`: {}", message.into()))
    }
}

/// One tool call, dispatched to the use-case the REST handler calls too (ADR-0013).
async fn execute(tool: &Tool, arguments: Value, config: &AppConfig) -> Result<Value, Refused> {
    match tool.name {
        "accounts.list" => value(accounts::service::list().await?),
        "accounts.show" => value(accounts::service::find(id(&arguments, "id")?).await?),
        "accounts.create" => {
            let input: accounts::AccountInput = decode(&arguments)?;
            value(accounts::service::create(input.into_new()?).await?)
        }
        "accounts.update" => {
            let id = id(&arguments, "id")?;
            let input: accounts::AccountInput = decode(&arguments)?;
            value(accounts::service::replace(id, input.into_new()?).await?)
        }
        "categories.list" => value(categories::service::list().await?),
        "categories.show" => {
            let found = categories::service::find(id(&arguments, "id")?)
                .await?
                .ok_or(ApiError::Missing)?;
            value(found)
        }
        "categories.create" => {
            let input: categories::NewCategory = decode(&arguments)?;
            value(categories::service::create(&input.name, input.parent_id).await?)
        }
        "categories.update" => {
            let id = id(&arguments, "id")?;
            let input: categories::EditCategory = decode(&arguments)?;
            let name = match input.name.present() {
                Some(Some(name)) => Some(name.as_str()),
                Some(None) => return Err(Refused::argument("name", "a category needs a name.")),
                None => None,
            };

            value(categories::service::update(id, name, input.parent_id.present().copied()).await?)
        }
        "categories.delete" => value(categories::service::delete(id(&arguments, "id")?).await?),
        "merchants.list" => value(merchants::service::list().await?),
        "merchants.show" => value(merchants::service::find(id(&arguments, "id")?).await?),
        "merchants.create" => {
            let input: merchants::NewMerchant = decode(&arguments)?;
            value(merchants::service::create(&input.name).await?)
        }
        "merchants.resolve" => {
            let input: merchants::ResolveInput = decode(&arguments)?;
            value(merchants::service::resolve(&input.text).await?)
        }
        "merchants.patterns.list" => {
            value(merchants::service::patterns(id(&arguments, "id")?).await?)
        }
        "merchants.patterns.create" => {
            let id = id(&arguments, "id")?;
            let input: merchants::PatternInput = decode(&arguments)?;
            value(merchants::service::add_pattern(id, &input.pattern).await?)
        }
        "merchants.patterns.update" => {
            let merchant = id(&arguments, "id")?;
            let pattern = id(&arguments, "pattern_id")?;
            let input: merchants::PatternInput = decode(&arguments)?;
            value(merchants::service::edit_pattern(merchant, pattern, &input.pattern).await?)
        }
        "merchants.rule.show" => value(merchants::service::rule(id(&arguments, "id")?).await?),
        "merchants.rule.save" => {
            let id = id(&arguments, "id")?;
            let input: merchants::RuleInput = decode(&arguments)?;
            value(merchants::service::save_rule(id, input.category_id).await?)
        }
        "transactions.list" => value(transactions::service::list().await?),
        "transactions.show" => value(transactions::service::find(id(&arguments, "id")?).await?),
        "transactions.create" => record(&arguments).await,
        "transactions.update" => {
            let id = id(&arguments, "id")?;
            let input: TransactionInput = decode(&arguments)?;
            value(transactions::service::replace(id, input.into_new()?).await?)
        }
        "transfers.list" => value(transfers::service::list().await?),
        "transfers.show" => value(transfers::service::find(id(&arguments, "id")?).await?),
        "transfers.create" => {
            let input: TransferInput = decode(&arguments)?;
            value(transfers::service::create(input.into_new()?).await?)
        }
        "transfers.fill" => {
            let id = id(&arguments, "id")?;
            let input: FillInput = decode(&arguments)?;
            value(transfers::service::fill(id, input.transaction_id).await?)
        }
        "budgets.view" => {
            let period = Period::parse(text(&arguments, "period")?).map_err(invalid)?;
            let currency = read_currency(text(&arguments, "currency")?)?;
            value(budgets::service::view(period, currency).await?)
        }
        "budgets.set" => {
            let input: BudgetInput = decode(&arguments)?;
            value(budgets::service::save(input.into_new()?).await?)
        }
        "budgets.remove" => {
            let period = Period::parse(text(&arguments, "period")?).map_err(invalid)?;
            value(budgets::service::remove(period, id(&arguments, "category_id")?).await?)
        }
        "config.show" => value(config::service::get().await?),
        "config.update" => {
            let input: config::RuntimeConfigInput = decode(&arguments)?;
            value(config::service::replace(input.into_config()?).await?)
        }
        "webhooks.list" => value(webhooks::service::list().await?),
        "webhooks.create" => {
            let input: webhooks::WebhookInput = decode(&arguments)?;
            value(webhooks::service::create(input.into_new()?).await?)
        }
        "webhooks.delete" => value(webhooks::service::delete(id(&arguments, "id")?).await?),
        "insights.weekly" => {
            let currency = read_currency(text(&arguments, "currency")?)?;
            let as_of = match arguments.get("as_of").and_then(Value::as_str) {
                Some(day) => Some(
                    NaiveDate::parse_from_str(day, "%Y-%m-%d")
                        .map_err(|_| Refused::argument("as_of", "the day is `YYYY-MM-DD`."))?,
                ),
                None => None,
            };
            let rollover = arguments
                .get("rollover")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            value(insights::service::weekly(currency, as_of, rollover).await?)
        }
        "onboarding.show" => value(onboarding::first_run(config).await?),
        "onboarding.backup" => {
            let input: BackupInput = decode(&arguments)?;
            value(onboarding::save_backup_location(config, input).await?)
        }
        other => Err(Refused(format!("`{other}` has no dispatch."))),
    }
}

/// Records a transaction, replaying one already recorded instead of writing a second: a source
/// transaction id returns its row whatever the window, and a natural-key match returns the row
/// with the same account, amount, merchant, type and `occurred_at` day, written inside 24 hours
/// (ADR-0011).
async fn record(arguments: &Value) -> Result<Value, Refused> {
    let input: TransactionInput = decode(arguments)?;
    let transaction = input.into_new()?;

    if let Some(source_id) = transaction
        .source
        .as_ref()
        .and_then(|source: &SourceFields| source.source_transaction_id.as_deref())
        && let Some(recorded) = Transactions.find_by_source(source_id).await?
    {
        return value(recorded);
    }

    let since = (Utc::now() - Duration::seconds(agent::REPLAY_WINDOW_SECONDS))
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    if let Some(recorded) = Transactions.replay_match(&transaction, &since).await? {
        return value(recorded);
    }

    value(transactions::service::create(transaction).await?)
}

fn decode<T: DeserializeOwned>(arguments: &Value) -> Result<T, Refused> {
    Ok(serde_json::from_value(arguments.clone())?)
}

fn value<T: Serialize>(answered: T) -> Result<Value, Refused> {
    Ok(serde_json::to_value(answered)?)
}

fn id(arguments: &Value, field: &str) -> Result<i64, Refused> {
    arguments
        .get(field)
        .and_then(Value::as_i64)
        .ok_or_else(|| Refused::argument(field, "it is required and is an integer."))
}

fn text<'a>(arguments: &'a Value, field: &str) -> Result<&'a str, Refused> {
    arguments
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| Refused::argument(field, "it is required and is a string."))
}

fn invalid(violation: Violation) -> Refused {
    Refused::argument(violation.field, violation.message)
}

fn now() -> i64 {
    Utc::now().timestamp()
}

fn answered(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn protocol_error(id: Value, code: i32, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message.into() },
    })
}

/// A tool's answer: the JSON as text for every client, and as structured content when it is an
/// object, as the protocol requires.
fn answered_value(value: Value) -> Value {
    let text = value.to_string();
    let mut result = json!({
        "content": [{ "type": "text", "text": text }],
        "isError": false,
    });

    if value.is_object() {
        result["structuredContent"] = value;
    }

    result
}

fn refused(message: impl Into<String>) -> Value {
    json!({
        "content": [{ "type": "text", "text": message.into() }],
        "isError": true,
    })
}

/// The arguments one tool takes. Every mutating tool also accepts the two control arguments the
/// surface reads itself.
fn schema(name: &str) -> Value {
    let object = |properties: Value, required: &[&str]| json!({ "type": "object", "properties": properties, "required": required });
    // Every mutating call accepts a client key; only a `confirm` call accepts an approval id.
    let write = |properties: Value, required: &[&str], trust: Trust| {
        let Value::Object(mut properties) = properties else {
            unreachable!("a schema's properties are an object");
        };
        properties.insert(
            "idempotency_key".to_owned(),
            json!({
                "type": "string",
                "description": "A client key; a repeated call with the same key answers the first result.",
            }),
        );
        if trust == Trust::Confirm {
            properties.insert(
                "approval_id".to_owned(),
                json!({
                    "type": "integer",
                    "description": "The approval id to retry with once a human approved this operation.",
                }),
            );
        }

        object(Value::Object(properties), required)
    };

    match name {
        "accounts.create" => write(
            account_fields(),
            &["name", "type", "currency"],
            Trust::Autonomous,
        ),
        "accounts.update" => write(
            with_id(account_fields()),
            &["id", "name", "type", "currency"],
            Trust::Confirm,
        ),
        "accounts.show"
        | "categories.show"
        | "merchants.show"
        | "merchants.patterns.list"
        | "merchants.rule.show"
        | "transactions.show"
        | "transfers.show" => object(json!({ "id": { "type": "integer" } }), &["id"]),
        "categories.delete" | "webhooks.delete" => write(
            json!({ "id": { "type": "integer" } }),
            &["id"],
            Trust::Confirm,
        ),
        "categories.create" => write(
            json!({
                "name": { "type": "string" },
                "parent_id": { "type": "integer" },
            }),
            &["name"],
            Trust::Autonomous,
        ),
        "categories.update" => write(
            json!({
                "id": { "type": "integer" },
                "name": { "type": "string" },
                "parent_id": { "type": ["integer", "null"] },
            }),
            &["id"],
            Trust::Autonomous,
        ),
        "merchants.create" => write(
            json!({ "name": { "type": "string" } }),
            &["name"],
            Trust::Autonomous,
        ),
        "merchants.resolve" => object(json!({ "text": { "type": "string" } }), &["text"]),
        "merchants.patterns.create" => write(
            json!({
                "id": { "type": "integer" },
                "pattern": { "type": "string" },
            }),
            &["id", "pattern"],
            Trust::Autonomous,
        ),
        "merchants.patterns.update" => write(
            json!({
                "id": { "type": "integer" },
                "pattern_id": { "type": "integer" },
                "pattern": { "type": "string" },
            }),
            &["id", "pattern_id", "pattern"],
            Trust::Autonomous,
        ),
        "merchants.rule.save" => write(
            json!({
                "id": { "type": "integer" },
                "category_id": { "type": "integer" },
            }),
            &["id", "category_id"],
            Trust::Autonomous,
        ),
        "transactions.create" => write(
            transaction_fields(),
            &["type", "amount_minor", "occurred_at", "account_id"],
            Trust::Autonomous,
        ),
        "transactions.update" => write(
            with_id(transaction_fields()),
            &["id", "type", "amount_minor", "occurred_at", "account_id"],
            Trust::Autonomous,
        ),
        "transfers.create" => write(
            json!({
                "occurred_at": { "type": "string" },
                "source_account_id": { "type": "integer" },
                "dest_account_id": { "type": "integer" },
                "source_amount_minor": { "type": "integer" },
                "dest_amount_minor": { "type": "integer" },
                "rate": { "type": "string" },
                "fee_minor": { "type": "integer" },
                "pending": { "type": "string" },
            }),
            &[
                "occurred_at",
                "source_account_id",
                "dest_account_id",
                "source_amount_minor",
            ],
            Trust::Confirm,
        ),
        "transfers.fill" => write(
            json!({
                "id": { "type": "integer" },
                "transaction_id": { "type": "integer" },
            }),
            &["id"],
            Trust::Confirm,
        ),
        "budgets.view" => object(
            json!({
                "period": { "type": "string" },
                "currency": { "type": "string" },
            }),
            &["period", "currency"],
        ),
        "budgets.set" => write(
            json!({
                "category_id": { "type": "integer" },
                "period": { "type": "string" },
                "amount_minor": { "type": "integer" },
                "currency": { "type": "string" },
            }),
            &["category_id", "period", "amount_minor", "currency"],
            Trust::Confirm,
        ),
        "budgets.remove" => write(
            json!({
                "category_id": { "type": "integer" },
                "period": { "type": "string" },
            }),
            &["category_id", "period"],
            Trust::Confirm,
        ),
        "config.update" => write(
            json!({
                "budget_rollover": { "type": "boolean" },
                "unusual_spend_multiplier": { "type": "number" },
                "unusual_spend_threshold_minor": { "type": "integer" },
            }),
            &["budget_rollover", "unusual_spend_multiplier"],
            Trust::Confirm,
        ),
        "webhooks.create" => write(
            json!({ "url": { "type": "string" } }),
            &["url"],
            Trust::Confirm,
        ),
        "insights.weekly" => object(
            json!({
                "currency": { "type": "string" },
                "as_of": { "type": "string" },
                "rollover": { "type": "boolean" },
            }),
            &["currency"],
        ),
        "onboarding.backup" => write(
            json!({ "backup_dir": { "type": "string" } }),
            &["backup_dir"],
            Trust::Confirm,
        ),
        _ => object(json!({}), &[]),
    }
}

fn account_fields() -> Value {
    json!({
        "name": { "type": "string" },
        "type": { "type": "string" },
        "currency": { "type": "string" },
        "statement_closing_day": { "type": "integer" },
        "statement_due_day": { "type": "integer" },
    })
}

fn transaction_fields() -> Value {
    json!({
        "type": { "type": "string" },
        "amount_minor": { "type": "integer" },
        "occurred_at": { "type": "string" },
        "account_id": { "type": "integer" },
        "category_id": { "type": "integer" },
        "note": { "type": "string" },
        "merchant_id": { "type": "integer" },
        "splits": { "type": "array", "items": { "type": "object" } },
        "source": { "type": "object" },
    })
}

fn with_id(mut fields: Value) -> Value {
    if let Value::Object(map) = &mut fields {
        map.insert("id".to_owned(), json!({ "type": "integer" }));
    }

    fields
}

#[cfg(test)]
mod tests {
    use super::*;

    const NO_ARGUMENTS: &[&str] = &[
        "accounts.list",
        "categories.list",
        "merchants.list",
        "transactions.list",
        "transfers.list",
        "config.show",
        "webhooks.list",
        "onboarding.show",
    ];

    #[test]
    fn every_tool_has_a_schema_of_its_own() {
        for tool in agent::exposed() {
            let schema = schema(tool.name);
            assert_eq!(schema["type"], "object", "{} is an object", tool.name);

            let properties = schema["properties"]
                .as_object()
                .unwrap_or_else(|| panic!("{} has properties", tool.name));
            if NO_ARGUMENTS.contains(&tool.name) {
                assert!(properties.is_empty(), "{} takes no arguments", tool.name);
            } else {
                assert!(
                    !properties.is_empty(),
                    "{} names the arguments it takes",
                    tool.name
                );
            }
        }
    }

    #[test]
    fn a_mutating_tool_accepts_a_client_key_and_a_confirm_tool_an_approval_id() {
        for tool in agent::exposed() {
            let schema = schema(tool.name);
            let key = &schema["properties"]["idempotency_key"];

            if tool.read_only {
                assert!(
                    key.is_null(),
                    "{} is read-only, so it takes no key",
                    tool.name
                );
                continue;
            }

            assert!(
                key.is_object(),
                "{} mutates, so its schema declares the client key it honours",
                tool.name
            );
            assert_eq!(
                schema["properties"]["approval_id"].is_object(),
                tool.trust == Trust::Confirm,
                "{} advertises an approval id exactly when it is `confirm`",
                tool.name
            );
        }
    }
}
