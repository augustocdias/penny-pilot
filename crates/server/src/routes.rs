//! HTTP routes. `/health` is registered by the bootstrap and answers before any
//! middleware; the REST and MCP surfaces arrive with their own tickets.

use laravel::prelude::*;

use crate::categories;

pub fn api(route: &mut Router) {
    route.get("/categories", categories::index);
    route.get("/categories/{id}", categories::show);
    route.post("/categories", categories::store);
    route.patch("/categories/{id}", categories::update);
    route.delete("/categories/{id}", categories::destroy);
}
