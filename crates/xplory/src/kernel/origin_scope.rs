use xplory_address::WebAddress;

const HEADERS_THAT_TRAVEL: [&str; 3] = ["accept", "accept-language", "user-agent"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OriginScope {
    home: WebAddress,
}

impl OriginScope {
    pub fn new(home: WebAddress) -> Self {
        Self { home }
    }

    pub fn home(&self) -> &WebAddress {
        &self.home
    }

    pub fn is_home(&self, destination: &WebAddress) -> bool {
        destination.origin() == self.home.origin()
    }

    pub fn admits_header(&self, name: &str, destination: &WebAddress) -> bool {
        self.is_home(destination)
            || HEADERS_THAT_TRAVEL
                .iter()
                .any(|travelling| name.eq_ignore_ascii_case(travelling))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(text: &str) -> WebAddress {
        WebAddress::new(text).unwrap()
    }

    #[test]
    fn every_header_reaches_the_origin_it_was_written_for() {
        let scope = OriginScope::new(address("https://shop.example.com/p/1"));
        for name in ["authorization", "x-api-key", "accept-language"] {
            assert!(
                scope.admits_header(name, &address("https://shop.example.com/cart")),
                "{name}"
            );
        }
    }

    #[test]
    fn only_headers_that_describe_the_reader_reach_another_origin() {
        let scope = OriginScope::new(address("https://shop.example.com/p/1"));
        for elsewhere in [
            "https://cdn.example.com/a.js",
            "http://shop.example.com/",
            "https://shop.example.com:8443/",
            "https://example.com.evil.net/",
        ] {
            let elsewhere = address(elsewhere);
            for name in ["Accept", "accept-language", "User-Agent"] {
                assert!(scope.admits_header(name, &elsewhere), "{name}");
            }
            for name in ["authorization", "cookie", "x-api-key", "referer"] {
                assert!(!scope.admits_header(name, &elsewhere), "{name}");
            }
        }
    }
}
