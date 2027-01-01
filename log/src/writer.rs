use crate::Fields;
use chrono::{SecondsFormat, Utc};
use serde::{Serialize, Serializer, ser::SerializeMap};
use serde_json::{Map, Value, json};
use std::{
    env, fs,
    io::{self, IsTerminal, Write},
    path::Path,
    sync::{Mutex, OnceLock},
    time::Instant,
};
use tracing::{
    Level, Metadata, Subscriber,
    span::{Attributes, Id, Record},
};
use tracing_subscriber::{Layer, Registry, layer::Context, registry::LookupSpan};

fn setting(key: &str) -> Option<String> {
    env::var(key).ok().filter(|v| !v.is_empty())
}
fn level(raw: &str) -> Option<Level> {
    if raw.eq_ignore_ascii_case("silent") {
        None
    } else {
        Some(raw.parse().expect("invalid logging level"))
    }
}
fn threshold(scope: &[&str]) -> Option<Level> {
    for n in (1..=scope.len()).rev() {
        let key: String = scope[..n]
            .join("_")
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_uppercase()
                } else {
                    '_'
                }
            })
            .collect();
        if let Some(raw) = setting(&format!("{key}_LOG_LEVEL")) {
            return level(&raw);
        }
    }
    level(&setting("LOG_LEVEL").unwrap_or_else(|| "info".into()))
}
fn colour() -> bool {
    if let Some(v) = setting("FORCE_COLOR") {
        return v != "0" && !v.eq_ignore_ascii_case("false");
    }
    setting("NO_COLOR").is_none()
        && setting("TERM").as_deref() != Some("dumb")
        && io::stderr().is_terminal()
}
fn random_id<const N: usize>() -> String {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("no system entropy for trace IDs");
    assert_ne!(bytes, [0; N]);
    use std::fmt::Write;
    let mut hex = String::with_capacity(N * 2);
    for b in bytes {
        write!(hex, "{b:02x}").unwrap();
    }
    hex
}
#[derive(Clone)]
struct Link {
    trace: String,
    span: String,
}
impl Link {
    fn remote() -> Option<Self> {
        let s = setting("TRACEPARENT")?;
        let parts: Vec<_> = s.split('-').collect();
        let ["00", trace, span, flags] = parts.as_slice() else {
            return None;
        };
        if trace.len() != 32
            || span.len() != 16
            || flags.len() != 2
            || [trace, span]
                .iter()
                .any(|id| id.trim_matches('0').is_empty())
            || !parts[1..].iter().all(|v| {
                v.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            })
        {
            return None;
        }
        Some(Self {
            trace: trace.to_string(),
            span: span.to_string(),
        })
    }
}

struct State {
    link: Link,
    parent: Option<Link>,
    root: bool,
    started: Instant,
    fields: Fields,
    route: Route,
}
impl State {
    fn visible(&self) -> Option<&Link> {
        if self.route.any() {
            Some(&self.link)
        } else {
            self.parent.as_ref()
        }
    }
}

/// The active span's W3C parent header for an outgoing request.
pub fn traceparent(span: &tracing::Span) -> Option<String> {
    span.with_subscriber(|(id, dispatch)| {
        let r = dispatch.downcast_ref::<Registry>()?;
        let s = r.span(id)?;
        let ext = s.extensions();
        let state = ext.get::<State>()?;
        let l = state.visible().unwrap_or(&state.link);
        Some(format!("00-{}-{}-01", l.trace, l.span))
    })
    .flatten()
}

#[derive(Clone, Copy)]
struct Route {
    stream: bool,
    record: bool,
}
impl Route {
    fn for_event(level: Level, scope: &[&str]) -> Self {
        Self {
            stream: threshold(scope).is_some_and(|max| level <= max),
            record: setting("LOG_RECORD_FILE").is_some()
                && self::level(&setting("LOG_RECORD_LEVEL").unwrap_or_else(|| "info".into()))
                    .is_some_and(|max| level <= max),
        }
    }
    fn any(self) -> bool {
        self.stream || self.record
    }
}

#[derive(Serialize)]
struct Line<'a> {
    time: String,
    level: String,
    verb: &'a str,
    msg: &'a str,
    service: &'a str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    scope: Vec<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    phase: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    trace_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    span_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    parent_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dur_ms: Option<f64>,
    #[serde(skip_serializing_if = "Map::is_empty", serialize_with = "ordered")]
    fields: Map<String, Value>,
}

