use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use hmac::{Hmac, KeyInit, Mac};
use serde_json::Value;
use sha2::Sha256;
use tokio::net::TcpListener;
use uuid::Uuid;

use crate::watching::contract::{CheckId, WatchId};
use crate::watching::domain::{
    ChangeNotice, ChangeNotifier, DestinationName, DueNotice, NoticeKind,
};

use super::{NtfyChangeNotifier, NtfySettings, WebhookChangeNotifier, WebhookSettings};

type Received = Arc<Mutex<Vec<(HeaderMap, String)>>>;

async fn receive(
    State((received, status)): State<(Received, StatusCode)>,
    headers: HeaderMap,
    body: String,
) -> StatusCode {
    received.lock().unwrap().push((headers, body));
    status
}

async fn receiver(status: StatusCode) -> (String, Received) {
    let received = Received::default();
    let router = Router::new()
        .route("/", post(receive))
        .with_state((Arc::clone(&received), status));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await });
    (address, received)
}

fn name() -> DestinationName {
    DestinationName::new("phone").unwrap()
}

fn notice() -> ChangeNotice {
    ChangeNotice {
        watch_id: WatchId::new(Uuid::from_u128(1)),
        watch_name: "Auriculares — ñandú".to_owned(),
        address: Some("https://shop.example/p/1".to_owned()),
        due: DueNotice {
            check_id: CheckId::new(Uuid::from_u128(2)),
            kind: NoticeKind::ConditionMet,
            before: Some("$ 120".to_owned()),
            now: "$ 90".to_owned(),
            checked_at: "2026-12-23T10:00:00Z".parse().unwrap(),
        },
    }
}

#[tokio::test]
async fn ntfy_receives_the_notice_with_its_topic_and_token() {
    let (server, received) = receiver(StatusCode::OK).await;
    let notifier = NtfyChangeNotifier::new(NtfySettings {
        name: name(),
        server,
        topic: "alerts".to_owned(),
        token: Some("tk_test".to_owned()),
    })
    .unwrap();
    notifier.notify(&name(), &notice()).await.unwrap();
    let received = received.lock().unwrap();
    let body: Value = serde_json::from_str(&received[0].1).unwrap();
    assert_eq!(body["topic"], "alerts");
    assert_eq!(body["title"], "Auriculares — ñandú");
    assert_eq!(body["message"], "Now: $ 90\nBefore: $ 120");
    assert_eq!(body["click"], "https://shop.example/p/1");
    assert_eq!(received[0].0["authorization"], "Bearer tk_test");
}

#[tokio::test]
async fn a_webhook_body_is_signed_with_its_secret() {
    let (address, received) = receiver(StatusCode::NO_CONTENT).await;
    let secret = "a secret of enough length";
    let notifier = WebhookChangeNotifier::new(WebhookSettings {
        name: name(),
        address,
        secret: secret.to_owned(),
    })
    .unwrap();
    notifier.notify(&name(), &notice()).await.unwrap();
    let received = received.lock().unwrap();
    let (headers, body) = &received[0];
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(body.as_bytes());
    assert_eq!(
        headers["xplory-signature"].to_str().unwrap(),
        format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
    );
    let body: Value = serde_json::from_str(body).unwrap();
    assert_eq!(body["kind"], "condition_met");
    assert_eq!(body["id"], Uuid::from_u128(2).to_string());
}

#[tokio::test]
async fn a_destination_that_answers_an_error_did_not_get_the_notice() {
    let (address, _) = receiver(StatusCode::INTERNAL_SERVER_ERROR).await;
    let notifier = WebhookChangeNotifier::new(WebhookSettings {
        name: name(),
        address,
        secret: "a secret of enough length".to_owned(),
    })
    .unwrap();
    assert!(notifier.notify(&name(), &notice()).await.is_err());
    assert!(
        WebhookChangeNotifier::new(WebhookSettings {
            name: name(),
            address: "https://example.com".to_owned(),
            secret: "short".to_owned(),
        })
        .is_err()
    );
}
