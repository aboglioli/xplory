use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::kernel::{DomainError, Result};

const MAX_QUERY_CHARS: usize = 500;
pub const MAX_QUERIES: usize = 10;
const MAX_NAME_CHARS: usize = 64;
const SHORTEST_TELLING_WORD: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PassageQuery {
    text: String,
    terms: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PassageQueries {
    One(PassageQuery),
    Named(BTreeMap<String, PassageQuery>),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PassageSearch {
    queries: PassageQueries,
    limit: usize,
    max_chars: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum FoundPassages {
    One(Vec<String>),
    Named(BTreeMap<String, Vec<String>>),
}

impl PassageQuery {
    pub fn new(text: &str) -> Result<Self> {
        if text.trim().is_empty() || text.chars().count() > MAX_QUERY_CHARS {
            return Err(DomainError::validation(
                "query",
                format!("must have between 1 and {MAX_QUERY_CHARS} characters"),
            ));
        }
        let words: Vec<String> = text
            .to_lowercase()
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        let is_telling = |word: &String| word.chars().count() >= SHORTEST_TELLING_WORD;
        let has_telling_words = words.iter().any(is_telling);
        Ok(Self {
            text: text.trim().to_owned(),
            terms: words
                .into_iter()
                .filter(|word| !has_telling_words || is_telling(word))
                .collect(),
        })
    }

    fn score(&self, passage: &str) -> usize {
        let lowered = passage.to_lowercase();
        self.terms
            .iter()
            .map(|term| lowered.matches(term.as_str()).count())
            .sum()
    }

    fn best_of(&self, text: &str, limit: usize, max_chars: usize) -> Vec<String> {
        let mut scored: Vec<(usize, usize, &str)> = text
            .lines()
            .enumerate()
            .map(|(position, passage)| (self.score(passage), position, passage))
            .filter(|(score, _, _)| *score > 0)
            .collect();
        scored.sort_by(|left, right| right.0.cmp(&left.0).then(left.1.cmp(&right.1)));
        scored.truncate(limit);
        scored.sort_by_key(|(_, position, _)| *position);
        scored
            .into_iter()
            .map(|(_, _, passage)| passage.chars().take(max_chars).collect())
            .collect()
    }
}

impl PassageQueries {
    pub fn named(queries: impl IntoIterator<Item = (String, PassageQuery)>) -> Result<Self> {
        let queries: BTreeMap<String, PassageQuery> = queries.into_iter().collect();
        if queries.is_empty() || queries.len() > MAX_QUERIES {
            return Err(DomainError::validation(
                "query",
                format!("must name between 1 and {MAX_QUERIES} queries"),
            ));
        }
        if let Some(name) = queries
            .keys()
            .find(|name| name.trim().is_empty() || name.chars().count() > MAX_NAME_CHARS)
        {
            return Err(DomainError::validation(
                "query",
                format!(
                    "has a name that is blank or longer than {MAX_NAME_CHARS} characters: {name:?}"
                ),
            ));
        }
        Ok(Self::Named(queries))
    }
}

impl PassageSearch {
    pub const MOST_PASSAGES: usize = 5;
    pub const LONGEST_PASSAGE: usize = 600;

    pub fn new(
        queries: PassageQueries,
        limit: Option<usize>,
        max_chars: Option<usize>,
    ) -> Result<Self> {
        let within = |field: &str, given: Option<usize>, most: usize| {
            let number = given.unwrap_or(most);
            if !(1..=most).contains(&number) {
                return Err(DomainError::validation(
                    field,
                    format!("must be between 1 and {most}"),
                ));
            }
            Ok(number)
        };
        Ok(Self {
            queries,
            limit: within("limit", limit, Self::MOST_PASSAGES)?,
            max_chars: within("max_chars", max_chars, Self::LONGEST_PASSAGE)?,
        })
    }

    pub fn find_in(&self, text: &str) -> FoundPassages {
        let best = |query: &PassageQuery| query.best_of(text, self.limit, self.max_chars);
        match &self.queries {
            PassageQueries::One(query) => FoundPassages::One(best(query)),
            PassageQueries::Named(queries) => FoundPassages::Named(
                queries
                    .iter()
                    .map(|(name, query)| (name.clone(), best(query)))
                    .collect(),
            ),
        }
    }

    pub fn canonical(&self) -> String {
        let queries = match &self.queries {
            PassageQueries::One(query) => format!("{:?}", query.text),
            PassageQueries::Named(queries) => {
                let queries: Vec<(&String, &String)> = queries
                    .iter()
                    .map(|(name, query)| (name, &query.text))
                    .collect();
                format!("{queries:?}")
            }
        };
        format!("{queries},{},{}", self.limit, self.max_chars)
    }
}

impl FoundPassages {
    pub fn is_empty(&self) -> bool {
        match self {
            Self::One(passages) => passages.is_empty(),
            Self::Named(passages) => passages.values().all(Vec::is_empty),
        }
    }

    pub fn unanswered(&self) -> Vec<String> {
        match self {
            Self::One(passages) if passages.is_empty() => vec!["query".to_owned()],
            Self::One(_) => Vec::new(),
            Self::Named(passages) => passages
                .iter()
                .filter(|(_, passages)| passages.is_empty())
                .map(|(name, _)| format!("query.{name}"))
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str =
        "Shipping costs apply.\nRefund refund refund.\nFree shipping.\nRefund window.";

    fn query(text: &str) -> PassageQuery {
        PassageQuery::new(text).unwrap()
    }

    fn found(text: &str, limit: usize, max_chars: usize) -> FoundPassages {
        PassageSearch::new(
            PassageQueries::One(query(text)),
            Some(limit),
            Some(max_chars),
        )
        .unwrap()
        .find_in(PAGE)
    }

    fn one(passages: &[&str]) -> FoundPassages {
        FoundPassages::One(passages.iter().map(|text| (*text).to_owned()).collect())
    }

    #[test]
    fn the_best_passages_are_chosen_and_come_back_in_the_order_of_the_page() {
        assert_eq!(
            found("shipping refund", 2, 600),
            one(&["Shipping costs apply.", "Refund refund refund."])
        );
        assert_eq!(
            found("shipping refund", 1, 600),
            one(&["Refund refund refund."])
        );
    }

    #[test]
    fn a_passage_is_cut_only_after_it_was_chosen() {
        assert_eq!(found("shipping refund", 1, 6), one(&["Refund"]));
    }

    #[test]
    fn named_queries_answer_under_their_names_and_say_which_found_nothing() {
        let queries = PassageQueries::named([
            ("money".to_owned(), query("refund")),
            ("nothing".to_owned(), query("warranty")),
        ])
        .unwrap();
        let found = PassageSearch::new(queries, None, None)
            .unwrap()
            .find_in(PAGE);
        assert_eq!(
            serde_json::to_value(&found).unwrap(),
            serde_json::json!({
                "money": ["Refund refund refund.", "Refund window."],
                "nothing": []
            })
        );
        assert_eq!(found.unanswered(), ["query.nothing"]);
        assert!(!found.is_empty());
        assert_eq!(one(&[]).unanswered(), ["query"]);
    }

    #[test]
    fn short_words_count_only_when_there_are_no_longer_ones() {
        assert_eq!(query("the price of it").terms, ["the", "price"]);
        assert_eq!(query("tv 4k").terms, ["tv", "4k"]);
    }

    #[test]
    fn queries_and_their_limits_are_bounded() {
        assert!(PassageQuery::new("  ").is_err());
        assert!(PassageQuery::new(&"a".repeat(MAX_QUERY_CHARS + 1)).is_err());
        assert!(PassageQueries::named([]).is_err());
        assert!(PassageQueries::named([(" ".to_owned(), query("a"))]).is_err());
        let many = (0..=MAX_QUERIES).map(|index| (index.to_string(), query("a")));
        assert!(PassageQueries::named(many).is_err());
        for (limit, max_chars, field) in [
            (Some(0), None, "limit"),
            (Some(6), None, "limit"),
            (None, Some(0), "max_chars"),
            (None, Some(601), "max_chars"),
        ] {
            let refused =
                PassageSearch::new(PassageQueries::One(query("a")), limit, max_chars).unwrap_err();
            assert!(refused.is_about(field), "{refused}");
        }
    }
}
