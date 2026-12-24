//! OpenTelemetry export: metrics, traces and logs over OTLP/HTTP (protobuf or
//! JSON), to a collector such as the OpenTelemetry Collector, Grafana Alloy,
//! Jaeger or SigNoz.
//!
//! Configured in `[OpenTelemetry]`; the standard environment variables
//! override it: `OTEL_SDK_DISABLED`, `OTEL_EXPORTER_OTLP_ENDPOINT` (also
//! enables the export), `OTEL_EXPORTER_OTLP_{METRICS,TRACES,LOGS}_ENDPOINT`,
//! `OTEL_EXPORTER_OTLP_PROTOCOL`, `OTEL_EXPORTER_OTLP_HEADERS`,
//! `OTEL_EXPORTER_OTLP_TIMEOUT`, `OTEL_SERVICE_NAME`,
//! `OTEL_RESOURCE_ATTRIBUTES`, `OTEL_METRIC_EXPORT_INTERVAL` and
//! `OTEL_{METRICS,TRACES,LOGS}_EXPORTER=none`.
//!
//! Exported:
//!
//! * metrics — `somfy.commands`, `somfy.command.errors` (by source: web,
//!   mqtt, schedule, cli), `somfy.rf.frames`,
//!   `somfy.rf.transmit.duration`, `somfy.receiver.presses`,
//!   `somfy.http.requests`, `somfy.mqtt.messages`, and the gauges
//!   `somfy.shutter.position`, `somfy.shutter.movement`,
//!   `somfy.component.alive`, `somfy.component.ready`, `somfy.started`;
//! * traces — one span per command (web, MQTT, schedule, CLI) with a
//!   child span per RF transmission, and one per received remote press;
//! * logs — this application's log records.
//!
//! Built without the `otel` feature, every function here is a no-op.

use std::time::Duration;

use anyhow::{bail, Result};

use crate::config::OtelSettings;

/// Where a command came from (`source` attribute).
pub mod source {
    pub const WEB: &str = "web";
    pub const MQTT: &str = "mqtt";
    pub const SCHEDULE: &str = "schedule";
    pub const CLI: &str = "cli";
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OtlpProtocol {
    HttpProtobuf,
    HttpJson,
}

impl OtlpProtocol {
    pub fn parse(value: &str) -> Result<OtlpProtocol> {
        match value.trim().to_ascii_lowercase().as_str() {
            "http/protobuf" | "http" | "protobuf" => Ok(OtlpProtocol::HttpProtobuf),
            "http/json" | "json" => Ok(OtlpProtocol::HttpJson),
            "grpc" => bail!("OTLP protocol grpc is not supported; use http/protobuf (port 4318) or http/json"),
            other => bail!("unknown OTLP protocol '{other}'; use http/protobuf or http/json"),
        }
    }
}

/// The resolved export configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct TelemetryConfig {
    pub metrics_endpoint: Option<String>,
    pub traces_endpoint: Option<String>,
    pub logs_endpoint: Option<String>,
    pub protocol: OtlpProtocol,
    pub headers: Vec<(String, String)>,
    pub service_name: String,
    pub export_interval: Duration,
    pub timeout: Duration,
}

/// Decode `%XX` escapes (the OTLP header format); `+` stays `+`, as base64
/// tokens need it.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(b) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `key=value,key2=value2` → pairs; keys are lowercased (HTTP headers).
pub fn parse_headers(text: &str) -> Result<Vec<(String, String)>> {
    let mut headers = Vec::new();
    for item in text.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let Some((key, value)) = item.split_once('=') else {
            bail!("invalid OTLP header '{item}', expected key=value");
        };
        let key = key.trim().to_ascii_lowercase();
        if key.is_empty() {
            bail!("invalid OTLP header '{item}', empty name");
        }
        headers.push((key, percent_decode(value.trim())));
    }
    Ok(headers)
}

fn signal_endpoint(base: &str, path: &str) -> String {
    format!("{}/{path}", base.trim_end_matches('/'))
}

fn check_endpoint(endpoint: &str) -> Result<()> {
    if endpoint.starts_with("http://") {
        return Ok(());
    }
    if endpoint.starts_with("https://") {
        if cfg!(feature = "otel-tls") {
            return Ok(());
        }
        bail!("OTLP endpoint {endpoint} needs TLS: build with the \"otel-tls\" feature, or use a local collector over http://");
    }
    bail!("invalid OTLP endpoint '{endpoint}': must start with http:// or https://")
}

