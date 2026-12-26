//! JSON text as values of no particular type.

use tsl_mir::PrimKind;
use tsl_runtime::{Heap, Raw, RuntimeError, StrBuilder, Units, NULL};

pub(super) struct Parser<'a, 'h> {
    pub(super) s: Units<'a>,
    pub(super) i: usize,
    pub(super) heap: &'h mut Heap,
}

/// The JSON value kind starting with `c`, for messages.
pub(super) fn token_kind(c: Option<char>) -> &'static str {
    match c {
        Some('{') => "an object",
        Some('[') => "an array",
        Some('"') => "a string",
        Some('t' | 'f') => "a boolean",
        Some('n') => "null",
        Some('-' | '0'..='9') => "a number",
        _ => "invalid JSON",
    }
}

/// Whether `u` holds the UTF-16 encoding of `s`.
fn units_eq(u: Units<'_>, s: &str) -> bool {
    let mut n = 0;
    for (i, c) in s.encode_utf16().enumerate() {
        if i >= u.len() || u.at(i) != c {
            return false;
        }
        n = i + 1;
    }
    n == u.len()
}

impl Parser<'_, '_> {
    /// The unit at the position, as a character (surrogates, which only
    /// occur inside strings, as U+FFFD).
    pub(crate) fn peek(&self) -> Option<char> {
        (self.i < self.s.len())
            .then(|| char::from_u32(self.s.at(self.i) as u32).unwrap_or('\u{fffd}'))
    }

    pub(crate) fn rest_starts_with(&self, word: &str) -> bool {
        self.s.starts_with_at(&Units::One(word.as_bytes()), self.i)
    }

