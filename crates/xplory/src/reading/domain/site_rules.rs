use std::time::Duration;

use crate::kernel::{DomainError, Result};

use super::read_plan::RenderPolicy;

#[derive(Debug, Clone, PartialEq)]
pub struct SiteRule {
    host: String,
    pub pause: Option<Duration>,
    pub concurrency: Option<usize>,
    pub proxy: Option<String>,
    pub render: RenderPolicy,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SiteRules(Vec<SiteRule>);

impl SiteRule {
    pub fn new(host: &str) -> Result<Self> {
        let host = host.trim().trim_matches('.').to_ascii_lowercase();
        let is_host = !host.is_empty()
            && host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'));
        if !is_host {
            return Err(DomainError::validation(
                "host",
                "names a host such as example.com, without a scheme or a path",
            ));
        }
        Ok(Self {
            host,
            pause: None,
            concurrency: None,
            proxy: None,
            render: RenderPolicy::Automatic,
        })
    }

    fn covers(&self, host: &str) -> bool {
        host.strip_suffix(self.host.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
    }
}

impl SiteRules {
    pub fn new(mut rules: Vec<SiteRule>) -> Self {
        rules.sort_by_key(|rule| std::cmp::Reverse(rule.host.len()));
        Self(rules)
    }

    pub fn for_host(&self, host: &str) -> Option<&SiteRule> {
        self.0.iter().find(|rule| rule.covers(host))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_covers_its_host_and_subdomains_and_the_closest_one_wins() {
        let rules = SiteRules::new(vec![
            SiteRule::new("example.com").unwrap(),
            SiteRule::new("Shop.Example.com").unwrap(),
        ]);
        let closest = |host: &str| rules.for_host(host).map(|rule| rule.host.as_str());
        assert_eq!(closest("example.com"), Some("example.com"));
        assert_eq!(closest("www.example.com"), Some("example.com"));
        assert_eq!(closest("eu.shop.example.com"), Some("shop.example.com"));
        assert_eq!(closest("notexample.com"), None);
        assert!(SiteRule::new("https://example.com/x").is_err());
    }
}
