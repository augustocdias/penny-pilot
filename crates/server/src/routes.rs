//! HTTP routes. `/health` is registered by the bootstrap and answers before any middleware;
//! every other route, including the MCP surface, is registered here.

use laravel::prelude::*;
use penny_pilot_api::Discovery;

use crate::accounts;
use crate::alerts;
use crate::approvals;
use crate::ask;
use crate::auth;
use crate::bootstrap::AppConfig;
use crate::budgets;
use crate::categories;
use crate::config;
use crate::insights;
use crate::mcp;
use crate::merchants;
use crate::onboarding;
use crate::scheduled;
use crate::transactions;
use crate::transfers;
use crate::webhooks;

pub fn api(route: &mut Router) {
    route.get("/accounts", accounts::index);
    route.get("/accounts/{id}", accounts::show);
    route.post("/accounts", accounts::store);
    route.put("/accounts/{id}", accounts::update);
    route.delete("/accounts/{id}", accounts::destroy);

    route.get("/categories", categories::index);
    route.get("/categories/{id}", categories::show);
    route.post("/categories", categories::store);
    route.patch("/categories/{id}", categories::update);
    route.delete("/categories/{id}", categories::destroy);

    route.get("/merchants", merchants::index);
    route.post("/merchants", merchants::store);
    route.post("/merchants/resolve", merchants::resolve);
    route.get("/merchants/{id}", merchants::show);
    route.get("/merchants/{id}/patterns", merchants::patterns);
    route.post("/merchants/{id}/patterns", merchants::store_pattern);
    route.patch(
        "/merchants/{id}/patterns/{pattern_id}",
        merchants::update_pattern,
    );
    route.get("/merchants/{id}/rule", merchants::rule);
    route.put("/merchants/{id}/rule", merchants::save_rule);

    route.get("/transactions", transactions::index);
    route.get("/transactions/{id}", transactions::show);
    route.post("/transactions", transactions::store);
    route.put("/transactions/{id}", transactions::update);

    route.get("/review-queue", transactions::review_queue);

    route.get("/insights/weekly", insights::weekly);

    route.get("/scheduled-transactions", scheduled::index);
    route.get("/scheduled-transactions/upcoming", scheduled::upcoming);
    route.get("/scheduled-transactions/{id}", scheduled::show);
    route.post("/scheduled-transactions", scheduled::store);
    route.put("/scheduled-transactions/{id}", scheduled::update);
    route.delete("/scheduled-transactions/{id}", scheduled::destroy);

    route.get("/budgets", budgets::index);
    route.put("/budgets", budgets::store);
    route.delete("/budgets", budgets::destroy);

    route.get("/onboarding", onboarding::show);
    route.post("/onboarding/provider", onboarding::provider);
    route.post("/onboarding/backup", onboarding::backup);

    route.get("/transfers", transfers::index);
    route.get("/transfers/{id}", transfers::show);
    route.post("/transfers", transfers::store);
    route.post("/transfers/{id}/fill", transfers::fill);

    route.get("/config", config::show);
    route.put("/config", config::update);

    route.get("/webhooks", webhooks::index);
    route.post("/webhooks", webhooks::store);
    route.delete("/webhooks/{id}", webhooks::destroy);

    route.get("/alerts", alerts::index);
    route.patch("/alerts/{id}", alerts::update);

    // The agent surface (ADR-0004, ADR-0011): one tool per API operation, and the queue a
    // `confirm` operation waits in until a human decides it.
    route.post("/mcp", mcp::handle);
    route.get("/approvals", approvals::index);
    route.post("/approvals/{id}/approve", approvals::approve);
    route.post("/approvals/{id}/deny", approvals::deny);

    route.post("/ask", ask::store);

    // The auth seam guards the whole `api` group; discovery is exempt because a client reads
    // the mode before it holds any credential (ADR-0009).
    route
        .get("/discovery", discovery)
        .without_middleware::<auth::authenticate>();
}

/// What a client reads before it calls anything else: which auth mode to expect.
async fn discovery(config: Inject<AppConfig>) -> Json<Discovery> {
    Json(Discovery {
        auth_mode: config.app.auth_mode.as_str().to_owned(),
    })
}
