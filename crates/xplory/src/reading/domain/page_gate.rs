use xplory_address::WebAddress;

use super::page::{ExtractedParts, PageSignals};

const MAX_GATE_TEXT: usize = 1500;
const SIGN_IN_NAMES: [&str; 8] = [
    "login",
    "log-in",
    "signin",
    "sign-in",
    "sign_in",
    "sso",
    "logon",
    "authenticate",
];
const SIGN_IN_HOST: &str = "accounts";
const CONSENT_NAMES: [&str; 2] = ["consent", "collectconsent"];

pub fn stands_before_the_content(
    asked: &WebAddress,
    landed: &WebAddress,
    page: &ExtractedParts,
) -> bool {
    if names_a_gate(asked) {
        return false;
    }
    if names_a_gate(landed) {
        return true;
    }
    let Some(PageSignals {
        text_length,
        has_password_field,
        has_consent_form,
        ..
    }) = page.signals
    else {
        return false;
    };
    let found_what_was_asked = page.evidence.has_matched_field && !page.is_missing_a_selection();
    (has_password_field || has_consent_form) && text_length < MAX_GATE_TEXT && !found_what_was_asked
}

fn names_a_gate(address: &WebAddress) -> bool {
    let is_a_gate = |name: &str| {
        let name = name
            .split('.')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        SIGN_IN_NAMES.contains(&name.as_str()) || CONSENT_NAMES.contains(&name.as_str())
    };
    let host = address.host();
    is_a_gate(host)
        || host.split('.').next() == Some(SIGN_IN_HOST)
        || address.path_segments().into_iter().any(is_a_gate)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn address(text: &str) -> WebAddress {
        WebAddress::new(text).unwrap()
    }

    fn page(text_length: usize, has_password_field: bool) -> ExtractedParts {
        ExtractedParts {
            signals: Some(PageSignals {
                text_length,
                has_password_field,
                ..PageSignals::default()
            }),
            ..ExtractedParts::default()
        }
    }

    #[test]
    fn a_redirect_to_a_sign_in_or_a_consent_page_stands_before_the_content() {
        let asked = address("https://shop.example/orders");
        for landed in [
            "https://shop.example/login?next=/orders",
            "https://shop.example/Login.aspx",
            "https://login.shop.example/",
            "https://accounts.shop.example/identifier",
            "https://consent.shop.example/m?continue=x",
        ] {
            assert!(
                stands_before_the_content(&asked, &address(landed), &page(9000, false)),
                "{landed}"
            );
        }
        for landed in [
            "https://shop.example/orders/",
            "https://shop.example/accounts/12",
            "https://shop.example/blog/login-tips",
            "https://catalogin.example/orders",
        ] {
            assert!(
                !stands_before_the_content(&asked, &address(landed), &page(9000, false)),
                "{landed}"
            );
        }
    }

    #[test]
    fn a_short_page_that_asks_for_a_password_in_place_is_one_too() {
        let asked = address("https://shop.example/orders");
        assert!(stands_before_the_content(&asked, &asked, &page(120, true)));
        assert!(!stands_before_the_content(
            &asked,
            &asked,
            &page(120, false)
        ));
        assert!(!stands_before_the_content(
            &asked,
            &asked,
            &page(9000, true)
        ));
    }

    #[test]
    fn a_page_that_was_asked_for_or_holds_what_was_asked_is_the_content() {
        let login = address("https://shop.example/login");
        assert!(!stands_before_the_content(&login, &login, &page(120, true)));
        let asked = address("https://shop.example/status");
        let mut found = page(120, true);
        found.fields = Some(json!({ "state": null }));
        assert!(stands_before_the_content(&asked, &asked, &found));
        found.evidence.has_matched_field = true;
        assert!(!stands_before_the_content(&asked, &asked, &found));
    }
}
