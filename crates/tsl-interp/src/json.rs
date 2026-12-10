//! `JSON` and `Object.keys` on `any` values (standard library S5): they
//! walk values by their runtime representation, using the program's class
//! metadata (field names and kinds).

use tsl_bytecode::Program;
use tsl_mir::ElemKind;
use tsl_runtime::{
    array_get, array_len, array_prim, dict_get, num, str_ref, ErrorKind, Heap, Intrinsic, Raw,
    RuntimeError, ValueKind, PRIM_REF,
};

use crate::field;

fn syntax_error(message: String) -> RuntimeError {
    let mut e = RuntimeError::new(ErrorKind::Error, message);
    e.name = "SyntaxError".into();
    e
}

fn quote(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn number(x: f64, out: &mut String) {
    if x.is_finite() {
        out.push_str(&num::f64_to_string(x));
    } else {
        out.push_str("null");
    }
}

/// A primitive of kind `k` (f64, f32, i32, i64, u8, boolean) as JSON.
fn prim(k: u8, raw: Raw, out: &mut String) {
    match k {
        0 => number(f64::from_bits(raw), out),
        1 => number(f32::from_bits(raw as u32) as f64, out),
        2 => number(raw as u32 as i32 as f64, out),
        3 => number(raw as i64 as f64, out),
        4 => number((raw as u8) as f64, out),
        _ => out.push_str(if raw & 1 != 0 { "true" } else { "false" }),
    }
}

struct Writer<'a> {
    heap: &'a mut Heap,
    prog: &'a Program,
    first_class: u32,
    indent: String,
    /// Objects being written (to detect cycles).
    stack: Vec<Raw>,
}

