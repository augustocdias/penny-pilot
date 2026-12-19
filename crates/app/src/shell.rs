//! The shell's state without gpui: which server it talks to, whether that server answers,
//! and which screen is showing. The window renders this; the tests drive it directly.

use penny_pilot_client::Client;
use penny_pilot_core::ports::SecretStore;

use crate::config::{ConnectionConfig, TOKEN_KEY};
use crate::screens::Screen;

/// Whether the configured server answered on boot (acceptance: the app connects).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Connection {
    /// Discovery answered; `auth_mode` is what the server expects (ADR-0009).
    Connected { auth_mode: String },
    /// The server or the keychain did not answer. The shell stays usable and shows why.
    Failed { message: String },
}

pub struct Shell {
    config: ConnectionConfig,
    connection: Connection,
    screen: Screen,
}

impl Shell {
    /// Read the bearer token from the keychain and ask the server what it expects of a
    /// client. A failure leaves the screens reachable with the message showing.
    pub fn boot(config: ConnectionConfig, secrets: &dyn SecretStore) -> Self {
        let connection = connect(&config, secrets);

        Self {
            config,
            connection,
            screen: Screen::default(),
        }
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    pub fn screen(&self) -> Screen {
        self.screen
    }

    pub fn server_url(&self) -> &str {
        &self.config.server_url
    }

    pub fn show(&mut self, screen: Screen) {
        self.screen = screen;
    }

    /// Try the configured server again, as the window's retry does.
    pub fn retry(&mut self, secrets: &dyn SecretStore) {
        self.connection = connect(&self.config, secrets);
    }
}

fn connect(config: &ConnectionConfig, secrets: &dyn SecretStore) -> Connection {
    let token = match secrets.get(TOKEN_KEY) {
        Ok(token) => token.map(|secret| secret.expose().to_owned()),
        Err(error) => {
            return Connection::Failed {
                message: error.to_string(),
            };
        }
    };

    let client = match Client::new(&config.server_url, token) {
        Ok(client) => client,
        Err(error) => {
            return Connection::Failed {
                message: error.to_string(),
            };
        }
    };

    match client.discovery() {
        Ok(discovery) => Connection::Connected {
            auth_mode: discovery.auth_mode,
        },
        Err(error) => Connection::Failed {
            message: error.to_string(),
        },
    }
}
