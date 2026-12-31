use std::collections::BTreeMap;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};

use crate::kernel::RetryAdvice;
use crate::reading::contract::{
    AssetDto, AssetKindDto, DataDto, ExchangeDto, FailureCodeDto, FailureDto, LinkDto, LinkKindDto,
    MatchesDto, MetadataDto, PartDto, ReadContentDto, ReadDto, ReadNoteCode, ReadNoteDto,
    ScreenshotDto, ShortfallDto, SnapshotPart, StepOutcomeDto, StepReasonDto, TraceStepDto,
};
use crate::reading::domain::{
    ExtractedParts, FailureCode, FoundPassages, LinkKind, NetworkExchange, PageLink, PageMetadata,
    PageResource, Part, ReadOutcome, ReadRecord, ResourceKind, RetainedText, SelectionGap,
    SelectionNote, Shortfall, Sourced, StepReason, StructuredData, TextCut, TextWindow,
    TraceOutcome, TraceStep,
};

use super::selection::TextWindows;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct ReadAnswer {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    retained: BTreeMap<SnapshotPart, RetainedText>,
    pub(super) content: Option<ReadContentDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) notes: Vec<ReadNoteDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) trail: Vec<String>,
}

impl ReadDto {
    pub(super) fn new(record: &ReadRecord, answer: Option<ReadAnswer>) -> Self {
        let ReadAnswer {
            content,
            notes,
            trail,
            ..
        } = answer.unwrap_or_default();
        let (via, failure, cached_from) = match record.outcome() {
            ReadOutcome::Resolved { way, .. } => (Some(way.to_string()), None, None),
            ReadOutcome::ServedFromCache { source, .. } => (None, None, Some(source.to_string())),
            ReadOutcome::Failed(failure) => (
                None,
                Some(FailureDto {
                    code: failure.code().into(),
                    detail: failure.detail().to_owned(),
                    retry: record.retry().unwrap_or(RetryAdvice::Never),
                    retry_after_seconds: None,
                    errors: Vec::new(),
                }),
                None,
            ),
        };
        let id = record.id().to_string();
        Self {
            ok: failure.is_none(),
            url: record.intent().address.as_str().to_owned(),
            final_url: record
                .content()
                .map(|content| content.final_address.as_str().to_owned()),
            status: record.content().map(|content| content.status),
            via,
            cached: cached_from.is_some(),
            cached_from,
            cached_at: None,
            cost: record.effort().cost.units(),
            elapsed_ms: record.effort().elapsed_ms,
            recorded_at: record.recorded_at().to_rfc3339(),
            failure,
            content: record
                .content()
                .and(content)
                .map(|content| content.linking_what_is_stored_with(&id)),
            notes,
            trail,
            trace: record
                .effort()
                .trace
                .iter()
                .map(TraceStepDto::from)
                .collect(),
            id,
        }
    }

    pub fn served_from(mut self, source: &ReadRecord) -> Self {
        if let ReadOutcome::Resolved { way, .. } = source.outcome() {
            self.via = Some(way.to_string());
        }
        self.cached_at = Some(source.recorded_at().to_rfc3339());
        self
    }

    pub fn inlining_the_screenshot(mut self, inlined: Option<String>) -> Self {
        if let Some(screenshot) = self
            .content
            .as_mut()
            .and_then(|content| content.screenshot.as_mut())
        {
            screenshot.base64 = inlined;
        }
        self
    }
}

impl ScreenshotDto {
    pub(super) fn png(image: impl AsRef<[u8]>) -> Self {
        let image = image.as_ref();
        Self {
            media_type: "image/png".to_owned(),
            bytes: image.len() as u64,
            url: None,
            base64: Some(STANDARD.encode(image)),
        }
    }
}

impl ReadContentDto {
    pub fn inlined_screenshot(&self) -> Option<String> {
        self.screenshot
            .as_ref()
            .and_then(|screenshot| screenshot.base64.clone())
    }

