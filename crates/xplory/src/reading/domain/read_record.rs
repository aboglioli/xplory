use async_trait::async_trait;
use chrono::{DateTime, Utc};
use eventuary::{AggregateVersion, Changes, EventCollector, OrganizationId};
use xplory_address::WebAddress;

use crate::access::contract::{Cost, KeyId};
use crate::kernel::{Clock, DomainError, IdGenerator, Result, RetryAdvice};
use crate::reading::contract::{
    ReadFailed, ReadId, ReadResolved, ReadServedFromCache, TraceStepPayload,
};

use super::body_store::BodyDigest;
use super::read_failure::{FailureCode, ReadFailure};
use super::read_plan::{ReadStep, ReadWay, Shortfall};
use super::requested_parts::RequestedParts;

#[async_trait]
pub trait ReadRecordRepository: ReadRetention {
    async fn find(&self, id: &ReadId) -> Result<Option<ReadRecord>>;
    async fn find_fresh(
        &self,
        request_hash: &RequestHash,
        not_before: DateTime<Utc>,
    ) -> Result<Option<ReadRecord>>;
    async fn search(&self, query: &ReadRecordQuery) -> Result<Vec<ReadRecord>>;
    async fn save(&self, record: &mut ReadRecord) -> Result<()>;
}

#[async_trait]
pub trait ReadRetention: Send + Sync {
    async fn expire(&self, before: DateTime<Utc>, limit: usize) -> Result<usize>;
    async fn referenced(&self, digests: &[BodyDigest]) -> Result<Vec<BodyDigest>>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadRecordQuery {
    pub key_id: Option<KeyId>,
    pub before: Option<ReadId>,
    pub limit: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RequestHash(String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceStep {
    pub step: String,
    pub outcome: TraceOutcome,
    pub reason: Option<StepReason>,
    pub chosen_by: Option<String>,
    pub judged_by: Option<String>,
    pub detail: String,
    pub elapsed_ms: u64,
    pub cost: Cost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepReason {
    Shortfall(Shortfall),
    Failure(FailureCode),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TraceOutcome {
    Answered,
    Insufficient,
    Failed,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredContent {
    pub final_address: WebAddress,
    pub status: u16,
    pub digest: BodyDigest,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadOutcome {
    Resolved {
        way: ReadWay,
        content: StoredContent,
    },
    Failed(ReadFailure),
    ServedFromCache {
        source: ReadId,
        content: StoredContent,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadIntent {
    pub key_id: KeyId,
    pub address: WebAddress,
    pub parts: RequestedParts,
    pub request_hash: Option<RequestHash>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadEffort {
    pub cost: Cost,
    pub elapsed_ms: u64,
    pub trace: Vec<TraceStep>,
}

pub struct ReadRecord {
    id: ReadId,
    intent: ReadIntent,
    outcome: ReadOutcome,
    effort: ReadEffort,
    recorded_at: DateTime<Utc>,
    events: EventCollector,
}

pub struct RestoreReadRecord {
    pub id: ReadId,
    pub intent: ReadIntent,
    pub outcome: ReadOutcome,
    pub effort: ReadEffort,
    pub recorded_at: DateTime<Utc>,
    pub version: AggregateVersion,
}

impl RequestHash {
    pub fn new(text: &str) -> Result<Self> {
        if !(16..=128).contains(&text.len()) || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(DomainError::validation(
                "request_hash",
                "is not a request hash",
            ));
        }
        Ok(Self(text.to_ascii_lowercase()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TraceOutcome {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Answered => "answered",
            Self::Insufficient => "insufficient",
            Self::Failed => "failed",
            Self::Skipped => "skipped",
        }
    }

    pub fn new(text: &str) -> Result<Self> {
        [
            Self::Answered,
            Self::Insufficient,
            Self::Failed,
            Self::Skipped,
        ]
        .into_iter()
        .find(|outcome| outcome.as_str() == text)
        .ok_or_else(|| DomainError::validation("trace", "holds an unknown outcome"))
    }
}

impl StepReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Shortfall(shortfall) => shortfall.as_str(),
            Self::Failure(code) => code.as_str(),
        }
    }

    pub fn new(text: &str) -> Result<Self> {
        let shortfalls = Shortfall::ALL.into_iter().map(Self::Shortfall);
        let failures = FailureCode::ALL.into_iter().map(Self::Failure);
        shortfalls
            .chain(failures)
            .find(|reason| reason.as_str() == text)
            .ok_or_else(|| DomainError::validation("trace", "holds an unknown reason"))
    }
}

impl TraceStep {
    pub fn read(
        way: &ReadWay,
        shortfall: Option<Shortfall>,
        detail: impl Into<String>,
        elapsed_ms: u64,
        cost: Cost,
    ) -> Self {
        Self {
            step: way.to_string(),
            outcome: match shortfall {
                None => TraceOutcome::Answered,
                Some(_) => TraceOutcome::Insufficient,
            },
            reason: shortfall.map(StepReason::Shortfall),
            chosen_by: None,
            judged_by: None,
            detail: detail.into(),
            elapsed_ms,
            cost,
        }
    }

    pub fn failed(way: &ReadWay, failure: &ReadFailure, elapsed_ms: u64, cost: Cost) -> Self {
        Self {
            step: way.to_string(),
            outcome: TraceOutcome::Failed,
            reason: Some(StepReason::Failure(failure.code())),
            chosen_by: None,
            judged_by: None,
            detail: failure.to_string(),
            elapsed_ms,
            cost,
        }
    }

    pub fn chosen_by(self, heuristic: Option<&str>) -> Self {
        Self {
            chosen_by: heuristic.map(str::to_owned),
            ..self
        }
    }

    pub fn judged_by(self, heuristic: Option<&str>) -> Self {
        Self {
            judged_by: heuristic.map(str::to_owned),
            ..self
        }
    }

    fn payload(&self) -> TraceStepPayload {
        TraceStepPayload {
            step: self.step.clone(),
            outcome: self.outcome.as_str().to_owned(),
            reason: self.reason.map(|reason| reason.as_str().to_owned()),
            chosen_by: self.chosen_by.clone(),
            judged_by: self.judged_by.clone(),
            detail: self.detail.clone(),
            elapsed_ms: self.elapsed_ms,
            cost: self.cost.units(),
        }
    }
}

impl ReadRecord {
    pub fn resolve(
        intent: ReadIntent,
        way: impl Into<ReadWay>,
        content: StoredContent,
        effort: ReadEffort,
        ids: &dyn IdGenerator,
        clock: &dyn Clock,
    ) -> Result<Self> {
        let way = way.into();
        let id = ReadId::generate(ids);
        let now = clock.now();
        let mut events = EventCollector::new(OrganizationId::platform());
        events.record(
            ReadResolved {
                read_id: id,
                key_id: intent.key_id,
                address: intent.address.as_str().to_owned(),
                final_address: content.final_address.as_str().to_owned(),
                parts: part_names(&intent.parts),
                step: way.to_string(),
                status: content.status,
                content_digest: content.digest.as_str().to_owned(),
                content_bytes: content.bytes,
                request_hash: intent
                    .request_hash
                    .as_ref()
                    .map(|hash| hash.as_str().to_owned()),
                cost: effort.cost.units(),
                elapsed_ms: effort.elapsed_ms,
                trace: effort.trace.iter().map(TraceStep::payload).collect(),
                resolved_at: now,
            },
            now,
        )?;
        Ok(Self {
            id,
            intent,
            outcome: ReadOutcome::Resolved { way, content },
            effort,
            recorded_at: now,
            events,
        })
    }

    pub fn fail(
        intent: ReadIntent,
        failure: ReadFailure,
        effort: ReadEffort,
        ids: &dyn IdGenerator,
        clock: &dyn Clock,
    ) -> Result<Self> {
        let id = ReadId::generate(ids);
        let now = clock.now();
        let mut events = EventCollector::new(OrganizationId::platform());
        events.record(
            ReadFailed {
                read_id: id,
                key_id: intent.key_id,
                address: intent.address.as_str().to_owned(),
                parts: part_names(&intent.parts),
                failure_code: failure.code().as_str().to_owned(),
                failure_detail: failure.detail().to_owned(),
                cost: effort.cost.units(),
                elapsed_ms: effort.elapsed_ms,
                trace: effort.trace.iter().map(TraceStep::payload).collect(),
                failed_at: now,
            },
            now,
        )?;
        Ok(Self {
            id,
            intent,
            outcome: ReadOutcome::Failed(failure),
            effort,
            recorded_at: now,
            events,
        })
    }

    pub fn serve_from_cache(
        intent: ReadIntent,
        source: &ReadRecord,
        ids: &dyn IdGenerator,
        clock: &dyn Clock,
    ) -> Result<Self> {
        let Some(request_hash) = intent.request_hash.clone() else {
            return Err(DomainError::conflict(
                "a read without a request hash cannot be served from cache",
            ));
        };
        let (ReadOutcome::Resolved { content, .. } | ReadOutcome::ServedFromCache { content, .. }) =
            &source.outcome
        else {
            return Err(DomainError::conflict(
                "a failed read cannot be served from cache",
            ));
        };
        let id = ReadId::generate(ids);
        let now = clock.now();
        let mut events = EventCollector::new(OrganizationId::platform());
        events.record(
            ReadServedFromCache {
                read_id: id,
                key_id: intent.key_id,
                address: intent.address.as_str().to_owned(),
                final_address: content.final_address.as_str().to_owned(),
                parts: part_names(&intent.parts),
                source_read_id: source.id,
                status: content.status,
                content_digest: content.digest.as_str().to_owned(),
                content_bytes: content.bytes,
                request_hash: request_hash.as_str().to_owned(),
                served_at: now,
            },
            now,
        )?;
        Ok(Self {
            id,
            intent,
            outcome: ReadOutcome::ServedFromCache {
                source: source.id,
                content: content.clone(),
            },
            effort: ReadEffort {
                cost: Cost::FREE,
                elapsed_ms: 0,
                trace: vec![TraceStep {
                    step: "cache".to_owned(),
                    outcome: TraceOutcome::Answered,
                    reason: None,
                    chosen_by: None,
                    judged_by: None,
                    detail: format!("served from the read {}", source.id),
                    elapsed_ms: 0,
                    cost: Cost::FREE,
                }],
            },
            recorded_at: now,
            events,
        })
    }

    pub fn new(restore: RestoreReadRecord) -> Result<Self> {
        Ok(Self {
            id: restore.id,
            intent: restore.intent,
            outcome: restore.outcome,
            effort: restore.effort,
            recorded_at: restore.recorded_at,
            events: EventCollector::restored(OrganizationId::platform(), restore.version)?,
        })
    }

    pub fn take_changes(&mut self) -> Option<Changes> {
        self.events.take_changes()
    }

    pub fn id(&self) -> ReadId {
        self.id
    }

    pub fn intent(&self) -> &ReadIntent {
        &self.intent
    }

    pub fn outcome(&self) -> &ReadOutcome {
        &self.outcome
    }

    pub fn effort(&self) -> &ReadEffort {
        &self.effort
    }

    pub fn recorded_at(&self) -> DateTime<Utc> {
        self.recorded_at
    }

    pub fn content(&self) -> Option<&StoredContent> {
        match &self.outcome {
            ReadOutcome::Resolved { content, .. }
            | ReadOutcome::ServedFromCache { content, .. } => Some(content),
            ReadOutcome::Failed(_) => None,
        }
    }

    pub fn retry(&self) -> Option<RetryAdvice> {
        let ReadOutcome::Failed(failure) = &self.outcome else {
            return None;
        };
        let has_tried_a_browser = self
            .effort
            .trace
            .iter()
            .any(|step| step.step.starts_with(ReadStep::Browser.as_str()));
        Some(failure.retry(has_tried_a_browser))
    }

    pub fn is_readable_by(&self, key_id: KeyId, is_admin: bool) -> bool {
        is_admin || self.intent.key_id == key_id
    }
}

fn part_names(parts: &RequestedParts) -> Vec<String> {
    parts.iter().map(|part| part.as_str().to_owned()).collect()
}

#[cfg(test)]
mod tests {
    use crate::reading::domain::ReadStep;
    use uuid::Uuid;

    use crate::kernel::{MemoryClock, MemoryIdGenerator};
    use crate::reading::domain::{FailureCode, Part};

    use super::*;

    fn clock() -> MemoryClock {
        MemoryClock::at("2026-12-21T10:00:00Z".parse().unwrap())
    }

    fn intent(request_hash: Option<&str>) -> ReadIntent {
        ReadIntent {
            key_id: KeyId::new(Uuid::from_u128(9)),
            address: WebAddress::new("https://example.com/a").unwrap(),
            parts: RequestedParts::new([Part::Metadata, Part::Markdown]).unwrap(),
            request_hash: request_hash.map(|hash| RequestHash::new(hash).unwrap()),
        }
    }

    fn content() -> StoredContent {
        StoredContent {
            final_address: WebAddress::new("https://example.com/b").unwrap(),
            status: 200,
            digest: BodyDigest::new(&"ab".repeat(32)).unwrap(),
            bytes: 1234,
        }
    }

    fn effort() -> ReadEffort {
        ReadEffort {
            cost: Cost::new(1),
            elapsed_ms: 80,
            trace: vec![TraceStep {
                step: "fetch".to_owned(),
                outcome: TraceOutcome::Answered,
                reason: None,
                chosen_by: None,
                judged_by: None,
                detail: "200".to_owned(),
                elapsed_ms: 80,
                cost: Cost::new(1),
            }],
        }
    }

    #[test]
    fn resolving_records_everything_about_the_read() {
        let hash = "cd".repeat(32);
        let mut record = ReadRecord::resolve(
            intent(Some(&hash)),
            ReadStep::Fetch,
            content(),
            effort(),
            &MemoryIdGenerator::new(),
            &clock(),
        )
        .unwrap();
        let changes = record.take_changes().unwrap();
        assert_eq!(changes.events().len(), 1);
        assert_eq!(changes.events()[0].topic().to_string(), "read.resolved");
        let payload: ReadResolved = changes.events()[0].payload().to_json().unwrap();
        assert_eq!(payload.read_id, record.id());
        assert_eq!(payload.address, "https://example.com/a");
        assert_eq!(payload.final_address, "https://example.com/b");
        assert_eq!(payload.parts, vec!["metadata", "markdown"]);
        assert_eq!(payload.step, "fetch");
        assert_eq!(payload.content_bytes, 1234);
        assert_eq!(payload.request_hash, Some(hash));
        assert_eq!(payload.trace[0].outcome, "answered");
    }

    #[test]
    fn failing_records_the_failure_code() {
        let mut record = ReadRecord::fail(
            intent(None),
            ReadFailure::new(FailureCode::BlockedAddress, "private"),
            effort(),
            &MemoryIdGenerator::new(),
            &clock(),
        )
        .unwrap();
        let changes = record.take_changes().unwrap();
        assert_eq!(changes.events()[0].topic().to_string(), "read.failed");
        let payload: ReadFailed = changes.events()[0].payload().to_json().unwrap();
        assert_eq!(payload.failure_code, "blocked_address");
        assert!(record.content().is_none());
    }

    #[test]
    fn a_cached_answer_names_its_source_and_costs_nothing() {
        let hash = "cd".repeat(32);
        let ids = MemoryIdGenerator::new();
        let source = ReadRecord::resolve(
            intent(Some(&hash)),
            ReadStep::Fetch,
            content(),
            effort(),
            &ids,
            &clock(),
        )
        .unwrap();
        let mut served =
            ReadRecord::serve_from_cache(intent(Some(&hash)), &source, &ids, &clock()).unwrap();
        let changes = served.take_changes().unwrap();
        assert_eq!(
            changes.events()[0].topic().to_string(),
            "read.served_from_cache"
        );
        let payload: ReadServedFromCache = changes.events()[0].payload().to_json().unwrap();
        assert_eq!(payload.source_read_id, source.id());
        assert_eq!(served.effort().cost, Cost::FREE);
        assert_eq!(served.content(), source.content());
    }

    #[test]
    fn a_failed_or_unhashed_read_is_never_served_from_cache() {
        let hash = "cd".repeat(32);
        let ids = MemoryIdGenerator::new();
        let failed = ReadRecord::fail(
            intent(Some(&hash)),
            ReadFailure::new(FailureCode::Timeout, "slow"),
            effort(),
            &ids,
            &clock(),
        )
        .unwrap();
        assert!(
            ReadRecord::serve_from_cache(intent(Some(&hash)), &failed, &ids, &clock()).is_err()
        );
        let resolved = ReadRecord::resolve(
            intent(None),
            ReadStep::Fetch,
            content(),
            effort(),
            &ids,
            &clock(),
        )
        .unwrap();
        assert!(ReadRecord::serve_from_cache(intent(None), &resolved, &ids, &clock()).is_err());
    }

    #[test]
    fn a_record_is_readable_by_its_key_and_by_an_administrator() {
        let record = ReadRecord::resolve(
            intent(None),
            ReadStep::Fetch,
            content(),
            effort(),
            &MemoryIdGenerator::new(),
            &clock(),
        )
        .unwrap();
        assert!(record.is_readable_by(KeyId::new(Uuid::from_u128(9)), false));
        assert!(!record.is_readable_by(KeyId::new(Uuid::from_u128(10)), false));
        assert!(record.is_readable_by(KeyId::new(Uuid::from_u128(10)), true));
    }
}
