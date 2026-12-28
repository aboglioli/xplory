use std::collections::BTreeSet;
use std::fmt;

use serde::Deserializer;
use serde::de::{DeserializeSeed, Error, MapAccess, SeqAccess, Visitor};
use xplory::kernel::{DomainError, InvalidReason};

struct Repeated(Option<String>);

struct ValueAt<'a> {
    path: String,
    repeated: &'a mut Repeated,
}

pub(crate) fn refuse_repeated_keys(body: &[u8]) -> Result<(), DomainError> {
    let mut repeated = Repeated(None);
    let root = ValueAt {
        path: String::new(),
        repeated: &mut repeated,
    };
    let _ = root.deserialize(&mut serde_json::Deserializer::from_slice(body));
    match repeated.0 {
        Some(place) => Err(DomainError::refused(
            place,
            "is written twice in the same object",
            InvalidReason::Repeated,
        )),
        None => Ok(()),
    }
}

impl<'de> DeserializeSeed<'de> for ValueAt<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for ValueAt<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("any JSON")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<(), A::Error> {
        let mut names = BTreeSet::new();
        while let Some(name) = entries.next_key::<String>()? {
            let path = match self.path.is_empty() {
                true => name.clone(),
                false => format!("{}.{name}", self.path),
            };
            if !names.insert(name) {
                self.repeated.0 = Some(path);
                return Err(A::Error::custom("a key is written twice"));
            }
            entries.next_value_seed(ValueAt {
                path,
                repeated: &mut *self.repeated,
            })?;
        }
        Ok(())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<(), A::Error> {
        let mut index = 0;
        while let Some(()) = items.next_element_seed(ValueAt {
            path: format!("{}[{index}]", self.path),
            repeated: &mut *self.repeated,
        })? {
            index += 1;
        }
        Ok(())
    }

    fn visit_bool<E: Error>(self, _: bool) -> Result<(), E> {
        Ok(())
    }

    fn visit_i64<E: Error>(self, _: i64) -> Result<(), E> {
        Ok(())
    }

    fn visit_u64<E: Error>(self, _: u64) -> Result<(), E> {
        Ok(())
    }

    fn visit_f64<E: Error>(self, _: f64) -> Result<(), E> {
        Ok(())
    }

    fn visit_str<E: Error>(self, _: &str) -> Result<(), E> {
        Ok(())
    }

    fn visit_unit<E: Error>(self) -> Result<(), E> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_written_twice_is_refused_naming_its_place() {
        for (body, place) in [
            (r#"{"url":"a","url":"b"}"#, "url"),
            (
                r#"{"select":{"fields":{"price":".a","price":".b"}}}"#,
                "select.fields.price",
            ),
            (
                r#"{"reads":[{"url":"a"},{"url":"b","select":{"text":true,"text":true}}]}"#,
                "reads[1].select.text",
            ),
            (r#"{"a\u0062":1,"ab":2}"#, "ab"),
        ] {
            assert!(
                refuse_repeated_keys(body.as_bytes())
                    .unwrap_err()
                    .is_about(place),
                "{body}"
            );
        }
        for body in [
            r#"{"a":{"x":1},"b":{"x":1},"c":[{"x":1.5},{"x":null},"y",true,-1]}"#,
            "not json",
            "",
        ] {
            assert!(refuse_repeated_keys(body.as_bytes()).is_ok(), "{body}");
        }
    }
}