    fn linking_what_is_stored_with(mut self, read_id: &str) -> Self {
        if let Some(file) = self.file.as_mut() {
            file.base64 = None;
            file.url = Some(format!("/v1/reads/{read_id}/file"));
        }
        if let Some(screenshot) = self.screenshot.as_mut() {
            screenshot.base64 = None;
            screenshot.url = Some(format!("/v1/reads/{read_id}/screenshot"));
        }
        self
    }
}

impl From<StepReason> for StepReasonDto {
    fn from(reason: StepReason) -> Self {
        match reason {
            StepReason::Shortfall(shortfall) => Self::Shortfall(match shortfall {
                Shortfall::Selection => ShortfallDto::MissingSelection,
                Shortfall::Text => ShortfallDto::MissingText,
                Shortfall::Title => ShortfallDto::MissingTitle,
                Shortfall::Parts => ShortfallDto::MissingParts,
            }),
            StepReason::Failure(code) => Self::Failure(code.into()),
        }
    }
}

impl From<FailureCode> for FailureCodeDto {
    fn from(code: FailureCode) -> Self {
        match code {
            FailureCode::BlockedAddress => Self::BlockedAddress,
            FailureCode::RobotsDisallowed => Self::RobotsDisallowed,
            FailureCode::Timeout => Self::Timeout,
            FailureCode::TooLarge => Self::TooLarge,
            FailureCode::HttpError => Self::HttpError,
            FailureCode::Unreachable => Self::Unreachable,
            FailureCode::UnsupportedContent => Self::UnsupportedContent,
            FailureCode::InvalidSelection => Self::InvalidSelection,
            FailureCode::BudgetExceeded => Self::BudgetExceeded,
            FailureCode::RenderUnavailable => Self::RenderUnavailable,
            FailureCode::ActionFailed => Self::ActionFailed,
            FailureCode::ProfileBusy => Self::ProfileBusy,
        }
    }
}

impl From<&TraceStep> for TraceStepDto {
    fn from(step: &TraceStep) -> Self {
        Self {
            step: step.step.clone(),
            outcome: match step.outcome {
                TraceOutcome::Answered => StepOutcomeDto::Answered,
                TraceOutcome::Insufficient => StepOutcomeDto::Insufficient,
                TraceOutcome::Failed => StepOutcomeDto::Failed,
                TraceOutcome::Skipped => StepOutcomeDto::Skipped,
            },
            reason: step.reason.map(StepReasonDto::from),
            detail: step.detail.clone(),
            elapsed_ms: step.elapsed_ms,
            cost: step.cost.units(),
        }
    }
}

impl From<PageMetadata> for MetadataDto {
    fn from(metadata: PageMetadata) -> Self {
        let mut sources = BTreeMap::new();
        Self {
            title: told(&mut sources, "title", metadata.title),
            description: told(&mut sources, "description", metadata.description),
            site_name: told(&mut sources, "site_name", metadata.site_name),
            image: told(&mut sources, "image", metadata.image),
            icon: told(&mut sources, "icon", metadata.icon),
            author: told(&mut sources, "author", metadata.author),
            language: metadata.language,
            canonical: metadata
                .canonical
                .map(|address| address.as_str().to_owned()),
            published_at: metadata.published_at,
            sources,
        }
    }
}

fn told<T: ToString>(
    sources: &mut BTreeMap<String, String>,
    name: &str,
    sourced: Option<Sourced<T>>,
) -> Option<String> {
    let sourced = sourced?;
    sources.insert(name.to_owned(), sourced.source.into());
    Some(sourced.value.to_string())
}

