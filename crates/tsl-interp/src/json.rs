//! `JSON` and `Object.keys` on `any` values (standard library S5): they
//! walk values by their runtime representation, using the program's class
//! metadata (field names and kinds).

use tsl_bytecode::Program;
use tsl_mir::{ClassKind, ElemKind, PrimKind, TypeDesc};
use tsl_runtime::{
    array_get, array_len, array_prim, dict_get, num, str_ref, ErrorKind, Heap, Intrinsic, Raw,
    RuntimeError, StrBuilder, Units, ValueKind, NULL, PRIM_REF,
};

use crate::field;

/// A string as a JSON string literal; unpaired surrogates are escaped.
fn quote(s: Units<'_>, out: &mut String) {
    out.push('"');
    for c in char::decode_utf16(s.iter()) {
        match c {
            Ok('"') => out.push_str("\\\""),
            Ok('\\') => out.push_str("\\\\"),
            Ok('\n') => out.push_str("\\n"),
            Ok('\r') => out.push_str("\\r"),
            Ok('\t') => out.push_str("\\t"),
            Ok('\u{8}') => out.push_str("\\b"),
            Ok('\u{c}') => out.push_str("\\f"),
            Ok(c) if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            Ok(c) => out.push(c),
            Err(e) => out.push_str(&format!("\\u{:04x}", e.unpaired_surrogate())),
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
        _ => out.push_str(match raw as u8 {
            0 => "false",
            1 => "true",
            _ => "null",
        }),
    }
}

struct Writer<'a> {
    heap: &'a mut Heap,
    prog: &'a Program,
    first_class: u32,
    indent: String,
    /// Optional property allowlist (`JSON.stringify(v, string[])`).
    allowlist: Option<Vec<String>>,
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
        // (`undefined` in a `number` or `boolean` slot: no JSON form, as
        // the value `undefined`; `null` there is `null`.)
        match (elem, raw) {
            (ElemKind::F64, tsl_runtime::UNDEFINED_F64) => return Ok(false),
            (ElemKind::F64, tsl_runtime::NULL_F64) => {
                out.push_str("null");
                return Ok(true);
            }
            (ElemKind::Bool, r) if r & 0xff == tsl_runtime::UNDEFINED_BOOL => return Ok(false),
            (ElemKind::Bool, r) if r & 0xff == tsl_runtime::NULL_BOOL => {
                out.push_str("null");
                return Ok(true);
            }
            _ => {}
        }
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
                ValueKind::Undefined => return Ok(false),
                ValueKind::Null => out.push_str("null"),
                ValueKind::Str => quote(self.heap.units(raw), out),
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
                    let mut tuple = false;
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
                            let k = array_get(keys, i).unwrap_or(0);
                            let v = dict_get(raw, self.heap.units(k)).unwrap_or(0);
                            let k = str_ref(k).into_owned();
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
                        if class.kind == ClassKind::ClassValue {
                            return Ok(false);
                        }
                        // `bigint` values (also in a typed array) cannot be
                        // serialized, as in JavaScript.
                        if class.kind == ClassKind::BigInt
                            || matches!(class.kind, ClassKind::TypedArray(k) if k.is_bigint())
                        {
                            return Err(RuntimeError::new(
                                ErrorKind::TypeError,
                                "Do not know how to serialize a BigInt",
                            ));
                        }
                        // A tuple (type `[A, B]`, fields `0`, `1`, ...).
                        tuple = class.kind == ClassKind::Tuple;
                        let read =
                            |name: &str| {
                                class.fields.iter().find(|f| f.0 == name).map(
                                    |(_, off, elem, _)| {
                                        let off = *off as u16;
                                        if elem.is_ref() {
                                            tsl_runtime::read_ref_field(raw, off)
                                        } else if elem.size() == 4 {
                                            field::<u32>(raw, off) as Raw
                                        } else {
                                            field::<u64>(raw, off)
                                        }
                                    },
                                )
                            };
                        // A typed array: its elements under `"0"`, `"1"`, ...
                        if let ClassKind::TypedArray(kind) = class.kind {
                            if let (Some(bytes), Some(offset), Some(len)) =
                                (read("__bytes"), read("__offset"), read("__len"))
                            {
                                let values = tsl_runtime::bytes::typed_array_values(
                                    kind,
                                    bytes,
                                    offset as u32,
                                    len as u32,
                                );
                                for (i, x) in values.into_iter().enumerate() {
                                    fields.push((i.to_string(), ElemKind::F64, x.to_bits()));
                                }
                            }
                        }
                        // A `RegExp`, `ArrayBuffer` or `DataView` has no own
                        // enumerable properties (nor, besides its elements, a
                        // typed array).
                        let fields_of = if matches!(
                            class.kind,
                            ClassKind::RegExp
                                | ClassKind::ArrayBuffer
                                | ClassKind::DataView
                                | ClassKind::TypedArray(_)
                        ) {
                            &[][..]
                        } else {
                            &class.fields[..]
                        };
                        for (name, off, elem, _) in fields_of {
                            // ES private fields and hidden method fields.
                            if tsl_bytecode::is_hidden_field(name) {
                                continue;
                            }
                            let off = *off as u16;
                            let v = if elem.is_ref() {
                                tsl_runtime::read_ref_field(raw, off)
                            } else {
                                match elem.size() {
                                    1 => field::<u8>(raw, off) as Raw,
                                    4 => field::<u32>(raw, off) as Raw,
                                    _ => field::<u64>(raw, off),
                                }
                            };
                            fields.push((name.clone(), *elem, v));
                        }
                        // Then the enumerable data properties of its dynamic
                        // area (design doc 11.17: `const o: any = {};
                        // o.k = v`), in the order they were added.
                        if let Some(d) = self.heap.ext_area(raw) {
                            for (name, p) in self.heap.dyn_props(d, false) {
                                if !matches!(p, tsl_runtime::DynProp::Data(_))
                                    || fields.iter().any(|f| f.0 == name)
                                {
                                    continue;
                                }
                                let v = self.heap.dyn_slot_value(d, &name).unwrap_or(0);
                                fields.push((name, ElemKind::Ref, v));
                            }
                        }
                    } else {
                        return Ok(false);
                    }
                    self.enter(raw)?;
                    if tuple {
                        fields.sort_by_key(|f| f.0.parse::<usize>().unwrap_or(usize::MAX));
                        out.push('[');
                        let n = fields.len();
                        for (i, (_, elem, v)) in fields.into_iter().enumerate() {
                            if i > 0 {
                                out.push(',');
                            }
                            self.newline(depth + 1, out);
                            // Values JSON leaves out are `null` in arrays.
                            if !self.elem(elem, v, depth + 1, out)? {
                                out.push_str("null");
                            }
                        }
                        if n > 0 {
                            self.newline(depth, out);
                        }
                        out.push(']');
                        self.stack.pop();
                        return Ok(true);
                    }
                    out.push('{');
                    let mut first = true;
                    let ordered: Vec<(String, ElemKind, Raw)> =
                        if let Some(allowed) = &self.allowlist {
                            let mut picked = Vec::new();
                            for ak in allowed {
                                if let Some(f) = fields.iter().find(|(k, _, _)| k == ak) {
                                    picked.push(f.clone());
                                }
                            }
                            picked
                        } else {
                            fields
                        };
                    for (k, elem, v) in ordered {
                        let mark = out.len();
                        if !first {
                            out.push(',');
                        }
                        self.newline(depth + 1, out);
                        quote(StrBuilder::from(k.as_str()).units(), out);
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
    s: Units<'a>,
    i: usize,
    heap: &'h mut Heap,
}

