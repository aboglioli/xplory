use std::collections::BTreeSet;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::TimeDelta;
use serde_json::json;
use tokio::time::{sleep, timeout};
use uuid::Uuid;
use xplory_address::WebAddress;

use crate::access::contract::{Budget, Caller, Capability, KeyId, ProfileName};
use crate::access::infrastructure::MemoryBudgetKeeper;
use crate::browsing::contract::{
    BrowseFailure, BrowseFailureKind, BrowseResult, NetworkFilter, PageAction, RenderFailure,
    RenderPageCommand, RenderedPageDto, RunSessionCommand, SessionStep, SessionStepCommand,
    SessionView, Viewport,
};
use crate::browsing::domain::{BrowserCookie, DestinationGuard, ProfileStore};
use crate::browsing::infrastructure::{MemoryBrowserEngine, MemoryPageScript, MemoryProfileStore};
use crate::kernel::{ErrorCode, MemoryClock, UuidV7IdGenerator};

use super::*;

const PAGE: &str = "https://shop.example/item";

struct RobotsGuard;

#[async_trait]
impl DestinationGuard for RobotsGuard {
    async fn admit_connection(&self, _host: &str, _port: u16) -> BrowseResult<Vec<IpAddr>> {
        Ok(Vec::new())
    }

    async fn admit_navigation(
        &self,
        address: &WebAddress,
        should_obey_robots: bool,
    ) -> BrowseResult<()> {
        if address.host() == "intranet.example" {
            return Err(BrowseFailure::new(
                BrowseFailureKind::BlockedAddress,
                "private",
            ));
        }
        if address.path().starts_with("/private") && should_obey_robots {
            return Err(BrowseFailure::new(
                BrowseFailureKind::RobotsDisallowed,
                "disallowed",
            ));
        }
        Ok(())
    }
}

struct Fixture {
    application: BrowsingApplication,
    engine: Arc<MemoryBrowserEngine>,
    profiles: Arc<MemoryProfileStore>,
    clock: Arc<MemoryClock>,
}

fn cookie(name: &str) -> BrowserCookie {
    BrowserCookie {
        name: name.to_owned(),
        value: "1".to_owned(),
        domain: "shop.example".to_owned(),
        path: "/".to_owned(),
        expires: None,
        http_only: true,
        secure: true,
        same_site: None,
    }
}

fn fixture() -> Fixture {
    let engine = Arc::new(MemoryBrowserEngine::new());
    engine.serve(
        PAGE,
        MemoryPageScript {
            status: 200,
            content: "<html><body>before</body></html>".to_owned(),
            content_after_actions: Some("<html><body>after</body></html>".to_owned()),
            cookies_set: vec![cookie("session")],
        },
    );
    engine.serve(
        "https://shop.example/private/a",
        MemoryPageScript {
            status: 200,
            content: "<html>private</html>".to_owned(),
            ..MemoryPageScript::default()
        },
    );
    let profiles = Arc::new(MemoryProfileStore::new());
    let clock = Arc::new(MemoryClock::at("2026-12-21T10:00:00Z".parse().unwrap()));
    let application = BrowsingApplication::new(BrowsingApplicationDeps {
        engine: Arc::<MemoryBrowserEngine>::clone(&engine),
        profiles: Arc::<MemoryProfileStore>::clone(&profiles),
        guard: Arc::new(RobotsGuard),
        ids: Arc::new(UuidV7IdGenerator),
        clock: Arc::<MemoryClock>::clone(&clock),
        budget: Budget::new(Arc::new(MemoryBudgetKeeper::unlimited())),
        settings: BrowsingSettings {
            max_sessions_per_key: 2,
            max_content_chars: 64,
            ..BrowsingSettings::default()
        },
    });
    Fixture {
        application,
        engine,
        profiles,
        clock,
    }
}

fn profile(name: &str) -> ProfileName {
    ProfileName::new(name).unwrap()
}

