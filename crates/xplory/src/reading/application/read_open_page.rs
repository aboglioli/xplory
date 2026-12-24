use std::collections::BTreeMap;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};

use crate::access::contract::{Caller, Capability};
use crate::kernel::{DomainError, Result};
use crate::reading::domain::{
    ContentSelection, DocumentExtractor, DocumentKind, ExtractionRequest, OpenPageReader,
    PageDocument, PagePicture, Part,
};

use super::read_dto::{ReadContentDto, ScreenshotDto, WantedPart};
use super::read_page::{FieldSpec, SelectOptions, check_selection, field_rules, requested_parts};
use super::read_settings::ReadSettings;

/// What to take from the page a session has open. The same `want` and `select` as a read, without
/// loading anything: the page is read as it is now.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReadOpenPageRequest {
    /// The parts to return, besides those an option already names, as in a read. `http`, `network` and
    /// `accessibility` belong to a read, not to a session.
    pub want: Vec<WantedPart>,
    pub select: SelectOptions,
    /// Return a screenshot of the whole page, instead of what the viewport shows.
    pub full_page: bool,
}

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

impl ReadOpenPageRequest {
    pub fn into_command(self, caller: Caller, session_id: String) -> ReadOpenPageCommand {
        let select = self.select;
        ReadOpenPageCommand {
            caller,
            session_id,
            want: self.want,
            include: select.include,
            exclude: select.exclude,
            should_keep_main_content_only: select.main_content,
            query: select.query,
            fields: select.fields,
            max_chars: select.max_chars,
            offset: select.offset,
            should_capture_full_page: self.full_page,
        }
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
        command.caller.require(Capability::Render)?;
        let fields = command.fields.as_ref().map(field_rules).transpose()?;
        let parts = requested_parts(
            &command.want,
            &[
                (fields.is_some(), Part::Fields),
                (command.query.is_some(), Part::Matches),
                (command.should_capture_full_page, Part::Screenshot),
            ],
        )?;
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
        let snapshot = self
            .pages
            .snapshot(&command.caller, &command.session_id, picture)
            .await?;
        let document = PageDocument {
            address: snapshot.address,
            content: snapshot.markup,
            kind: DocumentKind::Markup,
        };
        let extracted = self
            .extractor
            .extract(&document, &extraction)
            .await
            .map_err(|failure| DomainError::validation("select", failure.detail()))?;
        let max_chars = command
            .max_chars
            .unwrap_or(self.settings.max_part_chars)
            .min(self.settings.max_part_chars);
        let mut content = ReadContentDto::of(extracted, command.offset, max_chars);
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
