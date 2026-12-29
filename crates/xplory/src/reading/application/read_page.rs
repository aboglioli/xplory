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
use crate::browsing::contract::{BlockedResource, PageAction, Viewport, check_selector};
use crate::kernel::{Clock, DomainError, IdGenerator, OriginScope, Result};
use crate::reading::domain::{
    BodyStore, BrowserUse, DataPicker, DocumentDecoder, DocumentExtent, DocumentExtractor,
    DocumentFetcher, DocumentKind, DocumentRequest, ExtractedParts, FailureCode, FetchedDocument,
    FieldRules, NetworkExchange, OpenPageReader, PageDocument, PageMetadata, PageRenderer, Part,
    Picked, ReadEffort, ReadFailure, ReadIntent, ReadNeeds, ReadPlan, ReadRecord,
    ReadRecordRepository, ReadStep, ReadWay, RenderPolicy, RenderRequest, RequestCookie,
    RequestFingerprinter, RequestHash, RequestHeader, Reuse, RobotsRule, SelectionGap, Shortfall,
    SiteMetadataResolver, StepReason, StoredContent, TraceOutcome, TraceStep, shortfall_of,
    stands_before_the_content,
};

use super::content_archive::{ContentArchive, KeptContent};
use super::read_dto::{
    ExchangeDto, FileDto, HeaderDto, HttpDto, MetadataDto, ReadAnswer, ReadDto, ScreenshotDto,
};
use super::read_request::{PageOptions, ReadPageCommand};
use super::read_settings::ReadSettings;
use super::selection::{Selection, SelectionRules};

pub(super) const MAX_ACTIONS: usize = 50;
const NETWORK_BODY: &str = "select.network.body";
const NETWORK_FIELDS: &str = "select.network.body.fields";

pub struct ReadPageDeps {
    pub fetcher: Arc<dyn DocumentFetcher>,
    pub decoder: Arc<dyn DocumentDecoder>,
    pub extractor: Arc<dyn DocumentExtractor>,
    pub picker: Arc<dyn DataPicker>,
    pub renderer: Arc<dyn PageRenderer>,
    pub budget: Budget,
    pub site_resolvers: Vec<Arc<dyn SiteMetadataResolver>>,
    pub records: Arc<dyn ReadRecordRepository>,
    pub bodies: Arc<dyn BodyStore>,
    pub fingerprinter: Arc<dyn RequestFingerprinter>,
    pub open_pages: Arc<dyn OpenPageReader>,
    pub ids: Arc<dyn IdGenerator>,
    pub clock: Arc<dyn Clock>,
    pub settings: ReadSettings,
}

pub struct ReadPage {
    archive: ContentArchive,
    deps: ReadPageDeps,
}

struct ParsedRead {
    caller: Caller,
    address: WebAddress,
    scope: OriginScope,
    selection: Selection,
    needs: ReadNeeds,
    render: RenderPolicy,
    plan: ReadPlan,
    can_render: bool,
    headers: Vec<RequestHeader>,
    cookies: Vec<RequestCookie>,
    timeout: Option<Duration>,
    max_bytes: Option<u64>,
    robots: RobotsRule,
    max_age: Duration,
    max_cost: Option<Cost>,
    wait_for: Option<String>,
    actions: Vec<PageAction>,
    viewport: Viewport,
    profile: Option<String>,
    blocked: Vec<BlockedResource>,
    should_include_frames: bool,
    proxy: Option<String>,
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
}

impl ParsedRead {
    fn wants(&self, part: Part) -> bool {
        self.selection.parts().contains(part)
    }

    fn is_cacheable(&self) -> bool {
        self.headers.iter().all(|header| !header.is_credential())
            && self.cookies.is_empty()
            && self.profile.is_none()
            && self.actions.is_empty()
            && !self.max_age.is_zero()
    }

    fn carries_credentials(&self) -> bool {
        !self.cookies.is_empty()
            || self.headers.iter().any(RequestHeader::is_credential)
            || self.profile.is_some()
    }

