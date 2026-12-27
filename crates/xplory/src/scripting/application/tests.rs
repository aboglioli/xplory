use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::access::contract::{Budget, Caller, Capability, Cost, KeyId};
use crate::access::infrastructure::MemoryBudgetKeeper;
use crate::event_log::MemoryEventLog;
use crate::kernel::{ErrorCode, MemoryClock, UuidV7IdGenerator};
use crate::scripting::contract::{RunFailureCode, RunProgramCommand, ScriptingFacade};
use crate::scripting::domain::{
    ProgramHost, ProgramHostProvider, ProgramSource, RunnableSource, ScriptFailure,
    ScriptFailureKind, ScriptOutcome, ScriptRun, ScriptRuntime, SourceTranslator,
};
use crate::scripting::infrastructure::{MemoryProgramRepository, Sha256SourceVersioner};

use super::{
    RunScriptCommand, SaveProgramCommand, ScriptingApplication, ScriptingApplicationDeps,
    ScriptingSettings,
};

struct EchoTranslator;

impl SourceTranslator for EchoTranslator {
    fn translate(&self, source: &ProgramSource) -> Result<RunnableSource, ScriptFailure> {
        if source.as_str().contains("broken") {
            return Err(ScriptFailure::new(
                ScriptFailureKind::Syntax,
                "unexpected token",
            ));
        }
        Ok(RunnableSource::new(source.as_str()))
    }
}

struct EchoRuntime;

#[async_trait]
impl ScriptRuntime for EchoRuntime {
    fn name(&self) -> &str {
        "echo"
    }

    async fn run(
        &self,
        run: ScriptRun,
        host: Arc<dyn ProgramHost>,
    ) -> Result<ScriptOutcome, ScriptFailure> {
        if run.source.as_str().contains("throws") {
            return Err(ScriptFailure::new(ScriptFailureKind::Thrown, "boom")
                .with_logs(vec!["before".to_owned()]));
        }
        let read = host
            .call("read", json!({ "url": "https://a.example/" }))
            .await
            .unwrap();
        Ok(ScriptOutcome {
            value: json!({ "source": run.source.as_str(), "input": run.input, "read": read, "timeout_ms": run.limits.timeout.as_millis() as u64 }),
            logs: vec!["done".to_owned()],
            host_calls: 1,
            elapsed: Duration::from_millis(12),
        })
    }
}

#[derive(Default)]
struct CountingHosts {
    finished: Arc<AtomicUsize>,
}

struct CountingHost {
    caller: String,
    finished: Arc<AtomicUsize>,
}

impl ProgramHostProvider for CountingHosts {
    fn host_for(&self, caller: &Caller) -> Arc<dyn ProgramHost> {
        Arc::new(CountingHost {
            caller: caller.name().to_owned(),
            finished: Arc::clone(&self.finished),
        })
    }
}

#[async_trait]
impl ProgramHost for CountingHost {
    async fn call(&self, _function: &str, argument: Value) -> Result<Value, String> {
        Ok(json!({ "by": self.caller, "url": argument["url"] }))
    }

    async fn finish(&self) -> Cost {
        self.finished.fetch_add(1, Ordering::SeqCst);
        Cost::new(7)
    }
}

struct Fixture {
    application: ScriptingApplication,
    events: Arc<MemoryEventLog>,
    finished: Arc<AtomicUsize>,
}

fn fixture() -> Fixture {
    let events = Arc::new(MemoryEventLog::new());
    let hosts = CountingHosts::default();
    let finished = Arc::clone(&hosts.finished);
    Fixture {
        application: ScriptingApplication::new(ScriptingApplicationDeps {
            programs: Arc::new(MemoryProgramRepository::new(Arc::clone(&events))),
            translator: Arc::new(EchoTranslator),
            versioner: Arc::new(Sha256SourceVersioner),
            runtime: Arc::new(EchoRuntime),
            hosts: Arc::new(hosts),
            ids: Arc::new(UuidV7IdGenerator),
            clock: Arc::new(MemoryClock::at("2026-12-21T10:00:00Z".parse().unwrap())),
            budget: Budget::new(Arc::new(MemoryBudgetKeeper::unlimited())),
            settings: ScriptingSettings::default(),
        }),
        events,
        finished,
    }
}

fn caller(name: &str, capabilities: &[Capability]) -> Caller {
    Caller::new(
        KeyId::generate(&UuidV7IdGenerator),
        name.to_owned(),
        capabilities.iter().copied().collect(),
        Default::default(),
    )
}

fn inline(caller: Caller, source: &str) -> RunScriptCommand {
    RunScriptCommand {
        caller,
        source: Some(source.to_owned()),
        program: None,
        input: json!({ "n": 1 }),
        timeout_ms: None,
    }
}

fn save(caller: &Caller, source: &str) -> SaveProgramCommand {
    SaveProgramCommand {
        caller: caller.clone(),
        name: "prices".to_owned(),
        description: "Compare prices".to_owned(),
        source: source.to_owned(),
    }
}

