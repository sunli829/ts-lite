//! Node.js-compatible `node:stream`, `node:stream/promises`,
//! `node:string_decoder`, and `node:readline` modules for `ts-lite`.

use ts_lite::{Result, Vm};

pub const STRING_DECODER_TS: &str = include_str!("../ts/string_decoder.ts");
pub const STREAM_TS: &str = include_str!("../ts/stream.ts");
pub const STREAM_PROMISES_TS: &str = include_str!("../ts/stream_promises.ts");
pub const READLINE_TS: &str = include_str!("../ts/readline.ts");

/// Registers `node:string_decoder`, `node:stream`, `node:stream/promises`, and
/// `node:readline` (and bare aliases) on `vm`. Safe to call multiple times.
pub fn register(vm: &mut Vm) -> Result<()> {
    tsl_std_core::register(vm)?;
    for (name, src) in [
        ("node:string_decoder", STRING_DECODER_TS),
        ("node:stream", STREAM_TS),
        ("node:stream/promises", STREAM_PROMISES_TS),
        ("node:readline", READLINE_TS),
    ] {
        if !vm.has_ts_module(name) {
            vm.register_ts_module(name, src)?;
        }
    }
    Ok(())
}
