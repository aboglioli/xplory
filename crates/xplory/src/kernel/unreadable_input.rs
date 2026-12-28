use super::domain_error::DomainError;
use super::invalid_reason::InvalidReason;

const NAMED_REASONS: [(&str, InvalidReason); 3] = [
    ("missing field `", InvalidReason::Missing),
    ("unknown field `", InvalidReason::Unknown),
    ("duplicate field `", InvalidReason::Repeated),
];

pub fn unreadable_input(path: Option<&str>, message: &str) -> DomainError {
    let found = NAMED_REASONS.iter().find_map(|(marker, reason)| {
        let (_, rest) = message.split_once(marker)?;
        rest.split_once('`').map(|(name, _)| (name, *reason))
    });
    let path = path.filter(|path| !path.is_empty() && *path != ".");
    let Some((name, reason)) = found else {
        return DomainError::validation(path.unwrap_or("body"), message);
    };
    let field = match path {
        Some(path) if path.rsplit('.').next() == Some(name) => path.to_owned(),
        Some(path) => format!("{path}.{name}"),
        None => name.to_owned(),
    };
    DomainError::refused(field, message, reason)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(path: Option<&str>, message: &str) -> (String, InvalidReason) {
        match unreadable_input(path, message) {
            DomainError::Validation { field, reason, .. } => (field, reason),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_field_and_the_reason_come_from_what_the_reader_said() {
        let unknown = "unknown field `want`, expected one of `url`, `select`";
        for (path, message, field, reason) in [
            (None, "missing field `url`", "url", InvalidReason::Missing),
            (
                Some("read"),
                "missing field `url`",
                "read.url",
                InvalidReason::Missing,
            ),
            (Some("want"), unknown, "want", InvalidReason::Unknown),
            (
                Some("defaults.want"),
                unknown,
                "defaults.want",
                InvalidReason::Unknown,
            ),
            (
                Some("page"),
                "duplicate field `render`",
                "page.render",
                InvalidReason::Repeated,
            ),
            (
                Some("limits.max_cost"),
                "invalid type: string",
                "limits.max_cost",
                InvalidReason::Invalid,
            ),
            (
                Some("."),
                "EOF while parsing",
                "body",
                InvalidReason::Invalid,
            ),
        ] {
            assert_eq!(read(path, message), (field.to_owned(), reason), "{message}");
        }
    }
}