impl TelemetryConfig {
    /// Combine `[OpenTelemetry]` with the `OTEL_*` environment. `None` when
    /// the export is disabled.
    pub fn resolve(settings: &OtelSettings, env: impl Fn(&str) -> Option<String>) -> Result<Option<TelemetryConfig>> {
        let env = |key: &str| env(key).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        if env("OTEL_SDK_DISABLED").is_some_and(|v| v.eq_ignore_ascii_case("true")) {
            return Ok(None);
        }
        let signal_env = ["METRICS", "TRACES", "LOGS"].map(|s| env(&format!("OTEL_EXPORTER_OTLP_{s}_ENDPOINT")));
        let base_env = env("OTEL_EXPORTER_OTLP_ENDPOINT");
        if !settings.enabled && base_env.is_none() && signal_env.iter().all(Option::is_none) {
            return Ok(None);
        }
        let base = base_env.unwrap_or_else(|| settings.endpoint.clone());
        let protocol =
            OtlpProtocol::parse(&env("OTEL_EXPORTER_OTLP_PROTOCOL").unwrap_or_else(|| settings.protocol.clone()))?;

        let mut headers = parse_headers(&settings.headers)?;
        for (key, value) in parse_headers(&env("OTEL_EXPORTER_OTLP_HEADERS").unwrap_or_default())? {
            headers.retain(|(k, _)| *k != key);
            headers.push((key, value));
        }

        let millis = |key: &str| -> Result<Option<Duration>> {
            match env(key) {
                None => Ok(None),
                Some(v) => match v.parse::<u64>() {
                    Ok(ms) if ms > 0 => Ok(Some(Duration::from_millis(ms))),
                    _ => bail!("{key} must be a positive number of milliseconds, got '{v}'"),
                },
            }
        };
        let seconds = |key: &str, v: f64| -> Result<Duration> {
            if v.is_finite() && v > 0.0 {
                Ok(Duration::from_secs_f64(v))
            } else {
                bail!("[OpenTelemetry] {key} must be positive, got {v}")
            }
        };
        let export_interval = match millis("OTEL_METRIC_EXPORT_INTERVAL")? {
            Some(d) => d,
            None => seconds("ExportIntervalSeconds", settings.export_interval_seconds)?,
        };
        let timeout = match millis("OTEL_EXPORTER_OTLP_TIMEOUT")? {
            Some(d) => d,
            None => seconds("TimeoutSeconds", settings.timeout_seconds)?,
        };

        let enabled = |signal: &str, configured: bool| match env(&format!("OTEL_{signal}_EXPORTER")) {
            Some(v) if v.eq_ignore_ascii_case("none") => false,
            Some(_) => true,
            None => configured,
        };
        let endpoint = |on: bool, specific: &Option<String>, path: &str| -> Result<Option<String>> {
            if !on {
                return Ok(None);
            }
            let url = specific.clone().unwrap_or_else(|| signal_endpoint(&base, path));
            check_endpoint(&url)?;
            Ok(Some(url))
        };
        let config = TelemetryConfig {
            metrics_endpoint: endpoint(enabled("METRICS", settings.metrics), &signal_env[0], "v1/metrics")?,
            traces_endpoint: endpoint(enabled("TRACES", settings.traces), &signal_env[1], "v1/traces")?,
            logs_endpoint: endpoint(enabled("LOGS", settings.logs), &signal_env[2], "v1/logs")?,
            protocol,
            headers,
            service_name: env("OTEL_SERVICE_NAME").unwrap_or_else(|| settings.service_name.clone()),
            export_interval,
            timeout,
        };
        if config.metrics_endpoint.is_none() && config.traces_endpoint.is_none() && config.logs_endpoint.is_none() {
            return Ok(None);
        }
        Ok(Some(config))
    }

    pub fn from_environment(settings: &OtelSettings) -> Result<Option<TelemetryConfig>> {
        Self::resolve(settings, |key| std::env::var(key).ok())
    }
}

/// Span kinds used here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// An incoming request (web API).
    Server,
    /// A message we act on (MQTT, a received RF frame).
    Consumer,
    /// Something we send (an RF frame).
    Producer,
    Internal,
}

/// A span attribute value.
#[derive(Debug, Clone, Copy)]
pub enum Val<'a> {
    Str(&'a str),
    Int(i64),
}

impl<'a> From<&'a str> for Val<'a> {
    fn from(v: &'a str) -> Self {
        Val::Str(v)
    }
}

impl<'a> From<&'a String> for Val<'a> {
    fn from(v: &'a String) -> Self {
        Val::Str(v)
    }
}

impl From<i64> for Val<'_> {
    fn from(v: i64) -> Self {
        Val::Int(v)
    }
}

#[cfg(feature = "otel")]
pub use imp::*;
#[cfg(not(feature = "otel"))]
pub use noop::*;

#[cfg(feature = "otel")]
mod imp {
    use std::borrow::Cow;
    use std::collections::HashMap;
    use std::sync::{Arc, OnceLock};
    use std::time::{Duration, Instant};

