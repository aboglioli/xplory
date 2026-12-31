use std::result::Result as StdResult;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::json;
use tokio::time::{Instant, timeout_at};
use tracing::warn;
use xplory_address::WebAddress;

use crate::access::contract::{Budget, Caller, Capability, Cost, CostHold};
use crate::browsing::contract::{BlockedResource, check_selector};
use crate::kernel::{Clock, DomainError, IdGenerator, OriginScope, Result};
use crate::reading::contract::{
    FileDto, HeaderDto, HttpDto, MetadataDto, PageOptions, ReadDto, ScreenshotDto,
};
use crate::reading::domain::{
    AcquiredPage, BodyStore, DataPicker, DocumentExtractor, DocumentNeed, ExtractedParts,
    FailureCode, LivePage, OpenPageReader, PageAllowance, PageInspector, PageMetadata, PageRequest,
    PageSources, Part, ReadEffort, ReadFailure, ReadHeuristic, ReadIntent, ReadNeeds, ReadPlan,
    ReadRecord, ReadRecordRepository, ReadSources, ReadStep, ReadWay, RenderPolicy, RequestCookie,
    RequestFingerprinter, RequestHash, RequestHeader, Reuse, RobotsRule, SelectionGap, Shortfall,
    SiteMetadataResolver, StepReason, StoredContent, TraceOutcome, TraceStep,
};

use super::content_archive::{ContentArchive, KeptContent};
use super::read_dto::ReadAnswer;
use super::read_page_command::ReadPageCommand;
use super::read_settings::ReadSettings;
use super::selection::{Selection, SelectionRules};
use super::stored_answer::ANSWER_FORM;

pub(super) const MAX_ACTIONS: usize = 50;

pub struct ReadPageDeps {
    pub sources: PageSources,
    pub extractor: Arc<dyn DocumentExtractor>,
    pub picker: Arc<dyn DataPicker>,
    pub inspector: Arc<dyn PageInspector>,
    pub heuristic: Arc<dyn ReadHeuristic>,
    pub budget: Budget,
    pub site_resolvers: Vec<Arc<dyn SiteMetadataResolver>>,
    pub records: Arc<dyn ReadRecordRepository>,
    pub bodies: Arc<dyn BodyStore>,
    pub fingerprinter: Arc<dyn RequestFingerprinter>,
    pub open_pages: Arc<dyn OpenPageReader>,
    pub ids: Arc<dyn IdGenerator>,
    pub clock: Arc<dyn Clock>,
    pub allowance: PageAllowance,
    pub settings: ReadSettings,
}

pub struct ReadPage {
    archive: ContentArchive,
    deps: ReadPageDeps,
}

struct ParsedRead {
    caller: Caller,
    page: PageRequest,
    selection: Selection,
    plan: ReadPlan,
    max_age: Duration,
    max_cost: Option<Cost>,
}

struct RequestHashes {
    for_anyone: RequestHash,
    for_the_same_caller: RequestHash,
}

#[derive(Clone, Copy)]
enum Skipped {
    TooExpensive,
    OutOfTime,
}

struct Progress {
    trace: Vec<TraceStep>,
    hold: CostHold,
    deadline: Option<Instant>,
    answer: Option<(ReadWay, StepAnswer)>,
    failure: Option<ReadFailure>,
    site_metadata: Option<PageMetadata>,
}

struct StepAnswer {
    final_address: WebAddress,
    status: u16,
    metadata: Option<PageMetadata>,
    answer: ReadAnswer,
    reuse: Reuse,
    shortfall: Option<Shortfall>,
    judged_by: Option<&'static str>,
}

impl ParsedRead {
    fn wants(&self, part: Part) -> bool {
        self.selection.parts().contains(part)
    }

    fn is_cacheable(&self) -> bool {
        !self.page.carries_credentials()
            && self.page.live.actions.is_empty()
            && !self.max_age.is_zero()
    }

    fn response(&self, page: &AcquiredPage) -> Option<HttpDto> {
        self.wants(Part::Http).then(|| HttpDto {
            headers: self.shown_headers(page.headers()),
            redirects: page.redirects(),
            elapsed_ms: u64::try_from(page.elapsed().as_millis()).unwrap_or(u64::MAX),
            truncated: page.is_truncated(),
        })
    }

