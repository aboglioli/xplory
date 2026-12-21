#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RobotsRules {
    rules: Vec<RobotsRule>,
    is_closed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RobotsRule {
    pattern: String,
    is_allow: bool,
}

struct Group {
    agents: Vec<String>,
    rules: Vec<RobotsRule>,
}

impl RobotsRules {
    pub(crate) fn open() -> Self {
        Self {
            rules: Vec::new(),
            is_closed: false,
        }
    }

    pub(crate) fn closed() -> Self {
        Self {
            rules: Vec::new(),
            is_closed: true,
        }
    }

    pub(crate) fn parse(text: &str, product: &str) -> Self {
        let groups = Self::groups(text);
        let product = product.to_ascii_lowercase();
        let own: Vec<&Group> = groups
            .iter()
            .filter(|group| group.agents.contains(&product))
            .collect();
        let chosen = if own.is_empty() {
            groups
                .iter()
                .filter(|group| group.agents.iter().any(|agent| agent == "*"))
                .collect()
        } else {
            own
        };
        Self {
            rules: chosen
                .into_iter()
                .flat_map(|group| group.rules.iter().cloned())
                .collect(),
            is_closed: false,
        }
    }

    pub(crate) fn allows(&self, path_and_query: &str) -> bool {
        if path_and_query == "/robots.txt" {
            return true;
        }
        if self.is_closed {
            return false;
        }
        let mut best: Option<&RobotsRule> = None;
        for rule in &self.rules {
            if !matches_pattern(&rule.pattern, path_and_query) {
                continue;
            }
            let is_better = best.is_none_or(|current| {
                rule.pattern.len() > current.pattern.len()
                    || (rule.pattern.len() == current.pattern.len() && rule.is_allow)
            });
            if is_better {
                best = Some(rule);
            }
        }
        best.is_none_or(|rule| rule.is_allow)
    }

    fn groups(text: &str) -> Vec<Group> {
        let mut groups: Vec<Group> = Vec::new();
        let mut is_collecting_agents = false;
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or_default().trim();
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            let key = key.trim().to_ascii_lowercase();
            let value = value.trim();
            match key.as_str() {
                "user-agent" => {
                    if !is_collecting_agents {
                        groups.push(Group {
                            agents: Vec::new(),
                            rules: Vec::new(),
                        });
                    }
                    if let Some(group) = groups.last_mut() {
                        group.agents.push(value.to_ascii_lowercase());
                    }
                    is_collecting_agents = true;
                }
                "allow" | "disallow" => {
                    is_collecting_agents = false;
                    if value.is_empty() {
                        continue;
                    }
                    if let Some(group) = groups.last_mut() {
                        group.rules.push(RobotsRule {
                            pattern: value.to_owned(),
                            is_allow: key == "allow",
                        });
                    }
                }
                _ => is_collecting_agents = false,
            }
        }
        groups
    }
}

fn matches_pattern(pattern: &str, path: &str) -> bool {
    let (pattern, is_anchored) = match pattern.strip_suffix('$') {
        Some(stripped) => (stripped, true),
        None => (pattern, false),
    };
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = path.strip_prefix(first) else {
        return false;
    };
    let remaining: Vec<&str> = parts.collect();
    for (index, part) in remaining.iter().enumerate() {
        let is_last = index + 1 == remaining.len();
        if is_last && is_anchored {
            return rest.ends_with(part);
        }
        match rest.find(part) {
            Some(position) => rest = &rest[position + part.len()..],
            None => return false,
        }
    }
    !is_anchored || rest.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_without_rules_allows_everything() {
        let rules = RobotsRules::parse("", "xplory");
        assert!(rules.allows("/anything"));
    }

    #[test]
    fn the_wildcard_group_applies_when_no_group_names_the_product() {
        let rules = RobotsRules::parse("User-agent: *\nDisallow: /private\n", "xplory");
        assert!(!rules.allows("/private/page"));
        assert!(rules.allows("/public"));
    }

    #[test]
    fn a_group_naming_the_product_replaces_the_wildcard_group() {
        let text = "User-agent: *\nDisallow: /\n\nUser-agent: Xplory\nDisallow: /admin\n";
        let rules = RobotsRules::parse(text, "xplory");
        assert!(rules.allows("/page"));
        assert!(!rules.allows("/admin"));
    }

    #[test]
    fn several_agents_may_share_one_group() {
        let text = "User-agent: other\nUser-agent: xplory\nDisallow: /shared\n";
        assert!(!RobotsRules::parse(text, "xplory").allows("/shared"));
    }

    #[test]
    fn the_longest_match_wins_and_allow_wins_a_tie() {
        let text =
            "User-agent: *\nDisallow: /shop\nAllow: /shop/public\nDisallow: /tie\nAllow: /tie\n";
        let rules = RobotsRules::parse(text, "xplory");
        assert!(!rules.allows("/shop/cart"));
        assert!(rules.allows("/shop/public/item"));
        assert!(rules.allows("/tie"));
    }

    #[test]
    fn wildcards_and_the_end_anchor_are_honoured() {
        let text = "User-agent: *\nDisallow: /*.pdf$\nDisallow: /search?*q=\n";
        let rules = RobotsRules::parse(text, "xplory");
        assert!(!rules.allows("/files/report.pdf"));
        assert!(rules.allows("/files/report.pdf?download=1"));
        assert!(!rules.allows("/search?lang=es&q=hostel"));
        assert!(rules.allows("/search?lang=es"));
    }

    #[test]
    fn an_empty_disallow_allows_everything_and_comments_are_ignored() {
        let text = "# comment\nUser-agent: * # everyone\nDisallow:\n";
        assert!(RobotsRules::parse(text, "xplory").allows("/x"));
    }

    #[test]
    fn closed_rules_allow_only_the_robots_file() {
        let rules = RobotsRules::closed();
        assert!(!rules.allows("/"));
        assert!(rules.allows("/robots.txt"));
        assert!(RobotsRules::open().allows("/"));
    }
}
