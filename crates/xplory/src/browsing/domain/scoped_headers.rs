use xplory_address::WebAddress;

const CREDENTIAL_HEADERS: [&str; 3] = ["authorization", "cookie", "proxy-authorization"];

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ScopedHeaders {
    home: Option<WebAddress>,
    headers: Vec<(String, String)>,
}

impl ScopedHeaders {
    pub fn none() -> Self {
        Self::default()
    }

    pub fn new(home: WebAddress, headers: Vec<(String, String)>) -> Self {
        Self {
            home: Some(home),
            headers: headers
                .into_iter()
                .map(|(name, value)| (name.to_ascii_lowercase(), value))
                .collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.headers.is_empty()
    }

    pub fn reaching(&self, destination: &WebAddress) -> Vec<(&str, &str)> {
        let Some(home) = &self.home else {
            return Vec::new();
        };
        let is_home = destination.origin() == home.origin();
        let is_same_site = is_home
            || home
                .registrable_domain()
                .is_some_and(|site| destination.registrable_domain() == Some(site));
        self.headers
            .iter()
            .filter(|(name, _)| {
                is_home || (is_same_site && !CREDENTIAL_HEADERS.contains(&name.as_str()))
            })
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(text: &str) -> WebAddress {
        WebAddress::new(text).unwrap()
    }

    fn headers() -> ScopedHeaders {
        ScopedHeaders::new(
            address("https://shop.example.com/p/1"),
            vec![
                ("Authorization".to_owned(), "Bearer secret".to_owned()),
                ("Accept-Language".to_owned(), "es".to_owned()),
            ],
        )
    }

    #[test]
    fn the_site_asked_for_receives_every_header() {
        assert_eq!(
            headers().reaching(&address("https://shop.example.com/cart")),
            [
                ("authorization", "Bearer secret"),
                ("accept-language", "es")
            ]
        );
    }

    #[test]
    fn another_host_of_the_same_site_receives_no_credential() {
        for sibling in ["https://cdn.example.com/a.js", "http://shop.example.com/"] {
            assert_eq!(
                headers().reaching(&address(sibling)),
                [("accept-language", "es")],
                "{sibling}"
            );
        }
    }

    #[test]
    fn another_site_receives_nothing() {
        for other in [
            "https://tracker.net/pixel",
            "https://example.org/",
            "https://example.com.evil.net/",
        ] {
            assert!(headers().reaching(&address(other)).is_empty(), "{other}");
        }
        assert!(
            ScopedHeaders::none()
                .reaching(&address("https://shop.example.com/"))
                .is_empty()
        );
    }

    #[test]
    fn an_address_without_a_site_shares_only_with_its_own_origin() {
        let local = ScopedHeaders::new(
            address("http://203.0.113.7:8080/"),
            vec![("x-extra".to_owned(), "1".to_owned())],
        );
        assert_eq!(
            local.reaching(&address("http://203.0.113.7:8080/a")).len(),
            1
        );
        assert!(
            local
                .reaching(&address("http://203.0.113.7:9090/a"))
                .is_empty()
        );
    }
}
