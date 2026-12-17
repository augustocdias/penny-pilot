//! The auth seam every API and MCP route passes through (ADR-0009). v1 runs auth mode
//! `none`, so a request reaches its handler with no identity. `single` and `multi`
//! replace this body with a session or bearer-token check; the routes do not change.

use laravel::http::{Next, Request, Response, middleware};

#[middleware]
pub async fn authenticate(request: Request, next: Next) -> Response {
    next.run(request).await
}
