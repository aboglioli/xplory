use opentelemetry::global;
use opentelemetry::trace::TracerProvider;
use opentelemetry_otlp::{MetricExporter, SpanExporter, WithExportConfig};
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::metrics::SdkMeterProvider;
use opentelemetry_sdk::propagation::TraceContextPropagator;
use opentelemetry_sdk::trace::SdkTracerProvider;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer, fmt};

use crate::config::{LogFormat, ServerConfig};

const SERVICE: &str = "xplory";

pub(crate) struct Telemetry {
    traces: Option<SdkTracerProvider>,
    metrics: Option<SdkMeterProvider>,
}

impl Telemetry {
    pub(crate) fn start(config: &ServerConfig) -> Result<Self, String> {
        let (traces, metrics) = match &config.otlp_endpoint {
            Some(endpoint) => {
                let (traces, metrics) = exporters(endpoint)?;
                (Some(traces), Some(metrics))
            }
            None => (None, None),
        };
        if let Some(metrics) = &metrics {
            global::set_meter_provider(metrics.clone());
        }
        let spans = traces.as_ref().map(|traces| {
            global::set_text_map_propagator(TraceContextPropagator::new());
            tracing_opentelemetry::layer().with_tracer(traces.tracer(SERVICE))
        });
        let lines = match config.log_format {
            LogFormat::Json => fmt::layer().json().with_span_list(false).boxed(),
            LogFormat::Text => fmt::layer().boxed(),
        };
        let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
        let _ = tracing_subscriber::registry()
            .with(filter)
            .with(spans)
            .with(lines)
            .try_init();
        Ok(Self { traces, metrics })
    }

    pub(crate) async fn finish(self) {
        let sent = tokio::task::spawn_blocking(move || {
            let traces = self.traces.map(|traces| traces.shutdown());
            let metrics = self.metrics.map(|metrics| metrics.shutdown());
            traces.is_none_or(|result| result.is_ok())
                && metrics.is_none_or(|result| result.is_ok())
        })
        .await;
        if !matches!(sent, Ok(true)) {
            tracing::warn!("the last traces and metrics could not be sent");
        }
    }
}

fn exporters(endpoint: &str) -> Result<(SdkTracerProvider, SdkMeterProvider), String> {
    let base = endpoint.trim_end_matches('/').to_owned();
    let (spans, metrics) = std::thread::spawn(move || {
        let spans = SpanExporter::builder()
            .with_http()
            .with_endpoint(format!("{base}/v1/traces"))
            .build()
            .map_err(|error| error.to_string())?;
        let metrics = MetricExporter::builder()
            .with_http()
            .with_endpoint(format!("{base}/v1/metrics"))
            .build()
            .map_err(|error| error.to_string())?;
        Ok::<_, String>((spans, metrics))
    })
    .join()
    .map_err(|_| "the telemetry exporter could not be built".to_owned())?
    .map_err(|error| format!("server.otlp_endpoint: {error}"))?;
    let resource = Resource::builder().with_service_name(SERVICE).build();
    Ok((
        SdkTracerProvider::builder()
            .with_resource(resource.clone())
            .with_batch_exporter(spans)
            .build(),
        SdkMeterProvider::builder()
            .with_resource(resource)
            .with_periodic_exporter(metrics)
            .build(),
    ))
}
