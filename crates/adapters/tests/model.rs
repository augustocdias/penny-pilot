//! The provider adapters as the application resolves them from `config.toml` (ADR-0006).
//!
//! A stub server stands in for each provider so the test sees the request that really goes
//! out: the native shape of each wire protocol, and no request at all without a model.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread::JoinHandle;

use chrono::NaiveDate;
use penny_pilot_adapters::model::{ClassifierSchema, ModelSettings, Models, Provider};
use penny_pilot_core::Error;
use penny_pilot_core::Secret;
use penny_pilot_core::ask::Kind;
use serde_json::{Value, json};

/// One request as the stub server received it.
struct Request {
    head: String,
    body: Value,
}

/// Serve exactly one request with `status` and `reply`, and hand back the URL to use.
fn stub(status: &str, reply: &str) -> (String, JoinHandle<Request>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a free local port");
    let address = listener.local_addr().expect("the bound address");
    let status = status.to_owned();
    let reply = reply.to_owned();

    let server = std::thread::spawn(move || {
        // A request that never arrives must fail the test, not hang it.
        listener.set_nonblocking(true).expect("a pollable listener");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "the adapter sent no request"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(error) => panic!("the stub server: {error}"),
            }
        };
        socket
            .set_nonblocking(false)
            .expect("a blocking connection");
        let mut raw = Vec::new();
        let mut buffer = [0; 4096];

        let head_end = loop {
            let read = socket.read(&mut buffer).expect("the request head");
            raw.extend_from_slice(&buffer[..read]);

            if let Some(position) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
                break position + 4;
            }
        };
        let head = String::from_utf8_lossy(&raw[..head_end]).into_owned();
        let length: usize = head
            .lines()
            .find_map(|line| line.strip_prefix("content-length: "))
            .expect("a content length")
            .trim()
            .parse()
            .expect("a number of bytes");

        while raw.len() < head_end + length {
            let read = socket.read(&mut buffer).expect("the request body");
            raw.extend_from_slice(&buffer[..read]);
        }
        let body = serde_json::from_slice(&raw[head_end..head_end + length]).expect("a JSON body");

        let reply = format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
            reply.len()
        );
        socket.write_all(reply.as_bytes()).expect("the reply");

        Request { head, body }
    });

    (format!("http://{address}"), server)
}

fn settings(provider: Provider, endpoint: &str, model: Option<&str>) -> ModelSettings {
    ModelSettings {
        provider,
        endpoint: Some(endpoint.to_owned()),
        classifier_model: model.map(str::to_owned),
        reasoning_model: model.map(str::to_owned),
        classifier_schema: ClassifierSchema::Chat,
    }
}

fn key() -> Secret {
    Secret::new("test-key-1")
}

/// The categories the classifier is offered in these tests.
fn categories() -> Vec<String> {
    ["Food", "Leisure", "Transport"].map(str::to_owned).to_vec()
}

#[tokio::test]
async fn no_configured_model_never_reaches_the_provider() {
    // Nothing may connect: the listener stays open for the whole test and never accepts.
    let listener = TcpListener::bind("127.0.0.1:0").expect("a free local port");
    listener
        .set_nonblocking(true)
        .expect("a non-blocking listener");
    let endpoint = format!(
        "http://{}",
        listener.local_addr().expect("the bound address")
    );

    let models = Models::from_settings(&settings(Provider::Openai, &endpoint, None), Some(&key()));
    assert_eq!(models.classifier().name(), "none");
    assert_eq!(models.reasoning().name(), "none");
    assert!(matches!(
        models
            .classifier()
            .classify("Continente", &categories())
            .await,
        Err(Error::ModelNotConfigured)
    ));
    assert!(matches!(
        models.reasoning().answer("How much did I spend?").await,
        Err(Error::ModelNotConfigured)
    ));
    assert!(matches!(
        models
            .reasoning()
            .interpret("How much did I spend?", today())
            .await,
        Err(Error::ModelNotConfigured)
    ));
    assert!(
        listener.accept().is_err(),
        "no adapter may call out without a configured model"
    );
}

/// The day the tests ask their questions on.
fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, 20).expect("a date")
}

