use std::sync::Arc;

use crate::access::contract::Capability;
use crate::kernel::{DomainError, Result};
use crate::reading::contract::{
    OpenPageDto, ReadOpenPageCommand, ScopeOptions, ScreenshotDto, SelectOptions,
};
use crate::reading::domain::{
    DataPicker, DocumentExtractor, DocumentKind, FailureCode, OpenPageReader, OpenPageSnapshot,
    PageDocument, PageInspector, PageVisit,
};

use super::read_dto::ReadAnswer;
use super::read_settings::ReadSettings;
use super::selection::{Selection, SelectionRules};

pub struct ReadOpenPage {
    pages: Arc<dyn OpenPageReader>,
    extractor: Arc<dyn DocumentExtractor>,
    inspector: Arc<dyn PageInspector>,
    picker: Arc<dyn DataPicker>,
    settings: ReadSettings,
}

impl ReadOpenPage {
    pub fn new(
        pages: Arc<dyn OpenPageReader>,
        extractor: Arc<dyn DocumentExtractor>,
        inspector: Arc<dyn PageInspector>,
        picker: Arc<dyn DataPicker>,
        settings: ReadSettings,
    ) -> Self {
        Self {
            pages,
            extractor,
            inspector,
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
        if let Some(part) = selection
            .parts()
            .iter()
            .find(|part| !part.is_answered_by_an_open_page())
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
        let extracted = selection
            .extract(
                &*self.extractor,
                &*self.inspector,
                &document,
                snapshot.is_truncated,
            )
            .await
            .map_err(|failure| match failure.code() {
                FailureCode::UnsupportedContent => {
                    DomainError::unavailable(failure.detail().to_owned())
                }
                _ => DomainError::validation("select", failure.detail()),
            })?;
        let mut answer = selection.answer(&document.address, &document.address, extracted);
        answer.content_mut().screenshot = snapshot.picture.map(ScreenshotDto::png);
        Ok(answer)
    }
}