// The contract orders error properties by meaning. Other objects sort by key.
fn ordered<S: Serializer>(fields: &Map<String, Value>, serializer: S) -> Result<S::Ok, S::Error> {
    let mut map = serializer.serialize_map(Some(fields.len()))?;
    let mut entries: Vec<_> = fields.iter().collect();
    entries.sort_unstable_by_key(|(k, _)| *k);
    for (name, value) in entries {
        if name == "err" && value["type"].is_string() && value["message"].is_string() {
            #[derive(Serialize)]
            struct Failure<'a> {
                r#type: &'a Value,
                message: &'a Value,
            }
            map.serialize_entry(
                name,
                &Failure {
                    r#type: &value["type"],
                    message: &value["message"],
                },
            )?;
        } else {
            map.serialize_entry(name, value)?;
        }
    }
    map.end()
}

impl Line<'_> {
    fn human(&self) -> String {
        let mark = match self.verb {
            "success" => "✓ ",
            "wait" => "○ ",
            "warn" => "⚠ ",
            "error" | "fail" => "⨯ ",
            "ready" => "▶ ",
            "step" => "• ",
            "debug" => "◦ ",
            "trace" => "» ",
            _ => "",
        };
        let clock = match setting("LOG_TIME").as_deref() {
            Some("1") => chrono::Local::now().format("%H:%M:%S ").to_string(),
            Some("0") | None => String::new(),
            _ => panic!("invalid LOG_TIME"),
        };
        let prefix = if self.scope.is_empty() {
            String::new()
        } else {
            format!("[{}] ", self.scope.join("."))
        };
        let mut line = format!("{clock}{mark}{prefix}{}", self.msg);
        if let Some(ms) = self.dur_ms {
            line.push_str(&format!(" {ms:.1}ms"))
        }
        for (k, v) in &self.fields {
            line.push_str(&format!(" {k}={v}"))
        }
        if colour() {
            format!("\x1b[36m{line}\x1b[0m")
        } else {
            line
        }
    }
}
fn record(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut dirs = fs::DirBuilder::new();
    let mut options = fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        dirs.mode(0o700);
        options.mode(0o600);
    }
    if let Some(parent) = path.parent() {
        dirs.recursive(true).create(parent)?;
    }
    let mut file = options.create(true).append(true).open(path)?;
    file.write_all(bytes)?;
    if file.metadata()?.len() > 4 * 1024 * 1024 {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map_or("1".into(), |e| format!("1.{e}"));
        fs::rename(path, path.with_extension(ext))?;
    }
    Ok(())
}

