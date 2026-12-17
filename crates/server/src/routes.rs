//! HTTP routes. `/health` is registered by the bootstrap and answers before any
//! middleware; the REST and MCP surfaces arrive with their own tickets.

use laravel::prelude::*;

pub fn api(_route: &mut Router) {}
