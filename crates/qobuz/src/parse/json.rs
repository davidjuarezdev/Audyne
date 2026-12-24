//! A forgiving reader for JSON responses (R-63).
//!
//! Qobuz's API is undocumented and changes without notice, so the parsers do not map
//! responses onto strict structs. They read a [`serde_json::Value`] through a [`Node`],
//! which knows where it is in the document and applies two rules:
//!
//! - **Optional values degrade to `None`.** A field that is missing, null or of a type we
//!   cannot use becomes `None`, and the rest of the response still parses. Common type
//!   drift is accepted on the way: numbers sent as strings, whole numbers sent as floats,
//!   0 and 1 for booleans.
//! - **Required values fail with their path.** A required field that is missing or unusable
//!   becomes `ServiceError::Parse("track/get: missing or unusable `tracks.items[1].id`")`.
//!   Nothing here panics.

use audyne_plugin_api::ServiceError;
use serde_json::Value;

/// A parsed response body. Read it through [`Document::root`].
pub(crate) struct Document {
    endpoint: &'static str,
    value: Value,
}

/// Parses a response body, which must be a JSON object.
pub(crate) fn parse(endpoint: &'static str, body: &[u8]) -> Result<Document, ServiceError> {
    let value: Value = serde_json::from_slice(body)
        .map_err(|e| ServiceError::Parse(format!("{endpoint}: response is not JSON ({e})")))?;
    if !value.is_object() {
        return Err(ServiceError::Parse(format!(
            "{endpoint}: response is not a JSON object"
        )));
    }
    Ok(Document { endpoint, value })
}

impl Document {
    pub(crate) fn root(&self) -> Node<'_> {
        Node {
            endpoint: self.endpoint,
            path: String::new(),
            value: &self.value,
        }
    }
}

/// One place in a JSON document: its value, plus the path used in error messages.
///
/// Nodes borrow the [`Document`], not each other, so `doc.root().get("a").get("b")` can be
/// kept around after the intermediate nodes are gone.
#[derive(Clone)]
pub(crate) struct Node<'a> {
    endpoint: &'static str,
    path: String,
    value: &'a Value,
}

static NULL: Value = Value::Null;

