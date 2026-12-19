//! The desktop shell's binary: connect to the configured server, then run the window.

use std::process::ExitCode;

use penny_pilot_adapters::keyring_store::KeyringStore;
use penny_pilot_app::{ConnectionConfig, Shell, ui};

fn main() -> ExitCode {
    let secrets = KeyringStore::new();
    let shell = Shell::boot(ConnectionConfig::from_env(), secrets.as_ref());

    ui::run(shell);

    ExitCode::SUCCESS
}
