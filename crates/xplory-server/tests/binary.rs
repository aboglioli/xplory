use std::io::Write;
use std::net::TcpListener;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::Path;
use axum::routing::post;
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use tokio::net::TcpListener as AsyncListener;
use tokio::sync::mpsc::unbounded_channel;
use xplory::postgres::TestDatabase;

const BINARY: &str = env!("CARGO_BIN_EXE_xplory");

fn xplory(database_url: &str, arguments: &[&str]) -> Command {
    let mut command = Command::new(BINARY);
    command
        .args(arguments)
        .env_remove("XPLORY_CONFIG")
        .env("XPLORY_DATABASE_URL", database_url)
        .env("XPLORY_SERVER_LOG_FORMAT", "text");
    command
}

fn run(database_url: &str, arguments: &[&str]) -> Output {
    xplory(database_url, arguments).output().unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn only_the_first_separator_after_the_prefix_starts_a_setting_name() {
    let check = |name: &str, value: &str| {
        Command::new(BINARY)
            .env_clear()
            .env(name, value)
            .arg("check")
            .output()
            .unwrap()
    };
    let invalid = check("XPLORY_SCRIPTING_MAX_TIMEOUT_MS", "0");
    assert!(!invalid.status.success());
    assert!(text(&invalid.stderr).contains("scripting.max_timeout_ms"));
    assert!(
        check("XPLORY_SCRIPTING_MAX_TIMEOUT_MS", "600000")
            .status
            .success()
    );
    assert!(
        !check("XPLORY_SCRIPTING__MAX_TIMEOUT_MS", "600000")
            .status
            .success()
    );
}

#[tokio::test]
async fn the_binary_migrates_issues_keys_serves_and_stops() {
    let database = TestDatabase::start().await;
    let url = database.url.as_str();

    let status = run(url, &["migrate", "--status"]);
    assert!(status.status.success(), "{}", text(&status.stderr));
    assert_eq!(text(&status.stdout).trim(), "every migration is applied");
    assert!(run(url, &["migrate"]).status.success());

    let checked = run(url, &["check"]);
    assert!(
        text(&checked.stdout).contains("database: postgresql"),
        "{}",
        text(&checked.stdout)
    );
    let refused = xplory(url, &["check"])
        .env("XPLORY_FETCH_TIMEOUT_MS", "0")
        .output()
        .unwrap();
    assert!(!refused.status.success());
    assert!(text(&refused.stderr).contains("fetch.timeout_ms"));
    let beside_a_client = xplory(url, &["check"])
        .env("XPLORY_URL", "http://127.0.0.1:8787")
        .env("XPLORY_KEY", "a-client-key")
        .output()
        .unwrap();
    assert!(
        beside_a_client.status.success(),
        "{}",
        text(&beside_a_client.stderr)
    );
    let mistyped = xplory(url, &["check"])
        .env("XPLORY_SERVR_LISTEN", "127.0.0.1:1")
        .output()
        .unwrap();
    assert!(!mistyped.status.success());

    let created = run(
        url,
        &[
            "key",
            "create",
            "--name",
            "agents",
            "--capability",
            "read,run",
        ],
    );
    assert!(created.status.success(), "{}", text(&created.stderr));
    let output = text(&created.stdout);
    let token = output
        .lines()
        .find_map(|line| line.strip_prefix("token: "))
        .unwrap()
        .to_owned();
    let id = output
        .lines()
        .find_map(|line| line.strip_prefix("id: "))
        .unwrap()
        .to_owned();
    assert!(text(&run(url, &["key", "list"]).stdout).contains("agents"));
    assert!(!text(&run(url, &["key", "list"]).stdout).contains(&token));

    let data = std::env::temp_dir().join(format!("xplory-profiles-{}", std::process::id()));
    let profile = |arguments: &[&str]| {
        let mut command = xplory(url, arguments);
        command.env("XPLORY_STORAGE_DATA_DIRECTORY", &data);
        command
    };
    let mut importing = profile(&["profile", "import", "shop", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    importing
        .stdin
        .take()
        .unwrap()
        .write_all(br#"{"cookies":[{"name":"a","value":"1","domain":"shop.example","expires":-1}],"origins":[]}"#)
        .unwrap();
    let imported = importing.wait_with_output().unwrap();
    assert!(imported.status.success(), "{}", text(&imported.stderr));
    let listed = profile(&["profile", "list"]).output().unwrap();
    assert_eq!(text(&listed.stdout).trim(), "shop");
    std::fs::remove_dir_all(&data).unwrap();

    let collector = AsyncListener::bind("127.0.0.1:0").await.unwrap();
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let endpoint = format!("http://{}", collector.local_addr().unwrap());
    let (sender, mut signals) = unbounded_channel();
    let routes = Router::new().route(
        "/v1/{signal}",
        post(move |Path(signal): Path<String>, body: Bytes| async move {
            sender.send((signal, body)).unwrap();
            StatusCode::OK
        }),
    );
    let receiver = tokio::spawn(async move { axum::serve(collector, routes).await.unwrap() });
    let server = xplory(url, &["serve"])
        .env("XPLORY_SERVER_OTLP_ENDPOINT", endpoint)
        .env("XPLORY_SERVER_LISTEN", format!("127.0.0.1:{port}"))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let base = format!("http://127.0.0.1:{port}");
    let client = Client::new();
    let mut is_ready = false;
    for _ in 0..100 {
        if let Ok(response) = client.get(format!("{base}/readyz")).send().await
            && response.status() == StatusCode::NO_CONTENT
        {
            is_ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(is_ready, "the server did not become ready");

    let anonymous = client
        .get(format!("{base}/v1/capabilities"))
        .send()
        .await
        .unwrap();
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    let run_script = client
        .post(format!("{base}/v1/run"))
        .bearer_auth(&token)
        .json(&json!({ "source": "async (xplory, input) => (await xplory.read(input.url)).failure.code", "input": { "url": "http://127.0.0.1:9/" } }))
        .send()
        .await
        .unwrap();
    assert_eq!(run_script.status(), StatusCode::OK);
    let answer: Value = run_script.json().await.unwrap();
    assert_eq!(answer["value"], "blocked_address", "{answer}");

    let history: Value = client
        .get(format!("{base}/v1/reads"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(history["items"].as_array().unwrap().len(), 1);
    assert_eq!(history["items"][0]["ok"], false);

    assert!(run(url, &["key", "revoke", &id]).status.success());
    let revoked = client
        .get(format!("{base}/v1/capabilities"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(revoked.status(), StatusCode::UNAUTHORIZED);

    let events: Vec<String> = sqlx::query_scalar("SELECT topic FROM events.events ORDER BY topic")
        .fetch_all(database.database.pool())
        .await
        .unwrap();
    assert_eq!(events, ["key.issued", "key.revoked", "read.failed"]);

    let pid = server.id().to_string();
    assert!(
        Command::new("kill")
            .args(["-TERM", &pid])
            .status()
            .unwrap()
            .success()
    );
    let stopped = tokio::task::spawn_blocking(move || server.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert!(stopped.status.success(), "{}", text(&stopped.stderr));
    let logs = text(&stopped.stdout);
    assert!(logs.contains("listening"), "{logs}");
    assert!(logs.contains("stopped"), "{logs}");
    assert!(!logs.contains(&token));
    assert!(!text(&stopped.stderr).contains(&token));
    receiver.abort();
    let mut received = Vec::new();
    while let Ok((signal, body)) = signals.try_recv() {
        assert!(!body.is_empty());
        assert!(!text(&body).contains(&token));
        received.push(signal);
    }
    received.sort();
    received.dedup();
    assert_eq!(received, ["metrics", "traces"]);
}
