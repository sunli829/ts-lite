//! The bytecode interpreter.
//!
//! Frames live on one contiguous register stack; calls between TypeScript
//! functions do not recurse on the Rust stack.

mod dynamic;
mod enter;
mod errors;
mod fields;
mod host;
mod inspect;
mod json;
mod limits;
mod machine;
mod native;
mod read;
mod reflect;
mod run;
mod value;

pub use enter::MAX_CALL_DEPTH;
pub use host::{HostCx, HostData, HostFn, Pins, SharedPins};
pub use limits::Limits;
pub use machine::{ExecMode, HeapTypeStats, Machine, Options};
pub use native::helper_table;
pub use read::{ValueRef, ValueView};