impl From<PageLink> for LinkDto {
    fn from(link: PageLink) -> Self {
        Self {
            url: link.address.as_str().to_owned(),
            text: link.text,
            rel: link.rel,
            kind: match link.kind {
                LinkKind::Anchor => LinkKindDto::Anchor,
                LinkKind::Canonical => LinkKindDto::Canonical,
                LinkKind::Alternate => LinkKindDto::Alternate,
                LinkKind::Feed => LinkKindDto::Feed,
                LinkKind::Sitemap => LinkKindDto::Sitemap,
                LinkKind::Resource => LinkKindDto::Resource,
            },
            same_site: link.is_same_site,
        }
    }
}

impl From<StructuredData> for DataDto {
    fn from(data: StructuredData) -> Self {
        Self {
            linked_data: data.linked_data,
            open_graph: data.open_graph,
            twitter: data.twitter,
        }
    }
}

impl From<PageResource> for AssetDto {
    fn from(resource: PageResource) -> Self {
        Self {
            url: resource.address.as_str().to_owned(),
            kind: match resource.kind {
                ResourceKind::Stylesheet => AssetKindDto::Stylesheet,
                ResourceKind::Script => AssetKindDto::Script,
            },
        }
    }
}

impl From<&NetworkExchange> for ExchangeDto {
    fn from(exchange: &NetworkExchange) -> Self {
        Self {
            url: exchange.address.clone(),
            method: exchange.method.clone(),
            status: exchange.status,
            resource_kind: exchange.resource_kind.clone(),
            content_type: exchange.content_type.clone(),
            body: None,
            truncated: false,
        }
    }
}

impl From<Part> for PartDto {
    fn from(part: Part) -> Self {
        match part {
            Part::Metadata => Self::Metadata,
            Part::Text => Self::Text,
            Part::Markdown => Self::Markdown,
            Part::Html => Self::Html,
            Part::Links => Self::Links,
            Part::Data => Self::Data,
            Part::Assets => Self::Assets,
            Part::Http => Self::Http,
            Part::Matches => Self::Matches,
            Part::Fields => Self::Fields,
            Part::Screenshot => Self::Screenshot,
            Part::Network => Self::Network,
            Part::Accessibility => Self::Accessibility,
            Part::File => Self::File,
        }
    }
}

impl From<PartDto> for Part {
    fn from(part: PartDto) -> Self {
        match part {
            PartDto::Metadata => Self::Metadata,
            PartDto::Text => Self::Text,
            PartDto::Markdown => Self::Markdown,
            PartDto::Html => Self::Html,
            PartDto::Links => Self::Links,
            PartDto::Data => Self::Data,
            PartDto::Assets => Self::Assets,
            PartDto::Http => Self::Http,
            PartDto::Matches => Self::Matches,
            PartDto::Fields => Self::Fields,
            PartDto::Screenshot => Self::Screenshot,
            PartDto::Network => Self::Network,
            PartDto::Accessibility => Self::Accessibility,
            PartDto::File => Self::File,
        }
    }
}

impl From<FoundPassages> for MatchesDto {
    fn from(found: FoundPassages) -> Self {
        match found {
            FoundPassages::One(passages) => Self::One(passages),
            FoundPassages::Named(passages) => Self::Named(passages),
        }
    }
}

impl From<SelectionNote> for ReadNoteDto {
    fn from(note: SelectionNote) -> Self {
        Self {
            option: note.option,
            code: match note.gap {
                SelectionGap::NoMatch => ReadNoteCode::NoMatch,
                SelectionGap::NotANumber => ReadNoteCode::NotANumber,
                SelectionGap::Placeholder => ReadNoteCode::Placeholder,
                SelectionGap::NoArticle => ReadNoteCode::NoArticle,
                SelectionGap::Cut => ReadNoteCode::Cut,
                SelectionGap::PageCut => ReadNoteCode::PageCut,
                SelectionGap::NotMarkup => ReadNoteCode::NotMarkup,
                SelectionGap::NotJson => ReadNoteCode::NotJson,
                SelectionGap::Unavailable => ReadNoteCode::Unavailable,
                SelectionGap::Gated => ReadNoteCode::Gated,
            },
            total_chars: None,
            retained_chars: None,
            offset: None,
            returned_chars: None,
            next_offset: None,
        }
    }
}