    fn shown_headers(&self, received: &[(String, String)]) -> Vec<HeaderDto> {
        received
            .iter()
            .map(|(name, value)| {
                let is_secret =
                    name.eq_ignore_ascii_case("set-cookie") && self.page.carries_credentials();
                let shown = if is_secret { "[redacted]" } else { value };
                HeaderDto {
                    name: name.to_ascii_lowercase(),
                    value: shown.to_owned(),
                }
            })
            .collect()
    }

    fn canonical(&self) -> String {
        json!({
            "address": self.page.address.as_str(),
            "can_render": self.plan.can_render(),
            "answer_form": ANSWER_FORM,
            "page_bytes": self.page.allowance.page_bytes(),
            "text_bytes": self.page.allowance.text_bytes(),
            "render": self.plan.render().as_str(),
            "selection": self.selection.canonical(),
            "headers": self.page.headers.iter().map(|header| (header.name(), header.value())).collect::<Vec<_>>(),
            "robots": self.page.robots == RobotsRule::Obey,
            "page": self.plan.needs().needs_a_page(),
            "wait_for": self.page.live.wait_for,
            "viewport": [self.page.live.viewport.width, self.page.live.viewport.height],
            "block": self.page.live.blocked.iter().map(BlockedResource::as_str).collect::<Vec<_>>(),
            "frames": self.page.live.should_include_frames,
            "proxy": self.page.proxy,
        })
        .to_string()
    }
}

impl ReadPage {
    pub fn new(deps: ReadPageDeps) -> Self {
        Self {
            archive: ContentArchive::new(Arc::clone(&deps.bodies), Arc::clone(&deps.clock)),
            deps,
        }
    }

    pub async fn execute(&self, command: ReadPageCommand) -> Result<ReadDto> {
        let read = self.parse(command)?;
        let deadline = read.page.timeout.map(|allowed| Instant::now() + allowed);
        let hashes = read.is_cacheable().then(|| self.hashes_of(&read));
        let mut intent = ReadIntent {
            key_id: read.caller.key_id(),
            address: read.page.address.clone(),
            parts: read.selection.parts().clone(),
            request_hash: hashes.as_ref().map(|hashes| hashes.for_anyone.clone()),
        };
        if let Some(hashes) = &hashes
            && let Some(served) = self.serve_from_cache(&read, &intent, hashes).await?
        {
            return Ok(served);
        }
        let hold = self.hold_the_cost_of(&read).await?;
        let started = self.deps.clock.now();
        let mut progress = Progress {
            trace: Vec::new(),
            hold,
            deadline,
            answer: None,
            failure: None,
            site_metadata: None,
        };
        for step in read.plan.steps() {
            if progress
                .answer
                .as_ref()
                .is_some_and(|(_, answer)| answer.shortfall.is_none())
            {
                break;
            }
            if !self.take_step(&read, *step, &mut progress).await {
                break;
            }
        }
        let elapsed_ms =
            u64::try_from((self.deps.clock.now() - started).num_milliseconds()).unwrap_or(0);
        let effort = ReadEffort {
            cost: progress.hold.settle().await,
            elapsed_ms,
            trace: progress.trace,
        };
        let Some((step, taken)) = progress.answer else {
            let failure = progress.failure.unwrap_or_else(|| {
                ReadFailure::new(FailureCode::Unreachable, "no step could answer")
            });
            let mut record =
                ReadRecord::fail(intent, failure, effort, &*self.deps.ids, &*self.deps.clock)?;
            self.deps.records.save(&mut record).await?;
            return Ok(ReadDto::new(&record, None));
        };
        let StepAnswer {
            final_address,
            status,
            metadata,
            mut answer,
            reuse,
            shortfall,
            ..
        } = taken;
        let reuse = read.plan.reuse_of(step.step(), shortfall, reuse);
        let content = answer.content_mut();
        content.metadata = metadata.map(MetadataDto::from);
        let inlined = content
            .inlined_screenshot()
            .filter(|_| read.selection.should_inline_screenshot);
        intent.request_hash = hashes.and_then(|hashes| match reuse {
            Reuse::Anyone => Some(hashes.for_anyone),
            Reuse::SameCaller => Some(hashes.for_the_same_caller),
            Reuse::Nobody => None,
        });
        let KeptContent { digest, bytes } = self.archive.keep(&answer).await?;
        let mut record = ReadRecord::resolve(
            intent,
            step,
            StoredContent {
                final_address,
                status,
                digest,
                bytes,
            },
            effort,
            &*self.deps.ids,
            &*self.deps.clock,
        )?;
        self.deps.records.save(&mut record).await?;
        Ok(ReadDto::new(&record, Some(answer)).inlining_the_screenshot(inlined))
    }