#[test]
fn each_role_resolves_from_its_own_model() {
    let models = Models::from_settings(
        &ModelSettings {
            provider: Provider::Ollama,
            endpoint: None,
            classifier_model: Some("llama3".to_owned()),
            reasoning_model: None,
            classifier_schema: ClassifierSchema::Chat,
        },
        None,
    );
    assert_eq!(models.classifier().name(), "ollama");
    assert_eq!(models.reasoning().name(), "none");

    for provider in [Provider::Openai, Provider::Anthropic, Provider::Ollama] {
        let models = Models::from_settings(
            &settings(provider, "http://127.0.0.1:9", Some("m")),
            Some(&key()),
        );
        assert_eq!(models.classifier().name(), provider.as_str());
        assert_eq!(models.reasoning().name(), provider.as_str());
    }

    // A provider named with no key cannot be called either.
    let models = Models::from_settings(
        &settings(Provider::Anthropic, "http://127.0.0.1:9", Some("m")),
        None,
    );
    assert_eq!(models.classifier().name(), "none");
}

#[tokio::test]
async fn openai_sends_structured_outputs() {
    let (endpoint, server) = stub(
        "200 OK",
        r#"{"choices":[{"message":{"content":"{\"category\":\"Groceries\",\"confidence\":0.8}"}}]}"#,
    );
    let models = Models::from_settings(
        &settings(Provider::Openai, &endpoint, Some("gpt-test")),
        Some(&key()),
    );
    let suggestion = models
        .classifier()
        .classify("Continente", &categories())
        .await
        .expect("the suggestion");

    assert_eq!(suggestion.category, "Groceries");
    assert_eq!(suggestion.confidence, 0.8);

    let request = server.join().expect("the stub server");
    assert_eq!(request.body["model"], "gpt-test");
    assert_eq!(request.body["response_format"]["type"], "json_schema");
    assert_eq!(
        request.body["response_format"]["json_schema"]["name"],
        "suggestion"
    );
    assert_eq!(
        request.body["response_format"]["json_schema"]["schema"]["required"],
        json!(["category", "confidence"])
    );
    // The categories go with the merchant, so the answer names one the app can place.
    assert_eq!(
        request.body["messages"][1]["content"],
        "Merchant: Continente\nCategories: Food, Leisure, Transport"
    );
    let bearer = format!("authorization: Bearer {}", key().expose());
    assert!(request.head.contains(&bearer), "{}", request.head);
}

#[tokio::test]
async fn anthropic_sends_a_json_schema_output_format() {
    let (endpoint, server) = stub(
        "200 OK",
        r#"{"content":[{"type":"text","text":"{\"category\":\"Groceries\",\"confidence\":0.9}"}]}"#,
    );
    let models = Models::from_settings(
        &settings(Provider::Anthropic, &endpoint, Some("claude-test")),
        Some(&key()),
    );
    let suggestion = models
        .classifier()
        .classify("Continente", &categories())
        .await
        .expect("the suggestion");

    assert_eq!(suggestion.category, "Groceries");
    assert_eq!(suggestion.confidence, 0.9);

    let request = server.join().expect("the stub server");
    assert_eq!(request.body["model"], "claude-test");
    assert_eq!(
        request.body["output_config"]["format"]["type"],
        "json_schema"
    );
    assert_eq!(
        request.body["output_config"]["format"]["schema"]["required"],
        json!(["category", "confidence"])
    );
    assert!(request.body["system"].is_string(), "a system prompt");
    assert_eq!(
        request.body["messages"][0]["content"],
        "Merchant: Continente\nCategories: Food, Leisure, Transport"
    );
    let api_key = format!("x-api-key: {}", key().expose());
    assert!(request.head.contains(&api_key), "{}", request.head);
    assert!(
        request.head.contains("anthropic-version: 2026-10-21"),
        "{}",
        request.head
    );
}

