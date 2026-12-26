//! The parts of the standard library that are written in TypeScript and
//! compiled with every program, or with those that use them.

/// A part of the prelude.
pub(crate) struct Prelude {
    /// `<prelude:...>`.
    pub(crate) name: &'static str,
    pub(crate) text: &'static str,
    /// Whether a program with this source uses it (`None`: every one does).
    used: Option<fn(&str) -> bool>,
}

impl Prelude {
    pub(crate) fn used_by<'a>(&self, mut texts: impl Iterator<Item = &'a str>) -> bool {
        self.used.is_none_or(|used| texts.any(used))
    }
}

macro_rules! preludes {
    ($($name:literal $(if $used:expr)?;)*) => {
        &[$(Prelude {
            name: concat!("<prelude:", $name, ">"),
            text: include_str!(concat!("../prelude/", $name, ".ts")),
            used: preludes!(@used $($used)?),
        }),*]
    };
    (@used) => { None };
    (@used $used:expr) => { Some($used) };
}

/// Every part, in dependency order.
pub(crate) const PRELUDES: &[Prelude] = preludes! {
    "errors";
    "core";
    "math";
    "number";
    "string";
    "promise";
    "generator";
    "timers";
    "json";
    "array";
    "collections";
    "object";
    "console";
    // Binary data uses `bigint` (`BigInt64Array`, `DataView.getBigInt64`).
    "bigint" if |text| uses_bigint(text) || uses_binary(text);
    "symbol" if uses_symbol;
    "date" if |text| text.contains("Date");
    "regexp" if uses_regexp;
    "arraybuffer" if uses_binary;
};

/// All built-in prelude TypeScript sources (`(logical_name, source)`), for API
/// documentation generation (`tsl doc`).
pub fn prelude_sources() -> Vec<(&'static str, &'static str)> {
    let short = |name: &'static str| &name["<prelude:".len()..name.len() - 1];
    (PRELUDES.iter().map(|p| (short(p.name), p.text))).collect()
}

/// Whether `text` mentions `RegExp` or may contain a regular expression
/// literal (a `/` that starts an operand: after `(`, `,`, `=`, `:`, `[`,
/// `!`, `&`, `|`, `?`, `{`, `}`, `;`, `return` or at the start).
fn uses_regexp(text: &str) -> bool {
    // String methods that may take a pattern or a replacement function.
    if ["RegExp", ".match(", ".matchAll(", ".search(", ".replace("]
        .iter()
        .any(|w| text.contains(w))
    {
        return true;
    }
    let b = text.as_bytes();
    for i in 0..b.len() {
        if b[i] != b'/' || matches!(b.get(i + 1), Some(b'/' | b'*')) {
            continue;
        }
        if i > 0 && matches!(b[i - 1], b'/' | b'*') {
            continue;
        }
        let mut j = i;
        while j > 0 && b[j - 1].is_ascii_whitespace() {
            j -= 1;
        }
        match j.checked_sub(1).map(|k| b[k]) {
            None => return true,
            Some(c) if b"(,=:[!&|?{};".contains(&c) => return true,
            _ if b[..j].ends_with(b"return") => return true,
            _ => {}
        }
    }
    false
}

fn uses_symbol(text: &str) -> bool {
    text.contains("Symbol(")
        || text.contains("Symbol.")
        || text.contains("symbol")
        || text.contains("Disposable")
        || text.contains("AsyncDisposable")
        || text.contains("using ")
}

/// Whether `text` mentions binary data: `ArrayBuffer`, `DataView` or a
/// typed array.
fn uses_binary(text: &str) -> bool {
    [
        "ArrayBuffer",
        "DataView",
        "Int8Array",
        "Uint8Array",
        "Uint8ClampedArray",
    ]
    .iter()
    .chain(&["Int16Array", "Uint16Array", "Int32Array", "Uint32Array"])
    .chain(&[
        "Float32Array",
        "Float64Array",
        "BigInt64Array",
        "BigUint64Array",
    ])
    .any(|w| text.contains(w))
}

/// Whether `text` mentions `bigint`, `BigInt` or a bigint literal (`12n`).
fn uses_bigint(text: &str) -> bool {
    if text.contains("bigint") || text.contains("BigInt") {
        return true;
    }
    let b = text.as_bytes();
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'$';
    for i in 1..b.len() {
        if b[i] == b'n' && b[i - 1].is_ascii_hexdigit() && !b.get(i + 1).copied().is_some_and(ident)
        {
            // The digits must start a token (not be the end of a name).
            let mut j = i - 1;
            while j > 0 && (b[j - 1].is_ascii_hexdigit() || b[j - 1] == b'x' || b[j - 1] == b'_') {
                j -= 1;
            }
            if b[j].is_ascii_digit() && (j == 0 || !ident(b[j - 1])) {
                return true;
            }
        }
    }
    false
}