impl Writer<'_> {
    fn newline(&self, depth: usize, out: &mut String) {
        if !self.indent.is_empty() {
            out.push('\n');
            for _ in 0..depth {
                out.push_str(&self.indent);
            }
        }
    }

    /// Writes a value of a field or element kind.
    ///
    /// # Safety
    ///
    /// `raw` must be a value of kind `elem` (references: 0 or live).
    unsafe fn elem(
        &mut self,
        elem: ElemKind,
        raw: Raw,
        depth: usize,
        out: &mut String,
    ) -> Result<bool, RuntimeError> {
        let k = match elem {
            ElemKind::F64 => 0,
            ElemKind::F32 => 1,
            ElemKind::I32 => 2,
            ElemKind::I64 => 3,
            ElemKind::U8 => 4,
            ElemKind::Bool => 5,
            // SAFETY: guaranteed by the caller.
            ElemKind::Ref | ElemKind::NullableRef => return unsafe { self.value(raw, depth, out) },
        };
        prim(k, raw, out);
        Ok(true)
    }

    /// Writes a value; `false` when it has no JSON form (functions and
    /// other objects), which objects omit and arrays write as `null`.
    ///
    /// # Safety
    ///
    /// `raw` must be 0 or a live object of the heap.
    unsafe fn value(
        &mut self,
        raw: Raw,
        depth: usize,
        out: &mut String,
    ) -> Result<bool, RuntimeError> {
        // SAFETY: guaranteed by the caller.
        unsafe {
            let kind = self.heap.kind_of(raw);
            match kind {
                ValueKind::Null => out.push_str("null"),
                ValueKind::Str => quote(str_ref(raw), out),
                ValueKind::Prim(k) => prim(k, field::<u64>(raw, 8), out),
                ValueKind::Array => {
                    self.enter(raw)?;
                    let p = array_prim(raw);
                    let n = array_len(raw) as i64;
                    out.push('[');
                    for i in 0..n {
                        if i > 0 {
                            out.push(',');
                        }
                        self.newline(depth + 1, out);
                        let v = array_get(raw, i).unwrap_or(0);
                        if p == PRIM_REF {
                            let start = out.len();
                            if !self.value(v, depth + 1, out)? {
                                out.truncate(start);
                                out.push_str("null");
                            }
                        } else {
                            prim(p, v, out);
                        }
                    }
                    if n > 0 {
                        self.newline(depth, out);
                    }
                    out.push(']');
                    self.stack.pop();
                }
                ValueKind::Object(t) => {
                    let mut fields: Vec<(String, ElemKind, Raw)> = Vec::new();
                    if self.heap.is_dyn(raw) {
                        let shape = tsl_runtime::dyn_shape(raw);
                        let slots = tsl_runtime::dyn_slots(raw);
                        let keys: Vec<String> = self.heap.shapes().keys(shape).to_vec();
                        for (i, k) in keys.into_iter().enumerate() {
                            fields.push((
                                k,
                                ElemKind::Ref,
                                array_get(slots, i as i64).unwrap_or(0),
                            ));
                        }
                    } else if self.heap.is_dict(raw) {
                        let keys = self.heap.dict_keys(raw);
                        let vp = tsl_runtime::dict_value_prim(raw);
                        for i in 0..array_len(keys) as i64 {
                            let k = str_ref(array_get(keys, i).unwrap_or(0)).to_string();
                            let v = dict_get(raw, &k).unwrap_or(0);
                            let elem = match vp {
                                0 => ElemKind::F64,
                                1 => ElemKind::F32,
                                2 => ElemKind::I32,
                                3 => ElemKind::I64,
                                4 => ElemKind::U8,
                                5 => ElemKind::Bool,
                                _ => ElemKind::Ref,
                            };
                            fields.push((k, elem, v));
                        }
                    } else if t >= self.first_class
                        && ((t - self.first_class) as usize) < self.prog.classes.len()
                    {
                        let class = &self.prog.classes[(t - self.first_class) as usize];
                        for (name, off, elem, _) in &class.fields {
                            // ES private fields and hidden method fields.
                            if name.starts_with('#') || name.ends_with("#fn") {
                                continue;
                            }
                            let off = *off as u16;
                            let v = match elem.size() {
                                1 => field::<u8>(raw, off) as Raw,
                                4 => field::<u32>(raw, off) as Raw,
                                _ => field::<u64>(raw, off),
                            };
                            fields.push((name.clone(), *elem, v));
                        }
                    } else {
                        return Ok(false);
                    }
                    self.enter(raw)?;
                    out.push('{');
                    let mut first = true;
                    for (k, elem, v) in fields {
                        let mark = out.len();
                        if !first {
                            out.push(',');
                        }
                        self.newline(depth + 1, out);
                        quote(&k, out);
                        out.push(':');
                        if !self.indent.is_empty() {
                            out.push(' ');
                        }
                        if self.elem(elem, v, depth + 1, out)? {
                            first = false;
                        } else {
                            out.truncate(mark);
                        }
                    }
                    if !first {
                        self.newline(depth, out);
                    }
                    out.push('}');
                    self.stack.pop();
                }
            }
            Ok(true)
        }
    }

    fn enter(&mut self, raw: Raw) -> Result<(), RuntimeError> {
        if self.stack.contains(&raw) {
            return Err(RuntimeError::new(
                ErrorKind::TypeError,
                "Converting circular structure to JSON",
            ));
        }
        self.stack.push(raw);
        Ok(())
    }
}

struct Parser<'a, 'h> {
    s: &'a [u8],
    i: usize,
    heap: &'h mut Heap,
}

