//! What the embedding API fails with.

use std::fmt;

use crate::{Diagnostic, Diagnostics, RuntimeError, Severity, SourceMap};

/// Errors returned by the embedding API.
#[derive(Debug)]
pub enum Error {
    /// The source did not compile; `rendered` is the human-readable report.
    Compile {
        diagnostics: Diagnostics,
        rendered: String,
    },
    /// TypeScript code failed at run time.
    Runtime(RuntimeError),
    /// No exported function with this name.
    NotFound(String),
    /// The Rust signature does not match the TypeScript one.
    Signature(String),
    /// The call is not valid in the VM's current state.
    State(String),
    /// A native module could not be loaded.
    Native(String),
    /// A precompiled `.tslc` binary could not be encoded, decoded, or loaded.
    Binary(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Compile { rendered, .. } => f.write_str(rendered),
            Error::Runtime(e) => write!(f, "{e}"),
            Error::NotFound(name) => write!(f, "no exported function named `{name}`"),
            Error::Signature(msg) | Error::State(msg) | Error::Native(msg) | Error::Binary(msg) => {
                f.write_str(msg)
            }
        }
    }
}

impl std::error::Error for Error {}

impl From<RuntimeError> for Error {
    fn from(e: RuntimeError) -> Self {
        Error::Runtime(e)
    }
}

impl Error {
    /// `diagnostics`, some of them errors, of `sources`.
    pub(crate) fn compile(sources: &SourceMap, diagnostics: Diagnostics) -> Self {
        Error::Compile {
            rendered: render_errors_first(sources, &diagnostics),
            diagnostics,
        }
    }
}

/// `diagnostics` rendered, the errors before the warnings (each in their
/// order): what failed comes first, ahead of the notes on the code's cost
/// (an embedder shows the start of it, as nsh's error overlay does).
fn render_errors_first(sources: &SourceMap, diagnostics: &Diagnostics) -> String {
    let (errors, rest): (Vec<&Diagnostic>, Vec<&Diagnostic>) = diagnostics
        .iter()
        .partition(|d| d.severity == Severity::Error);
    errors
        .into_iter()
        .chain(rest)
        .map(|d| sources.render(d))
        .collect::<Vec<_>>()
        .join("\n")
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
