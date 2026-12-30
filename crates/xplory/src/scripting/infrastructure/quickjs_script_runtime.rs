use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use rquickjs::convert::Coerced;
use rquickjs::promise::PromiseState;
use rquickjs::{Context, Ctx, Error, Function, Promise, Runtime, Value as JsValue};
use serde_json::Value;
use tokio::runtime::Handle;
use tokio::task::{AbortHandle, spawn_blocking};
use tokio::time::sleep;

use crate::scripting::domain::{
    ProgramHost, ScriptFailure, ScriptFailureKind, ScriptOutcome, ScriptRun, ScriptRuntime,
};

const MAX_STACK_BYTES: usize = 512 * 1024;
const MAX_LOG_LINE_CHARS: usize = 2000;
const MAX_SLEEP: Duration = Duration::from_secs(60);
const PRELUDE: &str = include_str!("quickjs_prelude.js");

type HostAnswer = (u32, Result<Value, String>);

#[derive(Debug, Default, Clone, Copy)]
pub struct QuickJsScriptRuntime;

struct Sandbox {
    logs: Rc<RefCell<Vec<String>>>,
    host_calls: Rc<Cell<usize>>,
    waiting: Rc<Cell<usize>>,
    has_too_many_calls: Rc<Cell<bool>>,
    tasks: Rc<RefCell<Vec<AbortHandle>>>,
}

#[async_trait]
impl ScriptRuntime for QuickJsScriptRuntime {
    fn name(&self) -> &str {
        "quickjs"
    }

    async fn run(
        &self,
        run: ScriptRun,
        host: Arc<dyn ProgramHost>,
    ) -> Result<ScriptOutcome, ScriptFailure> {
        let handle = Handle::current();
        spawn_blocking(move || execute(&run, host, &handle))
            .await
            .map_err(|_| {
                ScriptFailure::new(ScriptFailureKind::Runtime, "the script runtime stopped")
            })?
    }
}

fn execute(
    run: &ScriptRun,
    host: Arc<dyn ProgramHost>,
    handle: &Handle,
) -> Result<ScriptOutcome, ScriptFailure> {
    let started = Instant::now();
    let deadline = started + run.limits.timeout;
    let runtime = Runtime::new().map_err(runtime_failure)?;
    runtime.set_memory_limit(run.limits.memory_bytes);
    runtime.set_max_stack_size(MAX_STACK_BYTES);
    runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() >= deadline)));
    let context = Context::full(&runtime).map_err(runtime_failure)?;
    let sandbox = Sandbox {
        logs: Rc::default(),
        host_calls: Rc::default(),
        waiting: Rc::default(),
        has_too_many_calls: Rc::default(),
        tasks: Rc::default(),
    };
    let outcome = context.with(|ctx| sandbox.run(&ctx, run, host, handle, deadline));
    for task in sandbox.tasks.borrow().iter() {
        task.abort();
    }
    let logs = sandbox.logs.take();
    match outcome {
        Ok(value) => Ok(ScriptOutcome {
            value,
            logs,
            host_calls: sandbox.host_calls.get(),
            elapsed: started.elapsed(),
        }),
        Err(failure) => Err(failure.with_logs(logs)),
    }
}