    use anyhow::{Context as _, Result};
    use log::{info, warn};
    use opentelemetry::metrics::{Counter, Histogram, Meter, MeterProvider as _};
    use opentelemetry::trace::{SpanKind, Status, TraceContextExt, Tracer as _};
    use opentelemetry::{global, Context, KeyValue};
    use opentelemetry_otlp::{Protocol, WithExportConfig, WithHttpConfig};
    use opentelemetry_sdk::logs::SdkLoggerProvider;
    use opentelemetry_sdk::metrics::{PeriodicReader, SdkMeterProvider};
    use opentelemetry_sdk::trace::SdkTracerProvider;
    use opentelemetry_sdk::Resource;

    use super::{Kind, OtlpProtocol, TelemetryConfig, Val};
    use crate::health::Health;
    use crate::shutter::{Movement, Shutter};

    const SCOPE: &str = env!("CARGO_PKG_NAME");

    /// The counters and histograms (gauges are registered by
    /// [`Telemetry::observe`]).
    pub struct Instruments {
        commands: Counter<u64>,
        command_errors: Counter<u64>,
        rf_frames: Counter<u64>,
        rf_duration: Histogram<f64>,
        receiver_presses: Counter<u64>,
        http_requests: Counter<u64>,
        mqtt_messages: Counter<u64>,
    }

    impl Instruments {
        pub fn new(meter: &Meter) -> Instruments {
            Instruments {
                commands: meter
                    .u64_counter("somfy.commands")
                    .with_description("Shutter commands received, by source and command")
                    .with_unit("{command}")
                    .build(),
                command_errors: meter
                    .u64_counter("somfy.command.errors")
                    .with_description("Shutter commands that failed, by source and command")
                    .with_unit("{command}")
                    .build(),
                rf_frames: meter
                    .u64_counter("somfy.rf.frames")
                    .with_description("RTS frames transmitted (outcome ok or error)")
                    .with_unit("{frame}")
                    .build(),
                rf_duration: meter
                    .f64_histogram("somfy.rf.transmit.duration")
                    .with_description("Time to transmit one command, all repetitions included")
                    .with_unit("s")
                    .with_boundaries(vec![0.05, 0.1, 0.2, 0.3, 0.5, 1.0, 2.0, 5.0, 10.0])
                    .build(),
                receiver_presses: meter
                    .u64_counter("somfy.receiver.presses")
                    .with_description("Physical remote presses heard by the receiver")
                    .with_unit("{press}")
                    .build(),
                http_requests: meter
                    .u64_counter("somfy.http.requests")
                    .with_description("Web API requests, by command and HTTP status")
                    .with_unit("{request}")
                    .build(),
                mqtt_messages: meter
                    .u64_counter("somfy.mqtt.messages")
                    .with_description("MQTT messages received, by action")
                    .with_unit("{message}")
                    .build(),
            }
        }

        pub fn command(&self, source: &str, command: &str, ok: bool) {
            let attrs = [KeyValue::new("source", source.to_string()), KeyValue::new("command", command.to_string())];
            self.commands.add(1, &attrs);
            if !ok {
                self.command_errors.add(1, &attrs);
            }
        }

        pub fn frame(&self, shutter_id: &str, button: &str, ok: bool, duration: Duration) {
            let attrs = [
                KeyValue::new("shutter.id", shutter_id.to_string()),
                KeyValue::new("button", button.to_string()),
                KeyValue::new("outcome", if ok { "ok" } else { "error" }),
            ];
            self.rf_frames.add(1, &attrs);
            self.rf_duration.record(duration.as_secs_f64(), &attrs[2..]);
        }

        pub fn remote_press(&self, address: Option<&str>, button: &str) {
            // Unknown remotes (e.g. the neighbours') are not split by address.
            let attrs = [
                KeyValue::new("remote.address", address.unwrap_or("unknown").to_string()),
                KeyValue::new("remote.known", address.is_some()),
                KeyValue::new("button", button.to_string()),
            ];
            self.receiver_presses.add(1, &attrs);
        }

        pub fn http(&self, command: &str, status: u16) {
            let attrs = [
                KeyValue::new("command", command.to_string()),
                KeyValue::new("http.response.status_code", i64::from(status)),
            ];
            self.http_requests.add(1, &attrs);
        }

        pub fn mqtt(&self, action: &str) {
            self.mqtt_messages.add(1, &[KeyValue::new("action", action.to_string())]);
        }
    }

    static INSTRUMENTS: OnceLock<Instruments> = OnceLock::new();

    pub fn record_command(source: &str, command: &str, ok: bool) {
        if let Some(i) = INSTRUMENTS.get() {
            i.command(source, command, ok);
        }
    }

    pub fn record_frame(shutter_id: &str, button: &str, ok: bool, duration: Duration) {
        if let Some(i) = INSTRUMENTS.get() {
            i.frame(shutter_id, button, ok, duration);
        }
    }

    pub fn record_remote_press(address: Option<&str>, button: &str) {
        if let Some(i) = INSTRUMENTS.get() {
            i.remote_press(address, button);
        }
    }

