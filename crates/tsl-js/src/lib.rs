//! JavaScript from ts-lite programs, for where a JavaScript engine runs
//! them (the web).
//!
//! The program is what the source says, its types taken out: modules stay
//! modules, objects, functions, classes, arrays and promises are the
//! engine's own, so the output works with other JavaScript as TypeScript's
//! does. What only ts-lite has is rewritten first, as edits of the source
//! ([`rewrite`]): mapped expressions, `new Promise<T>()` with `fulfill` /
//! `fail`, and the module `reflect`. These call the small runtime
//! [`RUNTIME`], imported by the modules that need it. [oxc](https://oxc.rs) does the rest: enums,
//! namespaces, parameter properties, unused imports, printing.
//!
//! What the types say about names of other modules (which are types only)
//! comes from the whole program: [`Program`].

mod edits;
mod names;
mod rewrite;

use std::path::Path;

pub use names::Program;
use oxc_allocator::Allocator;
use oxc_codegen::{Codegen, CodegenOptions};
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use oxc_transformer::{JsxOptions, JsxRuntime, TransformOptions, Transformer};

/// The runtime of the emitted code (a JavaScript module).
pub const RUNTIME: &str = include_str!("runtime.js");

/// How JSX is emitted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Jsx {
    /// As written, for another tool (a framework's own compiler).
    #[default]
    Preserve,
    /// Calls of `jsx` / `jsxs` of the module `<source>/jsx-runtime`.
    Automatic(String),
}

#[derive(Clone)]
pub struct Options<'a> {
    pub jsx: Jsx,
    /// The specifier modules import [`RUNTIME`] by.
    pub runtime: &'a str,
    /// Whether to make a source map.
    pub source_map: bool,
    /// Whether the output is still TypeScript, for a tool that takes the
    /// types out by itself: only what TypeScript does not have is
    /// rewritten, and every line stays where it was. (A module without any
    /// comes out as it is, without a map.)
    pub keep_types: bool,
    /// What an import of this specifier becomes (`None`: it stays as it
    /// is).
    pub specifier: Option<Specifier<'a>>,
}

/// See [`Options::specifier`].
pub type Specifier<'a> = &'a dyn Fn(&str) -> Option<String>;

/// An emitted module.
#[derive(Debug)]
pub struct Output {
    pub code: String,
    /// Whether `code` is not the source as it is (only with
    /// [`Options::keep_types`]).
    pub changed: bool,
    /// The source map (JSON), from the source to `code`.
    pub map: Option<String>,
}

/// Something the output cannot express.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub message: String,
    /// Where (byte offsets of the source).
    pub start: u32,
    pub end: u32,
}

/// The syntax `path`'s extension says; files are modules (a script has no
/// imports to add).
fn source_type(path: &str) -> SourceType {
    let ty = if path.ends_with(".d.ts") {
        SourceType::d_ts()
    } else if path.ends_with(".tsx") {
        SourceType::tsx()
    } else {
        SourceType::ts()
    };
    ty.with_module(true)
}

fn errors(list: Vec<oxc_diagnostics::OxcDiagnostic>) -> Vec<Error> {
    list.into_iter()
        .map(|e| {
            let (start, end) = e
                .labels
                .first()
                .map_or((0, 0), |l| (l.offset(), l.offset() + l.len()));
            Error {
                message: e.message.to_string(),
                start,
                end,
            }
        })
        .collect()
}

/// The JavaScript of the module at `path`, whose source is `text`.
pub fn emit(
    program: &Program,
    path: &str,
    text: &str,
    options: &Options<'_>,
) -> Result<Output, Vec<Error>> {
    if path.ends_with(".json") {
        return Ok(Output {
            code: match options.keep_types {
                true => text.to_owned(),
                false => format!("export default {};\n", text.trim()),
            },
            changed: !options.keep_types,
            map: None,
        });
    }
    let edits = rewrite::rewrite(program, path, text, options)?;
    let edited = edits.apply(text);
    if options.keep_types {
        let changed = !edits.is_empty();
        return Ok(Output {
            map: (changed && options.source_map).then(|| edits.map(path, text, &edited)),
            code: edited,
            changed,
        });
    }
    let place = |list: Vec<Error>| -> Vec<Error> {
        list.into_iter()
            .map(|e| Error {
                start: edits.source_offset(e.start),
                end: edits.source_offset(e.end),
                ..e
            })
            .collect()
    };
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, &edited, source_type(path)).parse();
    if !parsed.diagnostics.is_empty() {
        return Err(place(errors(parsed.diagnostics.into_vec())));
    }
    let mut ast = parsed.program;
    let scoping = SemanticBuilder::new()
        // (The transform of enums needs their members' values.)
        .with_enum_eval(true)
        .build(&ast)
        .semantic
        .into_scoping();
    let settings = TransformOptions {
        jsx: match &options.jsx {
            Jsx::Preserve => JsxOptions::disable(),
            Jsx::Automatic(source) => JsxOptions {
                runtime: JsxRuntime::Automatic,
                import_source: Some(source.clone()),
                ..JsxOptions::enable()
            },
        },
        ..TransformOptions::default()
    };
    let done = Transformer::new(&allocator, Path::new(path), &settings)
        .build_with_scoping(scoping, &mut ast);
    if !done.diagnostics.is_empty() {
        return Err(place(errors(done.diagnostics.into_vec())));
    }
    let out = Codegen::new()
        .with_options(CodegenOptions {
            source_map_path: options.source_map.then(|| path.into()),
            ..CodegenOptions::default()
        })
        .build(&ast);
    Ok(Output {
        map: out
            .map
            .map(|map| edits.source_map(path, text, &edited, &map)),
        code: out.code,
        changed: true,
    })
}

#[cfg(test)]
mod tests;