impl Sandbox {
    fn run(
        &self,
        ctx: &Ctx<'_>,
        run: &ScriptRun,
        host: Arc<dyn ProgramHost>,
        handle: &Handle,
        deadline: Instant,
    ) -> Result<Value, ScriptFailure> {
        let (answers, inbox) = channel::<HostAnswer>();
        let globals = ctx.globals();
        globals
            .set(
                "__send",
                self.sender(
                    ctx,
                    run.limits.max_host_calls,
                    host,
                    handle.clone(),
                    answers,
                )?,
            )
            .map_err(runtime_failure)?;
        globals
            .set("__log", self.logger(ctx, run.limits.max_log_lines)?)
            .map_err(runtime_failure)?;
        let settle: Function = ctx
            .eval(PRELUDE)
            .map_err(|error| thrown(ctx, &error, deadline))?;
        let input = serde_json::to_string(&run.input).map_err(|_| {
            ScriptFailure::new(
                ScriptFailureKind::Runtime,
                "the input cannot be given to the script",
            )
        })?;
        let program = format!(
            "(async () => {{ const __subject = {source};\n const __input = JSON.parse({input});\n \
             const __value = typeof __subject === 'function' ? await __subject(xplory, __input) : await __subject;\n \
             return JSON.stringify(__value === undefined ? null : __value); }})()",
            source = run.source.as_str(),
            input = serde_json::Value::String(input),
        );
        let promise: Promise =
            ctx.eval(program)
                .map_err(|error| match thrown(ctx, &error, deadline) {
                    failure if failure.kind() == ScriptFailureKind::Thrown => {
                        ScriptFailure::new(ScriptFailureKind::Syntax, failure.detail())
                    }
                    failure => failure,
                })?;
        loop {
            if ctx.drain_jobs().is_err() {
                return Err(thrown(ctx, &Error::Exception, deadline));
            }
            if self.has_too_many_calls.get() {
                return Err(ScriptFailure::new(
                    ScriptFailureKind::TooManyCalls,
                    format!(
                        "the script made more than {} calls",
                        run.limits.max_host_calls
                    ),
                ));
            }
            match promise.state() {
                PromiseState::Resolved => {
                    return self.finished(&promise, run.limits.max_output_bytes);
                }
                PromiseState::Rejected => {
                    let error = promise
                        .result::<JsValue>()
                        .and_then(Result::err)
                        .unwrap_or(Error::Exception);
                    return Err(thrown(ctx, &error, deadline));
                }
                PromiseState::Pending => {}
            }
            if self.waiting.get() == 0 {
                return Err(ScriptFailure::new(
                    ScriptFailureKind::NeverFinished,
                    "the script waits for something that will never happen",
                ));
            }
            let (id, answer) =
                match inbox.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(answer) => answer,
                    Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                        return Err(timed_out(run.limits.timeout));
                    }
                };
            self.waiting.set(self.waiting.get().saturating_sub(1));
            let (is_fulfilled, text) = match answer {
                Ok(value) => (true, value.to_string()),
                Err(detail) => (false, detail),
            };
            settle
                .call::<_, ()>((id, is_fulfilled, text))
                .map_err(|error| thrown(ctx, &error, deadline))?;
        }
    }

    fn finished(
        &self,
        promise: &Promise<'_>,
        max_output_bytes: usize,
    ) -> Result<Value, ScriptFailure> {
        let text = promise
            .result::<String>()
            .and_then(Result::ok)
            .ok_or_else(|| {
                ScriptFailure::new(ScriptFailureKind::Runtime, "the result cannot be read")
            })?;
        if text.len() > max_output_bytes {
            return Err(ScriptFailure::new(
                ScriptFailureKind::OutputTooLarge,
                format!(
                    "the result has {} bytes and at most {max_output_bytes} are returned",
                    text.len()
                ),
            ));
        }
        serde_json::from_str(&text).map_err(|_| {
            ScriptFailure::new(
                ScriptFailureKind::Runtime,
                "the result is not a value that can be returned",
            )
        })
    }

    fn sender<'js>(
        &self,
        ctx: &Ctx<'js>,
        max_host_calls: usize,
        host: Arc<dyn ProgramHost>,
        handle: Handle,
        answers: Sender<HostAnswer>,
    ) -> Result<Function<'js>, ScriptFailure> {
        let host_calls = Rc::clone(&self.host_calls);
        let waiting = Rc::clone(&self.waiting);
        let has_too_many_calls = Rc::clone(&self.has_too_many_calls);
        let tasks = Rc::clone(&self.tasks);
        Function::new(
            ctx.clone(),
            move |id: u32, name: String, argument: String| {
                waiting.set(waiting.get() + 1);
                if host_calls.get() >= max_host_calls {
                    has_too_many_calls.set(true);
                    let _ = answers.send((id, Err("too many calls".to_owned())));
                    return;
                }
                host_calls.set(host_calls.get() + 1);
                let host = Arc::clone(&host);
                let answers = answers.clone();
                let task = handle.spawn(async move {
                    let argument: Value = serde_json::from_str(&argument).unwrap_or(Value::Null);
                    let answer = if name == "sleep" {
                        let pause = Duration::from_millis(argument.as_u64().unwrap_or_default())
                            .min(MAX_SLEEP);
                        sleep(pause).await;
                        Ok(Value::Null)
                    } else {
                        host.call(&name, argument).await
                    };
                    let _ = answers.send((id, answer));
                });
                tasks.borrow_mut().push(task.abort_handle());
            },
        )
        .map_err(runtime_failure)
    }

    fn logger<'js>(
        &self,
        ctx: &Ctx<'js>,
        max_log_lines: usize,
    ) -> Result<Function<'js>, ScriptFailure> {
        let logs = Rc::clone(&self.logs);
        Function::new(ctx.clone(), move |line: String| {
            let mut logs = logs.borrow_mut();
            if logs.len() < max_log_lines {
                logs.push(line.chars().take(MAX_LOG_LINE_CHARS).collect());
            }
        })
        .map_err(runtime_failure)
    }
}