#[tokio::test]
async fn an_inline_script_runs_for_its_caller_and_is_charged_with_what_it_spent() {
    let fixture = fixture();
    let run = fixture
        .application
        .run_script
        .execute(inline(
            caller("agents", &[Capability::Run]),
            "async () => 1",
        ))
        .await
        .unwrap();
    assert!(run.ok);
    let value = run.value.unwrap();
    assert_eq!(value["input"], json!({ "n": 1 }));
    assert_eq!(value["read"]["by"], "agents");
    assert_eq!(value["timeout_ms"], 60_000);
    assert_eq!(run.cost, 8);
    assert_eq!(run.calls, 1);
    assert_eq!(run.logs, vec!["done".to_owned()]);
    assert_eq!(run.program, None);
    assert_eq!(fixture.finished.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_failing_script_is_an_answer_and_a_refused_one_is_an_error() {
    let fixture = fixture();
    let runner = caller("agents", &[Capability::Run]);
    let thrown = fixture
        .application
        .run_script
        .execute(inline(runner.clone(), "throws"))
        .await
        .unwrap();
    assert!(!thrown.ok);
    assert_eq!(
        thrown.failure.as_ref().unwrap().code,
        RunFailureCode::ScriptThrew
    );
    assert_eq!(thrown.logs, vec!["before".to_owned()]);
    assert_eq!(thrown.cost, 8);
    let broken = fixture
        .application
        .run_script
        .execute(inline(runner.clone(), "broken"))
        .await
        .unwrap();
    assert_eq!(broken.failure.unwrap().code, RunFailureCode::SyntaxError);
    assert_eq!(broken.cost, 1);
    let code = |outcome: crate::kernel::Result<_>| {
        outcome
            .map(|_: crate::scripting::contract::RunDto| ())
            .unwrap_err()
            .code()
    };
    let reader = caller("reader", &[Capability::Read]);
    assert_eq!(
        code(
            fixture
                .application
                .run_script
                .execute(inline(reader, "async () => 1"))
                .await
        ),
        ErrorCode::Forbidden
    );
    let mut both = inline(runner.clone(), "async () => 1");
    both.program = Some("prices".to_owned());
    assert_eq!(
        code(fixture.application.run_script.execute(both).await),
        ErrorCode::Validation
    );
    let mut neither = inline(runner.clone(), "x");
    neither.source = None;
    assert_eq!(
        code(fixture.application.run_script.execute(neither).await),
        ErrorCode::Validation
    );
    let mut instant = inline(runner.clone(), "async () => 1");
    instant.timeout_ms = Some(0);
    assert_eq!(
        code(fixture.application.run_script.execute(instant).await),
        ErrorCode::Validation
    );
    let mut long = inline(runner, "async () => 1");
    long.timeout_ms = Some(86_400_000);
    assert_eq!(
        fixture
            .application
            .run_script
            .execute(long)
            .await
            .unwrap()
            .value
            .unwrap()["timeout_ms"],
        600_000
    );
}

#[tokio::test]
async fn a_saved_program_is_versioned_listed_run_by_name_and_removed() {
    let fixture = fixture();
    let author = caller("author", &[Capability::Programs, Capability::Run]);
    let runner = caller("agents", &[Capability::Run]);
    let first = fixture
        .application
        .save_program
        .execute(save(&author, "async () => 1"))
        .await
        .unwrap();
    let again = fixture
        .application
        .save_program
        .execute(save(&author, "async () => 1"))
        .await
        .unwrap();
    assert_eq!(first.version, again.version);
    let second = fixture
        .application
        .save_program
        .execute(save(&author, "async () => 2"))
        .await
        .unwrap();
    assert_ne!(first.version, second.version);
    assert_eq!(second.id, first.id);
    assert_eq!(
        fixture.events.topics(),
        vec!["program.saved", "program.saved"]
    );

    let listed = fixture
        .application
        .list_programs
        .execute(runner.clone())
        .await
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].source, None);
    let shown = fixture
        .application
        .get_program
        .execute(runner.clone(), "prices".to_owned())
        .await
        .unwrap();
    assert_eq!(shown.source.as_deref(), Some("async () => 2"));

    let run = fixture
        .application
        .run_program(RunProgramCommand {
            caller: runner.clone(),
            program: "prices".to_owned(),
            input: json!({ "url": "https://a.example/" }),
        })
        .await
        .unwrap();
    assert_eq!(run.value.unwrap()["source"], "async () => 2");
    assert_eq!(run.program.unwrap().version, second.version);

    let stranger = caller("stranger", &[Capability::Programs]);
    let refused = fixture
        .application
        .remove_program
        .execute(stranger.clone(), "prices".to_owned())
        .await;
    assert_eq!(refused.unwrap_err().code(), ErrorCode::Forbidden);
    assert_eq!(
        fixture
            .application
            .save_program
            .execute(save(&stranger, "async () => 3"))
            .await
            .unwrap_err()
            .code(),
        ErrorCode::Forbidden
    );
    assert_eq!(
        fixture
            .application
            .save_program
            .execute(save(&runner, "async () => 3"))
            .await
            .unwrap_err()
            .code(),
        ErrorCode::Forbidden
    );
    assert_eq!(
        fixture
            .application
            .save_program
            .execute(save(&author, "broken"))
            .await
            .unwrap_err()
            .code(),
        ErrorCode::Validation
    );

    fixture
        .application
        .remove_program
        .execute(author.clone(), "prices".to_owned())
        .await
        .unwrap();
    assert!(
        fixture
            .application
            .list_programs
            .execute(runner.clone())
            .await
            .unwrap()
            .is_empty()
    );
    let missing = fixture
        .application
        .run_program(RunProgramCommand {
            caller: runner,
            program: "prices".to_owned(),
            input: Value::Null,
        })
        .await;
    assert_eq!(missing.unwrap_err().code(), ErrorCode::NotFound);
    let revived = fixture
        .application
        .save_program
        .execute(save(&author, "async () => 2"))
        .await
        .unwrap();
    assert_eq!(revived.id, first.id);
    assert_eq!(
        fixture.events.topics(),
        vec![
            "program.saved",
            "program.saved",
            "program.removed",
            "program.saved"
        ]
    );
}