fn caller(key: u128, capabilities: &[Capability], profiles: &[&str]) -> Caller {
    Caller::new(
        KeyId::new(Uuid::from_u128(key)),
        "agents".to_owned(),
        capabilities.iter().copied().collect(),
        profiles
            .iter()
            .map(|name| profile(name))
            .collect::<BTreeSet<_>>(),
    )
}

fn render(url: &str) -> RenderPageCommand {
    RenderPageCommand {
        url: url.to_owned(),
        home_url: url.to_owned(),
        headers: Vec::new(),
        cookies: Vec::new(),
        timeout_ms: 5000,
        wait_for: None,
        actions: Vec::new(),
        blocked: Vec::new(),
        network: None,
        should_include_frames: false,
        proxy: None,
        viewport: Viewport::DESKTOP,
        profile: None,
        should_obey_robots: true,
        should_capture_screenshot: false,
        should_capture_full_page: false,
        should_capture_accessibility: false,
    }
}

fn step(caller: &Caller, session_id: &str, step: SessionStep) -> SessionStepCommand {
    SessionStepCommand {
        caller: caller.clone(),
        session_id: session_id.to_owned(),
        step,
    }
}

#[tokio::test]
async fn a_page_is_rendered_after_its_actions_and_its_tab_is_closed() {
    let fixture = fixture();
    let mut command = render(PAGE);
    command.wait_for = Some("main".to_owned());
    command.actions = vec![PageAction::Click {
        selector: "#more".to_owned(),
    }];
    command.should_capture_screenshot = true;
    command.network = Some(NetworkFilter::everything());
    command.should_capture_accessibility = true;
    let rendered = fixture
        .application
        .render_page
        .execute(command)
        .await
        .unwrap();
    assert_eq!(rendered.status, 200);
    assert_eq!(rendered.final_url, PAGE);
    assert!(rendered.content.contains("after"));
    assert_eq!(rendered.screenshot_base64.as_deref(), Some("cG5n"));
    assert_eq!(rendered.network.unwrap()[0].url, PAGE);
    assert_eq!(
        json!(rendered.accessibility.unwrap()),
        json!([{ "role": "document" }])
    );
    assert_eq!(fixture.engine.open_pages(), 0);
}

fn kind_of(rendered: std::result::Result<RenderedPageDto, RenderFailure>) -> BrowseFailureKind {
    match rendered.unwrap_err() {
        RenderFailure::Browse(failure) => failure.kind(),
        other => panic!("{other}"),
    }
}

