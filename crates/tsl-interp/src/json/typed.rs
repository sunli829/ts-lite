//! `JSON.parse<T>`: JSON text as values of the representation of a type.

use tsl_bytecode::Program;
use tsl_mir::{ClassKind, ElemKind, PrimKind, TypeDesc};
use tsl_runtime::{ErrorKind, Heap, Raw, RuntimeError, NULL};

use super::parse::{token_kind, Parser};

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
                unsafe { crate::machine::init_fields(obj, &meta.init) };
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
                unsafe { crate::machine::init_fields(obj, &meta.init) };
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