    pub fn record_http(command: &str, status: u16) {
        if let Some(i) = INSTRUMENTS.get() {
            i.http(command, status);
        }
    }

    pub fn record_mqtt(action: &str) {
        if let Some(i) = INSTRUMENTS.get() {
            i.mqtt(action);
        }
    }

    fn key_values(attrs: &[(&'static str, Val<'_>)]) -> Vec<KeyValue> {
        attrs
            .iter()
            .map(|(k, v)| match *v {
                Val::Str(s) => KeyValue::new(*k, s.to_string()),
                Val::Int(i) => KeyValue::new(*k, i),
            })
            .collect()
    }

    /// Run `f` in a span (a child of the current one, if any); an `Err`
    /// marks the span as failed. Without a tracer provider this costs next
    /// to nothing.
    pub fn span<R>(
        name: impl Into<Cow<'static, str>>,
        kind: Kind,
        attrs: &[(&'static str, Val<'_>)],
        f: impl FnOnce() -> Result<R>,
    ) -> Result<R> {
        let tracer = global::tracer(SCOPE);
        let kind = match kind {
            Kind::Server => SpanKind::Server,
            Kind::Consumer => SpanKind::Consumer,
            Kind::Producer => SpanKind::Producer,
            Kind::Internal => SpanKind::Internal,
        };
        let span = tracer.span_builder(name).with_kind(kind).with_attributes(key_values(attrs)).start(&tracer);
        let cx = Context::current_with_span(span);
        let result = {
            let _guard = cx.clone().attach();
            f()
        };
        let span = cx.span();
        match &result {
            Ok(_) => span.set_status(Status::Ok),
            Err(e) => span.set_status(Status::error(format!("{e:#}"))),
        }
        span.end();
        result
    }

    fn headers_map(config: &TelemetryConfig) -> HashMap<String, String> {
        config.headers.iter().cloned().collect()
    }

    fn protocol(config: &TelemetryConfig) -> Protocol {
        match config.protocol {
            OtlpProtocol::HttpProtobuf => Protocol::HttpBinary,
            OtlpProtocol::HttpJson => Protocol::HttpJson,
        }
    }

    fn resource(config: &TelemetryConfig) -> Resource {
        let mut attrs = vec![KeyValue::new("service.version", env!("CARGO_PKG_VERSION"))];
        if let Some(host) = hostname() {
            attrs.push(KeyValue::new("host.name", host));
        }
        // Resource::builder() also reads OTEL_RESOURCE_ATTRIBUTES.
        Resource::builder().with_service_name(config.service_name.clone()).with_attributes(attrs).build()
    }

