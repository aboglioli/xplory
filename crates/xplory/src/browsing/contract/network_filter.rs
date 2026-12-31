use serde::Serialize;

use crate::kernel::{DomainError, Result};

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize)]
pub struct NetworkFilter {
    url_contains: Vec<String>,
    bodies_of: Vec<Vec<String>>,
}

impl NetworkFilter {
    pub const MOST_TEXTS: usize = 10;
    pub const LONGEST_TEXT: usize = 200;
    pub const MOST_TOGETHER: usize = 10;

    pub fn everything() -> Self {
        Self::default()
    }

    pub fn matching(texts: &[String]) -> Result<Self> {
        if texts.len() > Self::MOST_TEXTS {
            return Err(DomainError::validation(
                "url_contains",
                format!("takes at most {} texts", Self::MOST_TEXTS),
            ));
        }
        if let Some(index) = texts
            .iter()
            .position(|text| text.trim().is_empty() || text.chars().count() > Self::LONGEST_TEXT)
        {
            return Err(DomainError::validation(
                format!("url_contains[{index}]"),
                format!(
                    "must hold 1 to {} characters of an address",
                    Self::LONGEST_TEXT
                ),
            ));
        }
        Ok(Self {
            url_contains: texts.to_vec(),
            bodies_of: Vec::new(),
        })
    }

    pub fn with_bodies(self) -> Result<Self> {
        if self.url_contains.is_empty() {
            return Err(DomainError::validation(
                "body",
                "needs url_contains: say which addresses to keep the bodies of",
            ));
        }
        Ok(Self {
            bodies_of: vec![self.url_contains.clone()],
            ..self
        })
    }

    pub fn any_of<'a>(filters: impl IntoIterator<Item = &'a Self>) -> Self {
        let mut combined = Self::everything();
        let mut admits_everything = false;
        for filter in filters {
            admits_everything |= filter.url_contains.is_empty();
            combined
                .url_contains
                .extend_from_slice(&filter.url_contains);
            combined.bodies_of.extend_from_slice(&filter.bodies_of);
        }
        if admits_everything {
            combined.url_contains.clear();
        }
        combined
    }

    pub fn bodies_of(&self) -> &[Vec<String>] {
        &self.bodies_of
    }

    pub fn keeps_body(&self, address: &str) -> bool {
        self.bodies_of
            .iter()
            .any(|parts| names_part_of(parts, address))
    }

    pub fn admits(&self, address: &str) -> bool {
        self.url_contains.is_empty() || names_part_of(&self.url_contains, address)
    }
}

fn names_part_of(parts: &[String], address: &str) -> bool {
    parts.iter().any(|part| address.contains(part.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matching(text: &str) -> NetworkFilter {
        NetworkFilter::matching(&[text.to_owned()]).unwrap()
    }

    #[test]
    fn a_filter_refuses_texts_that_match_nothing_or_too_much() {
        let refused = |texts: &[String]| NetworkFilter::matching(texts).unwrap_err();
        assert!(refused(&vec!["a".to_owned(); 11]).is_about("url_contains"));
        assert!(refused(&["a".to_owned(), " ".to_owned()]).is_about("url_contains[1]"));
        assert!(refused(&["a".repeat(201)]).is_about("url_contains[0]"));
        let bodies = NetworkFilter::everything().with_bodies().unwrap_err();
        assert!(bodies.is_about("body"));
    }

    #[test]
    fn filters_together_admit_what_any_of_them_does_and_keep_only_the_bodies_asked_for() {
        let items = matching("/items");
        let stock = matching("/stock").with_bodies().unwrap();
        let both = NetworkFilter::any_of([&items, &stock]);
        assert!(both.admits("https://shop.example/items"));
        assert!(!both.admits("https://shop.example/other"));
        assert!(both.keeps_body("https://shop.example/stock"));
        assert!(!both.keeps_body("https://shop.example/items"));
        let all = NetworkFilter::any_of([&NetworkFilter::everything(), &stock]);
        assert!(all.admits("https://shop.example/other"));
        assert!(!all.keeps_body("https://shop.example/other"));
    }
}