impl Parser<'_, '_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && matches!(self.s[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }

    fn fail<T>(&self) -> Result<T, RuntimeError> {
        Err(syntax_error(match self.s.get(self.i) {
            Some(&c) => format!(
                "Unexpected token '{}' in JSON at position {}",
                c as char, self.i
            ),
            None => "Unexpected end of JSON input".into(),
        }))
    }

    fn eat(&mut self, c: u8) -> Result<(), RuntimeError> {
        self.ws();
        if self.s.get(self.i) == Some(&c) {
            self.i += 1;
            Ok(())
        } else {
            self.fail()
        }
    }

    fn string(&mut self) -> Result<String, RuntimeError> {
        self.eat(b'"')?;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let Some(&c) = self.s.get(self.i) else {
                return self.fail();
            };
            self.i += 1;
            match c {
                b'"' => break,
                b'\\' => {
                    let Some(&e) = self.s.get(self.i) else {
                        return self.fail();
                    };
                    self.i += 1;
                    match e {
                        b'"' | b'\\' | b'/' => out.push(e),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'u' => {
                            let hex = |p: &mut Self| -> Result<u32, RuntimeError> {
                                let h =
                                    p.s.get(p.i..p.i + 4)
                                        .and_then(|h| std::str::from_utf8(h).ok());
                                let Some(v) = h.and_then(|h| u32::from_str_radix(h, 16).ok())
                                else {
                                    return p.fail();
                                };
                                p.i += 4;
                                Ok(v)
                            };
                            let mut code = hex(self)?;
                            // A surrogate pair.
                            if (0xd800..0xdc00).contains(&code)
                                && self.s.get(self.i..self.i + 2) == Some(b"\\u")
                            {
                                self.i += 2;
                                let low = hex(self)?;
                                code = 0x10000
                                    + ((code - 0xd800) << 10)
                                    + (low.wrapping_sub(0xdc00) & 0x3ff);
                            }
                            let ch = char::from_u32(code).unwrap_or('\u{fffd}');
                            let mut buf = [0; 4];
                            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                        }
                        _ => {
                            self.i -= 1;
                            return self.fail();
                        }
                    }
                }
                c if c < 0x20 => {
                    self.i -= 1;
                    return self.fail();
                }
                c => out.push(c),
            }
        }
        String::from_utf8(out).map_err(|_| syntax_error("Invalid UTF-8 in JSON string".into()))
    }

    fn value(&mut self) -> Result<Raw, RuntimeError> {
        self.ws();
        let Some(&c) = self.s.get(self.i) else {
            return self.fail();
        };
        match c {
            b'{' => {
                self.i += 1;
                let mut keys: Vec<String> = Vec::new();
                let mut values: Vec<Raw> = Vec::new();
                self.ws();
                if self.s.get(self.i) == Some(&b'}') {
                    self.i += 1;
                } else {
                    loop {
                        let k = self.string()?;
                        self.eat(b':')?;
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
                        match self.s.get(self.i) {
                            Some(b',') => self.i += 1,
                            Some(b'}') => {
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
            b'[' => {
                self.i += 1;
                let mut items: Vec<Raw> = Vec::new();
                self.ws();
                if self.s.get(self.i) == Some(&b']') {
                    self.i += 1;
                } else {
                    loop {
                        items.push(self.value()?);
                        self.ws();
                        match self.s.get(self.i) {
                            Some(b',') => self.i += 1,
                            Some(b']') => {
                                self.i += 1;
                                break;
                            }
                            _ => return self.fail(),
                        }
                    }
                }
                let layout = tsl_runtime::ElemLayout {
                    size: 8,
                    is_ref: true,
                    prim: PRIM_REF,
                };
                let arr = self.heap.alloc_array(layout, items.len() as u32);
                for (i, v) in items.into_iter().enumerate() {
                    // SAFETY: `arr` was just allocated with this length.
                    unsafe { tsl_runtime::array_set(arr, i as i64, v) };
                }
                Ok(arr)
            }
            b'"' => {
                let s = self.string()?;
                Ok(self.heap.alloc_str(s))
            }
            b't' if self.s[self.i..].starts_with(b"true") => {
                self.i += 4;
                Ok(self.heap.alloc_prim(5, 1))
            }
            b'f' if self.s[self.i..].starts_with(b"false") => {
                self.i += 5;
                Ok(self.heap.alloc_prim(5, 0))
            }
            b'n' if self.s[self.i..].starts_with(b"null") => {
                self.i += 4;
                Ok(0)
            }
            b'-' | b'0'..=b'9' => {
                let start = self.i;
                if self.s[self.i] == b'-' {
                    self.i += 1;
                }
                let digits = |p: &mut Self| {
                    let st = p.i;
                    while p.i < p.s.len() && p.s[p.i].is_ascii_digit() {
                        p.i += 1;
                    }
                    p.i > st
                };
                if !digits(self) {
                    return self.fail();
                }
                if self.s.get(self.i) == Some(&b'.') {
                    self.i += 1;
                    if !digits(self) {
                        return self.fail();
                    }
                }
                if matches!(self.s.get(self.i), Some(b'e' | b'E')) {
                    self.i += 1;
                    if matches!(self.s.get(self.i), Some(b'+' | b'-')) {
                        self.i += 1;
                    }
                    if !digits(self) {
                        return self.fail();
                    }
                }
                let text = std::str::from_utf8(&self.s[start..self.i]).unwrap_or("0");
                let x: f64 = text.parse().unwrap_or(f64::NAN);
                Ok(self.heap.alloc_prim(0, x.to_bits()))
            }
            _ => self.fail(),
        }
    }
}

/// The functions that need the program: `None` for the others.
///
/// # Safety
///
/// As for `Heap::intrinsic`.
pub(crate) unsafe fn program_intrinsic(
    op: Intrinsic,
    heap: &mut Heap,
    prog: &Program,
    first_class: u32,
    a: &[Raw],
) -> Option<Result<Raw, RuntimeError>> {
    // SAFETY: guaranteed by the caller.
    unsafe {
        Some(match op {
            Intrinsic::JsonStringify => {
                // The indent: a number of spaces (at most 10) or a string
                // (its first 10 characters).
                let indent = match heap.kind_of(a[1]) {
                    ValueKind::Str => str_ref(a[1]).chars().take(10).collect(),
                    ValueKind::Prim(k) if k <= 4 => {
                        let mut s = String::new();
                        prim(k, field::<u64>(a[1], 8), &mut s);
                        let n: f64 = s.parse().unwrap_or(0.0);
                        " ".repeat(n.clamp(0.0, 10.0) as usize)
                    }
                    _ => String::new(),
                };
                let mut w = Writer {
                    heap: &mut *heap,
                    prog,
                    first_class,
                    indent,
                    stack: Vec::new(),
                };
                let mut out = String::new();
                match w.value(a[0], 0, &mut out) {
                    Ok(true) => Ok(heap.alloc_str(out)),
                    // `undefined` in JavaScript.
                    Ok(false) => Ok(heap.alloc_str("undefined")),
                    Err(e) => Err(e),
                }
            }
            Intrinsic::JsonParse => {
                let text = str_ref(a[0]).as_bytes().to_vec();
                let mut p = Parser {
                    s: &text,
                    i: 0,
                    heap: &mut *heap,
                };
                let v = p.value();
                v.and_then(|v| {
                    p.ws();
                    if p.i < p.s.len() {
                        p.fail()
                    } else {
                        Ok(v)
                    }
                })
            }
            Intrinsic::Inspect => {
                let text = crate::inspect::Inspector::new(&mut *heap, prog, first_class).top(a[0]);
                Ok(heap.alloc_str(text))
            }
            Intrinsic::AnyKeys => {
                let raw = a[0];
                let mut keys: Vec<String> = Vec::new();
                if let ValueKind::Object(t) = heap.kind_of(raw) {
                    if heap.is_dyn(raw) {
                        keys = heap.shapes().keys(tsl_runtime::dyn_shape(raw)).to_vec();
                    } else if heap.is_dict(raw) {
                        let ks = heap.dict_keys(raw);
                        for i in 0..array_len(ks) as i64 {
                            keys.push(str_ref(array_get(ks, i).unwrap_or(0)).to_string());
                        }
                    } else if t >= first_class && ((t - first_class) as usize) < prog.classes.len()
                    {
                        for (name, ..) in &prog.classes[(t - first_class) as usize].fields {
                            if !name.starts_with('#') && !name.ends_with("#fn") {
                                keys.push(name.clone());
                            }
                        }
                    }
                }
                let layout = tsl_runtime::ElemLayout {
                    size: 8,
                    is_ref: true,
                    prim: PRIM_REF,
                };
                let arr = heap.alloc_array(layout, keys.len() as u32);
                for (i, k) in keys.into_iter().enumerate() {
                    let s = heap.alloc_str(k);
                    tsl_runtime::array_set(arr, i as i64, s);
                }
                Ok(arr)
            }
            _ => return None,
        })
    }
}
