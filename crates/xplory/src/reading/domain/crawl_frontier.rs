use std::collections::{HashSet, VecDeque};

use xplory_address::WebAddress;

use crate::kernel::{DomainError, Result};

const MAX_PATTERNS: usize = 20;
const MAX_PATTERN_CHARS: usize = 200;
const MAX_WAITING: usize = 10_000;
const UNREADABLE_ENDINGS: [&str; 27] = [
    ".png", ".jpg", ".jpeg", ".gif", ".webp", ".avif", ".svg", ".ico", ".mp3", ".mp4", ".webm",
    ".avi", ".mov", ".zip", ".gz", ".tar", ".7z", ".rar", ".exe", ".dmg", ".iso", ".woff",
    ".woff2", ".ttf", ".css", ".js", ".wasm",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathPattern(String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrawlScope {
    max_pages: usize,
    max_depth: usize,
    include: Vec<PathPattern>,
    exclude: Vec<PathPattern>,
    can_leave_site: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrawlTarget {
    pub address: WebAddress,
    pub depth: usize,
    pub found_on: Option<WebAddress>,
}

#[derive(Debug)]
pub struct CrawlFrontier {
    start: WebAddress,
    scope: CrawlScope,
    seen: HashSet<String>,
    waiting: VecDeque<CrawlTarget>,
    taken: usize,
}

impl PathPattern {
    pub fn new(field: &'static str, text: &str) -> Result<Self> {
        if !text.starts_with('/') || text.chars().count() > MAX_PATTERN_CHARS {
            return Err(DomainError::validation(
                field,
                format!(
                    "takes paths that start with / and hold at most {MAX_PATTERN_CHARS} characters, where * stands for anything"
                ),
            ));
        }
        Ok(Self(text.to_owned()))
    }

    pub fn list(field: &'static str, texts: &[String]) -> Result<Vec<Self>> {
        if texts.len() > MAX_PATTERNS {
            return Err(DomainError::validation(
                field,
                format!("takes at most {MAX_PATTERNS} patterns"),
            ));
        }
        texts.iter().map(|text| Self::new(field, text)).collect()
    }

    pub fn matches(&self, path: &str) -> bool {
        let mut pieces = self.0.split('*');
        let Some(mut rest) = pieces.next().and_then(|first| path.strip_prefix(first)) else {
            return false;
        };
        let mut pieces = pieces.peekable();
        if pieces.peek().is_none() {
            return rest.is_empty();
        }
        while let Some(piece) = pieces.next() {
            if pieces.peek().is_none() {
                return rest.ends_with(piece);
            }
            match rest.find(piece) {
                Some(position) => rest = &rest[position + piece.len()..],
                None => return false,
            }
        }
        true
    }
}

impl CrawlScope {
    pub const MOST_PAGES: usize = 200;
    pub const DEEPEST: usize = 10;

    pub fn new(
        max_pages: usize,
        max_depth: usize,
        include: Vec<PathPattern>,
        exclude: Vec<PathPattern>,
        can_leave_site: bool,
    ) -> Result<Self> {
        if !(1..=Self::MOST_PAGES).contains(&max_pages) {
            return Err(DomainError::validation(
                "follow.max_pages",
                format!("must be between 1 and {}", Self::MOST_PAGES),
            ));
        }
        if max_depth > Self::DEEPEST {
            return Err(DomainError::validation(
                "follow.max_depth",
                format!("must be at most {}", Self::DEEPEST),
            ));
        }
        Ok(Self {
            max_pages,
            max_depth,
            include,
            exclude,
            can_leave_site,
        })
    }

    pub fn one_after_another(self) -> Self {
        Self {
            max_depth: self.max_pages,
            ..self
        }
    }

    fn admits(&self, start: &WebAddress, address: &WebAddress) -> bool {
        let path = address.path();
        let lowered = path.to_ascii_lowercase();
        (self.can_leave_site || address.is_same_site(start))
            && !UNREADABLE_ENDINGS
                .iter()
                .any(|ending| lowered.ends_with(ending))
            && (self.include.is_empty() || self.include.iter().any(|pattern| pattern.matches(path)))
            && !self.exclude.iter().any(|pattern| pattern.matches(path))
    }
}

impl CrawlFrontier {
    pub fn new(start: WebAddress, scope: CrawlScope) -> Self {
        let start = start.without_fragment();
        let target = CrawlTarget {
            address: start.clone(),
            depth: 0,
            found_on: None,
        };
        Self {
            seen: HashSet::from([start.cache_key()]),
            waiting: VecDeque::from([target]),
            start,
            scope,
            taken: 0,
        }
    }

    pub fn take(&mut self, at_most: usize) -> Vec<CrawlTarget> {
        let count = at_most
            .min(self.scope.max_pages - self.taken)
            .min(self.waiting.len());
        self.taken += count;
        self.waiting.drain(..count).collect()
    }

    pub fn discover<'a>(
        &mut self,
        page: &CrawlTarget,
        landed_on: &WebAddress,
        links: impl IntoIterator<Item = &'a WebAddress>,
    ) {
        self.seen.insert(landed_on.without_fragment().cache_key());
        let has_left_the_site = !self.scope.can_leave_site && !landed_on.is_same_site(&self.start);
        if has_left_the_site || page.depth >= self.scope.max_depth {
            return;
        }
        for link in links {
            if self.waiting.len() >= MAX_WAITING {
                return;
            }
            let address = link.without_fragment();
            if self.scope.admits(&self.start, &address) && self.seen.insert(address.cache_key()) {
                self.waiting.push_back(CrawlTarget {
                    address,
                    depth: page.depth + 1,
                    found_on: Some(page.address.clone()),
                });
            }
        }
    }

    pub fn has_reached_its_pages(&self) -> bool {
        self.taken >= self.scope.max_pages
    }

    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(text: &str) -> WebAddress {
        WebAddress::new(text).unwrap()
    }

    fn scope(max_pages: usize, max_depth: usize) -> CrawlScope {
        CrawlScope::new(max_pages, max_depth, Vec::new(), Vec::new(), false).unwrap()
    }

    fn paths(targets: &[CrawlTarget]) -> Vec<&str> {
        targets.iter().map(|target| target.address.path()).collect()
    }

    #[test]
    fn a_pattern_matches_the_whole_path_with_stars_for_anything() {
        let matches = |pattern: &str, path: &str| {
            PathPattern::new("follow.include_paths", pattern)
                .unwrap()
                .matches(path)
        };
        assert!(matches("/docs/*", "/docs/a/b"));
        assert!(matches("/*/edit", "/page/7/edit"));
        assert!(matches("/docs", "/docs"));
        assert!(!matches("/docs", "/docs/a"));
        assert!(!matches("/docs/*", "/blog/docs/a"));
        assert!(!matches("/a*b*c", "/axxc"));
        assert!(matches("/a*b*c", "/a1b2c"));
        assert!(PathPattern::new("follow.include_paths", "docs").is_err());
    }

    #[test]
    fn pages_are_visited_once_breadth_first_and_only_on_the_site() {
        let start = address("https://example.com/");
        let mut frontier = CrawlFrontier::new(start.clone(), scope(10, 2));
        let first = frontier.take(4);
        frontier.discover(
            &first[0],
            &start,
            &[
                address("https://example.com/a#top"),
                address("https://example.com/a"),
                address("https://example.com/"),
                address("https://example.com/logo.PNG"),
                address("https://other.example/x"),
                address("https://example.com/b"),
            ],
        );
        let second = frontier.take(4);
        assert_eq!(paths(&second), ["/a", "/b"]);
        assert_eq!(second[0].depth, 1);
        assert_eq!(second[0].found_on.as_ref(), Some(&start));
        frontier.discover(
            &second[0],
            &second[0].address,
            &[address("https://example.com/c")],
        );
        let third = frontier.take(4);
        assert_eq!((paths(&third), third[0].depth), (vec!["/c"], 2));
        frontier.discover(
            &third[0],
            &third[0].address,
            &[address("https://example.com/too-deep")],
        );
        assert!(frontier.take(4).is_empty());
    }

    #[test]
    fn the_page_limit_leaves_the_rest_waiting() {
        let start = address("https://example.com/");
        let mut frontier = CrawlFrontier::new(start.clone(), scope(2, 3));
        let first = frontier.take(4);
        let links: Vec<WebAddress> = (0..5)
            .map(|n| address(&format!("https://example.com/{n}")))
            .collect();
        frontier.discover(&first[0], &start, &links);
        assert_eq!(frontier.take(4).len(), 1);
        assert!(frontier.has_reached_its_pages());
        assert!(frontier.take(4).is_empty());
        assert_eq!(frontier.waiting(), 4);
    }

    #[test]
    fn links_of_a_page_that_redirected_off_the_site_are_not_followed() {
        let start = address("https://example.com/");
        let mut frontier = CrawlFrontier::new(start, scope(5, 3));
        let first = frontier.take(1);
        frontier.discover(
            &first[0],
            &address("https://elsewhere.example/"),
            &[address("https://example.com/a")],
        );
        assert_eq!(frontier.waiting(), 0);
    }

    #[test]
    fn a_scope_without_pages_is_refused() {
        assert!(CrawlScope::new(0, 1, Vec::new(), Vec::new(), false).is_err());
        assert!(
            CrawlScope::new(1, CrawlScope::DEEPEST + 1, Vec::new(), Vec::new(), false).is_err()
        );
    }
}
