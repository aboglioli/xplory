use std::num::NonZeroU64;

use crate::kernel::{DomainError, Result};

use super::read_failure::{FailureCode, ReadFailure};

const TEXT_GROWTH: u64 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageAllowance {
    page: NonZeroU64,
    most: NonZeroU64,
}

impl PageAllowance {
    pub fn up_to(most: u64) -> Result<Self> {
        let most = at_least_one("fetch.max_bytes", most)?;
        Ok(Self { page: most, most })
    }

    pub fn asked(self, bytes: Option<u64>) -> Result<Self> {
        let Some(bytes) = bytes else {
            return Ok(self);
        };
        let asked = at_least_one("limits.max_bytes", bytes)?;
        Ok(Self {
            page: asked.min(self.page),
            most: self.most,
        })
    }

    pub fn page_bytes(&self) -> u64 {
        self.page.get()
    }

    pub fn text_bytes(&self) -> u64 {
        self.most.get().saturating_mul(TEXT_GROWTH)
    }

    pub(super) fn admit(
        &self,
        sent: Option<usize>,
        text: Option<usize>,
    ) -> std::result::Result<(), ReadFailure> {
        let page = self.page_bytes();
        if sent.or(text).is_some_and(|bytes| bytes as u64 > page) {
            return Err(too_large(format!("the page is larger than {page} bytes")));
        }
        let most = self.text_bytes();
        if text.is_some_and(|bytes| bytes as u64 > most) {
            return Err(too_large(format!(
                "the text of the page is larger than {most} bytes"
            )));
        }
        Ok(())
    }
}

fn at_least_one(option: &str, bytes: u64) -> Result<NonZeroU64> {
    NonZeroU64::new(bytes).ok_or_else(|| DomainError::validation(option, "must be at least 1"))
}

fn too_large(detail: String) -> ReadFailure {
    ReadFailure::new(FailureCode::TooLarge, detail)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allowance(most: u64, asked: Option<u64>) -> PageAllowance {
        PageAllowance::up_to(most).unwrap().asked(asked).unwrap()
    }

    #[test]
    fn a_read_may_lower_what_the_operator_allows_and_never_raise_it() {
        for (asked, effective) in [(None, 5), (Some(200), 5), (Some(5), 5), (Some(3), 3)] {
            assert_eq!(allowance(5, asked).page_bytes(), effective);
        }
        assert_eq!(allowance(5, Some(200)), allowance(5, None));
    }

    #[test]
    fn an_allowance_of_nothing_is_refused_by_the_name_of_who_set_it() {
        let named = |refusal: DomainError, option: &str| {
            assert!(
                matches!(&refusal, DomainError::Validation { field, .. } if field == option),
                "{refusal}"
            );
        };
        named(PageAllowance::up_to(0).unwrap_err(), "fetch.max_bytes");
        named(
            allowance(5, None).asked(Some(0)).unwrap_err(),
            "limits.max_bytes",
        );
    }

    #[test]
    fn the_file_is_held_to_the_limit_of_the_read_and_its_text_to_that_of_the_operator() {
        for (asked, sent, text, is_admitted) in [
            (None, Some(5), None, true),
            (None, Some(6), None, false),
            (None, None, Some(5), true),
            (None, None, Some(6), false),
            (None, None, None, true),
            (Some(3), Some(3), Some(20), true),
            (Some(3), Some(3), Some(21), false),
            (Some(3), Some(4), Some(1), false),
        ] {
            assert_eq!(
                allowance(5, asked).admit(sent, text).is_ok(),
                is_admitted,
                "{asked:?} {sent:?} {text:?}"
            );
        }
    }
}