fn thrown(ctx: &Ctx<'_>, error: &Error, deadline: Instant) -> ScriptFailure {
    let detail = if matches!(error, Error::Exception) {
        let exception = ctx.catch();
        if exception.is_null() || exception.is_undefined() {
            return if Instant::now() >= deadline {
                ScriptFailure::new(ScriptFailureKind::Timeout, "the script ran out of time")
            } else {
                ScriptFailure::new(
                    ScriptFailureKind::OutOfMemory,
                    "the script used more memory than it may",
                )
            };
        }
        let message = exception
            .as_object()
            .and_then(|object| {
                object
                    .get::<_, Option<Coerced<String>>>("message")
                    .ok()
                    .flatten()
            })
            .map(|message| message.0);
        message
            .or_else(|| exception.get::<Coerced<String>>().ok().map(|text| text.0))
            .unwrap_or_else(|| "the script threw".to_owned())
    } else {
        error.to_string()
    };
    if Instant::now() >= deadline || detail.contains("interrupted") {
        return ScriptFailure::new(ScriptFailureKind::Timeout, "the script ran out of time");
    }
    if detail.contains("out of memory") {
        return ScriptFailure::new(
            ScriptFailureKind::OutOfMemory,
            "the script used more memory than it may",
        );
    }
    if detail.contains("stack overflow") || detail.contains("Maximum call stack") {
        return ScriptFailure::new(ScriptFailureKind::Thrown, "the script recursed too deeply");
    }
    ScriptFailure::new(ScriptFailureKind::Thrown, detail)
}

fn timed_out(limit: Duration) -> ScriptFailure {
    ScriptFailure::new(
        ScriptFailureKind::Timeout,
        format!("the script did not finish in {} ms", limit.as_millis()),
    )
}