    fn shown_headers(&self, received: &[(String, String)]) -> Vec<HeaderDto> {
        received
            .iter()
            .map(|(name, value)| {
                let is_secret =
                    name.eq_ignore_ascii_case("set-cookie") && self.carries_credentials();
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
            "address": self.address.as_str(),
            "can_render": self.can_render,
            "max_bytes": self.max_bytes,
            "render": self.render.as_str(),
            "selection": self.selection.canonical(),
            "headers": self.headers.iter().map(|header| (header.name(), header.value())).collect::<Vec<_>>(),
            "robots": self.robots == RobotsRule::Obey,
            "page": self.needs.needs_a_page(),
            "wait_for": self.wait_for,
            "viewport": [self.viewport.width, self.viewport.height],
            "block": self.blocked.iter().map(BlockedResource::as_str).collect::<Vec<_>>(),
            "frames": self.should_include_frames,
            "proxy": self.proxy,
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
        let deadline = read.timeout.map(|allowed| Instant::now() + allowed);
        let hashes = read.is_cacheable().then(|| self.hashes_of(&read));
        let mut intent = ReadIntent {
            key_id: read.caller.key_id(),
            address: read.address.clone(),
            parts: read.selection.parts().clone(),
            request_hash: hashes.as_ref().map(|hashes| hashes.for_anyone.clone()),
        };
        if let Some(hashes) = &hashes
            && let Some(served) = self
                .serve_from_cache(
                    &intent,
                    hashes,
                    read.max_age,
                    read.selection.should_inline_screenshot,
                )
                .await?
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
        if read.wants(Part::Metadata) {
            self.ask_the_site(&read, &mut progress).await;
        }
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
            ..
        } = taken;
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
        let may_ask_the_site = read.wants(Part::Metadata) && !self.deps.site_resolvers.is_empty();
        let steps = may_ask_the_site
            .then_some(ReadStep::Site)
            .into_iter()
            .chain(read.plan.steps().iter().copied());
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
        for (option, limit) in [
            ("limits.max_bytes", limits.max_bytes),
            ("limits.timeout_ms", limits.timeout_ms),
        ] {
            if limit == Some(0) {
                return Err(DomainError::validation(option, "must be at least 1"));
            }
        }
        check_page(&page)?;
        let selection = SelectionRules {
            extractor: &*self.deps.extractor,
            picker: &*self.deps.picker,
            max_part_chars: self.deps.settings.max_part_chars,
        }
        .parse(request.scope, &request.select, trail)?;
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
        let can_render = self.deps.renderer.can_render() && caller.can(Capability::Render);
        let browser = BrowserUse::of(&address, can_render);
        let render = match (RenderPolicy::asked(page.render), site) {
            (RenderPolicy::Automatic, Some(site))
                if (site.render != RenderPolicy::Required || caller.can(Capability::Render))
                    && ReadPlan::new(site.render, &needs, browser).is_ok() =>
            {
                site.render
            }
            (asked, _) => asked,
        };
        let plan = ReadPlan::new(render, &needs, browser)?;
        let address = if plan.only_drives_a_page() {
            address
        } else {
            address.without_fragment()
        };
        if render == RenderPolicy::Required
            || selection.parts().needs_browser()
            || needs.needs_a_page()
        {
            caller.require(Capability::Render)?;
        }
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
        Ok(ParsedRead {
            caller,
            address,
            scope,
            selection,
            needs,
            render,
            plan,
            can_render,
            headers,
            cookies,
            timeout: limits.timeout_ms.map(Duration::from_millis),
            max_bytes: limits.max_bytes,
            robots: if asked.ignore_robots {
                RobotsRule::Ignore
            } else {
                RobotsRule::Obey
            },
            max_age: limits
                .max_age_seconds
                .map_or(self.deps.settings.default_max_age, Duration::from_secs),
            max_cost: limits.max_cost.map(Cost::new),
            wait_for: page.wait_for,
            actions: page.actions,
            viewport: page.viewport.unwrap_or(Viewport::DESKTOP),
            profile: page.profile,
            blocked: page.block,
            should_include_frames: page.include_frames,
            proxy,
        })
    }

    async fn serve_from_cache(
        &self,
        intent: &ReadIntent,
        hashes: &RequestHashes,
        max_age: Duration,
        should_inline_screenshot: bool,
    ) -> Result<Option<ReadDto>> {
        let not_before = self.deps.clock.before_now(max_age);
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
            .filter(|_| should_inline_screenshot);
        Ok(Some(
            ReadDto::new(&record, Some(answer))
                .served_from(&source)
                .inlining_the_screenshot(inlined),
        ))
    }

    async fn ask_the_site(&self, read: &ParsedRead, progress: &mut Progress) {
        let cost = self.deps.settings.cost_of(ReadStep::Site);
        let is_enough =
            read.render != RenderPolicy::Required && read.needs.is_met_by_a_description();
        let cost_of_the_page = read
            .plan
            .steps()
            .first()
            .filter(|_| !is_enough)
            .map_or(Cost::FREE, |step| self.deps.settings.cost_of(*step));
        if !progress.hold.can_spend(cost + cost_of_the_page) {
            return;
        }
        progress.hold.spend(cost);
        for resolver in &self.deps.site_resolvers {
            let way = ReadWay::by(ReadStep::Site, Some(resolver.name()));
            let started = self.deps.clock.now();
            let outcome = within(progress.deadline, resolver.resolve(&read.address)).await;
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
            let shortfall = if is_enough {
                metadata.title.is_none().then_some(Shortfall::Title)
            } else {
                Some(Shortfall::Parts)
            };
            progress.trace.push(TraceStep::read(
                &way,
                shortfall,
                "the site described the address",
                elapsed_ms,
                cost,
            ));
            progress.site_metadata = Some(metadata.clone());
            if !read.needs.may_settle_for_a_description(read.render) {
                return;
            }
            let mut answer = ReadAnswer::default();
            for part in read.needs.beyond_a_description() {
                answer.note(
                    &format!("select.{}", part.as_str()),
                    SelectionGap::Unavailable,
                );
            }
            progress.answer = Some((
                way,
                StepAnswer {
                    final_address: read.address.clone(),
                    status: 200,
                    metadata: Some(metadata),
                    answer,
                    reuse: if is_enough {
                        Reuse::Anyone
                    } else {
                        Reuse::Nobody
                    },
                    shortfall,
                },
            ));
            return;
        }
        progress.hold.take_back(cost);
    }

    fn skip(progress: &mut Progress, step: ReadStep, reason: Skipped) {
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
            detail: detail.clone(),
            elapsed_ms: 0,
            cost: Cost::FREE,
        });
        if progress.answer.is_none() {
            progress.failure = Some(ReadFailure::new(code, detail));
        }
    }

    async fn take_step(&self, read: &ParsedRead, step: ReadStep, progress: &mut Progress) -> bool {
        let cost = self.deps.settings.cost_of(step);
        if !progress.hold.can_spend(cost) {
            Self::skip(progress, step, Skipped::TooExpensive);
            return false;
        }
        let time_left = progress
            .deadline
            .map(|deadline| deadline.saturating_duration_since(Instant::now()));
        if time_left.is_some_and(|left| left.is_zero()) {
            Self::skip(progress, step, Skipped::OutOfTime);
            return false;
        }
        progress.hold.spend(cost);
        let way = match step {
            ReadStep::Browser => ReadWay::by(step, self.deps.renderer.name().as_deref()),
            _ => step.into(),
        };
        let started = self.deps.clock.now();
        let outcome = match step {
            ReadStep::Site => return true,
            ReadStep::Partial | ReadStep::Fetch => {
                within(progress.deadline, self.fetch(read, step, time_left)).await
            }
            ReadStep::Browser => within(progress.deadline, self.render(read, time_left)).await,
        };
        let elapsed_ms =
            u64::try_from((self.deps.clock.now() - started).num_milliseconds()).unwrap_or(0);
        match outcome {
            Ok(mut answer) => {
                if let Some(described) = progress.site_metadata.clone() {
                    answer.metadata = answer
                        .metadata
                        .take()
                        .map(|read| described.filled_from(read));
                }
                progress.trace.push(TraceStep::read(
                    &way,
                    answer.shortfall,
                    format!("status {}", answer.status),
                    elapsed_ms,
                    cost,
                ));
                progress.answer = Some((way, answer));
                true
            }
            Err(failure) => {
                let is_final = failure.is_final();
                progress
                    .trace
                    .push(TraceStep::failed(&way, &failure, elapsed_ms, cost));
                let says_less = !failure.names_a_status()
                    && progress
                        .failure
                        .as_ref()
                        .is_some_and(ReadFailure::names_a_status);
                let has_read_the_page = progress
                    .answer
                    .as_ref()
                    .is_some_and(|(way, _)| way.step() != ReadStep::Site);
                if has_read_the_page {
                    return !is_final;
                }
                if is_final || (progress.answer.is_none() && !says_less) {
                    progress.failure = Some(failure);
                }
                if is_final {
                    progress.answer = None;
                }
                !is_final
            }
        }
    }

    async fn fetch(
        &self,
        read: &ParsedRead,
        step: ReadStep,
        time_left: Option<Duration>,
    ) -> StdResult<StepAnswer, ReadFailure> {
        let fetched = self
            .deps
            .fetcher
            .fetch(&DocumentRequest {
                address: read.address.clone(),
                scope: read.scope.clone(),
                extent: if step == ReadStep::Partial {
                    DocumentExtent::Partial
                } else {
                    DocumentExtent::Whole
                },
                headers: read.headers.clone(),
                cookies: read.cookies.clone(),
                timeout: time_left,
                max_bytes: read.max_bytes,
                robots: read.robots,
                proxy: read.proxy.clone(),
            })
            .await?;
        if !fetched.is_success() {
            return Err(ReadFailure::refused_with_status(fetched.status));
        }
        let response = HttpDto {
            headers: read.shown_headers(&fetched.headers),
            redirects: fetched.redirects,
            elapsed_ms: u64::try_from(fetched.elapsed.as_millis()).unwrap_or(u64::MAX),
            truncated: fetched.is_truncated,
        };
        let file = read.wants(Part::File).then(|| file_of(&fetched));
        let extracted = self.extract_from(read, &fetched).await?;
        let mut answer = self.answer(
            read,
            fetched.final_address,
            fetched.status,
            extracted,
            Some(response),
            fetched.reuse,
        );
        answer.answer.content_mut().file = file;
        Ok(answer)
    }

    async fn render(
        &self,
        read: &ParsedRead,
        time_left: Option<Duration>,
    ) -> StdResult<StepAnswer, ReadFailure> {
        let rendered = self
            .deps
            .renderer
            .render(&RenderRequest {
                address: read.address.clone(),
                scope: read.scope.clone(),
                headers: read.headers.clone(),
                cookies: read.cookies.clone(),
                timeout: time_left.unwrap_or(self.deps.settings.render_timeout),
                wait_for: read.wait_for.clone(),
                actions: read.actions.clone(),
                viewport: read.viewport,
                profile: read.profile.clone(),
                blocked: read.blocked.clone(),
                network: read
                    .selection
                    .network
                    .as_ref()
                    .map(|network| network.filter.clone()),
                picture: read.selection.picture,
                should_include_frames: read.should_include_frames,
                proxy: read.proxy.clone(),
                should_obey_robots: read.robots == RobotsRule::Obey,
                should_capture_accessibility: read.wants(Part::Accessibility),
            })
            .await?;
        if rendered.status >= 400 {
            return Err(ReadFailure::refused_with_status(rendered.status));
        }
        if read
            .max_bytes
            .is_some_and(|limit| rendered.content.len() as u64 > limit)
        {
            return Err(ReadFailure::new(
                FailureCode::TooLarge,
                "the rendered page is larger than the limit of this read",
            ));
        }
        let document = PageDocument {
            address: rendered.final_address.clone(),
            content: rendered.content,
            kind: DocumentKind::Markup,
        };
        let mut extracted = self.extract(read, &document).await?;
        if rendered.is_truncated {
            extracted.note_the_page_was_cut();
        }
        let response = read.wants(Part::Http).then(|| HttpDto {
            headers: read.shown_headers(&rendered.headers),
            redirects: rendered.redirects,
            elapsed_ms: u64::try_from(rendered.elapsed.as_millis()).unwrap_or(u64::MAX),
            truncated: rendered.is_truncated,
        });
        let mut answer = self.answer(
            read,
            rendered.final_address,
            rendered.status,
            extracted,
            response,
            rendered.reuse,
        );
        answer.shortfall = None;
        if let Some(exchanges) = rendered.network {
            let exchanges = self
                .shown_exchanges(read, exchanges, &mut answer.answer)
                .await;
            answer.answer.content_mut().network = Some(exchanges);
        }
        let content = answer.answer.content_mut();
        content.screenshot = rendered.screenshot.map(|image| ScreenshotDto {
            media_type: "image/png".to_owned(),
            bytes: 0,
            url: None,
            base64: Some(STANDARD.encode(image)),
        });
        content.accessibility = rendered.accessibility;
        Ok(answer)
    }

    async fn shown_exchanges(
        &self,
        read: &ParsedRead,
        exchanges: Vec<NetworkExchange>,
        answer: &mut ReadAnswer,
    ) -> Vec<ExchangeDto> {
        let Some(network) = &read.selection.network else {
            return Vec::new();
        };
        if network.filter.should_keep_bodies
            && exchanges.iter().any(|exchange| exchange.body.is_none())
        {
            answer.note(NETWORK_BODY, SelectionGap::Unavailable);
        }
        let Some(rules) = &network.fields else {
            return exchanges.into_iter().map(ExchangeDto::from).collect();
        };
        self.picked_exchanges(rules, exchanges, answer).await
    }

    async fn picked_exchanges(
        &self,
        rules: &FieldRules,
        mut exchanges: Vec<NetworkExchange>,
        answer: &mut ReadAnswer,
    ) -> Vec<ExchangeDto> {
        let mut whole_bodies = Vec::new();
        for (index, exchange) in exchanges.iter_mut().enumerate() {
            let Some(body) = exchange.body.take() else {
                continue;
            };
            if std::mem::take(&mut exchange.is_truncated) {
                answer.note(NETWORK_BODY, SelectionGap::Cut);
                continue;
            }
            whole_bodies.push((index, body));
        }
        let (places, documents): (Vec<usize>, Vec<String>) = whole_bodies.into_iter().unzip();
        let picked = self
            .deps
            .picker
            .pick(documents, rules, NETWORK_FIELDS)
            .await;
        let mut shown: Vec<ExchangeDto> = exchanges.into_iter().map(ExchangeDto::from).collect();
        for (place, picked) in places.into_iter().zip(picked) {
            match picked {
                Picked::NotData => answer.note(NETWORK_BODY, SelectionGap::NotJson),
                Picked::Values(values, notes) => {
                    shown[place].body = Some(values);
                    for note in notes {
                        answer.note(&note.option, note.gap);
                    }
                }
            }
        }
        shown
    }

    async fn extract_from(
        &self,
        read: &ParsedRead,
        fetched: &FetchedDocument,
    ) -> StdResult<ExtractedParts, ReadFailure> {
        let needs_no_page = read
            .selection
            .parts()
            .is_answered_without_reading_the_page();
        if needs_no_page && read.selection.extraction.trail.is_none() {
            return Ok(ExtractedParts::default());
        }
        match self.deps.decoder.decode(fetched).await {
            Ok(document) => self.extract(read, &document).await,
            Err(_) if needs_no_page => Ok(ExtractedParts::default()),
            Err(failure) => Err(failure),
        }
    }

    async fn extract(
        &self,
        read: &ParsedRead,
        document: &PageDocument,
    ) -> StdResult<ExtractedParts, ReadFailure> {
        self.deps
            .extractor
            .extract(document, &read.selection.extraction)
            .await
    }

    fn answer(
        &self,
        read: &ParsedRead,
        final_address: WebAddress,
        status: u16,
        extracted: ExtractedParts,
        response: Option<HttpDto>,
        reuse: Reuse,
    ) -> StepAnswer {
        let shortfall = shortfall_of(read.selection.parts(), &extracted);
        let is_gated = stands_before_the_content(&read.address, &final_address, &extracted);
        let mut extracted = extracted;
        let metadata = extracted.metadata.take();
        let mut answer = ReadAnswer::of(extracted, &read.selection.windows);
        if is_gated {
            answer.note("page", SelectionGap::Gated);
        }
        answer.content_mut().http = response.filter(|_| read.wants(Part::Http));
        StepAnswer {
            final_address,
            status,
            metadata,
            answer,
            reuse,
            shortfall,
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

fn file_of(fetched: &FetchedDocument) -> FileDto {
    let header = |wanted: &str| {
        fetched
            .headers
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
        fetched
            .final_address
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
        bytes: fetched.body.len() as u64,
        url: None,
        base64: Some(STANDARD.encode(&fetched.body)),
    }
}