    fn hashes_of(&self, read: &ParsedRead) -> RequestHashes {
        let canonical = read.canonical();
        let owned = format!("{}:{canonical}", read.caller.key_id());
        RequestHashes {
            for_anyone: self.deps.fingerprinter.fingerprint(&canonical),
            for_the_same_caller: self.deps.fingerprinter.fingerprint(&owned),
        }
    }

    async fn hold_the_cost_of(&self, read: &ParsedRead) -> Result<CostHold> {
        let steps = read.plan.steps().iter().copied();
        let costs: Vec<Cost> = steps.map(|step| self.deps.settings.cost_of(step)).collect();
        let cheapest = costs.iter().copied().min().unwrap_or(Cost::FREE);
        let every_way = costs
            .into_iter()
            .fold(Cost::FREE, |total, cost| total + cost);
        let most = read.max_cost.map_or(every_way, |max| every_way.min(max));
        self.deps.budget.hold(&read.caller, cheapest, most).await
    }

    fn parse(&self, command: ReadPageCommand) -> Result<ParsedRead> {
        let ReadPageCommand {
            caller,
            request,
            home,
            trail,
        } = command;
        let (asked, page, limits) = (request.request, request.page, request.limits);
        caller.require(Capability::Read)?;
        let address = WebAddress::new(&request.url)
            .map_err(|error| DomainError::validation("url", error.to_string()))?;
        let scope = OriginScope::new(home.unwrap_or_else(|| address.clone()));
        let allowance = self.deps.allowance.asked(limits.max_bytes)?;
        if limits.timeout_ms == Some(0) {
            return Err(DomainError::validation(
                "limits.timeout_ms",
                "must be at least 1",
            ));
        }
        check_page(&page)?;
        let mut selection = SelectionRules {
            extractor: &*self.deps.extractor,
            picker: &*self.deps.picker,
            max_part_chars: self.deps.settings.max_part_chars,
        }
        .parse(request.scope, &request.select, trail)?;
        selection.windows.snapshot_chars = limits
            .snapshot_chars
            .map(|chars| {
                selection
                    .parts()
                    .snapshot_limit(chars, self.deps.settings.max_part_chars)
            })
            .transpose()?;
        let needs = ReadNeeds::new(
            selection.parts().clone(),
            page.live_option(),
            selection.body_option(),
        );
        let site = self.deps.settings.sites.for_host(address.host());
        let proxy = asked
            .proxy
            .or_else(|| site.and_then(|site| site.proxy.clone()));
        if let Some(name) = &proxy
            && !self.deps.settings.proxies.contains(name)
        {
            return Err(DomainError::validation(
                "request.proxy",
                format!("this server has no proxy named {name}"),
            ));
        }
        let plan = ReadPlan::for_request(
            &address,
            &needs,
            RenderPolicy::asked(page.render),
            &*self.deps.heuristic,
            ReadSources {
                has_browser: self.deps.sources.can_take(ReadStep::Browser),
                can_render: caller.can(Capability::Render),
                has_site_resolver: !self.deps.site_resolvers.is_empty(),
            },
        )?;
        let address = if plan.only_drives_a_page() {
            caller.require(Capability::Render)?;
            address
        } else {
            address.without_fragment()
        };
        if asked.ignore_robots {
            caller.require(Capability::IgnoreRobots)?;
        }
        if let Some(profile) = &page.profile {
            caller.require_profile(profile)?;
        }
        let headers = asked
            .headers
            .iter()
            .map(|(name, value)| RequestHeader::new(name, value))
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .filter(|header| scope.admits_header(header.name(), &address))
            .collect();
        let cookies = asked
            .cookies
            .iter()
            .map(|(name, value)| RequestCookie::new(name, value))
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .filter(|_| scope.is_home(&address))
            .collect();
        let document = if !selection.parts().is_answered_without_reading_the_page() {
            DocumentNeed::Required
        } else if selection.extraction.trail.is_some() {
            DocumentNeed::IfReadable
        } else {
            DocumentNeed::Nothing
        };
        let live = LivePage {
            wait_for: page.wait_for,
            actions: page.actions,
            viewport: page.viewport.unwrap_or_default(),
            profile: page.profile,
            blocked: page.block,
            network: selection
                .network
                .as_ref()
                .map(|network| network.filter.clone()),
            picture: selection.picture,
            should_include_frames: page.include_frames,
            should_capture_accessibility: selection.parts().contains(Part::Accessibility),
        };
        Ok(ParsedRead {
            caller,
            page: PageRequest {
                address,
                scope,
                headers,
                cookies,
                timeout: limits.timeout_ms.map(Duration::from_millis),
                allowance,
                robots: if asked.ignore_robots {
                    RobotsRule::Ignore
                } else {
                    RobotsRule::Obey
                },
                proxy,
                document,
                should_keep_what_was_sent: selection.parts().contains(Part::File),
                live,
            },
            selection,
            plan,
            max_age: limits
                .max_age_seconds
                .map_or(self.deps.settings.default_max_age, Duration::from_secs),
            max_cost: limits.max_cost.map(Cost::new),
        })
    }

