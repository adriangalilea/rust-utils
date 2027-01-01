//! Structured event streams and host sinks.
use serde_json::{Map, Value};
use std::fmt;
use tracing::field::{Field, Visit};

#[cfg(feature = "writer")]
mod writer;
#[cfg(feature = "writer")]
pub use writer::{Events, traceparent};
#[cfg(feature = "ship")]
mod ship;

/// Render a value as a fixed marker in both %display and ?debug fields.
pub struct Redacted<T>(pub T);
impl<T> fmt::Display for Redacted<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}
impl<T> fmt::Debug for Redacted<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// Preserve integer signedness until the host chooses a wire format.
pub enum Scalar {
    Text(String),
    Signed(i64),
    Unsigned(u64),
    Float(f64),
    Bool(bool),
    Error(String),
}
pub trait Store {
    fn put(&mut self, key: &str, value: Scalar);
}
impl Store for Map<String, Value> {
    fn put(&mut self, key: &str, v: Scalar) {
        let value = match v {
            Scalar::Text(s) => s.into(),
            Scalar::Signed(n) => n.into(),
            Scalar::Unsigned(n) => n.into(),
            Scalar::Float(n) => n.into(),
            Scalar::Bool(b) => b.into(),
            Scalar::Error(message) => serde_json::json!({"type":"Error","message":message}),
        };
        self.insert(key.into(), value);
    }
}
impl<T: From<Scalar>> Store for std::collections::HashMap<String, T> {
    fn put(&mut self, key: &str, value: Scalar) {
        self.insert(key.into(), value.into());
    }
}

/// A tracing visitor for applications that already own the output format.
pub type Fields = Capture<Map<String, Value>>;
#[derive(Default, Clone)]
pub struct Capture<T> {
    pub message: String,
    pub rest: T,
}

impl<T: Store> Visit for Capture<T> {
    fn record_str(&mut self, f: &Field, v: &str) {
        if f.name() == "message" {
            self.message = v.into()
        } else {
            self.rest.put(f.name(), Scalar::Text(v.into()));
        }
    }
    fn record_debug(&mut self, f: &Field, v: &dyn fmt::Debug) {
        self.record_str(f, &format!("{v:?}"))
    }
    fn record_i64(&mut self, f: &Field, v: i64) {
        self.rest.put(f.name(), Scalar::Signed(v));
    }
    fn record_u64(&mut self, f: &Field, v: u64) {
        self.rest.put(f.name(), Scalar::Unsigned(v));
    }
    fn record_bool(&mut self, f: &Field, v: bool) {
        self.rest.put(f.name(), Scalar::Bool(v));
    }
    fn record_f64(&mut self, f: &Field, v: f64) {
        self.rest.put(f.name(), Scalar::Float(v));
    }
    fn record_error(&mut self, f: &Field, v: &(dyn std::error::Error + 'static)) {
        self.rest.put(f.name(), Scalar::Error(v.to_string()));
    }
}