impl ReadAnswer {
    pub(super) fn of(extracted: ExtractedParts, windows: &TextWindows) -> Self {
        let mut notes: Vec<ReadNoteDto> =
            extracted.notes.into_iter().map(ReadNoteDto::from).collect();
        let mut retained = BTreeMap::new();
        let mut shown = |part: SnapshotPart, whole: Option<String>, window: TextWindow| {
            whole.map(|text| {
                let retained_chars = windows.snapshot_chars.map(|limit| {
                    let prefix = RetainedText::prefix_of(&text, limit);
                    let chars = prefix.chars();
                    retained.insert(part, prefix);
                    chars
                });
                let (piece, cut) = window.cut(text);
                notes.extend(cut.map(|cut| part.note_of(cut, retained_chars)));
                piece
            })
        };
        let text = shown(SnapshotPart::Text, extracted.text, windows.text);
        let markdown = shown(SnapshotPart::Markdown, extracted.markdown, windows.markdown);
        let html = shown(SnapshotPart::Html, extracted.html, windows.html);
        Self {
            retained,
            content: Some(ReadContentDto {
                metadata: extracted.metadata.map(MetadataDto::from),
                text,
                markdown,
                html,
                links: extracted
                    .links
                    .map(|links| links.into_iter().map(LinkDto::from).collect()),
                data: extracted.data.map(DataDto::from),
                assets: extracted
                    .assets
                    .map(|assets| assets.into_iter().map(AssetDto::from).collect()),
                matches: extracted.matches.map(MatchesDto::from),
                fields: extracted.fields,
                ..ReadContentDto::default()
            }),
            notes,
            trail: extracted
                .trail
                .unwrap_or_default()
                .iter()
                .map(ToString::to_string)
                .collect(),
        }
    }

    pub(super) fn snapshot(mut self, part: SnapshotPart, window: TextWindow) -> Option<Self> {
        let retained = self.retained.remove(&part)?;
        let retained_chars = retained.chars();
        let (piece, cut) = window.cut_retained(retained);
        let mut content = ReadContentDto::default();
        match part {
            SnapshotPart::Text => content.text = Some(piece),
            SnapshotPart::Markdown => content.markdown = Some(piece),
            SnapshotPart::Html => content.html = Some(piece),
        }
        self.notes.retain(|note| {
            !note.option.starts_with("select.")
                || (note.option.starts_with(part.option()) && note.offset.is_none())
        });
        self.notes
            .extend(cut.map(|cut| part.note_of(cut, Some(retained_chars))));
        Some(Self {
            content: Some(content),
            notes: self.notes,
            ..Self::default()
        })
    }

    pub(super) fn keeps_every_text(&self) -> bool {
        let Some(content) = &self.content else {
            return true;
        };
        [
            (SnapshotPart::Text, &content.text),
            (SnapshotPart::Markdown, &content.markdown),
            (SnapshotPart::Html, &content.html),
        ]
        .iter()
        .all(|(part, shown)| shown.is_none() || self.retained.contains_key(part))
    }

    pub(super) fn note(&mut self, option: &str, gap: SelectionGap) {
        let note = ReadNoteDto::from(SelectionNote::new(option, gap));
        if !self.notes.contains(&note) {
            self.notes.push(note);
        }
    }

    pub(super) fn content_mut(&mut self) -> &mut ReadContentDto {
        self.content.get_or_insert_default()
    }
}

impl SnapshotPart {
    fn note_of(self, cut: TextCut, retained_chars: Option<usize>) -> ReadNoteDto {
        ReadNoteDto {
            option: self.option().to_owned(),
            code: ReadNoteCode::Cut,
            total_chars: Some(cut.total),
            retained_chars,
            offset: Some(cut.offset),
            returned_chars: Some(cut.returned),
            next_offset: cut.next,
        }
    }
}