pub struct Events {
    service: String,
    #[cfg(feature = "ship")]
    ship: Option<crate::ship::Queue>,
}
impl Events {
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: setting("LOG_SERVICE").unwrap_or_else(|| service.into()),
            #[cfg(feature = "ship")]
            ship: None,
        }
    }
    /// Explicit opt-in. The default writer never opens a network connection.
    #[cfg(feature = "ship")]
    pub fn with_shipping(mut self) -> Self {
        self.ship = setting("LOG_SHIP").map(crate::ship::Queue::new);
        self
    }
    fn scope<'a>(&self, target: &'a str) -> Vec<&'a str> {
        target
            .split("::")
            .enumerate()
            .filter_map(|(i, s)| (i != 0 || s != self.service).then_some(s))
            .collect()
    }
    fn line<'a>(
        &'a self,
        meta: &'a Metadata<'_>,
        fields: Fields,
        link: Option<&'a Link>,
    ) -> Line<'a> {
        let level = meta.level().as_str().to_lowercase();
        let mut rest = fields.rest;
        let verb = match rest.remove("verb").as_ref().and_then(Value::as_str) {
            Some("success") => "success",
            Some("step") => "step",
            Some("ready") => "ready",
            Some("wait") => "wait",
            Some("fail") => "fail",
            _ => match *meta.level() {
                Level::INFO => "info",
                Level::WARN => "warn",
                Level::ERROR => "error",
                Level::DEBUG => "debug",
                Level::TRACE => "trace",
            },
        };
        let keys: Vec<_> = rest
            .keys()
            .filter(|k| k.starts_with("json."))
            .cloned()
            .collect();
        for key in keys {
            let v = rest.remove(&key).unwrap();
            let mut parsed: Value =
                serde_json::from_str(v.as_str().expect("json field requires text"))
                    .expect("invalid json field");
            parsed.sort_all_objects();
            assert!(
                rest.insert(key[5..].to_string(), parsed).is_none(),
                "duplicate field"
            );
        }
        Line {
            time: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
            level,
            verb,
            msg: meta.name(),
            service: &self.service,
            scope: self.scope(meta.target()),
            phase: None,
            trace_id: link.map(|l| l.trace.as_str()),
            span_id: link.map(|l| l.span.as_str()),
            parent_id: None,
            status: None,
            dur_ms: None,
            fields: rest,
        }
    }
    fn write(&self, line: &Line<'_>, route: Route, root_end: bool) {
        static OUTPUT: Mutex<()> = Mutex::new(());
        static RECORD_WARNING: OnceLock<()> = OnceLock::new();
        let mut data = serde_json::to_vec(line).expect("serialize log event");
        data.push(b'\n');
        let _guard = OUTPUT.lock().unwrap();
        if route.record
            && let Some(file) = setting("LOG_RECORD_FILE")
            && record(Path::new(&file), &data).is_err()
        {
            RECORD_WARNING.get_or_init(|| eprintln!("log record unavailable"));
        }
        if !route.stream {
            return;
        }
        let human = match setting("LOG_FORMAT").map(|v| v.to_lowercase()).as_deref() {
            Some("human") => true,
            Some("json") => false,
            None => io::stderr().is_terminal(),
            _ => panic!("invalid LOG_FORMAT"),
        };
        if human {
            eprintln!("{}", line.human())
        } else {
            let _ = io::stderr().write_all(&data);
        }
        #[cfg(feature = "ship")]
        if let Some(q) = &self.ship {
            data.pop();
            q.send(data, root_end);
        }
        #[cfg(not(feature = "ship"))]
        let _ = root_end;
    }
}

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for Events {
    fn on_new_span(&self, attrs: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
        let span = ctx.span(id).unwrap();
        let meta = attrs.metadata();
        let parent = span.parent();
        let root = parent.is_none();
        let ancestor = if let Some(p) = parent {
            p.extensions()
                .get::<State>()
                .and_then(State::visible)
                .cloned()
        } else {
            Link::remote()
        };
        let link = Link {
            trace: ancestor
                .as_ref()
                .map_or_else(random_id::<16>, |l| l.trace.clone()),
            span: random_id::<8>(),
        };
        let route = Route::for_event(*meta.level(), &self.scope(meta.target()));
        let mut fields = Fields::default();
        attrs.record(&mut fields);
        let state = State {
            link,
            parent: ancestor,
            started: Instant::now(),
            fields,
            root,
            route,
        };
        if route.any() {
            let mut line = self.line(meta, state.fields.clone(), Some(&state.link));
            line.phase = Some("start");
            line.verb = "wait";
            line.parent_id = state.parent.as_ref().map(|p| p.span.as_str());
            self.write(&line, route, false);
        }
        span.extensions_mut().insert(state);
    }
    fn on_record(&self, id: &Id, values: &Record<'_>, ctx: Context<'_, S>) {
        if let Some(span) = ctx.span(id)
            && let Some(state) = span.extensions_mut().get_mut::<State>()
        {
            values.record(&mut state.fields);
        }
    }
    fn on_close(&self, id: Id, ctx: Context<'_, S>) {
        let span = ctx.span(&id).unwrap();
        let Some(state) = span.extensions_mut().remove::<State>() else {
            return;
        };
        let failed = state.fields.rest.contains_key("err") || std::thread::panicking();
        let ms = state.started.elapsed().as_secs_f64() * 1000.0;
        if !state.route.any() && !failed {
            return;
        }
        let mut line = self.line(span.metadata(), state.fields, state.parent.as_ref());
        line.verb = if failed { "fail" } else { "success" };
        if failed {
            line.level = "error".into();
        }
        let route = if state.route.any() {
            line.phase = Some("end");
            line.dur_ms = Some(ms);
            line.status = Some(if failed { "error" } else { "ok" });
            line.trace_id = Some(&state.link.trace);
            line.span_id = Some(&state.link.span);
            line.parent_id = state.parent.as_ref().map(|p| p.span.as_str());
            state.route
        } else {
            line.fields.insert("dur_ms".into(), json!(ms));
            Route::for_event(Level::ERROR, &line.scope)
        };
        self.write(&line, route, state.root);
    }
    fn on_event(&self, event: &tracing::Event<'_>, ctx: Context<'_, S>) {
        let meta = event.metadata();
        let route = Route::for_event(*meta.level(), &self.scope(meta.target()));
        if !route.any() {
            return;
        }
        let link = ctx.event_span(event).and_then(|s| {
            s.extensions()
                .get::<State>()
                .and_then(State::visible)
                .cloned()
        });
        let mut fields = Fields::default();
        event.record(&mut fields);
        let message = std::mem::take(&mut fields.message);
        let mut line = self.line(meta, fields, link.as_ref());
        if !message.is_empty() {
            line.msg = &message;
        }
        self.write(&line, route, false);
    }
}