fn runtime_failure(error: Error) -> ScriptFailure {
    ScriptFailure::new(
        ScriptFailureKind::Runtime,
        format!("the script runtime failed: {error}"),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use serde_json::json;

    use crate::access::contract::Cost;
    use crate::scripting::domain::{ProgramSource, ScriptLimits, SourceTranslator};
    use crate::scripting::infrastructure::SwcSourceTranslator;

    use super::*;

    #[derive(Default)]
    struct RecordingHost {
        calls: Mutex<Vec<(String, Value)>>,
    }

    #[async_trait]
    impl ProgramHost for RecordingHost {
        async fn call(&self, function: &str, argument: Value) -> Result<Value, String> {
            self.calls
                .lock()
                .unwrap()
                .push((function.to_owned(), argument.clone()));
            match function {
                "read" => {
                    sleep(Duration::from_millis(30)).await;
                    Ok(
                        json!({ "ok": true, "url": argument["url"], "content": { "text": "price 10" } }),
                    )
                }
                "search" => Ok(
                    json!({ "results": [{ "url": "https://a.example/" }, { "url": "https://b.example/" }] }),
                ),
                "session.open" => Ok(json!({ "id": "s1" })),
                "session.step" => Ok(
                    json!({ "url": "https://a.example/", "status": 200, "value": 7, "content": "<p>" }),
                ),
                "session.read" => Ok(
                    json!({ "url": "https://a.example/", "content": { "fields": { "price": 10 } } }),
                ),
                "session.close" => Ok(Value::Null),
                _ => Err(format!("unknown function {function}")),
            }
        }

        async fn finish(&self) -> Cost {
            Cost::FREE
        }
    }

    fn limits() -> ScriptLimits {
        ScriptLimits {
            timeout: Duration::from_secs(5),
            memory_bytes: 32 * 1024 * 1024,
            max_host_calls: 20,
            max_output_bytes: 10_000,
            max_log_lines: 5,
        }
    }

    async fn run_with(
        source: &str,
        input: Value,
        limits: ScriptLimits,
    ) -> (Result<ScriptOutcome, ScriptFailure>, Arc<RecordingHost>) {
        let host = Arc::new(RecordingHost::default());
        let source = SwcSourceTranslator
            .translate(&ProgramSource::new(source).unwrap())
            .unwrap();
        let run = ScriptRun {
            source,
            input,
            limits,
        };
        (
            QuickJsScriptRuntime
                .run(run, Arc::clone(&host) as Arc<dyn ProgramHost>)
                .await,
            host,
        )
    }

    async fn run(source: &str) -> Result<ScriptOutcome, ScriptFailure> {
        run_with(source, Value::Null, limits()).await.0
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_typed_script_reads_in_parallel_and_returns_only_its_value() {
        let (outcome, host) = run_with(
            "async (xplory: Xplory, input: { query: string }): Promise<unknown> => {\n  const found = await xplory.search(input.query, { limit: 2 });\n  const pages = await Promise.all(found.results.map((result: { url: string }) => xplory.read(result.url, { select: { text: true } })));\n  console.log('read', pages.length);\n  return pages.map((page: any) => ({ url: page.url, text: page.content.text }));\n}",
            json!({ "query": "headphones" }),
            limits(),
        )
        .await;
        let outcome = outcome.unwrap();
        assert_eq!(
            outcome.value,
            json!([
                { "url": "https://a.example/", "text": "price 10" },
                { "url": "https://b.example/", "text": "price 10" }
            ])
        );
        assert_eq!(outcome.logs, vec!["read 2".to_owned()]);
        assert_eq!(outcome.host_calls, 3);
        assert!(outcome.elapsed < Duration::from_millis(1500));
        let calls = host.calls.lock().unwrap();
        assert_eq!(
            calls[0],
            (
                "search".to_owned(),
                json!({ "query": "headphones", "limit": 2 })
            )
        );
        assert!(calls[1..].iter().any(
            |call| call.1 == json!({ "url": "https://a.example/", "select": { "text": true } })
        ));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_open_page_is_read_with_the_options_of_any_read() {
        let (outcome, host) = run_with(
            "async (xplory) => {\n  const page = await xplory.browser.open();\n  const read = await page.read({ scope: { include: 'main' }, select: { fields: { price: '.price' } } });\n  await page.read({ session: 'another' });\n  return read.content.fields.price;\n}",
            Value::Null,
            limits(),
        )
        .await;
        assert_eq!(outcome.unwrap().value, json!(10));
        let calls = host.calls.lock().unwrap();
        assert_eq!(
            calls[1],
            (
                "session.read".to_owned(),
                json!({ "session": "s1", "scope": { "include": "main" }, "select": { "fields": { "price": ".price" } } })
            )
        );
        assert_eq!(calls[2].1, json!({ "session": "s1" }));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_browser_page_is_driven_like_a_page_object() {
        let (outcome, host) = run_with(
            "async (xplory) => {\n  const page = await xplory.browser.open({ profile: 'shop' });\n  const landed = await page.goto('https://a.example/');\n  await page.fill('#q', 'nova');\n  await page.click('#go');\n  const count = await page.evaluate((n) => n + 1, 6);\n  await page.close();\n  return { landed, count };\n}",
            Value::Null,
            limits(),
        )
        .await;
        assert_eq!(
            outcome.unwrap().value,
            json!({ "landed": { "url": "https://a.example/", "status": 200 }, "count": 7 })
        );
        let calls = host.calls.lock().unwrap();
        let sent: Vec<&Value> = calls.iter().map(|call| &call.1).collect();
        assert_eq!(*sent[0], json!({ "profile": "shop" }));
        assert_eq!(
            *sent[1],
            json!({ "session": "s1", "step": "goto", "url": "https://a.example/", "ignore_robots": false })
        );
        assert_eq!(
            *sent[2],
            json!({ "session": "s1", "step": "act", "do": "fill", "selector": "#q", "value": "nova" })
        );
        assert_eq!(
            *sent[3],
            json!({ "session": "s1", "step": "act", "do": "click", "selector": "#go" })
        );
        assert_eq!(sent[4]["step"], "evaluate");
        assert_eq!(sent[4]["argument"], 6);
        assert_eq!(calls[5].0, "session.close");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_page_offers_typing_checking_history_and_element_queries() {
        let (outcome, host) = run_with(
            "async (xplory) => {\n  const page = await xplory.browser.open();\n  await page.type('#q', 'nova');\n  await page.check('role=checkbox[name=\"Agree\"]');\n  await page.uncheck('#news');\n  await page.waitForURL('/done');\n  await page.goBack();\n  await page.reload();\n  await page.$$eval('li', (items, limit) => items.length + limit, 2);\n  await page.$eval('h1', (heading) => heading.textContent);\n  await page.count('li');\n  await page.getAttribute('a', 'href');\n  await page.isVisible('#q');\n  await page.textContent('h1');\n  await page.title();\n  return 'done';\n}",
            Value::Null,
            limits(),
        )
        .await;
        assert_eq!(outcome.unwrap().value, json!("done"));
        let calls = host.calls.lock().unwrap();
        let sent: Vec<&Value> = calls.iter().map(|call| &call.1).collect();
        let act = |action: Value| {
            let mut step = json!({ "session": "s1", "step": "act" });
            step.as_object_mut()
                .unwrap()
                .extend(action.as_object().unwrap().clone());
            step
        };
        assert_eq!(
            *sent[1],
            act(json!({ "do": "type", "selector": "#q", "text": "nova" }))
        );
        assert_eq!(
            *sent[2],
            act(json!({ "do": "check", "selector": "role=checkbox[name=\"Agree\"]" }))
        );
        assert_eq!(
            *sent[3],
            act(json!({ "do": "uncheck", "selector": "#news" }))
        );
        assert_eq!(
            *sent[4],
            act(json!({ "do": "wait_for_url", "contains": "/done" }))
        );
        assert_eq!(*sent[5], act(json!({ "do": "go_back" })));
        assert_eq!(*sent[6], act(json!({ "do": "reload" })));
        assert_eq!(sent[7]["argument"], json!(["li", 2]));
        let many = sent[7]["script"].as_str().unwrap();
        assert!(
            many.contains("querySelectorAll(selector)") && many.contains("items.length + limit")
        );
        assert!(
            sent[8]["script"]
                .as_str()
                .unwrap()
                .contains("no element matches")
        );
        assert_eq!(sent[10]["argument"], json!(["a", "href"]));
        assert!(sent[7..=13].iter().all(|step| step["step"] == "evaluate"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn failures_say_what_went_wrong() {
        let kind = |outcome: Result<ScriptOutcome, ScriptFailure>| outcome.unwrap_err().kind();
        let thrown = run("async () => { console.log('before'); throw new Error('boom'); }")
            .await
            .unwrap_err();
        assert_eq!(thrown.kind(), ScriptFailureKind::Thrown);
        assert_eq!(thrown.detail(), "boom");
        assert_eq!(thrown.logs(), ["before".to_owned()]);
        let refused = run("async (xplory) => xplory.call('nothing', 1)")
            .await
            .unwrap_err();
        assert_eq!(refused.detail(), "unknown function nothing");
        assert_eq!(
            kind(run("async () => { await new Promise(() => {}); }").await),
            ScriptFailureKind::NeverFinished
        );
        assert_eq!(
            kind(run("() => 'x'.repeat(20000)").await),
            ScriptFailureKind::OutputTooLarge
        );
        assert_eq!(
            kind(run("async (xplory) => { for (let i = 0; i < 30; i++) await xplory.read('https://a.example/'); }").await),
            ScriptFailureKind::TooManyCalls
        );
        assert_eq!(
            kind(run("() => { const f = () => f(); return f(); }").await),
            ScriptFailureKind::Thrown
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn time_and_memory_are_bounded() {
        let short = ScriptLimits {
            timeout: Duration::from_millis(300),
            ..limits()
        };
        let spinning = run_with("() => { for (;;) {} }", Value::Null, short)
            .await
            .0
            .unwrap_err();
        assert_eq!(spinning.kind(), ScriptFailureKind::Timeout);
        let sleeping = run_with(
            "async (xplory) => { await xplory.sleep(5000); }",
            Value::Null,
            short,
        )
        .await
        .0;
        assert_eq!(sleeping.unwrap_err().kind(), ScriptFailureKind::Timeout);
        let small = ScriptLimits {
            memory_bytes: 2 * 1024 * 1024,
            ..limits()
        };
        let greedy = run_with(
            "() => { const kept = []; for (;;) kept.push(new Array(1000).fill('x'.repeat(100))); }",
            Value::Null,
            small,
        )
        .await
        .0;
        let greedy = greedy.unwrap_err();
        assert_eq!(greedy.kind(), ScriptFailureKind::OutOfMemory, "{greedy}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_sandbox_has_no_way_out() {
        let outcome = run(
            "() => ({ fetch: typeof fetch, require: typeof require, process: typeof process, send: typeof __send, std: typeof std, os: typeof os, timers: typeof setTimeout })",
        )
        .await
        .unwrap();
        assert_eq!(
            outcome.value,
            json!({ "fetch": "undefined", "require": "undefined", "process": "undefined", "send": "undefined", "std": "undefined", "os": "undefined", "timers": "undefined" })
        );
        assert_eq!(run("() => undefined").await.unwrap().value, Value::Null);
        assert_eq!(
            run("async (xplory, input) => input").await.unwrap().value,
            Value::Null
        );
    }
}
