//! Bounded JSON using maintained Serde syntax parsing and explicit duplicate-key rejection.
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolError(pub String);
impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for ProtocolError {}
struct Budget {
    maximum_depth: usize,
    maximum_tokens: usize,
    tokens: usize,
}
impl Budget {
    fn charge<E: de::Error>(&mut self, count: usize) -> Result<(), E> {
        self.tokens = self
            .tokens
            .checked_add(count)
            .ok_or_else(|| E::custom("JSON token budget exhausted"))?;
        if self.tokens > self.maximum_tokens {
            Err(E::custom("JSON token budget exhausted"))
        } else {
            Ok(())
        }
    }
}
struct Seed<'a> {
    budget: &'a mut Budget,
    depth: usize,
}
impl<'de> DeserializeSeed<'de> for Seed<'_> {
    type Value = Value;
    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        if self.depth > self.budget.maximum_depth {
            return Err(de::Error::custom("JSON depth budget exhausted"));
        }
        deserializer.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for Seed<'_> {
    type Value = Value;
    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("bounded JSON value")
    }
    fn visit_bool<E: de::Error>(self, value: bool) -> Result<Value, E> {
        self.budget.charge(1)?;
        Ok(Value::Bool(value))
    }
    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Value, E> {
        self.budget.charge(1)?;
        Ok(Value::Number(value.into()))
    }
    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Value, E> {
        self.budget.charge(1)?;
        Ok(Value::Number(value.into()))
    }
    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Value, E> {
        self.budget.charge(1)?;
        Number::from_f64(value)
            .map(Value::Number)
            .ok_or_else(|| E::custom("nonfinite JSON number"))
    }
    fn visit_str<E: de::Error>(self, value: &str) -> Result<Value, E> {
        self.budget.charge(1)?;
        Ok(Value::String(value.into()))
    }
    fn visit_string<E: de::Error>(self, value: String) -> Result<Value, E> {
        self.budget.charge(1)?;
        Ok(Value::String(value))
    }
    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        self.budget.charge(1)?;
        Ok(Value::Null)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Value, A::Error> {
        self.budget.charge(2)?;
        let mut values = Vec::new();
        while let Some(value) = sequence.next_element_seed(Seed {
            budget: self.budget,
            depth: self.depth + 1,
        })? {
            if !values.is_empty() {
                self.budget.charge(1)?;
            }
            values.push(value);
        }
        Ok(Value::Array(values))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut object: A) -> Result<Value, A::Error> {
        self.budget.charge(2)?;
        let mut values = Map::new();
        while let Some(key) = object.next_key::<String>()? {
            self.budget.charge(if values.is_empty() { 2 } else { 3 })?;
            if values.contains_key(&key) {
                return Err(de::Error::custom("duplicate JSON object key"));
            }
            let value = object.next_value_seed(Seed {
                budget: self.budget,
                depth: self.depth + 1,
            })?;
            values.insert(key, value);
        }
        Ok(Value::Object(values))
    }
}
pub fn parse_json(
    input: &[u8],
    max_depth: usize,
    max_tokens: usize,
) -> Result<Value, ProtocolError> {
    if input.len() > 1_048_576
        || !(1..=64).contains(&max_depth)
        || !(1..=100_000).contains(&max_tokens)
    {
        return Err(ProtocolError(
            "JSON byte/configuration budget exceeded".into(),
        ));
    }
    let mut budget = Budget {
        maximum_depth: max_depth,
        maximum_tokens: max_tokens,
        tokens: 0,
    };
    let mut deserializer = serde_json::Deserializer::from_slice(input);
    let value = Seed {
        budget: &mut budget,
        depth: 1,
    }
    .deserialize(&mut deserializer)
    .map_err(|e| ProtocolError(e.to_string()))?;
    deserializer
        .end()
        .map_err(|e| ProtocolError(e.to_string()))?;
    Ok(value)
}