    fn hostname() -> Option<String> {
        let mut buf = [0u8; 256];
        // SAFETY: the buffer is valid for its length; gethostname writes a
        // NUL-terminated name into it (possibly truncated).
        #[cfg(unix)]
        if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } == 0 {
            let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            return std::str::from_utf8(&buf[..end]).ok().map(str::to_string).filter(|h| !h.is_empty());
        }
        let _ = &mut buf;
        std::env::var("HOSTNAME").ok()
    }

    /// The installed providers; dropping without [`Telemetry::shutdown`]
    /// loses the last batch.
    pub struct Telemetry {
        meter_provider: Option<SdkMeterProvider>,
        tracer_provider: Option<SdkTracerProvider>,
        logger_provider: Option<SdkLoggerProvider>,
    }

    impl Telemetry {
        /// Build the exporters and install the global providers. Call outside
        /// an async runtime (the HTTP client is a blocking one).
        pub fn init(config: &TelemetryConfig) -> Result<Telemetry> {
            let resource = resource(config);
            let mut telemetry = Telemetry { meter_provider: None, tracer_provider: None, logger_provider: None };

            if let Some(endpoint) = &config.metrics_endpoint {
                let exporter = opentelemetry_otlp::MetricExporter::builder()
                    .with_http()
                    .with_protocol(protocol(config))
                    .with_endpoint(endpoint.clone())
                    .with_timeout(config.timeout)
                    .with_headers(headers_map(config))
                    .build()
                    .context("cannot create the OTLP metric exporter")?;
                let reader = PeriodicReader::builder(exporter).with_interval(config.export_interval).build();
                let provider = SdkMeterProvider::builder().with_reader(reader).with_resource(resource.clone()).build();
                global::set_meter_provider(provider.clone());
                let _ = INSTRUMENTS.set(Instruments::new(&provider.meter(SCOPE)));
                telemetry.meter_provider = Some(provider);
            }

            if let Some(endpoint) = &config.traces_endpoint {
                let exporter = opentelemetry_otlp::SpanExporter::builder()
                    .with_http()
                    .with_protocol(protocol(config))
                    .with_endpoint(endpoint.clone())
                    .with_timeout(config.timeout)
                    .with_headers(headers_map(config))
                    .build()
                    .context("cannot create the OTLP span exporter")?;
                let provider =
                    SdkTracerProvider::builder().with_batch_exporter(exporter).with_resource(resource.clone()).build();
                global::set_tracer_provider(provider.clone());
                telemetry.tracer_provider = Some(provider);
            }

            if let Some(endpoint) = &config.logs_endpoint {
                let exporter = opentelemetry_otlp::LogExporter::builder()
                    .with_http()
                    .with_protocol(protocol(config))
                    .with_endpoint(endpoint.clone())
                    .with_timeout(config.timeout)
                    .with_headers(headers_map(config))
                    .build()
                    .context("cannot create the OTLP log exporter")?;
                let provider =
                    SdkLoggerProvider::builder().with_batch_exporter(exporter).with_resource(resource).build();
                crate::logging::set_extra_sink(Box::new(opentelemetry_appender_log::OpenTelemetryLogBridge::new(
                    &provider,
                )));
                telemetry.logger_provider = Some(provider);
            }

            let enabled: Vec<&str> = [
                config.metrics_endpoint.as_ref().map(|_| "metrics"),
                config.traces_endpoint.as_ref().map(|_| "traces"),
                config.logs_endpoint.as_ref().map(|_| "logs"),
            ]
            .into_iter()
            .flatten()
            .collect();
            info!(
                "OpenTelemetry: exporting {} as {} ({:?}) to {}",
                enabled.join(", "),
                config.service_name,
                config.protocol,
                config
                    .metrics_endpoint
                    .as_ref()
                    .or(config.traces_endpoint.as_ref())
                    .or(config.logs_endpoint.as_ref())
                    .map(String::as_str)
                    .unwrap_or("-")
            );
            Ok(telemetry)
        }

        /// Register the gauges: shutter positions and movements, component
        /// health. Read when the metrics are collected.
        pub fn observe(&self, shutter: Arc<Shutter>, health: Arc<Health>) {
            let Some(provider) = &self.meter_provider else {
                return;
            };
            observe_with(&provider.meter(SCOPE), shutter, health);
        }

        /// Flush and stop every exporter (bounded by the export timeout).
        pub fn shutdown(self) {
            let started = Instant::now();
            if let Some(p) = self.tracer_provider {
                if let Err(e) = p.shutdown() {
                    warn!("OpenTelemetry: trace export at shutdown failed: {e}");
                }
            }
            if let Some(p) = self.meter_provider {
                if let Err(e) = p.shutdown() {
                    warn!("OpenTelemetry: metric export at shutdown failed: {e}");
                }
            }
            if let Some(p) = self.logger_provider {
                crate::logging::clear_extra_sink();
                if let Err(e) = p.shutdown() {
                    warn!("OpenTelemetry: log export at shutdown failed: {e}");
                }
            }
            log::debug!("OpenTelemetry shut down in {:?}", started.elapsed());
        }
    }

    /// The gauges, on any meter (tests use an in-memory one).
    pub fn observe_with(meter: &Meter, shutter: Arc<Shutter>, health: Arc<Health>) {
        fn shutters(shutter: &Shutter) -> Vec<(String, String)> {
            shutter.config().data().shutters.iter().map(|(id, s)| (id.clone(), s.name.clone())).collect()
        }
        let s = shutter.clone();
        meter
            .i64_observable_gauge("somfy.shutter.position")
            .with_description("Estimated shutter position: 0 = closed, 100 = open")
            .with_unit("%")
            .with_callback(move |observer| {
                for (id, name) in shutters(&s) {
                    if let Some(position) = s.get_display_position(&id) {
                        observer.observe(
                            i64::from(position),
                            &[KeyValue::new("shutter.id", id), KeyValue::new("shutter.name", name)],
                        );
                    }
                }
            })
            .build();
        let s = shutter;
        meter
            .i64_observable_gauge("somfy.shutter.movement")
            .with_description("1 = opening, -1 = closing, 0 = stopped")
            .with_callback(move |observer| {
                for (id, name) in shutters(&s) {
                    let value = match s.get_movement_state(&id) {
                        Some(Movement::Opening) => 1,
                        Some(Movement::Closing) => -1,
                        _ => 0,
                    };
                    observer.observe(value, &[KeyValue::new("shutter.id", id), KeyValue::new("shutter.name", name)]);
                }
            })
            .build();
        let h = health.clone();
        meter
            .i64_observable_gauge("somfy.component.alive")
            .with_description("1 while the component's thread keeps beating")
            .with_callback(move |observer| {
                for (name, alive, _) in h.snapshot() {
                    observer.observe(i64::from(alive), &[KeyValue::new("component", name)]);
                }
            })
            .build();
        let h = health.clone();
        meter
            .i64_observable_gauge("somfy.component.ready")
            .with_description("1 when the component is ready (e.g. MQTT connected)")
            .with_callback(move |observer| {
                for (name, _, ready) in h.snapshot() {
                    observer.observe(i64::from(ready), &[KeyValue::new("component", name)]);
                }
            })
            .build();
        let h = health;
        meter
            .i64_observable_gauge("somfy.started")
            .with_description("1 once start-up has completed")
            .with_callback(move |observer| observer.observe(i64::from(h.is_started()), &[]))
            .build();
    }
}

