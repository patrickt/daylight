use std::{fmt::Write, sync::LazyLock};

use super::{Outcome, Processor};
use crate::daylight_generated::daylight::ansi;
use crate::{languages, thread_locals::ThreadState};

use anstyle::{AnsiColor, Style};
use axum::response::IntoResponse;
use bytes::Bytes;
use http::StatusCode;
use tracing::instrument;
use tree_sitter_highlight as ts;

pub struct AnsiProcessor;

mod colors {
    pub const UNSTYLED: anstyle::Style = anstyle::Style::new();
    // pub const BOLD: anstyle::Style = UNSTYLED.bold();
}

static STYLES: LazyLock<[Style; languages::ALL_HIGHLIGHT_NAMES.len()]> =
    LazyLock::new(|| languages::ALL_HIGHLIGHT_NAMES.map(style_for));

fn style_for(name: &str) -> Style {
    match name {
        "comment" => AnsiColor::BrightBlack.on_default().italic(),
        "keyword" | "include" => AnsiColor::Magenta.on_default(),
        "string" => AnsiColor::Green.on_default(),
        "escape" | "string.escape" => AnsiColor::Cyan.on_default(),
        "string.special" => AnsiColor::Yellow.on_default(),
        "number" | "constant" => AnsiColor::Red.on_default(),
        "function" => AnsiColor::Blue.on_default(),
        "function.macro" => AnsiColor::Cyan.on_default(),
        "type" | "constructor" | "module" => AnsiColor::Yellow.on_default(),
        "attribute" | "label" => AnsiColor::Cyan.on_default(),
        "tag" => AnsiColor::Blue.on_default(),
        "tag.error" => AnsiColor::Red.on_default().underline(),
        "variable.builtin" => AnsiColor::Red.on_default().italic(),
        // variable, variable.parameter, operator, punctuation.*, delimiter,
        // property, embedded: plain
        _ => match name.rsplit_once('.') {
            Some((parent, _)) => style_for(parent),
            None => Style::new(),
        },
    }
}

fn lookup_color(hl: ts::Highlight) -> &'static anstyle::Style {
    STYLES.get(hl.0).unwrap_or(&colors::UNSTYLED)
}

impl Processor for AnsiProcessor {
    type Output = String;

    #[instrument(skip(language, contents, cancellation_flag))]
    fn process(
        ident: u16,
        filename: std::sync::Arc<str>,
        language: crate::languages::SharedConfig,
        contents: bytes::Bytes,
        include_injections: bool,
        cancellation_flag: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ) -> Outcome<Self::Output> {
        ThreadState::highlight_with_tree_sitter(|highlighter| {
            let iter_res = {
                highlighter.highlight(
                    &language.ts_config,
                    &contents,
                    Some(&cancellation_flag),
                    |s| {
                        if include_injections {
                            languages::from_name(s).map(|l| &l.ts_config)
                        } else {
                            None
                        }
                    },
                )
            };

            let iter = match iter_res {
                Ok(iter) => iter,
                Err(e) => {
                    return Outcome::failure(ident, filename, Some(language), e.into());
                }
            };

            use ts::HighlightEvent;
            let mut results = String::with_capacity(contents.len());
            let mut style_stack = vec![&colors::UNSTYLED];
            for item in iter {
                let evt = match item {
                    Ok(evt) => evt,
                    Err(e) => return Outcome::failure(ident, filename, Some(language), e.into()),
                };
                match evt {
                    HighlightEvent::Source { start, end } => {
                        let style = style_stack.last().unwrap();
                        // We know this is valid UTF-8, if we got this far.
                        let chunk = unsafe { str::from_utf8_unchecked(&contents[start..end]) };
                        write!(&mut results, "{}{}{:#}", style, chunk, style)
                            .expect("unexpected anstyle failure shold never happen")
                    }
                    HighlightEvent::HighlightStart(highlight) => {
                        style_stack.push(lookup_color(highlight));
                    }
                    HighlightEvent::HighlightEnd => {
                        style_stack.pop();
                    }
                }
            }
            Outcome::Success {
                ident,
                filename,
                language,
                contents: results,
            }
        })
    }

    #[instrument(skip(outputs), fields(count = outputs.len()))]
    fn build_response(
        outputs: Vec<Outcome<Self::Output>>,
    ) -> Result<axum::response::Response, crate::errors::FatalError> {
        ThreadState::build_flatbuffers(|mut builder| {
            builder.reset();
            let documents = outputs
                .into_iter()
                .map(|doc| {
                    let filename = builder.create_string(doc.filename());
                    let contents = match doc {
                        Outcome::Success { ref contents, .. } => {
                            Some(builder.create_string(&contents))
                        }
                        _ => None,
                    };
                    ansi::Document::create(
                        &mut builder,
                        &ansi::DocumentArgs {
                            ident: doc.ident(),
                            filename: Some(filename),
                            language: doc.language(),
                            contents,
                            error_code: doc.error_code(),
                        },
                    )
                })
                .collect::<Vec<_>>();
            let documents = Some(builder.create_vector(&documents));
            let response = ansi::Response::create(&mut builder, &ansi::ResponseArgs { documents });
            builder.finish(response, None);
            let response_bytes = builder.finished_data();
            Ok((StatusCode::OK, Bytes::copy_from_slice(response_bytes)).into_response())
        })
    }
}