#[tokio::test]
async fn ollama_asks_for_json_and_keeps_the_model_loaded() {
    let (endpoint, server) = stub(
        "200 OK",
        r#"{"message":{"role":"assistant","content":"{\"category\":\"Groceries\",\"confidence\":0.7}"}}"#,
    );
    let models = Models::from_settings(
        &settings(Provider::Ollama, &endpoint, Some("llama-test")),
        None,
    );
    let suggestion = models
        .classifier()
        .classify("Continente", &categories())
        .await
        .expect("the suggestion");

    assert_eq!(suggestion.category, "Groceries");
    assert_eq!(suggestion.confidence, 0.7);

    let request = server.join().expect("the stub server");
    assert_eq!(request.body["model"], "llama-test");
    assert_eq!(request.body["format"], "json");
    assert_eq!(request.body["keep_alive"], "5m");
    assert_eq!(request.body["stream"], false);
    assert_eq!(
        request.body["messages"][1]["content"],
        "Merchant: Continente\nCategories: Food, Leisure, Transport"
    );
}

#[tokio::test]
async fn every_provider_answers_the_reasoning_role() {
    let replies = [
        (
            Provider::Openai,
            r#"{"choices":[{"message":{"content":"You spent 10.00 EUR."}}]}"#,
        ),
        (
            Provider::Anthropic,
            r#"{"content":[{"type":"text","text":"You spent 10.00 EUR."}]}"#,
        ),
        (
            Provider::Ollama,
            r#"{"message":{"content":"You spent 10.00 EUR."}}"#,
        ),
    ];

    for (provider, reply) in replies {
        let (endpoint, server) = stub("200 OK", reply);
        let models = Models::from_settings(&settings(provider, &endpoint, Some("m")), Some(&key()));
        let answer = models
            .reasoning()
            .answer("How much did I spend?")
            .await
            .expect("the answer");

        assert_eq!(answer, "You spent 10.00 EUR.", "{}", provider.as_str());
        assert_eq!(server.join().expect("the stub server").body["model"], "m");
    }
}

#[tokio::test]
async fn every_provider_writes_the_question_as_a_query() {
    let replies = [
        (
            Provider::Openai,
            Kind::Spend,
            r#"{"choices":[{"message":{"content":"{\"kind\":\"spend\",\"from\":\"2026-01\",\"to\":\"2026-03\",\"category_id\":null}"}}]}"#,
        ),
        (
            Provider::Anthropic,
            Kind::Forecast,
            r#"{"content":[{"type":"text","text":"{\"kind\":\"forecast\",\"from\":\"2026-01\",\"to\":\"2026-03\",\"category_id\":null}"}]}"#,
        ),
        (
            Provider::Ollama,
            Kind::ByCategory,
            r#"{"message":{"content":"{\"kind\":\"by_category\",\"from\":\"2026-01\",\"to\":\"2026-01\",\"category_id\":2}"}}"#,
        ),
    ];

    for (provider, kind, reply) in replies {
        let (endpoint, server) = stub("200 OK", reply);
        let models = Models::from_settings(&settings(provider, &endpoint, Some("m")), Some(&key()));
        let query = models
            .reasoning()
            .interpret("how much did I spend?", today())
            .await
            .expect("the query");

        assert_eq!(query.kind, kind, "{}", provider.as_str());

        let request = server.join().expect("the stub server");
        assert_eq!(request.body["model"], "m", "{}", provider.as_str());

        match provider {
            Provider::Openai => {
                let format = &request.body["response_format"];
                assert_eq!(format["type"], "json_schema");
                assert_eq!(format["json_schema"]["name"], "query");
                assert_eq!(
                    format["json_schema"]["schema"]["required"],
                    json!(["kind", "from", "to", "category_id"])
                );
            }
            Provider::Anthropic => {
                let format = &request.body["output_config"]["format"];
                assert_eq!(format["type"], "json_schema");
                assert_eq!(
                    format["schema"]["properties"]["kind"]["enum"],
                    json!(["spend", "by_category", "month_over_month", "forecast"])
                );
            }
            Provider::Ollama => assert_eq!(request.body["format"], "json"),
            Provider::None => unreachable!("a provider named none is never built"),
        }

        assert!(
            request.body.to_string().contains("2026-12-20"),
            "{} asks against the day it was given: {}",
            provider.as_str(),
            request.body
        );
    }
}

