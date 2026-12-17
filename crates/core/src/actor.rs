//! Who made a change: the person at the desktop, or an agent acting for them.
//!
//! Every mutable entity stores this value in `created_by` and `updated_by`: `human`, or
//! `agent:<name>` (ADR-0009, spec #25).

use std::fmt;
use std::str::FromStr;

use crate::{Error, Result};

/// The attribution a mutable entity records in `created_by` and `updated_by` (ADR-0009).
///
/// The string form is the value and the field is private, so every value that exists is one
/// the database reads back.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Actor(String);

impl Actor {
    /// The person using the app.
    pub fn human() -> Self {
        Self("human".to_owned())
    }

    /// An agent, by the name it gave when it wrote. A name may be namespaced with colons.
    pub fn agent(name: &str) -> Result<Self> {
        if name.trim().is_empty() {
            return Err(Error::Invalid("an agent actor needs a name".to_owned()));
        }

        Ok(Self(format!("agent:{name}")))
    }
}

impl fmt::Display for Actor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for Actor {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        if value == "human" {
            return Ok(Self::human());
        }

        match value.strip_prefix("agent:") {
            Some(name) => Self::agent(name),
            None => Err(Error::Invalid(format!(
                "`{value}` is not an actor; write `human` or `agent:<name>`"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_human_actor_round_trips() {
        let actor: Actor = "human".parse().expect("a known actor");

        assert_eq!(actor, Actor::human());
        assert_eq!(actor.to_string(), "human");
    }

    #[test]
    fn an_agent_records_its_name() {
        let actor: Actor = "agent:hermes".parse().expect("a known actor");

        assert_eq!(actor, Actor::agent("hermes").expect("a name"));
        assert_eq!(actor.to_string(), "agent:hermes");
    }

    #[test]
    fn a_namespaced_agent_name_keeps_its_colons() {
        let actor = Actor::agent("hermes:v2").expect("a name");

        assert_eq!(actor.to_string(), "agent:hermes:v2");
        assert_eq!(
            actor.to_string().parse::<Actor>().expect("read back"),
            actor
        );
    }

    #[test]
    fn an_unnamed_agent_is_rejected() {
        for value in ["agent:", "agent: ", "robot", "Human", ""] {
            assert!(value.parse::<Actor>().is_err(), "`{value}` was accepted");
        }
    }
}
