//! Typed HTTP and SSE client for the Penny Pilot API (reqwest + reqwest-eventsource,
//! ADR-0013).
//!
//! The desktop shell is the only consumer and arrives with its own ticket. The crate
//! exists now so the dependency direction is fixed: `client` depends on `api`, never on
//! `server`.