    async fn serve_from_cache(
        &self,
        read: &ParsedRead,
        intent: &ReadIntent,
        hashes: &RequestHashes,
    ) -> Result<Option<ReadDto>> {
        let not_before = self.deps.clock.before_now(read.max_age);
        let records = &self.deps.records;
        let found = match records
            .find_fresh(&hashes.for_the_same_caller, not_before)
            .await?
        {
            Some(own) => Some(own),
            None => records.find_fresh(&hashes.for_anyone, not_before).await?,
        };
        let Some(source) = found else {
            return Ok(None);
        };
        let Some(stored) = source.content() else {
            return Ok(None);
        };
        let answer = match self.archive.reuse(stored).await {
            Ok(answer) => answer,
            Err(error) => {
                warn!(%error, read = %source.id(), "a stored answer cannot be reused");
                return Ok(None);
            }
        };
        if read.selection.windows.snapshot_chars.is_some() && !answer.keeps_every_text() {
            return Ok(None);
        }
        let mut record = ReadRecord::serve_from_cache(
            intent.clone(),
            &source,
            &*self.deps.ids,
            &*self.deps.clock,
        )?;
        self.deps.records.save(&mut record).await?;
        let inlined = answer
            .content
            .as_ref()
            .and_then(|content| content.inlined_screenshot())
            .filter(|_| read.selection.should_inline_screenshot);
        Ok(Some(
            ReadDto::new(&record, Some(answer))
                .served_from(&source)
                .inlining_the_screenshot(inlined),
        ))
    }

    async fn ask_the_site(&self, read: &ParsedRead, progress: &mut Progress) {
        let cost = self.deps.settings.cost_of(ReadStep::Site);
        let role = read.plan.description_role();
        let cost_of_the_page = read
            .plan
            .page_to_reserve()
            .map_or(Cost::FREE, |step| self.deps.settings.cost_of(step));
        if !progress.hold.can_spend(cost + cost_of_the_page) {
            return;
        }
        progress.hold.spend(cost);
        for resolver in &self.deps.site_resolvers {
            let way = ReadWay::by(ReadStep::Site, Some(resolver.name()));
            let started = self.deps.clock.now();
            let outcome = within(progress.deadline, resolver.resolve(&read.page.address)).await;
            let elapsed_ms =
                u64::try_from((self.deps.clock.now() - started).num_milliseconds()).unwrap_or(0);
            let metadata = match outcome {
                Ok(None) => continue,
                Ok(Some(metadata)) => metadata,
                Err(failure) => {
                    progress
                        .trace
                        .push(TraceStep::failed(&way, &failure, elapsed_ms, cost));
                    return;
                }
            };
            let shortfall = role.shortfall(&metadata);
            progress.trace.push(TraceStep::read(
                &way,
                shortfall,
                "the site described the address",
                elapsed_ms,
                cost,
            ));
            progress.site_metadata = Some(metadata.clone());
            let Some(reuse) = role.reuse() else {
                return;
            };
            let mut answer = ReadAnswer::default();
            for part in read.plan.needs().beyond_a_description() {
                answer.note(
                    &format!("select.{}", part.as_str()),
                    SelectionGap::Unavailable,
                );
            }
            progress.answer = Some((
                way,
                StepAnswer {
                    final_address: read.page.address.clone(),
                    status: 200,
                    metadata: Some(metadata),
                    answer,
                    reuse,
                    shortfall,
                    judged_by: None,
                },
            ));
            return;
        }
        progress.hold.take_back(cost);
    }