    pub(crate) fn ws(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            self.i += 1;
        }
    }

    pub(crate) fn fail<T>(&self) -> Result<T, RuntimeError> {
        Err(RuntimeError::syntax(match self.peek() {
            Some(c) => format!("Unexpected token '{c}' in JSON at position {}", self.i),
            None => "Unexpected end of JSON input".into(),
        }))
    }

    pub(crate) fn eat(&mut self, c: char) -> Result<(), RuntimeError> {
        self.ws();
        if self.peek() == Some(c) {
            self.i += 1;
            Ok(())
        } else {
            self.fail()
        }
    }

    fn hex4(&mut self) -> Result<u16, RuntimeError> {
        let mut v = 0u16;
        for _ in 0..4 {
            let Some(d) = self.peek().and_then(|c| c.to_digit(16)) else {
                return self.fail();
            };
            v = v * 16 + d as u16;
            self.i += 1;
        }
        Ok(v)
    }

    pub(crate) fn string(&mut self) -> Result<StrBuilder, RuntimeError> {
        self.eat('"')?;
        let mut out = StrBuilder::new();
        loop {
            let Some(c) = self.peek() else {
                return self.fail();
            };
            let unit = self.s.at(self.i);
            self.i += 1;
            match c {
                '"' => break,
                '\\' => {
                    let Some(e) = self.peek() else {
                        return self.fail();
                    };
                    self.i += 1;
                    let u = match e {
                        '"' | '\\' | '/' => e as u16,
                        'n' => 0x0A,
                        'r' => 0x0D,
                        't' => 0x09,
                        'b' => 0x08,
                        'f' => 0x0C,
                        'u' => self.hex4()?,
                        _ => {
                            self.i -= 1;
                            return self.fail();
                        }
                    };
                    out.push_unit(u);
                }
                c if (c as u32) < 0x20 => {
                    self.i -= 1;
                    return self.fail();
                }
                _ => out.push_unit(unit),
            }
        }
        Ok(out)
    }

    /// A number literal at the position.
    pub(crate) fn number(&mut self) -> Result<f64, RuntimeError> {
        let start = self.i;
        if self.peek() == Some('-') {
            self.i += 1;
        }
        let digits = |p: &mut Self| {
            let st = p.i;
            while p.peek().is_some_and(|c| c.is_ascii_digit()) {
                p.i += 1;
            }
            p.i > st
        };
        if !digits(self) {
            return self.fail();
        }
        if self.peek() == Some('.') {
            self.i += 1;
            if !digits(self) {
                return self.fail();
            }
        }
        if matches!(self.peek(), Some('e' | 'E')) {
            self.i += 1;
            if matches!(self.peek(), Some('+' | '-')) {
                self.i += 1;
            }
            if !digits(self) {
                return self.fail();
            }
        }
        let x = match self.s.slice(start, self.i) {
            Units::One(b) => std::str::from_utf8(b).ok().and_then(|t| t.parse().ok()),
            u => u.to_string_lossy().parse().ok(),
        };
        Ok(x.unwrap_or(f64::NAN))
    }

    /// A property key at the position, compared without decoding when it
    /// has no escapes: the index of the matching name in `names`, if any.
    pub(crate) fn key<'n>(
        &mut self,
        mut names: impl Iterator<Item = &'n str>,
    ) -> Result<Option<usize>, RuntimeError> {
        self.eat('"')?;
        let start = self.i;
        while self.i < self.s.len() {
            match self.s.at(self.i) {
                0x22 => {
                    let key = self.s.slice(start, self.i);
                    self.i += 1;
                    return Ok(names.position(|n| units_eq(key, n)));
                }
                0x5C | 0..=0x1F => break,
                _ => self.i += 1,
            }
        }
        // Escapes (or an error): decode it.
        self.i = start - 1;
        let k = self.string()?;
        Ok(names.position(|n| units_eq(k.units(), n)))
    }

    pub(crate) fn value(&mut self) -> Result<Raw, RuntimeError> {
        self.ws();
        let Some(c) = self.peek() else {
            return self.fail();
        };
        match c {
            '{' => {
                self.i += 1;
                let mut keys: Vec<String> = Vec::new();
                let mut values: Vec<Raw> = Vec::new();
                self.ws();
                if self.peek() == Some('}') {
                    self.i += 1;
                } else {
                    loop {
                        let k = self.string()?.units().to_string_lossy();
                        self.eat(':')?;
                        let v = self.value()?;
                        // A repeated key keeps the last value.
                        match keys.iter().position(|x| *x == k) {
                            Some(p) => values[p] = v,
                            None => {
                                keys.push(k);
                                values.push(v);
                            }
                        }
                        self.ws();
                        match self.peek() {
                            Some(',') => self.i += 1,
                            Some('}') => {
                                self.i += 1;
                                break;
                            }
                            _ => return self.fail(),
                        }
                    }
                }
                let names: Vec<&str> = keys.iter().map(String::as_str).collect();
                Ok(self.heap.alloc_dyn(&names, &values))
            }
            '[' => {
                self.i += 1;
                let mut items: Vec<Raw> = Vec::new();
                self.ws();
                if self.peek() == Some(']') {
                    self.i += 1;
                } else {
                    loop {
                        items.push(self.value()?);
                        self.ws();
                        match self.peek() {
                            Some(',') => self.i += 1,
                            Some(']') => {
                                self.i += 1;
                                break;
                            }
                            _ => return self.fail(),
                        }
                    }
                }
                let layout = tsl_runtime::ElemLayout::REFS;
                let arr = self.heap.alloc_array(layout, items.len() as u32);
                for (i, v) in items.into_iter().enumerate() {
                    // SAFETY: `arr` was just allocated with this length.
                    unsafe { tsl_runtime::array_set(arr, i as i64, v) };
                }
                Ok(arr)
            }
            '"' => {
                let s = self.string()?;
                Ok(self.heap.alloc_built(&s))
            }
            't' if self.rest_starts_with("true") => {
                self.i += 4;
                Ok(self.heap.alloc_prim(PrimKind::Bool.tag(), 1))
            }
            'f' if self.rest_starts_with("false") => {
                self.i += 5;
                Ok(self.heap.alloc_prim(PrimKind::Bool.tag(), 0))
            }
            'n' if self.rest_starts_with("null") => {
                self.i += 4;
                Ok(NULL)
            }
            '-' | '0'..='9' => {
                let x = self.number()?;
                Ok(self.heap.alloc_prim(PrimKind::F64.tag(), x.to_bits()))
            }
            _ => self.fail(),
        }
    }
}