#[cfg(not(feature = "otel"))]
mod noop {
    use std::borrow::Cow;
    use std::sync::Arc;
    use std::time::Duration;

    use anyhow::{bail, Result};

    use super::{Kind, TelemetryConfig, Val};
    use crate::health::Health;
    use crate::shutter::Shutter;

    pub fn record_command(_: &str, _: &str, _: bool) {}
    pub fn record_frame(_: &str, _: &str, _: bool, _: Duration) {}
    pub fn record_remote_press(_: Option<&str>, _: &str) {}
    pub fn record_http(_: &str, _: u16) {}
    pub fn record_mqtt(_: &str) {}

    pub fn span<R>(
        _: impl Into<Cow<'static, str>>,
        _: Kind,
        _: &[(&'static str, Val<'_>)],
        f: impl FnOnce() -> Result<R>,
    ) -> Result<R> {
        f()
    }

    pub struct Telemetry;

    impl Telemetry {
        pub fn init(_: &TelemetryConfig) -> Result<Telemetry> {
            bail!("OpenTelemetry export is not available: this binary was built without the \"otel\" feature")
        }
        pub fn observe(&self, _: Arc<Shutter>, _: Arc<Health>) {}
        pub fn shutdown(self) {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn resolve(settings: &OtelSettings, env: &[(&str, &str)]) -> Result<Option<TelemetryConfig>> {
        let env: HashMap<String, String> = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        TelemetryConfig::resolve(settings, |k| env.get(k).cloned())
    }

    fn enabled() -> OtelSettings {
        OtelSettings { enabled: true, ..OtelSettings::default() }
    }

    #[test]
    fn disabled_by_default() {
        assert_eq!(resolve(&OtelSettings::default(), &[]).unwrap(), None);
    }

    #[test]
    fn config_file_settings() {
        let settings = OtelSettings {
            endpoint: "http://collector:4318/".into(),
            protocol: "http/json".into(),
            headers: "Authorization=Bearer a+b%3D, X-Scope-OrgID=home".into(),
            service_name: "shutters".into(),
            export_interval_seconds: 15.0,
            traces: false,
            ..enabled()
        };
        let c = resolve(&settings, &[]).unwrap().unwrap();
        assert_eq!(c.metrics_endpoint.as_deref(), Some("http://collector:4318/v1/metrics"));
        assert_eq!(c.traces_endpoint, None);
        assert_eq!(c.logs_endpoint.as_deref(), Some("http://collector:4318/v1/logs"));
        assert_eq!(c.protocol, OtlpProtocol::HttpJson);
        assert_eq!(
            c.headers,
            vec![("authorization".into(), "Bearer a+b=".into()), ("x-scope-orgid".into(), "home".into())]
        );
        assert_eq!(c.service_name, "shutters");
        assert_eq!(c.export_interval, Duration::from_secs(15));
        assert_eq!(c.timeout, Duration::from_secs(10));
    }

    #[test]
    fn environment_overrides_and_enables() {
        let env = [
            ("OTEL_EXPORTER_OTLP_ENDPOINT", "http://otel:4318"),
            ("OTEL_EXPORTER_OTLP_TRACES_ENDPOINT", "http://tempo:4318/custom/traces"),
            ("OTEL_EXPORTER_OTLP_PROTOCOL", "http/json"),
            ("OTEL_EXPORTER_OTLP_HEADERS", "x-a=env"),
            ("OTEL_SERVICE_NAME", "from-env"),
            ("OTEL_METRIC_EXPORT_INTERVAL", "5000"),
            ("OTEL_EXPORTER_OTLP_TIMEOUT", "2500"),
            ("OTEL_LOGS_EXPORTER", "none"),
        ];
        let settings = OtelSettings { headers: "x-a=file,x-b=file".into(), ..OtelSettings::default() };
        let c = resolve(&settings, &env).unwrap().unwrap();
        assert_eq!(c.metrics_endpoint.as_deref(), Some("http://otel:4318/v1/metrics"));
        assert_eq!(c.traces_endpoint.as_deref(), Some("http://tempo:4318/custom/traces"));
        assert_eq!(c.logs_endpoint, None);
        assert_eq!(c.protocol, OtlpProtocol::HttpJson);
        assert_eq!(c.headers, vec![("x-b".into(), "file".into()), ("x-a".into(), "env".into())]);
        assert_eq!(c.service_name, "from-env");
        assert_eq!(c.export_interval, Duration::from_millis(5000));
        assert_eq!(c.timeout, Duration::from_millis(2500));
    }

    #[test]
    fn sdk_disabled_wins() {
        let env = [("OTEL_SDK_DISABLED", "TRUE"), ("OTEL_EXPORTER_OTLP_ENDPOINT", "http://otel:4318")];
        assert_eq!(resolve(&enabled(), &env).unwrap(), None);
    }

    #[test]
    fn all_signals_off_means_disabled() {
        let settings = OtelSettings { metrics: false, traces: false, logs: false, ..enabled() };
        assert_eq!(resolve(&settings, &[]).unwrap(), None);
    }

    #[test]
    fn rejects_invalid_values() {
        assert!(resolve(&OtelSettings { protocol: "grpc".into(), ..enabled() }, &[]).is_err());
        assert!(resolve(&OtelSettings { protocol: "smoke".into(), ..enabled() }, &[]).is_err());
        assert!(resolve(&OtelSettings { headers: "novalue".into(), ..enabled() }, &[]).is_err());
        assert!(resolve(&OtelSettings { endpoint: "collector:4318".into(), ..enabled() }, &[]).is_err());
        assert!(resolve(&OtelSettings { export_interval_seconds: 0.0, ..enabled() }, &[]).is_err());
        assert!(resolve(&enabled(), &[("OTEL_METRIC_EXPORT_INTERVAL", "soon")]).is_err());
        let https = resolve(&OtelSettings { endpoint: "https://otel.example".into(), ..enabled() }, &[]);
        assert_eq!(https.is_ok(), cfg!(feature = "otel-tls"));
    }

    #[test]
    fn header_decoding() {
        assert_eq!(percent_decode("a%20b%2Cc+d"), "a b,c+d");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz"), "%zz");
        assert!(parse_headers(" , ").unwrap().is_empty());
        assert!(parse_headers("=v").is_err());
    }

    #[test]
    fn span_passes_results_through() {
        let ok = span("test", Kind::Internal, &[("a", "b".into()), ("n", 1i64.into())], || Ok(42));
        assert_eq!(ok.unwrap(), 42);
        let err: Result<()> = span("test", Kind::Internal, &[], || bail!("boom"));
        assert_eq!(err.unwrap_err().to_string(), "boom");
    }
}

#[cfg(all(test, feature = "otel"))]
mod otel_tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    use opentelemetry::metrics::MeterProvider as _;
    use opentelemetry_sdk::metrics::data::{AggregatedMetrics, MetricData, ResourceMetrics};
    use opentelemetry_sdk::metrics::{InMemoryMetricExporter, PeriodicReader, SdkMeterProvider};

