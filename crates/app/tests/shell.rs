//! The desktop shell against a running server (ADR-0014): the whole application boots
//! in-process on a temp SQLite file with a fake model, and the client makes real HTTP calls
//! to it. The window's navigation is driven through gpui's own test harness (spec #25).

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Modifiers, TestAppContext, VisualTestContext};
use penny_pilot_adapters::model::Models;
use penny_pilot_app::config::TOKEN_KEY;
use penny_pilot_app::ui::ShellView;
use penny_pilot_app::{Connection, ConnectionConfig, Screen, Shell};
use penny_pilot_core::Secret;
use penny_pilot_core::ports::SecretStore;
use penny_pilot_server::bootstrap::{AppConfig, configure_with};
use penny_pilot_test_support::{FakeModel, FakeSecretStore};

/// A server with no keychain entry: v1 runs auth mode `none` (ADR-0009).
fn secrets() -> Arc<FakeSecretStore> {
    Arc::new(FakeSecretStore::default())
}

/// A keychain that cannot answer, as on Linux without a Secret Service daemon.
struct LockedKeychain;

impl SecretStore for LockedKeychain {
    fn get(&self, _key: &str) -> penny_pilot_core::Result<Option<Secret>> {
        Err(penny_pilot_core::Error::Backend(
            "Could not connect to D-Bus session bus".to_owned(),
        ))
    }

    fn set(&self, _key: &str, _secret: &Secret) -> penny_pilot_core::Result<()> {
        Err(penny_pilot_core::Error::Backend(
            "Could not connect to D-Bus session bus".to_owned(),
        ))
    }
}

fn offline_shell() -> Shell {
    Shell::boot(
        ConnectionConfig::resolve(Some("http://127.0.0.1:9".to_owned())),
        secrets().as_ref(),
    )
}

/// The application, booted the way the binary boots it, listening on an ephemeral port.
fn running_server() -> String {
    let dir = tempfile::tempdir().expect("a temp dir").keep();
    let database = dir.join("penny-pilot.sqlite");
    let config_path = dir.join("config.toml");
    std::fs::write(
        &config_path,
        format!("[app]\ndatabase_path = \"{}\"\n", database.display()),
    )
    .expect("the config file");
    let config = AppConfig::load(Some(&config_path)).expect("the configuration loads");
    let models = Models::with_classifier(FakeModel::new("Groceries", 0.9));
    let (ready, listening) = mpsc::channel();

    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        runtime.block_on(async move {
            let app = configure_with(config, models, secrets(), &dir)
                .expect("the application builds")
                .for_testing(&dir)
                .create();
            app.boot().await.expect("the application boots");

            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("a free port");
            ready
                .send(listener.local_addr().expect("a local address"))
                .expect("the test is listening");
            laravel::axum::serve(listener, app.into_router())
                .await
                .expect("the server serves");
        });
    });

    format!(
        "http://{}",
        listening.recv().expect("the server is listening")
    )
}

/// A one-shot HTTP server: it records the request head and answers `status` with `body`.
fn stub_server(status: u16, body: &'static str) -> (String, Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let address = listener.local_addr().expect("a local address");
    let (recorded, requests) = mpsc::channel();

    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("one request");
        let mut reader = BufReader::new(stream.try_clone().expect("a second handle"));
        let mut head = String::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).expect("the request head");
            head.push_str(&line);
            if line == "\r\n" || line.is_empty() {
                break;
            }
        }

        let response = format!(
            "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(response.as_bytes()).expect("the response");
        recorded.send(head).expect("the test is waiting");
    });

    (format!("http://{address}"), requests)
}

fn header(head: &str, name: &str) -> Option<String> {
    head.lines()
        .find(|line| line.to_ascii_lowercase().starts_with(&format!("{name}:")))
        .map(|line| line[name.len() + 1..].trim().to_owned())
}

/// A server that accepts the connection and never answers, then holds it open.
fn silent_server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let address = listener.local_addr().expect("a local address");

    std::thread::spawn(move || {
        let (stream, _) = listener.accept().expect("one request");
        std::thread::park();
        drop(stream);
    });

    format!("http://{address}")
}

#[test]
fn a_server_that_never_answers_reports_a_timeout_instead_of_freezing_the_launch() {
    let url = silent_server();
    let started = Instant::now();
    let shell = Shell::boot(
        ConnectionConfig::resolve(Some(url.clone())),
        secrets().as_ref(),
    );
    let elapsed = started.elapsed();

    let Connection::Failed { message } = shell.connection() else {
        panic!("a silent server cannot be connected to");
    };
    assert!(message.contains(&url), "{message}");
    assert!(message.contains("timed out"), "{message}");
    assert!(
        elapsed < Duration::from_secs(10),
        "boot waited {elapsed:?} for a server that never answers"
    );
}

#[test]
fn a_keychain_error_connects_without_a_token_and_keeps_the_warning() {
    let url = running_server();
    let shell = Shell::boot(ConnectionConfig::resolve(Some(url)), &LockedKeychain);

    let Connection::Connected { auth_mode, warning } = shell.connection() else {
        panic!("a healthy server connects even when the keychain does not answer");
    };
    assert_eq!(auth_mode, "none");
    let warning = warning
        .as_deref()
        .expect("the keychain failure is carried as a warning");
    assert!(warning.contains("D-Bus"), "{warning}");
}