    fn skip(plan: &ReadPlan, progress: &mut Progress, step: ReadStep, reason: Skipped) {
        let step = step.as_str();
        let (code, detail) = match reason {
            Skipped::TooExpensive => (
                FailureCode::BudgetExceeded,
                format!("the {step} step costs more than this read may still spend"),
            ),
            Skipped::OutOfTime => (
                FailureCode::Timeout,
                format!("no time was left for the {step} step"),
            ),
        };
        progress.trace.push(TraceStep {
            step: step.to_owned(),
            outcome: TraceOutcome::Skipped,
            reason: Some(StepReason::Failure(code)),
            chosen_by: plan.chosen_by().map(str::to_owned),
            judged_by: None,
            detail: detail.clone(),
            elapsed_ms: 0,
            cost: Cost::FREE,
        });
        if progress.answer.is_none() {
            progress.failure = Some(ReadFailure::new(code, detail));
        }
    }

    async fn take_step(&self, read: &ParsedRead, step: ReadStep, progress: &mut Progress) -> bool {
        if step == ReadStep::Site {
            self.ask_the_site(read, progress).await;
            return true;
        }
        let cost = self.deps.settings.cost_of(step);
        if !progress.hold.can_spend(cost) {
            Self::skip(&read.plan, progress, step, Skipped::TooExpensive);
            return false;
        }
        let time_left = progress
            .deadline
            .map(|deadline| deadline.saturating_duration_since(Instant::now()));
        if time_left.is_some_and(|left| left.is_zero()) {
            Self::skip(&read.plan, progress, step, Skipped::OutOfTime);
            return false;
        }
        progress.hold.spend(cost);
        let started = self.deps.clock.now();
        let way = ReadWay::by(step, self.deps.sources.name_of(step).as_deref());
        let outcome = within(progress.deadline, self.acquire(read, step, time_left)).await;
        let elapsed_ms =
            u64::try_from((self.deps.clock.now() - started).num_milliseconds()).unwrap_or(0);
        match outcome {
            Ok(mut answer) => {
                if let Some(described) = progress.site_metadata.clone() {
                    answer.metadata = answer
                        .metadata
                        .take()
                        .map(|found| read.plan.description_role().combined(described, found));
                }
                let taken = TraceStep::read(
                    &way,
                    answer.shortfall,
                    format!("status {}", answer.status),
                    elapsed_ms,
                    cost,
                );
                progress.trace.push(
                    taken
                        .chosen_by(read.plan.chosen_by())
                        .judged_by(answer.judged_by),
                );
                progress.answer = Some((way, answer));
                true
            }
            Err(failure) => {
                let is_final = failure.is_final();
                progress.trace.push(
                    TraceStep::failed(&way, &failure, elapsed_ms, cost)
                        .chosen_by(read.plan.chosen_by()),
                );
                let answered_by = progress.answer.as_ref().map(|(way, _)| way.step());
                if failure.supersedes(answered_by, progress.failure.as_ref()) {
                    progress.answer = None;
                    progress.failure = Some(failure);
                }
                !is_final
            }
        }
    }

