//! A form's fields in the order its author wrote them. `serde_json::Value`
//! sorts an object's keys, so a form would be asked in alphabetical order.
use serde::{
    de::{IgnoredAny, MapAccess, Visitor},
    Deserialize, Deserializer,
};
use serde_json::{json, Value};

/// Where the order is kept, in the requested schema itself.
pub(crate) const FIELD_ORDER: &str = "x-pockymoe-order";

struct Keys(Vec<String>);

impl<'de> Deserialize<'de> for Keys {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct KeysVisitor;
        impl<'de> Visitor<'de> for KeysVisitor {
            type Value = Keys;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("form fields")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Keys, A::Error> {
                let mut keys = Vec::new();
                while let Some((key, _)) = map.next_entry::<String, IgnoredAny>()? {
                    keys.push(key);
                }
                Ok(Keys(keys))
            }
        }
        deserializer.deserialize_map(KeysVisitor)
    }
}

#[derive(Deserialize)]
struct Schema {
    properties: Keys,
}

/// ACP and Codex call it `requestedSchema`, Claude's own protocol `requested_schema`.
#[derive(Deserialize)]
struct Body {
    #[serde(rename = "requestedSchema", alias = "requested_schema")]
    schema: Schema,
}

#[derive(Deserialize)]
struct Message {
    #[serde(alias = "request")]
    params: Body,
}

/// One message from an agent, with the field order of a form it asks for.
pub(crate) fn parse(frame: &[u8]) -> serde_json::Result<Value> {
    let mut message: Value = serde_json::from_slice(frame)?;
    let asks = |value: &Value| {
        value
            .as_str()
            .is_some_and(|name| name.contains("elicitation"))
    };
    if asks(&message["method"]) || asks(&message["request"]["subtype"]) {
        if let Ok(Message { params }) = serde_json::from_slice::<Message>(frame) {
            for path in ["/params/requestedSchema", "/request/requested_schema"] {
                if let Some(schema) = message.pointer_mut(path).and_then(Value::as_object_mut) {
                    schema.insert(FIELD_ORDER.into(), json!(params.schema.properties.0));
                }
            }
        }
    }
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_form_keeps_the_order_of_its_fields() {
        let acp = br#"{"jsonrpc":"2.0","id":1,"method":"elicitation/create","params":{"message":"m",
            "requestedSchema":{"type":"object","properties":{"zone":{"type":"string"},"age":{"type":"integer"},"name":{"type":"string"}}}}}"#;
        let params = &parse(acp).unwrap()["params"];
        let ids: Vec<_> = super::super::elicitation::questions(params, false)
            .unwrap()
            .iter()
            .map(|question| question["id"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(ids, ["zone", "age", "name"]);

        let claude =
            br#"{"type":"control_request","request_id":"r","request":{"subtype":"elicitation",
            "requested_schema":{"properties":{"b":{"type":"string"},"a":{"type":"string"}}}}}"#;
        assert_eq!(
            parse(claude).unwrap()["request"]["requested_schema"][FIELD_ORDER],
            json!(["b", "a"])
        );
        // Other messages stay as they are, and a form without fields still parses.
        let other = br#"{"method":"session/update","params":{"b":1,"a":2}}"#;
        assert_eq!(
            parse(other).unwrap(),
            serde_json::from_slice::<Value>(other).unwrap()
        );
        assert!(parse(br#"{"method":"elicitation/create","params":{"mode":"url"}}"#).is_ok());
    }
}
