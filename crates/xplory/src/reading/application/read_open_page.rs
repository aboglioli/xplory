use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use crate::access::contract::{Caller, Capability};
use crate::browsing::contract::{SessionStep, SessionStepDto};
use crate::kernel::{DomainError, Result};
use crate::reading::domain::{
    DataPicker, DocumentExtractor, DocumentKind, OpenPageReader, OpenPageSnapshot, PageDocument,
    PageVisit, Part,
};

use super::read_dto::{ReadAnswer, ReadContentDto, ReadNoteDto, ScreenshotDto};
use super::read_settings::ReadSettings;
use super::select_options::{ScopeOptions, SelectOptions};
use super::selection::{Selection, SelectionRules};

#[derive(Debug, Clone)]
pub struct ReadOpenPageCommand {
    pub caller: Caller,
    pub session_id: String,
    pub steps: Vec<SessionStep>,
    pub scope: ScopeOptions,
    pub select: SelectOptions,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OpenPageDto {
    pub url: Option<String>,
    pub steps: Vec<SessionStepDto>,
    pub content: Option<ReadContentDto>,
    pub notes: Vec<ReadNoteDto>,
}

pub struct ReadOpenPage {
    pages: Arc<dyn OpenPageReader>,
    extractor: Arc<dyn DocumentExtractor>,
    picker: Arc<dyn DataPicker>,
    settings: ReadSettings,
}

impl ReadOpenPage {
    pub fn new(
        pages: Arc<dyn OpenPageReader>,
        extractor: Arc<dyn DocumentExtractor>,
        picker: Arc<dyn DataPicker>,
        settings: ReadSettings,
    ) -> Self {
        Self {
            pages,
            extractor,
            picker,
            settings,
        }
    }

    pub async fn execute(&self, command: ReadOpenPageCommand) -> Result<OpenPageDto> {
        command.caller.require(Capability::Render)?;
        let should_read =
            command.steps.is_empty() || !command.select.is_empty() || !command.scope.is_empty();
        let selection = if should_read {
            Some(self.selection(command.scope, &command.select)?)
        } else {
            None
        };
        let driven = self
            .pages
            .drive(
                &command.caller,
                &command.session_id,
                PageVisit {
                    steps: command.steps,
                    should_take_a_snapshot: selection.is_some(),
                    picture: selection.as_ref().and_then(|selection| selection.picture),
                },
            )
            .await?;
        let mut page = OpenPageDto {
            url: driven.steps.last().and_then(|step| step.url.clone()),
            steps: driven.steps,
            content: None,
            notes: Vec::new(),
        };
        if let Some((selection, snapshot)) = selection.zip(driven.snapshot) {
            page.url = Some(snapshot.address.as_str().to_owned());
            let answer = self.read(&selection, snapshot).await?;
            page.content = answer.content;
            page.notes = answer.notes;
        }
        Ok(page)
    }

    fn selection(&self, scope: ScopeOptions, select: &SelectOptions) -> Result<Selection> {
        let selection = SelectionRules {
            extractor: &*self.extractor,
            picker: &*self.picker,
            max_part_chars: self.settings.max_part_chars,
        }
        .parse(scope, select, None)?;
        if let Some(part) = [Part::Http, Part::Network, Part::Accessibility, Part::File]
            .into_iter()
            .find(|part| selection.parts().contains(*part))
        {
            return Err(DomainError::validation(
                format!("select.{}", part.as_str()),
                "is not something a session can answer; ask for it in a read",
            ));
        }
        if selection.should_inline_screenshot {
            return Err(DomainError::validation(
                "select.screenshot.inline",
                "does not apply to a session, which always answers the image inside",
            ));
        }
        Ok(selection)
    }

    async fn read(&self, selection: &Selection, snapshot: OpenPageSnapshot) -> Result<ReadAnswer> {
        let document = PageDocument {
            address: snapshot.address,
            content: snapshot.markup,
            kind: DocumentKind::Markup,
        };
        let mut extracted = self
            .extractor
            .extract(&document, &selection.extraction)
            .await
            .map_err(|failure| DomainError::validation("select", failure.detail()))?;
        if snapshot.is_truncated {
            extracted.note_the_page_was_cut();
        }
        let mut answer = ReadAnswer::of(extracted, &selection.windows);
        answer.content_mut().screenshot = snapshot.picture.map(|picture| ScreenshotDto {
            media_type: "image/png".to_owned(),
            bytes: picture.len() as u64,
            url: None,
            base64: Some(STANDARD.encode(&picture)),
        });
        Ok(answer)
    }
}