    async fn acquire(
        &self,
        read: &ParsedRead,
        step: ReadStep,
        time_left: Option<Duration>,
    ) -> StdResult<StepAnswer, ReadFailure> {
        let page = self
            .deps
            .sources
            .acquire(
                step,
                &PageRequest {
                    timeout: time_left,
                    ..read.page.clone()
                },
            )
            .await?;
        let extracted = match page.document() {
            Some(document) => {
                read.selection
                    .extract(
                        &*self.deps.extractor,
                        &*self.deps.inspector,
                        document,
                        page.is_document_cut(),
                    )
                    .await?
            }
            None => ExtractedParts::default(),
        };
        let mut answer = self.answer(read, &page, extracted, step);
        if let Some(network) = &read.selection.network {
            let exchanges = page.network().unwrap_or_default();
            let shown = network
                .show(exchanges, &*self.deps.picker, &mut answer.answer)
                .await;
            answer.answer.content_mut().network = Some(shown);
        }
        let content = answer.answer.content_mut();
        content.http = read.response(&page);
        content.file = page
            .sent()
            .filter(|_| read.wants(Part::File))
            .map(|sent| file_of(page.final_address(), page.headers(), sent));
        content.screenshot = page.screenshot().map(ScreenshotDto::png);
        content.accessibility = page.accessibility().map(<[_]>::to_vec);
        Ok(answer)
    }

    fn answer(
        &self,
        read: &ParsedRead,
        page: &AcquiredPage,
        mut extracted: ExtractedParts,
        step: ReadStep,
    ) -> StepAnswer {
        let opinion = read.plan.verdict(
            step,
            page.final_address(),
            &extracted,
            &*self.deps.heuristic,
        );
        let metadata = extracted.metadata.take();
        let answer = read
            .selection
            .answer(&read.page.address, page.final_address(), extracted);
        StepAnswer {
            final_address: page.final_address().clone(),
            status: page.status(),
            metadata,
            answer,
            reuse: page.reuse(),
            shortfall: opinion.and_then(|opinion| opinion.value.shortfall()),
            judged_by: opinion.and_then(|opinion| opinion.identifier()),
        }
    }
}

fn check_page(page: &PageOptions) -> Result<()> {
    if let Some(selector) = &page.wait_for {
        check_selector("page.wait_for", selector)?;
    }
    if page.actions.len() > MAX_ACTIONS {
        return Err(DomainError::validation(
            "page.actions",
            format!("must be at most {MAX_ACTIONS} actions"),
        ));
    }
    page.actions
        .iter()
        .enumerate()
        .try_for_each(|(index, action)| {
            action
                .check()
                .map_err(|error| error.within(&format!("page.actions[{index}]")))
        })
}

async fn within<T>(
    deadline: Option<Instant>,
    work: impl Future<Output = StdResult<T, ReadFailure>>,
) -> StdResult<T, ReadFailure> {
    let Some(deadline) = deadline else {
        return work.await;
    };
    timeout_at(deadline, work).await.unwrap_or_else(|_| {
        Err(ReadFailure::new(
            FailureCode::Timeout,
            "the site did not answer in the time this read may take",
        ))
    })
}

fn file_of(address: &WebAddress, headers: &[(String, String)], sent: &[u8]) -> FileDto {
    let header = |wanted: &str| {
        headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(wanted))
            .map(|(_, value)| value.as_str())
    };
    let given = header("content-disposition")
        .and_then(|value| {
            value
                .split(';')
                .find_map(|part| part.trim().strip_prefix("filename="))
        })
        .map(|name| name.trim_matches('"').to_owned());
    let ending = || {
        address
            .path()
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .to_owned()
    };
    let name: String = given
        .unwrap_or_else(ending)
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | '"'))
        .take(120)
        .collect();
    FileDto {
        name: if name.is_empty() {
            "file".to_owned()
        } else {
            name
        },
        media_type: header("content-type")
            .and_then(|value| value.split(';').next())
            .map(|kind| kind.trim().to_ascii_lowercase())
            .filter(|kind| kind.contains('/'))
            .unwrap_or_else(|| "application/octet-stream".to_owned()),
        bytes: sent.len() as u64,
        url: None,
        base64: Some(STANDARD.encode(sent)),
    }
}
