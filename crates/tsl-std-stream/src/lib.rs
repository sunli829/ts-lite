//! Node.js-compatible `node:stream`, `node:stream/promises`,
//! `node:stream/consumers`, `node:stream/web`, `node:string_decoder`,
//! `node:readline`, and `node:readline/promises` modules for `ts-lite`.

use tsl_native::Extension;

pub const STRING_DECODER_TS: &str = include_str!("../ts/string_decoder.ts");
pub const STREAM_TS: &str = include_str!("../ts/stream.ts");
pub const STREAM_PROMISES_TS: &str = include_str!("../ts/stream_promises.ts");
pub const STREAM_CONSUMERS_TS: &str = include_str!("../ts/stream_consumers.ts");
pub const STREAM_WEB_TS: &str = include_str!("../ts/stream_web.ts");
pub const READLINE_TS: &str = include_str!("../ts/readline.ts");
pub const READLINE_PROMISES_TS: &str = include_str!("../ts/readline_promises.ts");

/// Builds the `tsl-std-stream` extension (pure TypeScript modules depending on
/// `tsl-std-core`).
pub fn extension() -> Extension {
    Extension::new("tsl-std-stream")
        .with(tsl_std_core::extension())
        .ts_modules([
            ("node:string_decoder", STRING_DECODER_TS),
            ("node:stream", STREAM_TS),
            ("node:stream/promises", STREAM_PROMISES_TS),
            ("node:stream/consumers", STREAM_CONSUMERS_TS),
            ("node:stream/web", STREAM_WEB_TS),
            ("node:readline", READLINE_TS),
            ("node:readline/promises", READLINE_PROMISES_TS),
        ])
}

tsl_native::define_extension!(extension());