#[test]
fn a_token_stored_with_a_trailing_newline_is_trimmed() {
    let (url, requests) = stub_server(200, r#"{"auth_mode":"none"}"#);
    let secrets = FakeSecretStore::with(TOKEN_KEY, "sk-desktop\n");
    let shell = Shell::boot(ConnectionConfig::resolve(Some(url)), secrets.as_ref());

    assert_eq!(
        shell.connection(),
        &Connection::Connected {
            auth_mode: "none".to_owned(),
            warning: None,
        }
    );
    assert_eq!(
        header(&requests.recv().expect("the request"), "authorization").as_deref(),
        Some("Bearer sk-desktop")
    );
}

#[test]
fn a_token_that_cannot_be_a_header_names_the_problem() {
    let secrets = FakeSecretStore::with(TOKEN_KEY, "töken-42");
    // Port 9 refuses connections, so a request would fail with a transport error, not this.
    let shell = Shell::boot(
        ConnectionConfig::resolve(Some("http://127.0.0.1:9".to_owned())),
        secrets.as_ref(),
    );

    assert_eq!(
        shell.connection(),
        &Connection::Failed {
            message: "the stored token is not a valid HTTP header value".to_owned()
        }
    );
}

#[test]
fn the_shell_connects_to_the_running_server() {
    let url = running_server();
    let shell = Shell::boot(ConnectionConfig::resolve(Some(url)), secrets().as_ref());

    assert_eq!(
        shell.connection(),
        &Connection::Connected {
            auth_mode: "none".to_owned(),
            warning: None,
        }
    );
}

#[test]
fn the_bearer_token_comes_from_the_keychain() {
    let (url, requests) = stub_server(200, r#"{"auth_mode":"none"}"#);
    let secrets = FakeSecretStore::with(TOKEN_KEY, "sk-desktop");
    let shell = Shell::boot(ConnectionConfig::resolve(Some(url)), secrets.as_ref());

    assert_eq!(
        shell.connection(),
        &Connection::Connected {
            auth_mode: "none".to_owned(),
            warning: None,
        }
    );
    assert_eq!(
        header(&requests.recv().expect("the request"), "authorization").as_deref(),
        Some("Bearer sk-desktop")
    );
}

#[test]
fn a_server_that_answers_an_error_keeps_the_screens_and_shows_why() {
    let (url, _requests) = stub_server(503, "");
    let mut shell = Shell::boot(ConnectionConfig::resolve(Some(url)), secrets().as_ref());

    assert_eq!(
        shell.connection(),
        &Connection::Failed {
            message: "the server answered 503".to_owned()
        }
    );

    shell.show(Screen::Settings);
    assert_eq!(shell.screen(), Screen::Settings);
}

#[test]
fn an_unreachable_server_reports_the_failure() {
    let shell = offline_shell();

    let Connection::Failed { message } = shell.connection() else {
        panic!("port 9 does not answer");
    };
    assert!(message.contains("http://127.0.0.1:9"), "{message}");
}

#[test]
fn a_configured_server_url_wins_over_the_local_default() {
    assert_eq!(
        ConnectionConfig::resolve(Some("http://192.0.2.10:8787".to_owned())).server_url,
        "http://192.0.2.10:8787"
    );
    assert_eq!(
        ConnectionConfig::resolve(None).server_url,
        "http://127.0.0.1:8787"
    );
}

#[test]
fn the_nav_reaches_every_screen() {
    let mut shell = offline_shell();

    let titles: Vec<&str> = Screen::ALL.iter().map(|screen| screen.title()).collect();
    assert_eq!(
        titles,
        [
            "Accounts",
            "Transactions",
            "Categories",
            "Budgets",
            "Scheduled",
            "Insights",
            "Alerts",
            "Approvals",
            "Settings",
        ]
    );

    for screen in Screen::ALL {
        shell.show(screen);
        assert_eq!(shell.screen(), screen);
    }
}

#[gpui::test]
async fn clicking_a_nav_item_shows_that_screen(cx: &mut TestAppContext) {
    let shell = offline_shell();
    let window = cx
        .update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|_| ShellView::new(shell))
            })
        })
        .await
        .expect("the window opens");
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    let view = window.root(&mut cx).expect("the shell is the root view");

    // gpui looks debug selectors up by `&'static str`, so the table is written out rather
    // than derived from `Screen::key`.
    let nav = [
        ("nav-accounts", Screen::Accounts),
        ("nav-transactions", Screen::Transactions),
        ("nav-categories", Screen::Categories),
        ("nav-budgets", Screen::Budgets),
        ("nav-scheduled", Screen::Scheduled),
        ("nav-insights", Screen::Insights),
        ("nav-alerts", Screen::Alerts),
        ("nav-approvals", Screen::Approvals),
        ("nav-settings", Screen::Settings),
    ];

    for (selector, screen) in nav {
        let bounds = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("the {selector} item draws"));
        cx.simulate_click(bounds.center(), Modifiers::none());
        assert_eq!(view.read_with(&cx, |view, _| view.shell().screen()), screen);
    }
}

#[test]
fn a_url_without_a_scheme_is_reported_as_typed() {
    let shell = Shell::boot(
        ConnectionConfig::resolve(Some("localhost:8787".to_owned())),
        secrets().as_ref(),
    );

    assert_eq!(
        shell.connection(),
        &Connection::Failed {
            message: "`localhost:8787` is not a server URL".to_owned()
        }
    );
}

#[test]
fn an_answer_that_is_not_a_discovery_payload_names_the_server() {
    let (url, _requests) = stub_server(200, "<html>not penny pilot</html>");
    let shell = Shell::boot(
        ConnectionConfig::resolve(Some(url.clone())),
        secrets().as_ref(),
    );

    let Connection::Failed { message } = shell.connection() else {
        panic!("a page that is not a discovery answer cannot be connected to");
    };
    assert!(message.contains(&url), "{message}");
    assert!(message.contains("discovery payload"), "{message}");
}