impl Parser<'_, '_> {
    /// The unit at the position, as a character (surrogates, which only
    /// occur inside strings, as U+FFFD).
    fn peek(&self) -> Option<char> {
        (self.i < self.s.len())
            .then(|| char::from_u32(self.s.at(self.i) as u32).unwrap_or('\u{fffd}'))
    }

    fn rest_starts_with(&self, word: &str) -> bool {
        self.s.starts_with_at(&Units::One(word.as_bytes()), self.i)
    }

    fn ws(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            self.i += 1;
        }
    }

    fn fail<T>(&self) -> Result<T, RuntimeError> {
        Err(RuntimeError::syntax(match self.peek() {
            Some(c) => format!("Unexpected token '{c}' in JSON at position {}", self.i),
            None => "Unexpected end of JSON input".into(),
        }))
    }

    fn eat(&mut self, c: char) -> Result<(), RuntimeError> {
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

    fn string(&mut self) -> Result<StrBuilder, RuntimeError> {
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
    fn number(&mut self) -> Result<f64, RuntimeError> {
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
    fn key<'n>(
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

    fn value(&mut self) -> Result<Raw, RuntimeError> {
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

/// The JSON value kind starting with `c`, for messages.
fn token_kind(c: Option<char>) -> &'static str {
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

fn type_name(types: &[TypeDesc], ty: &TypeDesc) -> String {
    match ty {
        TypeDesc::Unknown => "any value".into(),
        TypeDesc::Prim(PrimKind::Bool) => "a boolean".into(),
        TypeDesc::Prim(_) => "a number".into(),
        TypeDesc::Str => "a string".into(),
        TypeDesc::StrIn(values) => {
            let quoted: Vec<String> = values.iter().map(|v| format!("{v:?}")).collect();
            quoted.join(" or ")
        }
        TypeDesc::OrNullish { inner, null, .. } => {
            let inner = type_name(types, &types[*inner as usize]);
            if *null {
                format!("{inner} or null")
            } else {
                inner
            }
        }
        TypeDesc::Array { .. } => "an array".into(),
        TypeDesc::Object { .. } | TypeDesc::Dict { .. } => "an object".into(),
        TypeDesc::Union(members) => {
            let mut names: Vec<String> = members
                .iter()
                .map(|m| type_name(types, &types[*m as usize]))
                .collect();
            names.dedup();
            match names.split_last() {
                Some((last, rest)) if !rest.is_empty() => {
                    format!("{} or {last}", rest.join(", "))
                }
                _ => names.concat(),
            }
        }
        TypeDesc::Other { name, .. } => format!("`{name}`"),
    }
}

/// The first type reachable from `types[t]` that values cannot be parsed
/// into (`TypeDesc::Other`): its name and why.
fn unparsable(types: &[TypeDesc], t: u32) -> Option<(&str, &str)> {
    let mut seen = vec![false; types.len()];
    let mut stack = vec![t];
    while let Some(t) = stack.pop() {
        if std::mem::replace(&mut seen[t as usize], true) {
            continue;
        }
        match &types[t as usize] {
            TypeDesc::Other { name, why } => return Some((name, why)),
            TypeDesc::OrNullish { inner, .. } => stack.push(*inner),
            TypeDesc::Array { elem, .. } => stack.push(*elem),
            TypeDesc::Dict { value, .. } => stack.push(*value),
            TypeDesc::Union(members) => stack.extend(members),
            TypeDesc::Object { fields, .. } => stack.extend(fields.iter().map(|f| f.1)),
            TypeDesc::Unknown | TypeDesc::Prim(_) | TypeDesc::Str | TypeDesc::StrIn(_) => {}
        }
    }
    None
}

/// Whether the result of intrinsic `op` with arguments `a` is a
/// reference (a GC root at the safepoint after it).
pub(crate) fn returns_ref(op: Intrinsic, prog: &Program, a: &[Raw]) -> bool {
    match op {
        Intrinsic::JsonParse => prog.types[a[1] as u32 as usize].is_ref(),
        _ => op.returns_ref(),
    }
}

/// Parses straight into the representation of a static type
/// (`JSON.parse<T>`, design doc 4.x).
struct TypedParser<'a, 'h, 'p> {
    p: Parser<'a, 'h>,
    prog: &'p Program,
    first_class: u32,
    /// After a type error, the property path to the value, innermost
    /// first (built as the error propagates).
    path: Vec<String>,
    /// Whether a type error (rather than a syntax error) occurred.
    type_failed: bool,
}

impl<'p> TypedParser<'_, '_, 'p> {
    fn mismatch<T>(&mut self, ty: &TypeDesc) -> Result<T, RuntimeError> {
        let found = token_kind(self.p.peek());
        if found == "invalid JSON" {
            return self.p.fail();
        }
        Err(self.type_error(format!(
            "expected {}, got {found}",
            type_name(&self.prog.types, ty)
        )))
    }

    fn type_error(&mut self, what: String) -> RuntimeError {
        self.type_failed = true;
        RuntimeError::new(ErrorKind::TypeError, what)
    }

    /// Records path segment `seg` for an error from a nested value.
    fn at(&mut self, e: RuntimeError, seg: impl FnOnce() -> String) -> RuntimeError {
        if self.type_failed {
            self.path.push(seg());
        }
        e
    }

    /// Parses a value of type `types[t]` as a union value (primitives
    /// boxed).
    ///
    /// # Safety
    ///
    /// As for [`Self::value`].
    unsafe fn union_member(&mut self, t: u32) -> Result<Raw, RuntimeError> {
        // SAFETY: guaranteed by the caller.
        let v = unsafe { self.value(t)? };
        Ok(match &self.prog.types[t as usize] {
            TypeDesc::Prim(k) => self.p.heap.alloc_prim(k.tag(), v),
            _ => v,
        })
    }

    /// Parses a value of type `ty`: a raw primitive for primitive types,
    /// a reference otherwise.
    ///
    /// # Safety
    ///
    /// Class indices in `ty` must be classes of the program.
    unsafe fn value(&mut self, t: u32) -> Result<Raw, RuntimeError> {
        let ty: &'p TypeDesc = &self.prog.types[t as usize];
        self.p.ws();
        let c = self.p.peek();
        match ty {
            TypeDesc::Unknown => self.p.value(),
            TypeDesc::Other { .. } => unreachable!("checked before parsing"),
            TypeDesc::Prim(PrimKind::Bool) => {
                if c == Some('t') && self.p.rest_starts_with("true") {
                    self.p.i += 4;
                    Ok(1)
                } else if c == Some('f') && self.p.rest_starts_with("false") {
                    self.p.i += 5;
                    Ok(0)
                } else {
                    self.mismatch(ty)
                }
            }
            TypeDesc::Prim(k) => {
                if matches!(c, Some('-' | '0'..='9')) {
                    let x = self.p.number()?;
                    Ok(crate::dynamic::from_f64(k.tag(), x))
                } else {
                    self.mismatch(ty)
                }
            }
            TypeDesc::Str => {
                if c == Some('"') {
                    let s = self.p.string()?;
                    Ok(self.p.heap.alloc_built(&s))
                } else {
                    self.mismatch(ty)
                }
            }
            TypeDesc::StrIn(values) => {
                if c != Some('"') {
                    return self.mismatch(ty);
                }
                let s = self.p.string()?;
                let text = s.units().to_string_lossy();
                if !values.contains(&text) {
                    return Err(self.type_error(format!(
                        "expected {}, got {text:?}",
                        type_name(&self.prog.types, ty)
                    )));
                }
                Ok(self.p.heap.alloc_built(&s))
            }
            TypeDesc::OrNullish { inner, null, .. } => {
                if *null && c == Some('n') && self.p.rest_starts_with("null") {
                    self.p.i += 4;
                    return Ok(NULL);
                }
                // SAFETY: guaranteed by the caller.
                unsafe { self.union_member(*inner) }
            }
            TypeDesc::Union(members) => {
                let types = &self.prog.types;
                let fits = |m: &&u32| match (&types[**m as usize], c) {
                    (TypeDesc::Prim(PrimKind::Bool), Some('t' | 'f')) => true,
                    (TypeDesc::Prim(k), Some('-' | '0'..='9')) => *k != PrimKind::Bool,
                    (TypeDesc::Str | TypeDesc::StrIn(_), Some('"')) => true,
                    (TypeDesc::Array { .. }, Some('[')) => true,
                    (TypeDesc::Object { .. } | TypeDesc::Dict { .. }, Some('{')) => true,
                    (TypeDesc::Unknown, _) => true,
                    _ => false,
                };
                match members.iter().find(fits) {
                    // SAFETY: guaranteed by the caller.
                    Some(m) => unsafe { self.union_member(*m) },
                    None => self.mismatch(ty),
                }
            }
            TypeDesc::Dict { value, kind } => {
                if c != Some('{') {
                    return self.mismatch(ty);
                }
                self.p.i += 1;
                let mut keys: Vec<Raw> = Vec::new();
                let mut values: Vec<Raw> = Vec::new();
                self.p.ws();
                if self.p.peek() == Some('}') {
                    self.p.i += 1;
                } else {
                    loop {
                        self.p.ws();
                        if self.p.peek() != Some('"') {
                            return self.p.fail();
                        }
                        let key = self.p.string()?;
                        self.p.eat(':')?;
                        // SAFETY: guaranteed by the caller.
                        let v = unsafe { self.value(*value) };
                        values.push(v.map_err(|e| {
                            self.at(e, || format!(".{}", key.units().to_string_lossy()))
                        })?);
                        keys.push(self.p.heap.alloc_built(&key));
                        self.p.ws();
                        match self.p.peek() {
                            Some(',') => self.p.i += 1,
                            Some('}') => {
                                self.p.i += 1;
                                break;
                            }
                            _ => return self.p.fail(),
                        }
                    }
                }
                let layout = tsl_runtime::ElemLayout {
                    size: kind.size(),
                    is_ref: kind.is_ref(),
                    prim: kind.prim_tag(),
                };
                Ok(crate::dynamic::dict_new(
                    self.p.heap,
                    layout,
                    &keys,
                    &values,
                ))
            }
            TypeDesc::Array { elem, kind } => {
                if c != Some('[') {
                    return self.mismatch(ty);
                }
                self.p.i += 1;
                let mut items: Vec<Raw> = Vec::new();
                self.p.ws();
                if self.p.peek() == Some(']') {
                    self.p.i += 1;
                } else {
                    loop {
                        // SAFETY: guaranteed by the caller.
                        let v = unsafe { self.value(*elem) };
                        let n = items.len();
                        items.push(v.map_err(|e| self.at(e, || format!("[{n}]")))?);
                        self.p.ws();
                        match self.p.peek() {
                            Some(',') => self.p.i += 1,
                            Some(']') => {
                                self.p.i += 1;
                                break;
                            }
                            _ => return self.p.fail(),
                        }
                    }
                }
                let layout = tsl_runtime::ElemLayout {
                    size: kind.size(),
                    is_ref: kind.is_ref(),
                    prim: kind.prim_tag(),
                };
                let arr = self.p.heap.alloc_array(layout, items.len() as u32);
                for (i, v) in items.into_iter().enumerate() {
                    // SAFETY: `arr` was just allocated with this length.
                    unsafe { tsl_runtime::array_set(arr, i as i64, v) };
                }
                Ok(arr)
            }
            // A tuple stored as an object, from an array: its elements in
            // order (a missing one `undefined`, extra ones ignored).
            TypeDesc::Object { class, fields }
                if c == Some('[')
                    && self.prog.classes[*class as usize].kind == ClassKind::Tuple =>
            {
                self.p.i += 1;
                let meta = &self.prog.classes[*class as usize];
                let obj = self
                    .p
                    .heap
                    .alloc_object(tsl_runtime::GcTypeId(self.first_class + class), meta.size);
                // SAFETY: a new object of the class.
                unsafe { crate::init_fields(obj, &meta.init) };
                self.p.ws();
                if self.p.peek() == Some(']') {
                    self.p.i += 1;
                    return Ok(obj);
                }
                let mut n = 0usize;
                loop {
                    let name = n.to_string();
                    match fields.iter().find(|(f, _)| *f == name) {
                        Some((_, fty)) => {
                            // SAFETY: guaranteed by the caller.
                            let v = unsafe { self.value(*fty) };
                            let v = v.map_err(|e| self.at(e, || format!("[{n}]")))?;
                            let (_, off, ek, _) = meta
                                .fields
                                .iter()
                                .find(|m| m.0 == name)
                                .expect("tuple field");
                            // SAFETY: the offset is inside the object.
                            unsafe { write_field(obj, *off, *ek, v) };
                        }
                        None => {
                            self.p.value()?;
                        }
                    }
                    n += 1;
                    self.p.ws();
                    match self.p.peek() {
                        Some(',') => self.p.i += 1,
                        Some(']') => {
                            self.p.i += 1;
                            break;
                        }
                        _ => return self.p.fail(),
                    }
                }
                Ok(obj)
            }
            TypeDesc::Object { class, fields } => {
                if c != Some('{') {
                    return self.mismatch(ty);
                }
                self.p.i += 1;
                let meta = &self.prog.classes[*class as usize];
                let obj = self
                    .p
                    .heap
                    .alloc_object(tsl_runtime::GcTypeId(self.first_class + class), meta.size);
                // SAFETY: a new object of the class. (Its fields start as
                // `undefined`: a missing property reads as `undefined`, as
                // in JavaScript.)
                unsafe { crate::init_fields(obj, &meta.init) };
                self.p.ws();
                if self.p.peek() == Some('}') {
                    self.p.i += 1;
                } else {
                    loop {
                        let found = self.p.key(fields.iter().map(|(n, _)| n.as_str()))?;
                        self.p.eat(':')?;
                        match found {
                            Some(f) => {
                                let (name, fty) = &fields[f];
                                // SAFETY: guaranteed by the caller.
                                let v = unsafe { self.value(*fty) };
                                let v = v.map_err(|e| self.at(e, || format!(".{name}")))?;
                                // The shape class has the properties in the
                                // same order.
                                let (_, off, ek, _) = match meta.fields.get(f) {
                                    Some(m) if m.0 == *name => m,
                                    _ => meta
                                        .fields
                                        .iter()
                                        .find(|m| m.0 == *name)
                                        .expect("shape field"),
                                };
                                // SAFETY: the offset is inside the object.
                                unsafe { write_field(obj, *off, *ek, v) };
                            }
                            // Unknown properties are ignored.
                            None => {
                                self.p.value()?;
                            }
                        }
                        self.p.ws();
                        match self.p.peek() {
                            Some(',') => self.p.i += 1,
                            Some('}') => {
                                self.p.i += 1;
                                break;
                            }
                            _ => return self.p.fail(),
                        }
                    }
                }
                Ok(obj)
            }
        }
    }
}

/// Writes `v` to a field of representation `kind` at `off`.
///
/// # Safety
///
/// `obj` must be a live object with such a field at `off`.
pub(crate) unsafe fn write_field(obj: Raw, off: u32, kind: ElemKind, v: Raw) {
    // SAFETY: guaranteed by the caller.
    unsafe {
        if kind.is_ref() {
            tsl_runtime::write_ref_field(obj, off as u16, v);
        } else {
            let p = (obj as *mut u8).add(off as usize);
            match kind.size() {
                1 => *p = v as u8,
                4 => *(p as *mut u32) = v as u32,
                _ => *(p as *mut u64) = v,
            }
        }
    }
}

/// `JSON.parse<T>(s)`: parses `s` into the representation of
/// `prog.types[ty]`; `SyntaxError` for invalid JSON, `TypeError` for a
/// value that does not have the type or a type that values cannot be
/// parsed into.
///
/// # Safety
///
/// `s` must be a live string; `ty` an index into `prog.types`, whose
/// class indices are classes of `prog` with GC type ids from
/// `first_class`.
pub(crate) unsafe fn parse_into(
    heap: &mut Heap,
    prog: &Program,
    first_class: u32,
    s: Raw,
    ty: u32,
) -> Result<Raw, RuntimeError> {
    if let Some((name, why)) = unparsable(&prog.types, ty) {
        return Err(RuntimeError::new(
            ErrorKind::TypeError,
            format!("JSON.parse: cannot parse into `{name}`: {why}"),
        ));
    }
    let mut t = TypedParser {
        p: Parser {
            s: heap.units(s),
            i: 0,
            heap,
        },
        prog,
        first_class,
        path: Vec::new(),
        type_failed: false,
    };
    // SAFETY: guaranteed by the caller.
    let v = match unsafe { t.value(ty) } {
        Ok(v) => v,
        Err(mut e) => {
            if t.type_failed {
                let path: String = t.path.iter().rev().map(String::as_str).collect();
                e.message = format!("JSON.parse: {} at ${path}", e.message);
            }
            return Err(e);
        }
    };
    t.p.ws();
    if t.p.i < t.p.s.len() {
        t.p.fail()
    } else {
        Ok(v)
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
                // (its first 10 units).
                let indent = match heap.kind_of(a[1]) {
                    ValueKind::Str => {
                        let u = heap.units(a[1]);
                        u.slice(0, u.len().min(10)).to_string_lossy()
                    }
                    ValueKind::Prim(k) if k <= 4 => {
                        let mut s = String::new();
                        prim(k, field::<u64>(a[1], 8), &mut s);
                        let n: f64 = s.parse().unwrap_or(0.0);
                        " ".repeat(n.clamp(0.0, 10.0) as usize)
                    }
                    _ => String::new(),
                };
                let allowlist = a.get(2).and_then(|&raw| {
                    if heap.kind_of(raw) != ValueKind::Array || array_prim(raw) != PRIM_REF {
                        return None;
                    }
                    let n = array_len(raw) as i64;
                    let mut list = Vec::new();
                    for i in 0..n {
                        let el = array_get(raw, i).unwrap_or(0);
                        if heap.kind_of(el) == ValueKind::Str {
                            let s = str_ref(el).into_owned();
                            if !list.contains(&s) {
                                list.push(s);
                            }
                        }
                    }
                    Some(list)
                });
                let mut w = Writer {
                    heap: &mut *heap,
                    prog,
                    first_class,
                    indent,
                    allowlist,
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
            Intrinsic::JsonParse => parse_into(heap, prog, first_class, a[0], a[1] as u32),
            Intrinsic::Inspect => {
                let text = crate::inspect::Inspector::new(&mut *heap, prog, first_class).top(a[0]);
                Ok(heap.alloc_str(text))
            }
            Intrinsic::ReflectDeepEqual => {
                let eq = crate::inspect::Inspector::new(&mut *heap, prog, first_class).deep_equal(
                    a[0],
                    a[1],
                    a[2] & 1 != 0,
                );
                Ok(eq as u64)
            }
            Intrinsic::AnyKeys => {
                let raw = a[0];
                let mut keys: Vec<String> = Vec::new();
                if let ValueKind::Object(t) = heap.kind_of(raw) {
                    // (A dynamic object's enumerable properties: accessors
                    // by their names, not those marked hidden.)
                    let enumerable = |heap: &mut Heap, d: Raw| -> Vec<String> {
                        heap.shapes()
                            .props(tsl_runtime::dyn_shape(d), false)
                            .into_iter()
                            .map(|(k, _)| k)
                            .collect()
                    };
                    if heap.is_dyn(raw) {
                        keys = enumerable(heap, raw);
                    } else if heap.is_dict(raw) {
                        let ks = heap.dict_keys(raw);
                        for i in 0..array_len(ks) as i64 {
                            keys.push(str_ref(array_get(ks, i).unwrap_or(0)).to_string());
                        }
                    } else if t >= first_class && ((t - first_class) as usize) < prog.classes.len()
                    {
                        let fields = &prog.classes[(t - first_class) as usize].fields;
                        for (name, ..) in fields {
                            if !tsl_bytecode::is_hidden_field(name) {
                                keys.push(name.clone());
                                continue;
                            }
                            // An object literal's accessor property (its
                            // `get#x#fn` / `set#x#fn` fields), as in JS.
                            let accessor = name.strip_suffix("#fn").and_then(|n| {
                                n.strip_prefix("get#").or_else(|| {
                                    let p = n.strip_prefix("set#")?;
                                    let getter = format!("get#{p}#fn");
                                    (!fields.iter().any(|f| f.0 == getter)).then_some(p)
                                })
                            });
                            if let Some(p) = accessor {
                                keys.push(p.to_string());
                            }
                        }
                        // (Then the properties of its dynamic area, design
                        // doc 11.17.)
                        if let Some(d) = heap.ext_area(raw) {
                            keys.extend(enumerable(heap, d));
                        }
                    }
                } else if heap.kind_of(raw) == ValueKind::Array {
                    // An array's indices, as `for...in` / `Object.keys`.
                    keys = (0..array_len(raw)).map(|i| i.to_string()).collect();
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
            Intrinsic::AnyHas => {
                let raw = a[0];
                let key = str_ref(a[1]);
                let found = if let ValueKind::Object(t) = heap.kind_of(raw) {
                    if heap.is_dyn(raw) {
                        heap.shapes()
                            .keys(tsl_runtime::dyn_shape(raw))
                            .iter()
                            .any(|k| k.as_str() == key.as_ref())
                    } else if heap.is_dict(raw) {
                        tsl_runtime::dict_get(raw, heap.units(a[1])).is_some()
                    } else if t >= first_class && ((t - first_class) as usize) < prog.classes.len()
                    {
                        let cls = &prog.classes[(t - first_class) as usize];
                        let fn_field = format!("{key}#fn");
                        let getter = format!("get#{key}");
                        cls.fields.iter().any(|(name, ..)| {
                            (!tsl_bytecode::is_hidden_field(name) && name.as_str() == key.as_ref())
                                || name == &fn_field
                        }) || cls
                            .methods
                            .iter()
                            .any(|(name, _)| name.as_str() == key.as_ref() || *name == getter)
                            || heap.ext_area(raw).is_some_and(|d| {
                                // (A property of its dynamic area, design doc
                                // 11.17.)
                                heap.shapes()
                                    .prop(tsl_runtime::dyn_shape(d), &key)
                                    .is_some()
                            })
                    } else {
                        false
                    }
                } else if heap.kind_of(raw) == ValueKind::Array {
                    // `length` and an index below it.
                    key == "length"
                        || key.parse::<u32>().is_ok_and(|i| {
                            i.to_string() == key.as_ref() && i < tsl_runtime::array_len(raw)
                        })
                } else {
                    false
                };
                Ok(found as u64)
            }
            Intrinsic::AnyDefine => {
                let (obj, key) = (a[0], str_ref(a[1]).into_owned());
                let flags = a[5] as u32;
                let area = match heap.kind_of(obj) {
                    ValueKind::Object(_) if heap.is_dyn(obj) => Some(obj),
                    ValueKind::Object(t)
                        if t >= first_class
                            && ((t - first_class) as usize) < prog.classes.len()
                            && prog.classes[(t - first_class) as usize]
                                .fields
                                .iter()
                                .any(|f| f.0 == key) =>
                    {
                        return Some(Err(RuntimeError::new(
                            ErrorKind::TypeError,
                            format!("cannot redefine property `{key}` declared by the class"),
                        )));
                    }
                    ValueKind::Object(_) | ValueKind::Array => heap.ext_area_or_new(obj),
                    _ => None,
                };
                let Some(d) = area else {
                    return Some(Err(RuntimeError::new(
                        ErrorKind::TypeError,
                        "properties can only be defined on objects",
                    )));
                };
                heap.dyn_delete(d, &key);
                let put = |heap: &mut Heap, k: String, v: Raw| heap.dyn_put(d, &k, v);
                let r = if flags & 1 != 0 {
                    let mut r = Ok(());
                    if a[3] != tsl_runtime::UNDEFINED {
                        r = put(heap, format!("{}{key}", tsl_runtime::GETTER_KEY), a[3]);
                    }
                    if r.is_ok() && a[4] != tsl_runtime::UNDEFINED {
                        r = put(heap, format!("{}{key}", tsl_runtime::SETTER_KEY), a[4]);
                    }
                    if r.is_ok() && a[3] == tsl_runtime::UNDEFINED && a[4] == tsl_runtime::UNDEFINED
                    {
                        // (An accessor without functions reads `undefined`.)
                        r = put(heap, format!("{}{key}", tsl_runtime::GETTER_KEY), NULL);
                    }
                    r
                } else {
                    put(heap, key.clone(), a[2])
                };
                let r = match r {
                    Ok(()) if flags & 2 == 0 => {
                        put(heap, format!("{}{key}", tsl_runtime::HIDDEN_KEY), NULL)
                    }
                    r => r,
                };
                r.map(|()| 0)
            }
            Intrinsic::OwnKeys => {
                let raw = a[0];
                let mut keys: Vec<String> = Vec::new();
                // The enumerable properties of a dynamic area (accessors by
                // their names, not those marked hidden).
                let area_keys = |heap: &mut Heap, d: Raw, keys: &mut Vec<String>| {
                    let all = heap.shapes().keys(tsl_runtime::dyn_shape(d)).to_vec();
                    for k in &all {
                        if k.starts_with(tsl_runtime::HIDDEN_KEY) {
                            continue;
                        }
                        let name = k
                            .strip_prefix(tsl_runtime::GETTER_KEY)
                            .or_else(|| k.strip_prefix(tsl_runtime::SETTER_KEY))
                            .unwrap_or(k);
                        let hidden = format!("{}{name}", tsl_runtime::HIDDEN_KEY);
                        if !all.contains(&hidden) && !keys.iter().any(|x| x == name) {
                            keys.push(name.to_string());
                        }
                    }
                };
                if let ValueKind::Object(t) = heap.kind_of(raw) {
                    if heap.is_dyn(raw) {
                        area_keys(heap, raw, &mut keys);
                    } else if heap.is_dict(raw) {
                        let ks = heap.dict_keys(raw);
                        for i in 0..array_len(ks) as i64 {
                            keys.push(str_ref(array_get(ks, i).unwrap_or(0)).to_string());
                        }
                    } else if t >= first_class && ((t - first_class) as usize) < prog.classes.len()
                    {
                        for (name, ..) in &prog.classes[(t - first_class) as usize].fields {
                            // (An object literal's getter `get#x#fn` and
                            // method `m#fn`: own properties `x`, `m`.)
                            let own = match name.strip_suffix("#fn") {
                                Some(m) if m.starts_with("set#") => None,
                                Some(m) => Some(m.strip_prefix("get#").unwrap_or(m)),
                                None if tsl_bytecode::is_hidden_field(name) => None,
                                None => Some(name.as_str()),
                            };
                            if let Some(n) = own.filter(|n| !keys.iter().any(|k| k == n)) {
                                keys.push(n.to_string());
                            }
                        }
                        if let Some(d) = heap.ext_area(raw) {
                            area_keys(heap, d, &mut keys);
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
            Intrinsic::AnyDelete => {
                let (obj, key) = (a[0], str_ref(a[1]).into_owned());
                match heap.kind_of(obj) {
                    ValueKind::Object(_) if heap.is_dyn(obj) => {
                        heap.dyn_delete(obj, &key);
                        Ok(1)
                    }
                    ValueKind::Object(t)
                        if t >= first_class
                            && ((t - first_class) as usize) < prog.classes.len()
                            && prog.classes[(t - first_class) as usize]
                                .fields
                                .iter()
                                .any(|f| f.0 == key) =>
                    {
                        Ok(0)
                    }
                    ValueKind::Object(_) | ValueKind::Array => {
                        if let Some(d) = heap.ext_area(obj) {
                            heap.dyn_delete(d, &key);
                        }
                        Ok(1)
                    }
                    _ => Ok(1),
                }
            }
            _ => return None,
        })
    }
}