    use crate::health::Health;
    use crate::shutter::tests::{fixture, SID};

    fn collect(f: impl FnOnce(&opentelemetry::metrics::Meter)) -> Vec<ResourceMetrics> {
        let exporter = InMemoryMetricExporter::default();
        let provider =
            SdkMeterProvider::builder().with_reader(PeriodicReader::builder(exporter.clone()).build()).build();
        f(&provider.meter("test"));
        provider.force_flush().unwrap();
        exporter.get_finished_metrics().unwrap()
    }

    /// `(attributes, value)` of every data point of `name`, as strings.
    fn points(metrics: &[ResourceMetrics], name: &str) -> Vec<(Vec<String>, String)> {
        let mut out = Vec::new();
        for rm in metrics {
            for sm in rm.scope_metrics() {
                for m in sm.metrics().filter(|m| m.name() == name) {
                    let attrs = |it: &mut dyn Iterator<Item = &opentelemetry::KeyValue>| {
                        let mut v: Vec<String> = it.map(|kv| format!("{}={}", kv.key, kv.value)).collect();
                        v.sort();
                        v
                    };
                    match m.data() {
                        AggregatedMetrics::U64(MetricData::Sum(s)) => {
                            for p in s.data_points() {
                                out.push((attrs(&mut p.attributes()), p.value().to_string()));
                            }
                        }
                        AggregatedMetrics::I64(MetricData::Gauge(g)) => {
                            for p in g.data_points() {
                                out.push((attrs(&mut p.attributes()), p.value().to_string()));
                            }
                        }
                        AggregatedMetrics::F64(MetricData::Histogram(h)) => {
                            for p in h.data_points() {
                                out.push((attrs(&mut p.attributes()), p.count().to_string()));
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        out
    }

    #[test]
    fn counters_record_by_attribute() {
        let metrics = collect(|meter| {
            let i = Instruments::new(meter);
            i.command(source::WEB, "up", true);
            i.command(source::WEB, "up", true);
            i.command(source::MQTT, "down", false);
            i.frame(SID, "UP", true, Duration::from_millis(150));
            i.remote_press(None, "DOWN");
            i.remote_press(Some("0x27abcd"), "UP");
            i.http("getConfig", 200);
            i.mqtt("set_position");
        });
        let commands = points(&metrics, "somfy.commands");
        assert!(commands.contains(&(vec!["command=up".into(), "source=web".into()], "2".into())));
        assert!(commands.contains(&(vec!["command=down".into(), "source=mqtt".into()], "1".into())));
        assert_eq!(
            points(&metrics, "somfy.command.errors"),
            vec![(vec!["command=down".to_string(), "source=mqtt".to_string()], "1".to_string())]
        );
        assert_eq!(points(&metrics, "somfy.rf.frames")[0].1, "1");
        assert_eq!(
            points(&metrics, "somfy.rf.transmit.duration")[0],
            (vec!["outcome=ok".to_string()], "1".to_string())
        );
        let presses = points(&metrics, "somfy.receiver.presses");
        assert!(presses
            .iter()
            .any(|(a, _)| a.contains(&"remote.address=unknown".to_string())
                && a.contains(&"remote.known=false".to_string())));
        assert!(presses.iter().any(|(a, _)| a.contains(&"remote.address=0x27abcd".to_string())));
        assert_eq!(
            points(&metrics, "somfy.http.requests")[0].0,
            vec!["command=getConfig".to_string(), "http.response.status_code=200".to_string()]
        );
        assert_eq!(points(&metrics, "somfy.mqtt.messages")[0].0, vec!["action=set_position".to_string()]);
    }

    #[test]
    fn gauges_observe_shutters_and_health() {
        let f = fixture(Some(40), None, 1, false);
        let health = Arc::new(Health::new());
        health.register("MQTT", Duration::from_secs(60), true);
        health.set_ready("MQTT", true, "connected");
        health.mark_started();
        f.shutter.rise(SID).unwrap();
        let metrics = collect(|meter| observe_with(meter, f.shutter.clone(), health.clone()));
        assert_eq!(
            points(&metrics, "somfy.shutter.position"),
            vec![(vec![format!("shutter.id={SID}"), "shutter.name=Test".to_string()], "40".to_string())]
        );
        assert_eq!(points(&metrics, "somfy.shutter.movement")[0].1, "1");
        assert_eq!(
            points(&metrics, "somfy.component.ready"),
            vec![(vec!["component=MQTT".to_string()], "1".to_string())]
        );
        assert_eq!(points(&metrics, "somfy.component.alive")[0].1, "1");
        assert_eq!(points(&metrics, "somfy.started")[0].1, "1");
    }

    /// `(path, lowercased head, body)` of each request.
    type Requests = Arc<Mutex<Vec<(String, String, String)>>>;

    /// A minimal OTLP/HTTP receiver.
    fn fake_collector() -> (String, Requests) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let received: Requests = Default::default();
        let r = received.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut data = Vec::new();
                let mut buf = [0u8; 8192];
                let (head, body) = loop {
                    let Ok(n) = stream.read(&mut buf) else { break (String::new(), String::new()) };
                    if n == 0 {
                        break (String::new(), String::new());
                    }
                    data.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&data).to_string();
                    if let Some((head, body)) = text.split_once("\r\n\r\n") {
                        let len = head
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().to_string())
                            })
                            .and_then(|v| v.parse::<usize>().ok())
                            .unwrap_or(0);
                        if body.len() >= len {
                            break (head.to_string(), body.to_string());
                        }
                    }
                };
                let path = head.split_whitespace().nth(1).unwrap_or_default().to_string();
                r.lock().unwrap().push((path, head.to_ascii_lowercase(), body));
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}");
            }
        });
        (url, received)
    }

    /// The only test that installs the global providers.
    #[test]
    fn exports_all_signals_over_otlp_http() {
        crate::logging::init();
        let (url, received) = fake_collector();
        let settings = OtelSettings {
            enabled: true,
            endpoint: url,
            protocol: "http/json".into(),
            headers: "x-test=yes".into(),
            service_name: "somfy-test".into(),
            ..OtelSettings::default()
        };
        let config = TelemetryConfig::resolve(&settings, |_| None).unwrap().unwrap();
        let telemetry = Telemetry::init(&config).unwrap();
        record_command(source::CLI, "up", true);
        span("cli up", Kind::Internal, &[("shutter.id", SID.into())], || {
            span("rf.transmit", Kind::Producer, &[("rolling_code", 7i64.into())], || Ok(()))
        })
        .unwrap();
        log::info!("hello from the telemetry test");
        telemetry.shutdown();

        let received = received.lock().unwrap();
        let find = |path: &str| received.iter().find(|(p, _, _)| p == path).unwrap_or_else(|| panic!("no {path}"));
        let (_, head, metrics) = find("/v1/metrics");
        assert!(head.contains("x-test: yes"));
        assert!(head.contains("content-type: application/json"));
        assert!(metrics.contains("somfy.commands"));
        assert!(metrics.contains("somfy-test"));
        let (_, _, traces) = find("/v1/traces");
        assert!(traces.contains("cli up") && traces.contains("rf.transmit"));
        let (_, _, logs) = find("/v1/logs");
        assert!(logs.contains("hello from the telemetry test"));
    }
}
