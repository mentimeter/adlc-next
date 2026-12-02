use crate::Problem;
use serde::de::{DeserializeSeed, Error, MapAccess, SeqAccess, Visitor};
use std::collections::BTreeSet;

/// Checks original bytes before JSON object keys can be collapsed into a value.
pub fn check(bytes: &[u8]) -> Result<(), Problem> {
    let mut duplicate = None;
    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    let result = Keys(&mut duplicate)
        .deserialize(&mut deserializer)
        .and_then(|()| deserializer.end());
    result.map_err(|error| match duplicate {
        Some(key) => Problem {
            file: "ticket.json",
            line: Some(error.line()),
            message: format!("Duplicate `{key}` key in ticket.json."),
            next: format!("Remove the duplicate `{key}` key from ticket.json, then call done."),
        },
        None => Problem {
            file: "ticket.json",
            line: Some(error.line()),
            message: format!("Invalid ticket.json: {error}."),
            next: "Fix ticket.json against adlc.ticket/1, then call done.".into(),
        },
    })
}

/// The first object key that repeats in `bytes`, at any depth. `None` when no key repeats
/// or the bytes are not JSON.
pub fn duplicate_key(bytes: &[u8]) -> Option<String> {
    let mut duplicate = None;
    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    let _ = Keys(&mut duplicate).deserialize(&mut deserializer);
    duplicate
}

struct Keys<'a>(&'a mut Option<String>);

impl<'de> DeserializeSeed<'de> for Keys<'_> {
    type Value = ();

    fn deserialize<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Keys<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("JSON without duplicate object keys")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<(), M::Error> {
        let mut keys = BTreeSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if !keys.insert(key.clone()) {
                *self.0 = Some(key);
                return Err(M::Error::custom("duplicate object key"));
            }
            map.next_value_seed(Keys(self.0))?;
        }
        Ok(())
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<(), S::Error> {
        while seq.next_element_seed(Keys(self.0))?.is_some() {}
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