#[tokio::test]
async fn navigation_is_admitted_before_any_tab_opens() {
    let fixture = fixture();
    let blocked = fixture
        .application
        .render_page
        .execute(render("https://intranet.example/"))
        .await;
    assert_eq!(kind_of(blocked), BrowseFailureKind::BlockedAddress);
    let disallowed = fixture
        .application
        .render_page
        .execute(render("https://shop.example/private/a"))
        .await;
    assert_eq!(kind_of(disallowed), BrowseFailureKind::RobotsDisallowed);
    assert!(fixture.engine.journal().is_empty());
    let mut ignoring = render("https://shop.example/private/a");
    ignoring.should_obey_robots = false;
    assert!(
        fixture
            .application
            .render_page
            .execute(ignoring)
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn a_failed_action_still_closes_the_tab() {
    let fixture = fixture();
    let mut command = render(PAGE);
    command.actions = vec![PageAction::Click {
        selector: "#missing".to_owned(),
    }];
    let failed = fixture.application.render_page.execute(command).await;
    assert_eq!(kind_of(failed), BrowseFailureKind::ElementNotFound);
    assert_eq!(fixture.engine.open_pages(), 0);
}

#[tokio::test]
async fn a_profile_lends_its_cookies_and_keeps_the_ones_the_page_set() {
    let fixture = fixture();
    let name = profile("shop");
    fixture
        .profiles
        .save(&name, &[cookie("remembered")])
        .await
        .unwrap();
    let mut command = render(PAGE);
    command.profile = Some(profile("shop"));
    fixture
        .application
        .render_page
        .execute(command)
        .await
        .unwrap();
    assert_eq!(fixture.engine.journal()[0], "open cookies=1");
    let stored = fixture.profiles.load(&name).await.unwrap().unwrap();
    let names: Vec<&str> = stored.iter().map(|cookie| cookie.name.as_str()).collect();
    assert_eq!(names, ["remembered", "session"]);
    let mut unknown = render(PAGE);
    unknown.profile = Some(profile("nobody"));
    let unknown = fixture.application.render_page.execute(unknown).await;
    assert_eq!(kind_of(unknown), BrowseFailureKind::Unavailable);
}

#[tokio::test]
async fn a_profile_serves_one_page_at_a_time() {
    let fixture = fixture();
    fixture
        .profiles
        .save(&profile("shop"), &[cookie("remembered")])
        .await
        .unwrap();
    let owner = caller(1, &[Capability::Render, Capability::Profile], &["shop"]);
    let session = fixture
        .application
        .open_session
        .execute(owner.clone(), Some(profile("shop")), None)
        .await
        .unwrap();
    let mut command = render(PAGE);
    command.profile = Some(profile("shop"));
    let busy = fixture
        .application
        .render_page
        .execute(command.clone())
        .await;
    assert_eq!(kind_of(busy), BrowseFailureKind::ProfileBusy);
    fixture
        .application
        .close_session
        .execute(owner, session.id)
        .await
        .unwrap();
    assert!(
        fixture
            .application
            .render_page
            .execute(command)
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn an_opening_nobody_waits_for_frees_its_profile_and_its_tab() {
    let fixture = fixture();
    fixture
        .profiles
        .save(&profile("shop"), &[cookie("remembered")])
        .await
        .unwrap();
    let owner = caller(1, &[Capability::Render, Capability::Profile], &["shop"]);
    fixture.engine.hold_openings();
    let abandoned = timeout(
        Duration::from_millis(20),
        fixture
            .application
            .open_session
            .execute(owner, Some(profile("shop")), None),
    )
    .await;
    assert!(abandoned.is_err());
    fixture.engine.let_openings_through();
    let mut command = render(PAGE);
    command.profile = Some(profile("shop"));
    let mut is_free = false;
    for _ in 0..100 {
        let outcome = fixture
            .application
            .render_page
            .execute(command.clone())
            .await;
        if outcome.is_ok() {
            is_free = true;
            break;
        }
        sleep(Duration::from_millis(5)).await;
    }
    assert!(is_free);
    assert_eq!(fixture.engine.open_pages(), 0);
}

#[tokio::test]
async fn sessions_still_opening_count_towards_the_limit_of_their_key() {
    let fixture = fixture();
    let owner = caller(1, &[Capability::Render], &[]);
    fixture.engine.hold_openings();
    let open = || {
        fixture
            .application
            .open_session
            .execute(owner.clone(), None, None)
    };
    let (first, second, third, ()) = tokio::join!(open(), open(), open(), async {
        sleep(Duration::from_millis(20)).await;
        fixture.engine.let_openings_through();
    });
    let outcomes = [first, second, third];
    assert_eq!(outcomes.iter().filter(|outcome| outcome.is_ok()).count(), 2);
    let refused = outcomes
        .into_iter()
        .find_map(std::result::Result::err)
        .unwrap();
    assert_eq!(refused.code(), ErrorCode::Conflict);
}

#[tokio::test]
async fn a_page_cut_at_the_limit_says_so() {
    let fixture = fixture();
    let long = "https://shop.example/long";
    fixture.engine.serve(
        long,
        MemoryPageScript {
            status: 200,
            content: "x".repeat(65),
            ..MemoryPageScript::default()
        },
    );
    let cut = fixture
        .application
        .render_page
        .execute(render(long))
        .await
        .unwrap();
    assert!(cut.is_truncated);
    assert_eq!(cut.content.len(), 64);
    let whole = fixture
        .application
        .render_page
        .execute(render(PAGE))
        .await
        .unwrap();
    assert!(!whole.is_truncated);
}

#[tokio::test]
async fn cookies_written_for_another_origin_never_enter_the_page() {
    let fixture = fixture();
    let mut command = render(PAGE);
    command.cookies = vec![("session".to_owned(), "abc".to_owned())];
    fixture
        .application
        .render_page
        .execute(command.clone())
        .await
        .unwrap();
    command.home_url = "https://start.example/".to_owned();
    fixture
        .application
        .render_page
        .execute(command)
        .await
        .unwrap();
    let openings: Vec<String> = fixture
        .engine
        .journal()
        .into_iter()
        .filter(|entry| entry.starts_with("open "))
        .collect();
    assert_eq!(openings, ["open cookies=1", "open cookies=0"]);
}

#[tokio::test]
async fn a_session_keeps_its_page_between_steps() {
    let fixture = fixture();
    let owner = caller(1, &[Capability::Render], &[]);
    let session = fixture
        .application
        .open_session
        .execute(owner.clone(), None, None)
        .await
        .unwrap();
    let run = |next: SessionStep| {
        fixture
            .application
            .run_session_step
            .execute(step(&owner, &session.id, next))
    };
    let landed = run(SessionStep::Goto {
        url: PAGE.to_owned(),
        ignore_robots: false,
    })
    .await
    .unwrap();
    assert_eq!(
        (landed.status, landed.url.as_deref()),
        (Some(200), Some(PAGE))
    );
    let listed = fixture
        .application
        .list_sessions
        .execute(owner.clone())
        .await
        .unwrap();
    assert_eq!(listed[0].url.as_deref(), Some(PAGE));
    assert!(
        run(SessionStep::Content)
            .await
            .unwrap()
            .content
            .unwrap()
            .contains("before")
    );
    run(SessionStep::Act {
        action: PageAction::Fill {
            selector: "#q".to_owned(),
            value: "nova".to_owned(),
        },
    })
    .await
    .unwrap();
    assert!(
        run(SessionStep::Content)
            .await
            .unwrap()
            .content
            .unwrap()
            .contains("after")
    );
    let evaluated = run(SessionStep::Evaluate {
        script: "(x) => x".to_owned(),
        argument: json!(7),
    })
    .await
    .unwrap();
    assert_eq!(evaluated.value.unwrap(), json!({ "argument": 7 }));
    assert_eq!(
        run(SessionStep::Screenshot { full_page: true })
            .await
            .unwrap()
            .screenshot_base64
            .as_deref(),
        Some("cG5n")
    );
    let refused = run(SessionStep::Goto {
        url: "https://shop.example/private/a".to_owned(),
        ignore_robots: false,
    })
    .await
    .unwrap_err();
    assert!(refused.to_string().contains("robots_disallowed"));
    assert_eq!(fixture.engine.open_pages(), 1);
    fixture
        .application
        .close_session
        .execute(owner.clone(), session.id.clone())
        .await
        .unwrap();
    assert_eq!(fixture.engine.open_pages(), 0);
    assert_eq!(
        run(SessionStep::Content).await.unwrap_err().code(),
        ErrorCode::NotFound
    );
}

#[tokio::test]
async fn sessions_belong_to_their_key_and_are_limited_per_key() {
    let fixture = fixture();
    let owner = caller(1, &[Capability::Render], &[]);
    let stranger = caller(2, &[Capability::Render], &[]);
    let first = fixture
        .application
        .open_session
        .execute(owner.clone(), None, None)
        .await
        .unwrap();
    fixture
        .application
        .open_session
        .execute(owner.clone(), None, None)
        .await
        .unwrap();
    assert_eq!(
        fixture
            .application
            .open_session
            .execute(owner.clone(), None, None)
            .await
            .unwrap_err()
            .code(),
        ErrorCode::Conflict
    );
    assert_eq!(
        fixture
            .application
            .run_session_step
            .execute(step(&stranger, &first.id, SessionStep::Content))
            .await
            .unwrap_err()
            .code(),
        ErrorCode::NotFound
    );
    assert_eq!(
        fixture
            .application
            .list_sessions
            .execute(owner)
            .await
            .unwrap()
            .len(),
        2
    );
    assert!(
        fixture
            .application
            .list_sessions
            .execute(stranger.clone())
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        fixture
            .application
            .list_sessions
            .execute(Caller::trusted("operator"))
            .await
            .unwrap()
            .len(),
        2
    );
    let reader = caller(3, &[Capability::Read], &[]);
    assert_eq!(
        fixture
            .application
            .open_session
            .execute(reader, None, None)
            .await
            .unwrap_err()
            .code(),
        ErrorCode::Forbidden
    );
    assert_eq!(
        fixture
            .application
            .open_session
            .execute(stranger, Some(profile("shop")), None)
            .await
            .unwrap_err()
            .code(),
        ErrorCode::Forbidden
    );
}

#[tokio::test]
async fn idle_sessions_are_closed() {
    let fixture = fixture();
    let owner = caller(1, &[Capability::Render], &[]);
    let old = fixture
        .application
        .open_session
        .execute(owner.clone(), None, None)
        .await
        .unwrap();
    fixture.clock.advance(TimeDelta::minutes(20));
    let recent = fixture
        .application
        .open_session
        .execute(owner.clone(), None, None)
        .await
        .unwrap();
    fixture.clock.advance(TimeDelta::minutes(15));
    let free = fixture.application.render_page.free_slots();
    assert_eq!(
        fixture
            .application
            .close_idle_sessions
            .execute()
            .await
            .unwrap(),
        1
    );
    let left = fixture
        .application
        .list_sessions
        .execute(owner)
        .await
        .unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].id, recent.id);
    assert_eq!(fixture.application.render_page.free_slots(), free + 1);
    assert_eq!(fixture.application.close_idle_sessions.closed(), 1);
    assert_eq!(fixture.application.close_idle_sessions.failed(), 0);
    assert_ne!(left[0].id, old.id);
    assert_eq!(fixture.engine.open_pages(), 1);
}

#[tokio::test]
async fn profiles_are_imported_from_a_cookie_list_or_a_storage_state() {
    let fixture = fixture();
    let operator = Caller::trusted("operator");
    let import = |name: &str, json: &str| {
        fixture
            .application
            .import_profile
            .execute(ImportProfileCommand {
                caller: operator.clone(),
                name: name.to_owned(),
                cookies_json: json.to_owned(),
            })
    };
    let list =
        r#"[{"name":"a","value":"1","domain":".shop.example","httpOnly":true,"sameSite":"Lax"}]"#;
    let state = r#"{"cookies":[{"name":"a","value":"1","domain":"x.example","path":"/p","expires":1900000000.5,"secure":true},{"name":"b","value":"2","domain":"x.example","expires":-1}],"origins":[]}"#;
    assert_eq!(import("one", list).await.unwrap(), 1);
    assert_eq!(import("two", state).await.unwrap(), 2);
    assert_eq!(
        fixture
            .application
            .list_profiles
            .execute(operator.clone())
            .await
            .unwrap(),
        ["one", "two"]
    );
    let stored = fixture
        .profiles
        .load(&ProfileName::new("one").unwrap())
        .await
        .unwrap()
        .unwrap();
    let expiries = |cookies: Vec<BrowserCookie>| -> Vec<Option<i64>> {
        cookies.into_iter().map(|cookie| cookie.expires).collect()
    };
    let session = fixture
        .profiles
        .load(&ProfileName::new("two").unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(expiries(session), [Some(1_900_000_000), None]);
    assert!(stored[0].http_only);
    assert_eq!(stored[0].path, "/");
    for (name, json) in [
        ("Bad Name", list),
        ("ok", "not json"),
        ("ok", r#"[{"name":"","value":"1","domain":"x"}]"#),
    ] {
        assert_eq!(
            import(name, json).await.unwrap_err().code(),
            ErrorCode::Validation
        );
    }
    fixture
        .application
        .remove_profile
        .execute(operator.clone(), "one".to_owned())
        .await
        .unwrap();
    assert_eq!(
        fixture
            .application
            .list_profiles
            .execute(operator)
            .await
            .unwrap(),
        ["two"]
    );
    let plain = caller(1, &[Capability::Render], &[]);
    assert_eq!(
        fixture
            .application
            .list_profiles
            .execute(plain)
            .await
            .unwrap_err()
            .code(),
        ErrorCode::Forbidden
    );
}

#[tokio::test]
async fn two_requests_on_one_session_never_mix_their_steps() {
    let fixture = fixture();
    let owner = caller(1, &[Capability::Render, Capability::IgnoreRobots], &[]);
    let session = fixture
        .application
        .open_session
        .execute(owner.clone(), None, None)
        .await
        .unwrap();
    let run = |address: &str| {
        fixture.application.run_session.execute(RunSessionCommand {
            caller: owner.clone(),
            session_id: session.id.clone(),
            steps: vec![
                SessionStep::Goto {
                    url: address.to_owned(),
                    ignore_robots: true,
                },
                SessionStep::Act {
                    action: PageAction::ScrollToBottom {},
                },
                SessionStep::Evaluate {
                    script: "(x) => x".to_owned(),
                    argument: json!(address),
                },
            ],
            view: Some(SessionView::WithWholePicture),
        })
    };
    let other = "https://shop.example/private/a";
    let (first, second) = tokio::join!(run(PAGE), run(other));
    let (first, second) = (first.unwrap(), second.unwrap());
    assert_eq!(first.view.unwrap().url, PAGE);
    assert_eq!(second.view.unwrap().url, other);
    assert_eq!(first.steps.len(), 3);
    let kinds: Vec<String> = fixture
        .engine
        .journal()
        .iter()
        .skip(1)
        .filter_map(|entry| entry.split(' ').next().map(str::to_owned))
        .collect();
    let one = ["goto", "perform", "evaluate", "screenshot"];
    assert_eq!(kinds, [one, one].concat());
}

#[tokio::test]
async fn every_step_is_checked_before_the_first_one_runs() {
    let fixture = fixture();
    let owner = caller(1, &[Capability::Render], &[]);
    let session = fixture
        .application
        .open_session
        .execute(owner.clone(), None, None)
        .await
        .unwrap();
    let goto = |ignore_robots| SessionStep::Goto {
        url: PAGE.to_owned(),
        ignore_robots,
    };
    for (last, message) in [
        (
            SessionStep::Act {
                action: PageAction::Click {
                    selector: " ".to_owned(),
                },
            },
            "steps[1].selector",
        ),
        (
            SessionStep::Find {
                text: String::new(),
            },
            "steps[1].text",
        ),
        (
            SessionStep::Evaluate {
                script: String::new(),
                argument: json!(null),
            },
            "steps[1].script",
        ),
        (
            SessionStep::Goto {
                url: "ftp://a".to_owned(),
                ignore_robots: false,
            },
            "steps[1].url",
        ),
        (goto(true), "steps[1]: "),
    ] {
        let refused = fixture
            .application
            .run_session
            .execute(RunSessionCommand {
                caller: owner.clone(),
                session_id: session.id.clone(),
                steps: vec![goto(false), last],
                view: None,
            })
            .await
            .unwrap_err()
            .to_string();
        assert!(refused.starts_with(message), "{refused}");
    }
    assert_eq!(fixture.engine.journal().len(), 1);
}

#[tokio::test]
async fn a_session_without_a_page_has_nothing_to_show() {
    let fixture = fixture();
    let owner = caller(1, &[Capability::Render], &[]);
    let session = fixture
        .application
        .open_session
        .execute(owner.clone(), None, None)
        .await
        .unwrap();
    let refused = fixture
        .application
        .run_session
        .execute(RunSessionCommand {
            caller: owner,
            session_id: session.id,
            steps: Vec::new(),
            view: Some(SessionView::Markup),
        })
        .await
        .unwrap_err();
    assert_eq!(refused.code(), ErrorCode::Conflict);
    assert!(refused.to_string().contains("goto"));
}
