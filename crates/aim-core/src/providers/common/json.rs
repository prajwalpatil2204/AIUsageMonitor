//! Parses only the parts of a JSON text that are used. Log lines carry whole
//! prompts and tool results, which would otherwise be copied just to be dropped.

use serde::de::{DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::fmt;

/// Which part of a value to keep.
#[derive(Clone, Copy)]
pub enum Keep {
    All,
    /// Of an object, only these fields. Other kinds of values are kept, except
    /// that a list loses its items.
    Fields(&'static [(&'static str, Keep)]),
}

/// Like `serde_json::from_str`, without the fields `keep` leaves out.
pub fn parse_kept(text: &str, keep: Keep) -> serde_json::Result<Value> {
    let mut deserializer = serde_json::Deserializer::from_str(text);
    let value = keep.deserialize(&mut deserializer)?;
    deserializer.end()?;
    Ok(value)
}

impl<'de> DeserializeSeed<'de> for Keep {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        match self {
            Keep::All => Value::deserialize(deserializer),
            Keep::Fields(fields) => deserializer.deserialize_any(FieldsVisitor(fields)),
        }
    }
}

struct FieldsVisitor(&'static [(&'static str, Keep)]);

impl<'de> Visitor<'de> for FieldsVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut kept = Map::new();
        while let Some(field) = map.next_key_seed(FieldName(self.0))? {
            match field {
                Some((name, keep)) => {
                    kept.insert(name.to_string(), map.next_value_seed(keep)?);
                }
                None => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(Value::Object(kept))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(Value::Array(Vec::new()))
    }

    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(v.into())
    }

    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(v.into())
    }

    fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
        Ok(v.into())
    }

    fn visit_f64<E>(self, v: f64) -> Result<Value, E> {
        Ok(v.into())
    }

    fn visit_str<E>(self, v: &str) -> Result<Value, E> {
        Ok(v.into())
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
}

/// Finds a field name in the list without copying it.
struct FieldName(&'static [(&'static str, Keep)]);

impl<'de> DeserializeSeed<'de> for FieldName {
    type Value = Option<(&'static str, Keep)>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_str(self)
    }
}

impl Visitor<'_> for FieldName {
    type Value = Option<(&'static str, Keep)>;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a field name")
    }

    fn visit_str<E>(self, name: &str) -> Result<Self::Value, E> {
        Ok(self.0.iter().find(|(known, _)| *known == name).copied())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const KEEP: Keep = Keep::Fields(&[("a", Keep::All), ("b", Keep::Fields(&[("c", Keep::All)]))]);

    #[test]
    fn only_the_named_fields_are_kept() {
        let text = r#"{"x":{"a":1},"a":{"any":[1,{"k":null}]},"b":{"c":"é\n","d":2},"y":[1,2]}"#;
        assert_eq!(parse_kept(text, KEEP).unwrap(), json!({"a":{"any":[1,{"k":null}]},"b":{"c":"é\n"}}));
    }

    #[test]
    fn a_repeated_field_keeps_its_last_value_like_serde_json() {
        assert_eq!(parse_kept(r#"{"a":1,"a":2}"#, KEEP).unwrap(), json!({"a":2}));
    }

    #[test]
    fn other_kinds_of_values_stay_what_they_are() {
        for (text, value) in [("null", json!(null)), ("true", json!(true)), ("-3", json!(-3)), ("1.5", json!(1.5)), (r#""s""#, json!("s")), ("[1,[2]]", json!([]))] {
            assert_eq!(parse_kept(text, KEEP).unwrap(), value, "{text}");
        }
    }

    #[test]
    fn broken_json_is_an_error_also_in_a_field_that_is_left_out() {
        for text in ["", "{", r#"{"x":[1,}"#, r#"{"a":1} {"#, r#"{"a":1"#] {
            assert!(parse_kept(text, KEEP).is_err(), "{text}");
        }
    }
}
