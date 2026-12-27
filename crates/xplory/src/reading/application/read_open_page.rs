use std::collections::BTreeMap;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Serialize;

use crate::access::contract::{Caller, Capability};
use crate::kernel::{DomainError, Result};
use crate::reading::domain::{
    ContentSelection, DocumentExtractor, DocumentKind, ExtractionRequest, OpenPageReader,
    PageDocument, PagePicture, Part,
};

use super::read_dto::{ReadContentDto, ScreenshotDto, WantedPart};
use super::read_page::{
    FieldSpec, SelectOptions, check_selection, field_rules, parts_named_by_the_selection,
    requested_parts,
};
use super::read_settings::ReadSettings;

#[derive(Debug, Clone)]
pub struct ReadOpenPageCommand {
    pub caller: Caller,
    pub session_id: String,
    pub want: Vec<WantedPart>,
    pub include: Option<String>,
    pub exclude: Option<String>,
    pub should_keep_main_content_only: bool,
    pub query: Option<String>,
    pub fields: Option<BTreeMap<String, FieldSpec>>,
    pub max_chars: Option<usize>,
    pub offset: usize,
    pub should_capture_full_page: bool,
}

/// A read of an open page whose request is valid.
pub struct OpenPageRead {
    caller: Caller,
    session_id: String,
    extraction: ExtractionRequest,
    picture: Option<PagePicture>,
    max_chars: usize,
    offset: usize,
}

/// The page a session has open, in the same shape as the `content` of a read.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OpenPageDto {
    /// The address the page is at now.
    pub url: String,
    pub content: ReadContentDto,
}

pub struct ReadOpenPage {
    pages: Arc<dyn OpenPageReader>,
    extractor: Arc<dyn DocumentExtractor>,
    settings: ReadSettings,
}

impl ReadOpenPageCommand {
    pub fn new(
        caller: Caller,
        session_id: String,
        want: Vec<WantedPart>,
        select: SelectOptions,
        should_capture_full_page: bool,
    ) -> Self {
        Self {
            caller,
            session_id,
            want,
            include: select.include,
            exclude: select.exclude,
            should_keep_main_content_only: select.main_content,
            query: select.query,
            fields: select.fields,
            max_chars: select.max_chars,
            offset: select.offset,
            should_capture_full_page,
        }
    }

    pub fn asks_for_something(&self) -> bool {
        !self.want.is_empty()
            || self.fields.is_some()
            || self.query.is_some()
            || self.include.is_some()
            || self.exclude.is_some()
            || self.should_keep_main_content_only
            || self.max_chars.is_some()
            || self.offset > 0
            || self.should_capture_full_page
    }
}

impl ReadOpenPage {
    pub fn new(
        pages: Arc<dyn OpenPageReader>,
        extractor: Arc<dyn DocumentExtractor>,
        settings: ReadSettings,
    ) -> Self {
        Self {
            pages,
            extractor,
            settings,
        }
    }

    pub async fn execute(&self, command: ReadOpenPageCommand) -> Result<OpenPageDto> {
        self.take(self.check(command)?).await
    }

    pub fn check(&self, command: ReadOpenPageCommand) -> Result<OpenPageRead> {
        command.caller.require(Capability::Render)?;
        let fields = command.fields.as_ref().map(field_rules).transpose()?;
        let mut named = parts_named_by_the_selection(fields.as_ref(), command.query.as_deref());
        if command.should_capture_full_page {
            named.push((Part::Screenshot, "page.full_page"));
        }
        let parts = requested_parts(&command.want, &named)?;
        if let Some(part) = [Part::Http, Part::Network, Part::Accessibility, Part::File]
            .into_iter()
            .find(|part| parts.contains(*part))
        {
            return Err(DomainError::validation(
                "want",
                format!(
                    "a session cannot answer {}; ask for it in a read",
                    part.as_str()
                ),
            ));
        }
        let selection = ContentSelection {
            include: command.include,
            exclude: command.exclude,
            should_keep_main_content_only: command.should_keep_main_content_only,
        };
        check_selection(
            &parts,
            &selection,
            fields.as_ref(),
            command.query.as_deref(),
            command.max_chars,
            command.offset,
        )?;
        let extraction = ExtractionRequest {
            parts,
            selection,
            query: command.query,
            fields,
            trail: None,
        };
        self.extractor.check(&extraction)?;
        let picture = extraction.parts.contains(Part::Screenshot).then_some(
            if command.should_capture_full_page {
                PagePicture::Whole
            } else {
                PagePicture::Visible
            },
        );
        Ok(OpenPageRead {
            caller: command.caller,
            session_id: command.session_id,
            extraction,
            picture,
            max_chars: command
                .max_chars
                .unwrap_or(self.settings.max_part_chars)
                .min(self.settings.max_part_chars),
            offset: command.offset,
        })
    }

    pub async fn take(&self, read: OpenPageRead) -> Result<OpenPageDto> {
        let snapshot = self
            .pages
            .snapshot(&read.caller, &read.session_id, read.picture)
            .await?;
        let document = PageDocument {
            address: snapshot.address,
            content: snapshot.markup,
            kind: DocumentKind::Markup,
        };
        let mut extracted = self
            .extractor
            .extract(&document, &read.extraction)
            .await
            .map_err(|failure| DomainError::validation("select", failure.detail()))?;
        if snapshot.is_truncated {
            extracted.note_the_page_was_cut();
        }
        let mut content = ReadContentDto::of(extracted, read.offset, read.max_chars);
        content.screenshot = snapshot.picture.map(|picture| ScreenshotDto {
            media_type: "image/png".to_owned(),
            bytes: picture.len() as u64,
            url: None,
            base64: Some(STANDARD.encode(&picture)),
        });
        Ok(OpenPageDto {
            url: document.address.as_str().to_owned(),
            content,
        })
    }
}
