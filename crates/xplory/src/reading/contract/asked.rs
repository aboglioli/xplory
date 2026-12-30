use std::fmt;
use std::marker::PhantomData;
use std::result::Result as StdResult;

use serde::de::value::MapAccessDeserializer;
use serde::de::{self, Deserialize, Deserializer, MapAccess, Visitor};
use serde::{Serialize, Serializer};

const NOT_ASKED: &str = "is asked for with true; leave it out when you do not want it";

/// Only `true`: what is not wanted is left out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Asked;

#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum AskedWith<T> {
    Plainly(Asked),
    With(T),
}

struct AskedVisitor;

struct AskedWithVisitor<T>(PhantomData<T>);

struct GroupVisitor<T>(PhantomData<T>);

impl<T> AskedWith<T> {
    pub fn options(&self) -> Option<&T> {
        match self {
            Self::Plainly(_) => None,
            Self::With(options) => Some(options),
        }
    }
}

impl Serialize for Asked {
    fn serialize<S: Serializer>(&self, serializer: S) -> StdResult<S::Ok, S::Error> {
        serializer.serialize_bool(true)
    }
}

impl<'de> Deserialize<'de> for Asked {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> StdResult<Self, D::Error> {
        deserializer.deserialize_any(AskedVisitor)
    }
}

impl Visitor<'_> for AskedVisitor {
    type Value = Asked;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("true")
    }

    fn visit_bool<E: de::Error>(self, is_asked: bool) -> StdResult<Asked, E> {
        if !is_asked {
            return Err(E::custom(NOT_ASKED));
        }
        Ok(Asked)
    }
}

impl<'de, T: Deserialize<'de> + Default + PartialEq> Deserialize<'de> for AskedWith<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> StdResult<Self, D::Error> {
        deserializer.deserialize_any(AskedWithVisitor(PhantomData))
    }
}

impl<'de, T: Deserialize<'de> + Default + PartialEq> Visitor<'de> for AskedWithVisitor<T> {
    type Value = AskedWith<T>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("true or an object with options")
    }

    fn visit_bool<E: de::Error>(self, is_asked: bool) -> StdResult<AskedWith<T>, E> {
        AskedVisitor.visit_bool(is_asked).map(AskedWith::Plainly)
    }

    fn visit_map<A: MapAccess<'de>>(self, entries: A) -> StdResult<AskedWith<T>, A::Error> {
        let options = T::deserialize(MapAccessDeserializer::new(entries))?;
        if options == T::default() {
            return Err(de::Error::custom("sets no option; send true instead"));
        }
        Ok(AskedWith::With(options))
    }
}

pub(in crate::reading) fn given<'de, D, T>(deserializer: D) -> StdResult<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

impl<'de, T: Deserialize<'de>> Visitor<'de> for GroupVisitor<T> {
    type Value = T;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("an object")
    }

    fn visit_map<A: MapAccess<'de>>(self, entries: A) -> StdResult<T, A::Error> {
        T::deserialize(MapAccessDeserializer::new(entries))
    }
}

pub fn group<'de, D, T>(deserializer: D) -> StdResult<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    deserializer.deserialize_any(GroupVisitor(PhantomData))
}

pub fn given_group<'de, D, T>(deserializer: D) -> StdResult<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    group(deserializer).map(Some)
}

#[cfg(feature = "openapi")]
mod schema {
    use std::borrow::Cow;

    use utoipa::openapi::schema::{ObjectBuilder, SchemaType, Type};
    use utoipa::openapi::{RefOr, Schema};
    use utoipa::{PartialSchema, ToSchema};

    use super::Asked;

    impl PartialSchema for Asked {
        fn schema() -> RefOr<Schema> {
            ObjectBuilder::new()
                .schema_type(SchemaType::Type(Type::Boolean))
                .enum_values(Some([true]))
                .description(Some("Only `true`: what is not wanted is left out."))
                .into()
        }
    }

    impl ToSchema for Asked {
        fn name() -> Cow<'static, str> {
            Cow::Borrowed("Asked")
        }
    }
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;
    use serde_json::{from_value, json};

    use super::*;

    #[derive(Debug, Default, PartialEq, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    struct Options {
        size: usize,
    }

    #[test]
    fn a_part_is_asked_for_with_true_or_with_its_options() {
        let read = |value| from_value::<AskedWith<Options>>(value);
        assert_eq!(read(json!(true)).unwrap(), AskedWith::Plainly(Asked));
        assert_eq!(
            read(json!({ "size": 3 })).unwrap(),
            AskedWith::With(Options { size: 3 })
        );
        for refused in [
            json!(false),
            json!(null),
            json!({}),
            json!({ "size": 0 }),
            json!({ "other": 1 }),
            json!("true"),
            json!([]),
        ] {
            assert!(read(refused.clone()).is_err(), "{refused}");
        }
        assert!(from_value::<Asked>(json!(false)).is_err());
        assert!(from_value::<Asked>(json!({})).is_err());
    }

    #[test]
    fn a_group_of_options_is_an_object_and_never_a_list_of_its_values() {
        assert_eq!(
            group::<_, Options>(json!({ "size": 3 })).unwrap(),
            Options { size: 3 }
        );
        for refused in [json!([3]), json!([]), json!(null), json!(3)] {
            assert!(group::<_, Options>(refused.clone()).is_err(), "{refused}");
            assert!(given_group::<_, Options>(refused).is_err());
        }
    }
}
