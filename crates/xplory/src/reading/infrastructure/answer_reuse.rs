use crate::reading::domain::Reuse;

pub(super) fn reuse_of(headers: &[(String, String)]) -> Reuse {
    let has = |name: &str, directive: &str| {
        values(headers, name).any(|value| {
            value.split(',').any(|part| {
                part.split('=')
                    .next()
                    .is_some_and(|word| word.trim().eq_ignore_ascii_case(directive))
            })
        })
    };
    if has("cache-control", "no-store") || has("vary", "*") {
        return Reuse::Nobody;
    }
    if has("cache-control", "private") || values(headers, "set-cookie").next().is_some() {
        return Reuse::SameCaller;
    }
    Reuse::Anyone
}

fn values<'a>(headers: &'a [(String, String)], name: &'a str) -> impl Iterator<Item = &'a str> {
    headers
        .iter()
        .filter(move |(candidate, _)| candidate.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reuse(headers: &[(&str, &str)]) -> Reuse {
        let headers: Vec<_> = headers
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        reuse_of(&headers)
    }

    #[test]
    fn a_public_answer_serves_anyone() {
        assert_eq!(reuse(&[]), Reuse::Anyone);
        assert_eq!(
            reuse(&[
                ("cache-control", "public, max-age=60"),
                ("vary", "accept-language")
            ]),
            Reuse::Anyone
        );
    }

    #[test]
    fn an_answer_made_for_one_reader_serves_only_the_same_caller() {
        assert_eq!(
            reuse(&[("Cache-Control", "max-age=60, Private")]),
            Reuse::SameCaller
        );
        assert_eq!(
            reuse(&[("cache-control", "private=\"set-cookie\"")]),
            Reuse::SameCaller
        );
        assert_eq!(reuse(&[("Set-Cookie", "sid=1")]), Reuse::SameCaller);
    }

    #[test]
    fn an_answer_the_site_forbids_to_keep_serves_nobody() {
        assert_eq!(
            reuse(&[("set-cookie", "sid=1"), ("cache-control", "no-store")]),
            Reuse::Nobody
        );
        assert_eq!(reuse(&[("vary", "accept, *")]), Reuse::Nobody);
    }
}
