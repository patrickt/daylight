mod html;
mod spans;
mod ansi;

pub use html::HtmlProcessor;
pub use spans::SpansProcessor;
pub use ansi::AnsiProcessor;
use opentelemetry::trace::Status;
use tracing_opentelemetry::OpenTelemetrySpanExt;

use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use axum::body::Bytes;

use crate::errors::{FatalError, NonFatalError};
use crate::languages;
use crate::daylight_generated::daylight::common;

/// The result of an enqueued highlight task.
pub struct Outcome<'a, T> {
    pub ident: u16,
    pub filename: &'a str,
    pub language: Option<languages::SharedConfig>,
    pub result: Result<T, NonFatalError>,
}

impl<'a, T> Outcome<'a, T> {
    pub fn failure(ident: u16, filename: &'a str, language: Option<languages::SharedConfig>, reason: NonFatalError) -> Self {
        tracing::Span::current().set_status(Status::Error {
            description: reason.to_string().into(),
        });
        Self { ident, filename, language, result: Err(reason) }
    }


    pub fn language(&self) -> common::Language {
        self.language.map(|l| l.fb_language).unwrap_or_default()
    }

    pub fn error_code(&self) -> common::ErrorCode {
        match self.result {
            Ok(_) => common::ErrorCode::NoError,
            Err(e) => e.into(),
        }
    }
}

/// Trait for processing highlight events into different output formats.
pub trait Processor: Send + Sync + 'static {
    type Output: Send;

    /// Process file contents and return the processed output.
    fn process(
        language: languages::SharedConfig,
        contents: Bytes,
        include_injections: bool,
        cancellation_flag: Arc<AtomicUsize>,
    ) -> Result<Self::Output, NonFatalError>;

    /// Build the final HTTP response from a collection of outputs.
    fn build_response(
        outputs: Vec<Outcome<'_, Self::Output>>,
    ) -> Result<axum::response::Response, FatalError>;
}