impl<'a> Node<'a> {
    fn value(&self) -> &'a Value {
        self.value
    }

    fn child_path(&self, key: &str) -> String {
        if self.path.is_empty() {
            key.to_string()
        } else {
            format!("{}.{key}", self.path)
        }
    }

    /// The field `key` of this object. A missing field, or a field of something that is not
    /// an object, gives a null node, so chains like `node.get("album").get("title")` are safe.
    pub(crate) fn get(&self, key: &str) -> Node<'a> {
        Node {
            endpoint: self.endpoint,
            path: self.child_path(key),
            value: self.value.get(key).unwrap_or(&NULL),
        }
    }

    /// The items of this array, each with its index in its path. Not an array: no items.
    pub(crate) fn items(&self) -> Vec<Node<'a>> {
        match self.value {
            Value::Array(items) => items
                .iter()
                .enumerate()
                .map(|(i, item)| Node {
                    endpoint: self.endpoint,
                    path: format!("{}[{i}]", self.path),
                    value: item,
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    pub(crate) fn is_object(&self) -> bool {
        self.value.is_object()
    }

    /// Missing, or an explicit `null`.
    pub(crate) fn is_null(&self) -> bool {
        self.value.is_null()
    }

    /// The error for a required value that is missing or unusable.
    pub(crate) fn missing(&self) -> ServiceError {
        ServiceError::Parse(format!(
            "{}: missing or unusable `{}`",
            self.endpoint, self.path
        ))
    }

    // ---------------------------------------------------------------- optional values

    /// Non-empty text. Numbers are accepted and written out, because ids, ISRCs and UPCs
    /// sometimes arrive as numbers.
    pub(crate) fn text(&self) -> Option<String> {
        match self.value() {
            Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        }
    }

    /// Text from a JSON string only, never a number: for values such as URLs, where a number
    /// means the response is broken rather than written loosely.
    pub(crate) fn string(&self) -> Option<String> {
        match self.value() {
            Value::String(_) => self.text(),
            _ => None,
        }
    }

    /// A number as `f64`, from a JSON number or a numeric string.
    pub(crate) fn number(&self) -> Option<f64> {
        match self.value() {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.trim().parse().ok(),
            _ => None,
        }
        .filter(|n: &f64| n.is_finite())
    }

    /// A non-negative whole number. Fractions are rounded down (290.8 seconds is 290).
    pub(crate) fn uint(&self) -> Option<u64> {
        self.number()
            .filter(|n| *n >= 0.0 && *n <= u64::MAX as f64)
            .map(|n| n.floor() as u64)
    }

    pub(crate) fn u32(&self) -> Option<u32> {
        self.uint().and_then(|n| u32::try_from(n).ok())
    }

    pub(crate) fn u8(&self) -> Option<u8> {
        self.uint().and_then(|n| u8::try_from(n).ok())
    }

    /// A flag. `true`/`false`, `1`/`0` and their string forms are understood.
    pub(crate) fn flag(&self) -> Option<bool> {
        match self.value() {
            Value::Bool(b) => Some(*b),
            Value::Number(n) => match n.as_f64() {
                Some(1.0) => Some(true),
                Some(0.0) => Some(false),
                _ => None,
            },
            Value::String(s) => match s.trim() {
                "true" | "1" => Some(true),
                "false" | "0" => Some(false),
                _ => None,
            },
            _ => None,
        }
    }

    // ---------------------------------------------------------------- required values

    pub(crate) fn require_text(&self) -> Result<String, ServiceError> {
        self.text().ok_or_else(|| self.missing())
    }

    pub(crate) fn require_string(&self) -> Result<String, ServiceError> {
        self.string().ok_or_else(|| self.missing())
    }

    pub(crate) fn require_u32(&self) -> Result<u32, ServiceError> {
        self.u32().ok_or_else(|| self.missing())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(json: &str) -> Document {
        parse("test/endpoint", json.as_bytes()).unwrap()
    }

    #[test]
    fn rejects_non_objects_without_panicking() {
        for body in ["", "nope", "[1]", "null", "3"] {
            let err = parse("test/endpoint", body.as_bytes()).err().unwrap();
            assert!(matches!(err, ServiceError::Parse(m) if m.starts_with("test/endpoint:")));
        }
    }

    #[test]
    fn missing_paths_read_as_none_at_any_depth() {
        let parsed = doc(r#"{"a": {"b": 1}, "s": "x"}"#);
        let d = parsed.root();
        assert_eq!(d.get("nope").text(), None);
        assert_eq!(d.get("a").get("nope").get("deeper").u32(), None);
        // Asking a string for a field is not an error either.
        assert_eq!(d.get("s").get("b").u32(), None);
    }

    #[test]
    fn errors_name_the_full_path() {
        let parsed = doc(r#"{"tracks": {"items": [{"id": 1}, {}]}}"#);
        let d = parsed.root();
        let items = d.get("tracks").get("items").items();
        assert_eq!(items[0].get("id").require_text().unwrap(), "1");
        let err = items[1].get("id").require_text().unwrap_err();
        assert_eq!(
            err,
            ServiceError::Parse("test/endpoint: missing or unusable `tracks.items[1].id`".into())
        );
    }

    #[test]
    fn text_accepts_numbers_and_skips_blank_strings() {
        let parsed = doc(r#"{"n": 42, "f": 4.5, "blank": "  ", "pad": " x ", "arr": []}"#);
        let d = parsed.root();
        assert_eq!(d.get("n").text().as_deref(), Some("42"));
        assert_eq!(d.get("f").text().as_deref(), Some("4.5"));
        assert_eq!(d.get("blank").text(), None);
        assert_eq!(d.get("pad").text().as_deref(), Some("x"));
        assert_eq!(d.get("arr").text(), None);
    }

    #[test]
    fn string_takes_strings_only() {
        let parsed = doc(r#"{"n": 42, "s": " https://x ", "blank": ""}"#);
        let d = parsed.root();
        assert_eq!(d.get("n").string(), None);
        assert_eq!(d.get("s").string().as_deref(), Some("https://x"));
        assert_eq!(d.get("blank").string(), None);
        assert!(d.get("n").require_string().is_err());
    }

    #[test]
    fn numbers_accept_strings_and_floats() {
        let parsed =
            doc(r#"{"s": " 245 ", "f": 290.87, "neg": -1, "big": 5000000000, "word": "ten"}"#);
        let d = parsed.root();
        assert_eq!(d.get("s").u32(), Some(245));
        assert_eq!(d.get("f").u32(), Some(290));
        assert_eq!(d.get("neg").u32(), None);
        assert_eq!(d.get("big").u32(), None, "too big for u32");
        assert_eq!(d.get("big").uint(), Some(5_000_000_000));
        assert_eq!(d.get("word").u32(), None);
        assert_eq!(d.get("f").number(), Some(290.87));
    }

    #[test]
    fn small_numbers_fit_u8_or_are_dropped() {
        let parsed = doc(r#"{"ok": 24, "big": 300}"#);
        let d = parsed.root();
        assert_eq!(d.get("ok").u8(), Some(24));
        assert_eq!(d.get("big").u8(), None);
    }

    #[test]
    fn flags_accept_numbers_and_strings() {
        let parsed = doc(r#"{"t": true, "one": 1, "zero": 0, "s": "false", "two": 2, "x": "yes"}"#);
        let d = parsed.root();
        assert_eq!(d.get("t").flag(), Some(true));
        assert_eq!(d.get("one").flag(), Some(true));
        assert_eq!(d.get("zero").flag(), Some(false));
        assert_eq!(d.get("s").flag(), Some(false));
        assert_eq!(d.get("two").flag(), None);
        assert_eq!(d.get("x").flag(), None);
    }
}