#[tokio::test]
async fn a_refused_call_is_a_backend_error() {
    let (endpoint, server) = stub("500 Internal Server Error", r#"{"error":"overloaded"}"#);
    let models = Models::from_settings(&settings(Provider::Ollama, &endpoint, Some("m")), None);

    let error = models
        .classifier()
        .classify("Continente", &categories())
        .await
        .expect_err("a failed call has no suggestion");

    assert!(matches!(error, Error::Backend(_)), "{error}");
    server.join().expect("the stub server");
}

#[tokio::test]
async fn a_confidence_outside_zero_to_one_is_refused() {
    let (endpoint, server) = stub(
        "200 OK",
        r#"{"message":{"content":"{\"category\":\"Groceries\",\"confidence\":1.5}"}}"#,
    );
    let models = Models::from_settings(&settings(Provider::Ollama, &endpoint, Some("m")), None);

    let error = models
        .classifier()
        .classify("Continente", &categories())
        .await
        .expect_err("a confidence of 1.5 would pass every threshold");

    assert!(matches!(error, Error::Backend(_)), "{error}");
    server.join().expect("the stub server");
}

fn systemone(endpoint: &str) -> ModelSettings {
    ModelSettings {
        classifier_schema: ClassifierSchema::Systemone,
        ..settings(Provider::Ollama, endpoint, Some("decision-test"))
    }
}

#[tokio::test]
async fn systemone_asks_one_choice_over_the_categories() {
    let (endpoint, server) = stub(
        "200 OK",
        r#"{"model":"decision-test","answers":{"category":{"type":"choice","choice":"Food","probabilities":{"Food":0.91,"Leisure":0.06,"Transport":0.03},"confidence":0.8}},"usage":{"input_tokens":90,"output_tokens":1}}"#,
    );
    let models = Models::from_settings(&systemone(&endpoint), None);
    let mut offered = categories();
    offered.push("Food".to_owned());

    let suggestion = models
        .classifier()
        .classify(" Continente ", &offered)
        .await
        .expect("the suggestion");

    // The chosen category's own probability, not the answer's margin-based confidence.
    assert_eq!(suggestion.category, "Food");
    assert_eq!(suggestion.confidence, 0.91);

    let request = server.join().expect("the stub server");
    assert!(
        request.head.starts_with("POST /v1/systemone "),
        "{}",
        request.head
    );
    assert_eq!(
        request.body,
        json!({
            "model": "decision-test",
            "state": "Continente",
            "questions": {
                "category": {
                    "type": "choice",
                    "instructions": "Which of the user's spending categories fits a bank transaction from this merchant?",
                    "criteria": {"Food": null, "Leisure": null, "Transport": null},
                },
            },
            "keep_alive": "5m",
        })
    );
    // The reasoning role keeps the chat API.
    assert_eq!(models.reasoning().name(), "ollama");
}

#[tokio::test]
async fn systemone_refuses_an_answer_it_cannot_read() {
    for reply in [
        r#"{"answers":{"category":{"type":"choice","choice":"Food","probabilities":{"Food":1.5}}}}"#,
        r#"{"answers":{"category":{"type":"choice","choice":"Food","probabilities":{}}}}"#,
        r#"{"answers":{}}"#,
    ] {
        let (endpoint, server) = stub("200 OK", reply);
        let models = Models::from_settings(&systemone(&endpoint), None);

        let error = models
            .classifier()
            .classify("Continente", &categories())
            .await
            .expect_err("no usable choice");

        assert!(matches!(error, Error::Backend(_)), "{reply}: {error}");
        server.join().expect("the stub server");
    }
}

#[tokio::test]
async fn systemone_needs_two_categories_and_only_classifies() {
    // Nothing may connect: the listener never accepts.
    let listener = TcpListener::bind("127.0.0.1:0").expect("a free local port");
    listener
        .set_nonblocking(true)
        .expect("a non-blocking listener");
    let endpoint = format!(
        "http://{}",
        listener.local_addr().expect("the bound address")
    );
    let classifier = Models::from_settings(&systemone(&endpoint), None);
    let classifier = classifier.classifier();

    assert!(matches!(
        classifier
            .classify("Continente", &["Food".to_owned()])
            .await,
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        classifier.answer("How much?").await,
        Err(Error::Invalid(_))
    ));
    assert!(
        listener.accept().is_err(),
        "no request without a choice to make"
    );
}
