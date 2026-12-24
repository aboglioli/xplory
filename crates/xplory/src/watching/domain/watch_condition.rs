use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::kernel::{DomainError, Result, written_number};

const MAX_PHRASE_CHARS: usize = 500;
const MAX_SUMMARY_CHARS: usize = 300;

/// What makes a check worth a notice.
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "when", rename_all = "snake_case", deny_unknown_fields)]
pub enum WatchCondition {
    /// The watched content differs from the check before.
    Changes,
    /// A number falls below this. Ready for a price.
    FallsBelow { value: f64 },
    /// A number rises above this.
    RisesAbove { value: f64 },
    /// A number moves by at least this percentage since the last notice, or since the first check.
    MovesBy { percent: f64 },
    /// A phrase that was not there appears. Case is ignored.
    Appears { text: String },
    /// A phrase that was there disappears. Case is ignored.
    Disappears { text: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Observation {
    content: String,
    number: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckVerdict {
    First,
    Same,
    Changed,
}

impl WatchCondition {
    pub fn checked(self) -> Result<Self> {
        let refuse = |message: &str| Err(DomainError::validation("condition", message.to_owned()));
        match &self {
            Self::FallsBelow { value } | Self::RisesAbove { value } if !value.is_finite() => {
                refuse("needs a finite number")
            }
            Self::MovesBy { percent } if !percent.is_finite() || *percent <= 0.0 => {
                refuse("needs a percentage above 0")
            }
            Self::Appears { text } | Self::Disappears { text }
                if text.trim().is_empty() || text.chars().count() > MAX_PHRASE_CHARS =>
            {
                refuse("needs a phrase of 1 to 500 characters")
            }
            _ => Ok(self),
        }
    }

    pub fn needs_a_number(&self) -> bool {
        matches!(
            self,
            Self::FallsBelow { .. } | Self::RisesAbove { .. } | Self::MovesBy { .. }
        )
    }

    pub fn is_met(
        &self,
        before: Option<&Observation>,
        noticed: Option<&Observation>,
        now: &Observation,
    ) -> bool {
        let number_before = before.and_then(Observation::number);
        match self {
            Self::Changes => before.is_some_and(|before| before.content != now.content),
            Self::FallsBelow { value } => {
                now.number.is_some_and(|number| number < *value)
                    && number_before.is_none_or(|number| number >= *value)
            }
            Self::RisesAbove { value } => {
                now.number.is_some_and(|number| number > *value)
                    && number_before.is_none_or(|number| number <= *value)
            }
            Self::MovesBy { percent } => {
                match (noticed.and_then(Observation::number), now.number) {
                    (Some(from), Some(to)) if from != 0.0 => {
                        ((to - from) / from).abs() * 100.0 >= *percent
                    }
                    (Some(from), Some(to)) => from != to,
                    _ => false,
                }
            }
            Self::Appears { text } => {
                now.holds(text) && before.is_none_or(|before| !before.holds(text))
            }
            Self::Disappears { text } => {
                !now.holds(text) && before.is_some_and(|before| before.holds(text))
            }
        }
    }
}

impl Observation {
    pub fn of_text(text: &str) -> Self {
        Self {
            content: text.split_whitespace().collect::<Vec<_>>().join(" "),
            number: written_number(text),
        }
    }

    pub fn of_value(value: &Value) -> Self {
        match value {
            Value::String(text) => Self::of_text(text),
            Value::Object(fields) if fields.len() == 1 => fields
                .values()
                .next()
                .map_or_else(|| Self::of_text(""), Self::of_value),
            other => Self {
                content: other.to_string(),
                number: other.as_f64(),
            },
        }
    }

    pub fn is_empty(&self) -> bool {
        self.content.is_empty() || self.content == "null" || self.content == "{}"
    }

    pub fn number(&self) -> Option<f64> {
        self.number
    }

    pub fn summary(&self) -> String {
        let mut summary: String = self.content.chars().take(MAX_SUMMARY_CHARS).collect();
        if summary.len() < self.content.len() {
            summary.push('…');
        }
        summary
    }

    pub fn verdict_after(&self, before: Option<&Self>) -> CheckVerdict {
        match before {
            None => CheckVerdict::First,
            Some(before) if before.content == self.content => CheckVerdict::Same,
            Some(_) => CheckVerdict::Changed,
        }
    }

    fn holds(&self, phrase: &str) -> bool {
        self.content
            .to_lowercase()
            .contains(&phrase.trim().to_lowercase())
    }
}

impl CheckVerdict {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::First => "first",
            Self::Same => "same",
            Self::Changed => "changed",
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn seen(text: &str) -> Observation {
        Observation::of_text(text)
    }

    #[test]
    fn the_number_of_a_page_is_found_in_its_text_or_its_only_field() {
        assert_eq!(seen("$ 1.234,56").number(), Some(1234.56));
        assert_eq!(seen("sold out").number(), None);
        assert_eq!(Observation::of_value(&json!(9.5)).number(), Some(9.5));
        assert_eq!(
            Observation::of_value(&json!({ "price": "$ 10,50" })).number(),
            Some(10.5)
        );
    }

    #[test]
    fn a_threshold_is_met_when_crossed_and_not_again_while_beyond_it() {
        let below = WatchCondition::FallsBelow { value: 100.0 };
        let (high, low, lower) = (seen("120"), seen("90"), seen("80"));
        assert!(below.is_met(Some(&high), Some(&high), &low));
        assert!(!below.is_met(Some(&low), Some(&low), &lower));
        assert!(below.is_met(None, None, &low));
        assert!(!below.is_met(Some(&low), Some(&low), &seen("sold out")));
        let above = WatchCondition::RisesAbove { value: 100.0 };
        assert!(above.is_met(Some(&low), None, &high));
        assert!(!above.is_met(Some(&high), None, &high));
    }

    #[test]
    fn a_slow_drift_adds_up_against_the_last_notice() {
        let moves = WatchCondition::MovesBy { percent: 10.0 };
        assert!(!moves.is_met(Some(&seen("100")), Some(&seen("100")), &seen("95")));
        assert!(moves.is_met(Some(&seen("95")), Some(&seen("100")), &seen("90")));
        assert!(!moves.is_met(None, None, &seen("90")));
    }

    #[test]
    fn a_phrase_appears_or_disappears_whatever_its_case() {
        let appears = WatchCondition::Appears {
            text: "In stock".to_owned(),
        };
        assert!(appears.is_met(Some(&seen("Sold out")), None, &seen("now IN STOCK")));
        assert!(!appears.is_met(Some(&seen("in stock")), None, &seen("in stock")));
        let gone = WatchCondition::Disappears {
            text: "sold out".to_owned(),
        };
        assert!(gone.is_met(Some(&seen("SOLD OUT")), None, &seen("buy")));
        assert!(!gone.is_met(None, None, &seen("buy")));
    }

    #[test]
    fn spacing_alone_is_not_a_change() {
        let changes = WatchCondition::Changes;
        assert!(!changes.is_met(Some(&seen("a  b\n")), None, &seen("a b")));
        assert!(changes.is_met(Some(&seen("a b")), None, &seen("a c")));
        assert_eq!(
            seen("a b").verdict_after(Some(&seen("a  b"))),
            CheckVerdict::Same
        );
    }

    #[test]
    fn a_condition_that_can_never_be_met_is_refused() {
        assert!(WatchCondition::MovesBy { percent: 0.0 }.checked().is_err());
        assert!(
            WatchCondition::FallsBelow { value: f64::NAN }
                .checked()
                .is_err()
        );
        assert!(
            WatchCondition::Appears {
                text: " ".to_owned()
            }
            .checked()
            .is_err()
        );
    }
}
