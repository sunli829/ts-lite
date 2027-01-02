//! `console.log` of non-string values, formatted like Node's
//! `util.inspect` with its defaults (depth 2, `breakLength` 80, `compact`
//! 3, at most 100 array items): `{ a: 1, b: 'x' }`, `[ 1, 2 ]`,
//! `Point { x: 1 }`, `Map(1) { 'a' => 1 }`, long arrays grouped in columns.

use std::borrow::Cow;

use crate::{
    bytecode::{Class, Program},
    diagnostics::names::{is_hidden_field, is_symbol, symbol_of, MemberName, BUILTIN_MEMBER},
    interp::{
        fields::field,
        functions::{self, function_info},
        own::{each_own_field, listed_property, property_of, with_added, CLASS_OBJECT},
    },
    mir::{ClassKind, ElemKind, TypedArrayKind},
    runtime::{
        array_get, array_len, array_prim, dict_get, is_nullish, num, str_ref, DynProp, Heap, Raw,
        StrBuilder, Units, ValueKind, PRIM_REF,
    },
};

const DEPTH: usize = 2;
const BREAK_LENGTH: usize = 80;
const COMPACT: usize = 3;
const MAX_ARRAY_LENGTH: usize = 100;

/// A value read from a field or element.
#[derive(Clone, Copy)]
enum Val {
    Prim(u8, Raw),
    Ref(Raw),
    /// An accessor property: its getter and its setter (0: none). It is not
    /// called.
    Accessor(Raw, Raw),
}

/// Properties: name and value.
type Props = Vec<(String, Val)>;

pub(crate) struct Inspector<'a> {
    heap: &'a mut Heap,
    prog: &'a Program,
    first_class: u32,
    indentation: usize,
    current_depth: usize,
    seen: Vec<Raw>,
    /// Objects referenced circularly, numbered in order of discovery.
    circular: Vec<Raw>,
}

fn number(x: f64) -> String {
    if x == 0.0 && x.is_sign_negative() {
        "-0".into()
    } else {
        num::f64_to_string(x)
    }
}

fn prim(k: u8, raw: Raw) -> String {
    match k {
        0 => number(f64::from_bits(raw)),
        1 => number(f32::from_bits(raw as u32) as f64),
        2 => number(raw as u32 as i32 as f64),
        3 => number(raw as i64 as f64),
        4 => number((raw as u8) as f64),
        _ => crate::runtime::bool_text(raw).into(),
    }
}

/// A string in quotes, as Node shows strings inside objects (unpaired
/// surrogates escaped).
fn quote(u: Units<'_>) -> String {
    let has = |c: u8| u.iter().any(|x| x == c as u16);
    let q = if !has(b'\'') {
        '\''
    } else if !has(b'"') {
        '"'
    } else if !has(b'`') && u.index_of(&Units::One(b"${"), 0).is_none() {
        '`'
    } else {
        '\''
    };
    let mut out = String::with_capacity(u.len() + 2);
    out.push(q);
    for c in char::decode_utf16(u.iter()) {
        let c = match c {
            Ok(c) => c,
            Err(e) => {
                out.push_str(&format!("\\u{:x}", e.unpaired_surrogate()));
                continue;
            }
        };
        match c {
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\u{b}' => out.push_str("\\v"),
            '\\' => out.push_str("\\\\"),
            c if c == q => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02X}", c as u32))
            }
            c => out.push(c),
        }
    }
    out.push(q);
    out
}

/// Time `t`, in milliseconds since 1970, as `Date.toISOString` has it.
fn date_text(t: f64) -> String {
    if !t.is_finite() {
        return "Invalid Date".into();
    }
    let ms = t as i64;
    let (days, time) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    // The civil date, by 400-year eras of years that start in March.
    let z = days + 719_468;
    let (era, day) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let from_march = (5 * day + 2) / 153;
    let day = day - (153 * from_march + 2) / 5 + 1;
    let month = from_march + if from_march < 10 { 3 } else { -9 };
    let year = year + era * 400 + i64::from(month <= 2);
    let year = match year {
        0..=9999 => format!("{year:04}"),
        _ if year < 0 => format!("-{:06}", -year),
        _ => format!("+{year:06}"),
    };
    let (h, m) = (time / 3_600_000, time / 60_000 % 60);
    let (s, ms) = (time / 1000 % 60, time % 1000);
    format!("{year}-{month:02}-{day:02}T{h:02}:{m:02}:{s:02}.{ms:03}Z")
}

fn is_identifier(k: &str) -> bool {
    let mut cs = k.chars();
    matches!(cs.next(), Some(c) if c.is_ascii_alphabetic() || c == '_' || c == '$')
        && cs.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

fn elem_val(elem: ElemKind, raw: Raw) -> Val {
    match elem {
        ElemKind::F64 => Val::Prim(0, raw),
        ElemKind::F32 => Val::Prim(1, raw),
        ElemKind::I32 => Val::Prim(2, raw),
        ElemKind::I64 => Val::Prim(3, raw),
        ElemKind::U8 => Val::Prim(4, raw),
        ElemKind::Bool => Val::Prim(5, raw),
        ElemKind::Ref | ElemKind::NullableRef => Val::Ref(raw),
    }
}

/// The class name shown before an instance (`Stack<number>` is `Stack`).
pub(crate) fn display_name(name: &str) -> &str {
    let base = name.split('<').next().unwrap_or(name);
    let base = base.rsplit('.').next().unwrap_or(base);
    match base.starts_with("#class") {
        true => "",
        false => base,
    }
}

impl<'a> Inspector<'a> {
    pub(crate) fn new(heap: &'a mut Heap, prog: &'a Program, first_class: u32) -> Self {
        Inspector {
            heap,
            prog,
            first_class,
            indentation: 0,
            current_depth: 0,
            seen: Vec::new(),
            circular: Vec::new(),
        }
    }

    /// A `console.log` argument: strings as they are, other values
    /// inspected.
    ///
    /// # Safety
    ///
    /// `raw` must be 0 or a live object of the heap.
    pub(crate) unsafe fn top(&mut self, raw: Raw) -> String {
        // SAFETY: guaranteed by the caller.
        unsafe {
            if self.heap.kind_of(raw) == ValueKind::Str {
                return str_ref(raw).into_owned();
            }
            self.value(Val::Ref(raw), 0)
        }
    }

    fn class_of(&self, t: u32) -> Option<&'a crate::bytecode::Class> {
        self.prog.class_of_type(t, self.first_class)
    }

    /// The fields of a class instance that are properties: name and value
    /// (private and hidden fields skipped).
    unsafe fn class_fields(&self, raw: Raw, class: &crate::bytecode::Class) -> Props {
        let mut out = Vec::new();
        // SAFETY: `raw` is a live instance of `class`.
        unsafe {
            each_own_field(self.heap, class, raw, &mut |(name, _, elem, _), v| {
                if let Some(name) = listed_property(name) {
                    out.push((name.to_string(), elem_val(*elem, v)));
                }
            });
        }
        out
    }

    /// [`Self::class_fields`] and the fields the standard library keeps in
    /// it, which tell it from another.
    unsafe fn all_fields(&self, raw: Raw, class: &crate::bytecode::Class) -> Props {
        let internal = (class.fields.iter().zip(&class.internal))
            .filter(|((name, ..), &internal)| internal && !is_hidden_field(name));
        // SAFETY: `raw` is a live instance of `class`, the offsets of it.
        unsafe {
            let read = |(name, off, elem, _): &crate::interp::own::Field| {
                let v = crate::interp::read::read(raw, *off, *elem);
                (name.to_string(), elem_val(*elem, v))
            };
            let mut out: Props = internal.map(|(f, _)| read(f)).collect();
            for prop in self.class_fields(raw, class) {
                if !out.iter().any(|p| p.0 == prop.0) {
                    out.push(prop);
                }
            }
            out
        }
    }

    /// The properties of an object literal of `class`: its methods (fields
    /// `m#fn`) and accessors (`get#x#fn`, `set#x#fn`) too.
    unsafe fn literal_props(&self, raw: Raw, class: &crate::bytecode::Class) -> Props {
        let mut out = Props::new();
        // SAFETY: `raw` is a live instance of `class`.
        unsafe {
            each_own_field(self.heap, class, raw, &mut |(field, _, elem, _), v| {
                let Some(name) = property_of(field) else {
                    return;
                };
                let accessor = field.method_of().map(|m| (m.is_getter(), m.is_setter()));
                let value = match accessor {
                    Some((true, _)) => Val::Accessor(v, 0),
                    Some((_, true)) => Val::Accessor(0, v),
                    _ => elem_val(*elem, v),
                };
                match (out.iter_mut().find(|(n, _)| n == name), value) {
                    (Some((_, Val::Accessor(g, s))), Val::Accessor(get, set)) => {
                        (*g, *s) = (*g | get, *s | set);
                    }
                    _ => out.push((name.to_string(), value)),
                }
            });
        }
        out
    }

    /// The enumerable properties of dynamic object `obj`.
    unsafe fn dyn_props(&self, obj: Raw) -> Props {
        // SAFETY: `obj` is a live dynamic object.
        unsafe {
            let slots = crate::runtime::dyn_slots(obj);
            let slot = |i: u32| array_get(slots, i as i64).unwrap_or(0);
            let props = self.heap.dyn_props(obj, false).into_iter();
            let value = |p| match p {
                DynProp::Data(i) => Val::Ref(slot(i)),
                DynProp::Accessor { get, set } => {
                    Val::Accessor(get.map_or(0, slot), set.map_or(0, slot))
                }
            };
            props.map(|(name, p)| (name, value(p))).collect()
        }
    }

    /// The properties `raw` was given besides those of its class or its
    /// elements (its dynamic area, design doc 11.17).
    unsafe fn added_props(&self, raw: Raw) -> Props {
        // SAFETY: `raw` is a live object; its area is a dynamic object.
        unsafe {
            self.heap
                .ext_area(raw)
                .map_or_else(Props::new, |area| self.dyn_props(area))
        }
    }

    /// The entries of dictionary `raw`.
    unsafe fn dict_props(&mut self, raw: Raw) -> Props {
        // SAFETY: `raw` is a live dictionary.
        unsafe {
            let keys = self.heap.dict_keys(raw, true);
            let prim = crate::runtime::dict_value_prim(raw);
            let entry = |i| {
                let k = array_get(keys, i).unwrap_or(0);
                let v = dict_get(raw, self.heap.units(k)).unwrap_or(0);
                let v = if prim == PRIM_REF {
                    Val::Ref(v)
                } else {
                    Val::Prim(prim, v)
                };
                (str_ref(k).into_owned(), v)
            };
            (0..array_len(keys) as i64).map(entry).collect()
        }
    }

    /// The own properties of an instance of `class`.
    unsafe fn instance_props(&self, raw: Raw, class: &crate::bytecode::Class) -> Props {
        // SAFETY: guaranteed by the caller.
        unsafe {
            let props = match class.kind {
                ClassKind::ObjectLiteral => self.literal_props(raw, class),
                _ => self.class_fields(raw, class),
            };
            with_added(self.heap, class, raw, props, self.added_props(raw), |p| {
                &p.0
            })
        }
    }

    /// `key: value` for each property.
    unsafe fn prop_texts(&mut self, props: Props, recurse: usize, out: &mut Vec<String>) {
        // (Those whose keys are symbols last.)
        let (symbols, named): (Props, Props) = props.into_iter().partition(|p| is_symbol(&p.0));
        for (k, v) in named.into_iter().chain(symbols) {
            let key = match symbol_of(&k) {
                Some(symbol) => symbol,
                None if is_identifier(&k) => k,
                None => quote(StrBuilder::from(k.as_str()).units()),
            };
            // SAFETY: the values were read from a live object.
            let v = unsafe { self.value(v, recurse) };
            out.push(format!("{key}: {v}"));
        }
    }

    /// A `bigint` (an instance of the prelude's `__bigint`) as `-123n`.
    unsafe fn bigint_text(&self, raw: Raw, class: &crate::bytecode::Class) -> String {
        // SAFETY: as for `class_fields`; they are its fields.
        unsafe {
            let small = match self.field_named(raw, class, "small") {
                Some(Val::Prim(_, small)) => small,
                _ => 0,
            };
            let big = match self.field_named(raw, class, "big") {
                Some(Val::Ref(big)) => big,
                _ => 0,
            };
            crate::runtime::bigint_text(small, big, 10) + "n"
        }
    }

    unsafe fn field_named(
        &self,
        raw: Raw,
        class: &crate::bytecode::Class,
        name: &str,
    ) -> Option<Val> {
        let (_, off, elem, _) = class.fields.iter().find(|f| *f.0 == *name)?;
        // SAFETY: as for `class_fields`; the offset is of its class.
        Some(elem_val(*elem, unsafe {
            crate::interp::read::read(raw, *off, *elem)
        }))
    }

    /// Whether class `t` is the prelude's `Error` or derives from it.
    fn is_error(&self, mut class: &'a crate::bytecode::Class) -> bool {
        let Some(error) = self
            .prog
            .errors
            .map(|e| &self.prog.classes[e.error as usize])
        else {
            return false;
        };
        loop {
            if std::ptr::eq(class, error) {
                return true;
            }
            match class.parent.and_then(|p| self.prog.classes.get(p as usize)) {
                Some(p) => class = p,
                None => return false,
            }
        }
    }

    /// The name of the object `raw`, of `class`, of the standard library that
    /// is no function: `Math`, `JSON`.
    unsafe fn builtin_object<'c>(&self, raw: Raw, class: &'c Class) -> Option<Cow<'c, str>> {
        if class.kind == ClassKind::ClassValue {
            return None;
        }
        if let Some(name) = class.name.strip_prefix("#class:") {
            return Some(name.into());
        }
        class.fields.first().filter(|f| f.0 == BUILTIN_MEMBER)?;
        // SAFETY: guaranteed by the caller.
        match unsafe { self.field_named(raw, class, "@@toStringTag") } {
            // SAFETY: a field that holds a string.
            Some(Val::Ref(tag)) => Some(unsafe { str_ref(tag) }.into_owned().into()),
            _ => None,
        }
    }

    unsafe fn value(&mut self, v: Val, recurse: usize) -> String {
        let raw = match v {
            Val::Prim(k, r) => return prim(k, r),
            Val::Accessor(_, 0) => return "[Getter]".into(),
            Val::Accessor(0, _) => return "[Setter]".into(),
            Val::Accessor(..) => return "[Getter/Setter]".into(),
            Val::Ref(r) => r,
        };
        // SAFETY: values read from live objects are 0 or live.
        unsafe {
            match self.heap.kind_of(raw) {
                ValueKind::Undefined => "undefined".into(),
                ValueKind::Null => "null".into(),
                ValueKind::Str => quote(self.heap.units(raw)),
                ValueKind::Prim(k) => prim(k, field::<u64>(raw, 8)),
                ValueKind::Array | ValueKind::Object(_) => self.object(raw, recurse),
            }
        }
    }

    /// The array elements of `raw` (all of them).
    unsafe fn array_items(&self, raw: Raw) -> Vec<Val> {
        // SAFETY: `raw` is a live array.
        unsafe {
            let p = array_prim(raw);
            (0..array_len(raw) as i64)
                .map(|i| {
                    let x = array_get(raw, i).unwrap_or(0);
                    if p == PRIM_REF {
                        Val::Ref(x)
                    } else {
                        Val::Prim(p, x)
                    }
                })
                .collect()
        }
    }

    unsafe fn object(&mut self, raw: Raw, recurse: usize) -> String {
        if self.seen.contains(&raw) {
            let index = match self.circular.iter().position(|c| *c == raw) {
                Some(i) => i + 1,
                None => {
                    self.circular.push(raw);
                    self.circular.len()
                }
            };
            return format!("[Circular *{index}]");
        }
        // SAFETY: `raw` is a live array or object.
        let out = unsafe { self.object_inner(raw, recurse) };
        match self.circular.iter().position(|c| *c == raw) {
            Some(i) => format!("<ref *{}> {out}", i + 1),
            None => out,
        }
    }

    unsafe fn object_inner(&mut self, raw: Raw, recurse: usize) -> String {
        // SAFETY: `raw` is a live array or object.
        unsafe {
            let kind = self.heap.kind_of(raw);
            // What kind of object, its braces and its entries.
            enum Shape {
                Array(Vec<Val>),
                Props(Props),
                Map(Vec<(Val, Val)>),
                Set(Vec<Val>),
            }
            // `index`, `input` and `groups` of a regular expression match.
            let mut extras: Props = Vec::new();
            // How the function of one with properties is shown.
            let mut function = None;
            let (prefix, shape, constructor) = match kind {
                ValueKind::Array => {
                    extras = self.match_extras(raw);
                    (String::new(), Shape::Array(self.array_items(raw)), "Array")
                }
                ValueKind::Object(t) => {
                    if self.heap.is_dyn(raw) {
                        (String::new(), Shape::Props(self.dyn_props(raw)), "Object")
                    } else if self.heap.is_dict(raw) {
                        (String::new(), Shape::Props(self.dict_props(raw)), "Object")
                    } else if let Some(class) = self.class_of(t) {
                        let name = display_name(&class.name);
                        if self.is_error(class) {
                            return self.error_text(raw, class, recurse);
                        }
                        // The prelude's classes for the `bigint` and
                        // `symbol` primitives: `5n`, `Symbol(k)`.
                        if class.kind == ClassKind::BigInt {
                            return self.bigint_text(raw, class);
                        }
                        if class.kind == ClassKind::Symbol {
                            let desc = match self.field_named(raw, class, "description") {
                                Some(Val::Ref(r)) if self.heap.kind_of(r) == ValueKind::Str => {
                                    str_ref(r).into_owned()
                                }
                                _ => String::new(),
                            };
                            return format!("Symbol({desc})");
                        }
                        if class.kind == ClassKind::RegExp {
                            let text = |v: Option<Val>| match v {
                                Some(Val::Ref(r)) if r != 0 => str_ref(r).into_owned(),
                                _ => String::new(),
                            };
                            let source = text(self.field_named(raw, class, "source"));
                            let flags = text(self.field_named(raw, class, "flags"));
                            return format!("/{source}/{flags}");
                        }
                        if class.kind == ClassKind::Generator {
                            let kind = match self.field_named(raw, class, "kind") {
                                Some(Val::Ref(r)) if r != 0 => str_ref(r).into_owned(),
                                _ => String::new(),
                            };
                            let kind = if kind.is_empty() { "Generator" } else { &kind };
                            return format!("Object [{kind}] {{}}");
                        }
                        if *class.name == *"Date" && !class.internal.is_empty() {
                            if let Some(Val::Prim(k, t)) = self.field_named(raw, class, "t") {
                                return date_text(crate::interp::dynamic::to_f64(k, t));
                            }
                        }
                        if let Some(text) = self.binary_text(raw, class, recurse) {
                            return text;
                        }
                        if let Some(name) = self.builtin_object(raw, class) {
                            return format!("Object [{name}] {{}}");
                        }
                        if matches!(class.kind, ClassKind::Map | ClassKind::Set) {
                            let map_raw = if class.kind == ClassKind::Set {
                                match self.field_named(raw, class, "map") {
                                    Some(Val::Ref(m)) => m,
                                    _ => 0,
                                }
                            } else {
                                raw
                            };
                            let entries = self.map_entries(map_raw);
                            let shape = if class.kind == ClassKind::Set {
                                Shape::Set(entries.into_iter().map(|(k, _)| k).collect())
                            } else {
                                Shape::Map(entries)
                            };
                            (String::new(), shape, name)
                        } else if class.kind == ClassKind::Tuple {
                            // A tuple (fields `0`, `1`, ... in order).
                            let items = self
                                .class_fields(raw, class)
                                .into_iter()
                                .map(|(_, v)| v)
                                .collect();
                            (String::new(), Shape::Array(items), "Array")
                        } else if let Some(shown) = &class.shown {
                            return shown.to_string();
                        } else if &*class.name == CLASS_OBJECT {
                            // SAFETY: a field that holds a string.
                            let name = match self.field_named(raw, class, "name") {
                                Some(Val::Ref(name)) => str_ref(name).into_owned(),
                                _ => String::new(),
                            };
                            return format!("[Function: {name}]");
                        } else if class.kind == ClassKind::ObjectLiteral {
                            // An object literal's layout.
                            let props = Shape::Props(self.instance_props(raw, class));
                            function = function_info(self.heap, self.prog, self.first_class, raw)
                                .map(|i| functions::shown(&i));
                            let prefix = function.as_ref().map(|f| format!("{f} "));
                            (prefix.unwrap_or_default(), props, "Object")
                        } else {
                            let props = self.instance_props(raw, class);
                            (format!("{name} "), Shape::Props(props), name)
                        }
                    } else {
                        let info = function_info(self.heap, self.prog, self.first_class, raw);
                        let shown = info.map_or_else(String::new, |i| functions::shown(&i));
                        let prefix = format!("{shown} ");
                        function = Some(shown);
                        (prefix, Shape::Props(self.added_props(raw)), "Object")
                    }
                }
                _ => unreachable!("an array or object"),
            };
            // (Those of an object with its own properties are there already.)
            let added = match &shape {
                Shape::Props(_) => Props::new(),
                _ => self.added_props(raw),
            };
            let len = match &shape {
                Shape::Array(v) => v.len() + extras.len(),
                Shape::Set(v) => v.len(),
                Shape::Props(p) => p.len(),
                Shape::Map(m) => m.len(),
            };
            let (open, close) = match &shape {
                Shape::Array(_) => (format!("{prefix}["), "]"),
                Shape::Props(_) => (format!("{prefix}{{"), "}"),
                Shape::Map(_) => (format!("Map({len}) {{"), "}"),
                Shape::Set(_) => (format!("Set({len}) {{"), "}"),
            };
            if len + added.len() == 0 {
                return function.unwrap_or_else(|| format!("{open}{close}"));
            }
            if recurse > DEPTH {
                if let Some(function) = function {
                    return function;
                }
                return match shape {
                    Shape::Array(_) => "[Array]".into(),
                    _ => format!("[{constructor}]"),
                };
            }
            self.seen.push(raw);
            self.current_depth = recurse;
            self.indentation += 2;
            let mut output: Vec<String> = Vec::new();
            let mut values_for_grouping: Option<Vec<Val>> = None;
            match shape {
                Shape::Array(items) => {
                    let shown = items.len().min(MAX_ARRAY_LENGTH);
                    for v in &items[..shown] {
                        output.push(self.value(*v, recurse + 1));
                    }
                    if items.len() > shown {
                        let more = items.len() - shown;
                        output.push(format!(
                            "... {more} more item{}",
                            if more > 1 { "s" } else { "" }
                        ));
                    }
                    if extras.is_empty() && added.is_empty() {
                        values_for_grouping = Some(items);
                    }
                    for (k, v) in std::mem::take(&mut extras) {
                        let mut text = self.value(v, recurse + 1);
                        if k == "groups" && text != "undefined" {
                            text = format!("[Object: null prototype] {text}");
                        }
                        output.push(format!("{k}: {text}"));
                    }
                }
                Shape::Props(props) => self.prop_texts(props, recurse + 1, &mut output),
                Shape::Map(entries) => {
                    for (k, v) in entries {
                        let k = self.value(k, recurse + 1);
                        let v = self.value(v, recurse + 1);
                        output.push(format!("{k} => {v}"));
                    }
                }
                Shape::Set(items) => {
                    for v in items {
                        output.push(self.value(v, recurse + 1));
                    }
                }
            }
            self.prop_texts(added, recurse + 1, &mut output);
            self.indentation -= 2;
            self.seen.pop();
            let entries = output.len();
            if let Some(values) = &values_for_grouping {
                if entries > 6 {
                    output = self.group_array_elements(output, values);
                }
            }
            self.reduce_to_single_string(output, &open, close, entries, recurse)
        }
    }

    /// `index`, `input` and `groups` of a regular expression match array
    /// (from its extra `__MatchInfo`, C6b), when it has an index.
    unsafe fn match_extras(&self, raw: Raw) -> Props {
        // SAFETY: `raw` is a live array; its extra is 0 or a live object.
        unsafe {
            let info = self.heap.array_extra(raw);
            if info == 0 {
                return Vec::new();
            }
            let ValueKind::Object(t) = self.heap.kind_of(info) else {
                return Vec::new();
            };
            let Some(class) = self.class_of(t) else {
                return Vec::new();
            };
            let mut fields = self.all_fields(info, class);
            if fields.iter().any(|(n, v)| {
                n == "index"
                    && (matches!(v, Val::Ref(0))
                        || matches!(v, Val::Prim(0, bits) if f64::from_bits(*bits) < 0.0))
            }) {
                return Vec::new();
            }
            fields.retain(|(n, v)| !(n == "indices" && matches!(v, Val::Ref(0))));
            fields
        }
    }

    unsafe fn map_entries(&self, map: Raw) -> Vec<(Val, Val)> {
        // SAFETY: `map` is 0 or a live `Map` instance.
        unsafe {
            let ValueKind::Object(t) = self.heap.kind_of(map) else {
                return Vec::new();
            };
            let Some(class) = self.class_of(t) else {
                return Vec::new();
            };
            let get = |name: &str| match self.field_named(map, class, name) {
                Some(Val::Ref(a)) if !is_nullish(a) => self.array_items(a),
                _ => Vec::new(),
            };
            let (ks, vs, live) = (get("ks"), get("vs"), get("live"));
            ks.into_iter()
                .zip(vs)
                .zip(live)
                .filter(|(_, l)| matches!(l, Val::Prim(_, r) if r & 1 != 0))
                .map(|((k, v), _)| (k, v))
                .collect()
        }
    }

    /// `ArrayBuffer`, `DataView` and the typed arrays as Node shows them:
    /// `Uint8Array(2) [ 1, 2 ]`, `ArrayBuffer { [Uint8Contents]: <01 02>,
    /// byteLength: 2 }`, `DataView { byteLength, byteOffset, buffer }`.
    unsafe fn binary_text(
        &mut self,
        raw: Raw,
        class: &crate::bytecode::Class,
        recurse: usize,
    ) -> Option<String> {
        // SAFETY: `raw` is a live instance of `class`.
        unsafe {
            let int = |v: Option<Val>| match v {
                Some(Val::Prim(_, r)) => r as u32,
                _ => 0,
            };
            let reference = |v: Option<Val>| match v {
                Some(Val::Ref(r)) if !is_nullish(r) => r,
                _ => 0,
            };
            let name: &str = &class.name;
            // `Buffer` of module `buffer` (a `Uint8Array`, so with its
            // view fields): `<Buffer 68 69>`, at most `INSPECT_MAX_BYTES`
            // (50) bytes.
            if display_name(name) == "Buffer" && self.field_named(raw, class, "__len").is_some() {
                let bytes = reference(self.field_named(raw, class, "__bytes"));
                if bytes != 0 {
                    let offset = int(self.field_named(raw, class, "__offset")) as usize;
                    let len = int(self.field_named(raw, class, "__len")) as usize;
                    let all = crate::runtime::bytes::byte_slice(bytes);
                    let view = all.get(offset..offset + len).unwrap_or(&[]);
                    let shown = view.len().min(50);
                    let mut text = String::from("<Buffer");
                    for b in &view[..shown] {
                        text.push_str(&format!(" {b:02x}"));
                    }
                    if view.len() > shown {
                        let more = view.len() - shown;
                        text.push_str(&format!(
                            " ... {more} more byte{}",
                            if more > 1 { "s" } else { "" }
                        ));
                    }
                    if view.is_empty() {
                        text.push(' ');
                    }
                    text.push('>');
                    return Some(text);
                }
            }
            let mut entries: Vec<String>;
            let open;
            if let ClassKind::TypedArray(kind) = class.kind {
                let bytes = reference(self.field_named(raw, class, "__bytes"));
                let offset = int(self.field_named(raw, class, "__offset"));
                let len = int(self.field_named(raw, class, "__len"));
                if bytes == 0 {
                    return None;
                }
                if recurse > DEPTH && len > 0 {
                    return Some(format!("[{name}]"));
                }
                let values = crate::runtime::bytes::typed_array_values(kind, bytes, offset, len);
                let vals: Vec<Val> = values.iter().map(|x| Val::Prim(0, x.to_bits())).collect();
                open = format!("{name}({len}) [");
                if vals.is_empty() {
                    return Some(format!("{open}]"));
                }
                let shown = vals.len().min(MAX_ARRAY_LENGTH);
                self.current_depth = recurse;
                entries = if kind.is_bigint() {
                    // 64-bit integers, exactly: `5n` (the values above only
                    // serve the column alignment).
                    let all = crate::runtime::bytes::byte_slice(bytes);
                    (0..shown)
                        .map(|i| {
                            let at = offset as usize + i * 8;
                            let mut w = [0u8; 8];
                            w.copy_from_slice(&all[at..at + 8]);
                            if kind == TypedArrayKind::BigInt64 {
                                format!("{}n", i64::from_le_bytes(w))
                            } else {
                                format!("{}n", u64::from_le_bytes(w))
                            }
                        })
                        .collect()
                } else {
                    vals[..shown]
                        .iter()
                        .map(|v| self.value(*v, recurse + 1))
                        .collect()
                };
                if vals.len() > shown {
                    let more = vals.len() - shown;
                    entries.push(format!(
                        "... {more} more item{}",
                        if more > 1 { "s" } else { "" }
                    ));
                }
                let n = entries.len();
                if n > 6 {
                    entries = self.group_array_elements(entries, &vals);
                }
                return Some(self.reduce_to_single_string(entries, &open, "]", n, recurse));
            }
            match class.kind {
                ClassKind::ArrayBuffer => {
                    let bytes = reference(self.field_named(raw, class, "__bytes"));
                    if bytes == 0 {
                        return None;
                    }
                    let all = crate::runtime::bytes::byte_slice(bytes);
                    let shown = all.len().min(MAX_ARRAY_LENGTH);
                    let mut hex: Vec<String> =
                        all[..shown].iter().map(|b| format!("{b:02x}")).collect();
                    if all.len() > shown {
                        let more = all.len() - shown;
                        hex.push(format!(
                            "... {more} more byte{}",
                            if more > 1 { "s" } else { "" }
                        ));
                    }
                    entries = vec![
                        format!("[Uint8Contents]: <{}>", hex.join(" ")),
                        format!("byteLength: {}", all.len()),
                    ];
                    open = "ArrayBuffer {".to_string();
                    self.current_depth = recurse;
                }
                ClassKind::DataView => {
                    let buffer = reference(self.field_named(raw, class, "buffer"));
                    let num = |v: Option<Val>| match v {
                        Some(Val::Prim(k, r)) => prim(k, r),
                        _ => "0".into(),
                    };
                    let len = num(self.field_named(raw, class, "byteLength"));
                    let offset = num(self.field_named(raw, class, "byteOffset"));
                    if recurse > DEPTH {
                        return Some("[DataView]".into());
                    }
                    self.current_depth = recurse;
                    self.indentation += 2;
                    let buf = self.value(Val::Ref(buffer), recurse + 1);
                    self.indentation -= 2;
                    entries = vec![
                        format!("byteLength: {len}"),
                        format!("byteOffset: {offset}"),
                        format!("buffer: {buf}"),
                    ];
                    open = "DataView {".to_string();
                }
                _ => return None,
            }
            if recurse > DEPTH {
                return Some(format!("[{name}]"));
            }
            let n = entries.len();
            Some(self.reduce_to_single_string(entries, &open, "}", n, recurse))
        }
    }

    /// Deep equality of two values (`util.isDeepStrictEqual` and
    /// `assert.deepStrictEqual` with `strict`, the loose forms without),
    /// by reflection over the runtime layout (design doc 11.14): primitives
    /// by value (`strict`: SameValue; loose: `null == undefined`), arrays and
    /// tuples element by element, `Map` / `Set` by entries, `RegExp` by
    /// source and flags, other objects by their own fields.
    ///
    /// # Safety
    ///
    /// The values must be 0 or live objects of the heap.
    pub(crate) unsafe fn deep_equal(&mut self, a: Raw, b: Raw, strict: bool) -> bool {
        // SAFETY: guaranteed by the caller.
        unsafe { self.deep_eq(Val::Ref(a), Val::Ref(b), strict, 0) }
    }

    /// A primitive's value: whether it is a boolean, and its value as `f64`;
    /// `None` for references.
    unsafe fn scalar(&self, v: Val) -> Option<(bool, f64)> {
        let (k, raw) = match v {
            Val::Prim(k, r) => (k, r),
            Val::Accessor(..) => return None,
            // SAFETY: values read from live objects are 0 or live.
            Val::Ref(r) => match unsafe { self.heap.kind_of(r) } {
                ValueKind::Prim(k) => (k, unsafe { field::<u64>(r, 8) }),
                _ => return None,
            },
        };
        let n = match k {
            0 => f64::from_bits(raw),
            1 => f32::from_bits(raw as u32) as f64,
            2 => raw as u32 as i32 as f64,
            3 => raw as i64 as f64,
            4 => (raw as u8) as f64,
            _ => return Some((true, (raw & 1) as f64)),
        };
        Some((false, n))
    }

    unsafe fn text_of(&mut self, raw: Raw) -> String {
        // SAFETY: `raw` is a live string.
        unsafe { self.heap.units(raw).to_string_lossy() }
    }

    /// The elements of an array or tuple; `None` for other values.
    unsafe fn seq_items(&self, raw: Raw, kind: ValueKind) -> Option<Vec<Val>> {
        // SAFETY: `raw` is a live object of kind `kind`.
        unsafe {
            match kind {
                ValueKind::Array => Some(self.array_items(raw)),
                ValueKind::Object(t) => {
                    let class = self.class_of(t)?;
                    if class.kind == ClassKind::Tuple {
                        Some(
                            self.class_fields(raw, class)
                                .into_iter()
                                .map(|(_, v)| v)
                                .collect(),
                        )
                    } else {
                        None
                    }
                }
                _ => None,
            }
        }
    }

    /// The kind of class (`ObjectLiteral` for dynamic objects and
    /// dictionaries) and the own properties of an object.
    unsafe fn obj_props(&mut self, raw: Raw, t: u32) -> Option<(ClassKind, Props)> {
        // SAFETY: `raw` is a live object of type `t`.
        unsafe {
            if self.heap.is_dyn(raw) {
                return Some((ClassKind::ObjectLiteral, self.dyn_props(raw)));
            }
            if self.heap.is_dict(raw) {
                return Some((ClassKind::ObjectLiteral, self.dict_props(raw)));
            }
            let class = self.class_of(t)?;
            let mut props = self.instance_props(raw, class);
            if !class.internal.is_empty() {
                props.extend(self.all_fields(raw, class));
                props.sort_by(|a, b| a.0.cmp(&b.0));
                props.dedup_by(|a, b| a.0 == b.0);
            }
            Some((class.kind, props))
        }
    }

    unsafe fn deep_eq(&mut self, a: Val, b: Val, strict: bool, depth: usize) -> bool {
        // SAFETY: values read from live objects are 0 or live.
        unsafe {
            match (self.scalar(a), self.scalar(b)) {
                (Some((ba, x)), Some((bb, y))) => {
                    if ba != bb {
                        return false;
                    }
                    if x.is_nan() && y.is_nan() {
                        return strict;
                    }
                    if strict && x == 0.0 && y == 0.0 {
                        return x.is_sign_negative() == y.is_sign_negative();
                    }
                    return x == y;
                }
                (Some(_), None) | (None, Some(_)) => return false,
                (None, None) => {}
            }
            let (ra, rb) = match (a, b) {
                (Val::Ref(ra), Val::Ref(rb)) => (ra, rb),
                // (Equal when they compute the same: getters are not
                // called.)
                (Val::Accessor(ga, _), Val::Accessor(gb, _)) => return ga == gb,
                _ => return false,
            };
            if ra == rb {
                return true;
            }
            let (ka, kb) = (self.heap.kind_of(ra), self.heap.kind_of(rb));
            match (ka, kb) {
                (
                    ValueKind::Null | ValueKind::Undefined,
                    ValueKind::Null | ValueKind::Undefined,
                ) => {
                    return !strict || ka == kb;
                }
                (ValueKind::Str, ValueKind::Str) => return self.text_of(ra) == self.text_of(rb),
                _ => {}
            }
            if depth > 64 {
                return false;
            }
            match (self.seq_items(ra, ka), self.seq_items(rb, kb)) {
                (Some(xs), Some(ys)) => {
                    if xs.len() != ys.len() {
                        return false;
                    }
                    for (x, y) in xs.into_iter().zip(ys) {
                        if !self.deep_eq(x, y, strict, depth + 1) {
                            return false;
                        }
                    }
                    return true;
                }
                (Some(_), None) | (None, Some(_)) => return false,
                (None, None) => {}
            }
            let (ValueKind::Object(ta), ValueKind::Object(tb)) = (ka, kb) else {
                return false;
            };
            let (Some((na, pa)), Some((nb, pb))) = (self.obj_props(ra, ta), self.obj_props(rb, tb))
            else {
                return false;
            };
            // (Objects of any other two kinds are equal by their properties.)
            let special = |k| match k {
                ClassKind::Map | ClassKind::Set | ClassKind::RegExp => Some(k),
                _ => None,
            };
            let kind = special(na);
            if kind != special(nb) {
                return false;
            }
            let field = |p: &[(String, Val)], name: &str| {
                p.iter().find(|(n, _)| n == name).map(|(_, v)| *v)
            };
            match kind {
                Some(ClassKind::RegExp) => {
                    for f in ["source", "flags"] {
                        match (field(&pa, f), field(&pb, f)) {
                            (Some(x), Some(y)) if self.deep_eq(x, y, true, depth + 1) => {}
                            _ => return false,
                        }
                    }
                    true
                }
                Some(kind) => {
                    let (ea, eb) = if kind == ClassKind::Set {
                        let m = |p: &[(String, Val)]| match field(p, "map") {
                            Some(Val::Ref(m)) => m,
                            _ => 0,
                        };
                        (self.map_entries(m(&pa)), self.map_entries(m(&pb)))
                    } else {
                        (self.map_entries(ra), self.map_entries(rb))
                    };
                    if ea.len() != eb.len() {
                        return false;
                    }
                    for (k, v) in ea {
                        let mut found = false;
                        for (k2, v2) in &eb {
                            if self.same_key(k, *k2)
                                && (kind == ClassKind::Set
                                    || self.deep_eq(v, *v2, strict, depth + 1))
                            {
                                found = true;
                                break;
                            }
                        }
                        if !found {
                            return false;
                        }
                    }
                    true
                }
                None => {
                    if pa.len() != pb.len() {
                        return false;
                    }
                    for (n, v) in pa {
                        match field(&pb, &n) {
                            Some(w) if self.deep_eq(v, w, strict, depth + 1) => {}
                            _ => return false,
                        }
                    }
                    true
                }
            }
        }
    }

    /// Whether two `Map` keys / `Set` members are the same (SameValueZero:
    /// primitives and strings by value, objects by identity).
    unsafe fn same_key(&mut self, a: Val, b: Val) -> bool {
        // SAFETY: values read from live objects are 0 or live.
        unsafe {
            match (self.scalar(a), self.scalar(b)) {
                (Some((ba, x)), Some((bb, y))) => {
                    ba == bb && (x == y || (x.is_nan() && y.is_nan()))
                }
                (None, None) => {
                    let (Val::Ref(ra), Val::Ref(rb)) = (a, b) else {
                        return false;
                    };
                    if ra == rb {
                        return true;
                    }
                    let (ka, kb) = (self.heap.kind_of(ra), self.heap.kind_of(rb));
                    match (ka, kb) {
                        (ValueKind::Str, ValueKind::Str) => self.text_of(ra) == self.text_of(rb),
                        _ => ka == kb && matches!(ka, ValueKind::Null | ValueKind::Undefined),
                    }
                }
                _ => false,
            }
        }
    }

    /// An error: its stack (or `Name: message` before it is thrown), then
    /// its own properties and its `cause`, when it has some
    /// (`{ code: 1, [cause]: ... }`, on several lines).
    unsafe fn error_text(
        &mut self,
        raw: Raw,
        class: &crate::bytecode::Class,
        recurse: usize,
    ) -> String {
        // SAFETY: `raw` is a live instance of `class`.
        unsafe {
            let indent = format!("\n{}", " ".repeat(self.indentation));
            let head = self.error_head(raw, class).replace('\n', &indent);
            let mut props = self.instance_props(raw, class);
            // (`name` is in the head.)
            props.retain(|(n, _)| n != "name");
            let own = |name: &str| {
                let value = self.field_named(raw, class, name)?;
                let set =
                    !matches!(value, Val::Ref(v) if self.heap.kind_of(v) == ValueKind::Undefined);
                set.then_some(value)
            };
            let inner_errors = [("cause", own("cause")), ("errors", own("errors"))];
            let mut inner = Vec::new();
            self.seen.push(raw);
            self.indentation += 2;
            self.prop_texts(props, recurse + 1, &mut inner);
            for (name, value) in inner_errors {
                if let Some(value) = value {
                    inner.push(format!("[{name}]: {}", self.value(value, recurse + 1)));
                }
            }
            self.indentation -= 2;
            self.seen.pop();
            if inner.is_empty() {
                return head;
            }
            let inner = inner.join(&format!(",{indent}  "));
            format!("{head} {{{indent}  {inner}{indent}}}")
        }
    }

    /// The stack of an error, or `Name: message` when it has none.
    unsafe fn error_head(&self, raw: Raw, class: &crate::bytecode::Class) -> String {
        // SAFETY: `raw` is a live instance of `class`.
        unsafe {
            let text = |name: &str| match self.field_named(raw, class, name) {
                Some(Val::Ref(s)) if self.heap.kind_of(s) == ValueKind::Str => {
                    str_ref(s).into_owned()
                }
                _ => String::new(),
            };
            let (name, message, stack) = (text("name"), text("message"), text("stack"));
            if !stack.is_empty() {
                // (Named after it was made: as Node's `improveStack`.)
                let (head, frames) = stack.split_at(stack.find('\n').unwrap_or(stack.len()));
                let end = head.find(':').unwrap_or(head.len());
                if !name.is_empty() && !head.contains(&name) && head[..end].ends_with("Error") {
                    return format!("{name}{}{frames}", &head[end..]);
                }
                return stack;
            }
            if message.is_empty() {
                name
            } else {
                format!("{name}: {message}")
            }
        }
    }

    fn reduce_to_single_string(
        &mut self,
        output: Vec<String>,
        open: &str,
        close: &str,
        entries: usize,
        recurse: usize,
    ) -> String {
        if self.current_depth - recurse < COMPACT && entries == output.len() {
            let start = output.len() + self.indentation + open.len() + 10;
            if self.is_below_break_length(&output, start) {
                let joined = output.join(", ");
                if !joined.contains('\n') {
                    return format!("{open} {joined} {close}");
                }
            }
        }
        let indent = format!("\n{}", " ".repeat(self.indentation));
        format!(
            "{open}{indent}  {}{indent}{close}",
            output.join(&format!(",{indent}  "))
        )
    }

    fn is_below_break_length(&self, output: &[String], start: usize) -> bool {
        let mut total = output.len() + start;
        if total + output.len() > BREAK_LENGTH {
            return false;
        }
        for o in output {
            total += o.chars().count();
            if total > BREAK_LENGTH {
                return false;
            }
        }
        true
    }

    /// Node's `groupArrayElements`: arrays of more than 6 short items in
    /// aligned columns.
    fn group_array_elements(&self, output: Vec<String>, values: &[Val]) -> Vec<String> {
        let mut output_length = output.len();
        if values.len() > MAX_ARRAY_LENGTH {
            output_length -= 1;
        }
        let separator_space = 2;
        let data_len: Vec<usize> = output[..output_length]
            .iter()
            .map(|o| o.chars().count())
            .collect();
        let total_length: usize = data_len.iter().map(|l| l + separator_space).sum();
        let max_length = data_len.iter().copied().max().unwrap_or(0);
        let actual_max = max_length + separator_space;
        if actual_max * 3 + self.indentation < BREAK_LENGTH
            && (total_length as f64 / actual_max as f64 > 5.0 || max_length <= 6)
        {
            let approx_char_heights = 2.5;
            let average_bias =
                (actual_max as f64 - total_length as f64 / output.len() as f64).sqrt();
            let biased_max = (actual_max as f64 - 3.0 - average_bias).max(1.0);
            let columns = ((approx_char_heights * biased_max * output_length as f64).sqrt()
                / biased_max)
                .round()
                .min(((BREAK_LENGTH - self.indentation) / actual_max) as f64)
                .min((COMPACT * 4) as f64)
                .min(15.0) as usize;
            if columns <= 1 {
                return output;
            }
            let mut max_line_length = Vec::new();
            for i in 0..columns {
                let mut line = 0;
                let mut j = i;
                while j < output_length {
                    line = line.max(data_len[j]);
                    j += columns;
                }
                max_line_length.push(line + separator_space);
            }
            let numeric = values[..output_length]
                .iter()
                .all(|v| matches!(v, Val::Prim(k, _) if *k != 5) || self.is_boxed_number(*v));
            let mut tmp = Vec::new();
            let mut i = 0;
            while i < output_length {
                let max = (i + columns).min(output_length);
                let mut line = String::new();
                let mut j = i;
                while j < max - 1 {
                    let cell = format!("{}, ", output[j]);
                    let width = max_line_length[j - i];
                    line.push_str(&pad(&cell, width, numeric));
                    j += 1;
                }
                if numeric {
                    let width = max_line_length[j - i] - separator_space;
                    line.push_str(&pad(&output[j], width, true));
                } else {
                    line.push_str(&output[j]);
                }
                tmp.push(line);
                i += columns;
            }
            if values.len() > MAX_ARRAY_LENGTH {
                tmp.push(output[output_length].clone());
            }
            return tmp;
        }
        output
    }

    fn is_boxed_number(&self, v: Val) -> bool {
        match v {
            // SAFETY: a value read from a live array.
            Val::Ref(r) => matches!(unsafe { self.heap.kind_of(r) }, ValueKind::Prim(k) if k != 5),
            Val::Prim(..) | Val::Accessor(..) => false,
        }
    }
}

/// `padStart` (numbers) or `padEnd` to `width` characters.
fn pad(s: &str, width: usize, start: bool) -> String {
    let n = s.chars().count();
    if n >= width {
        return s.to_string();
    }
    let fill = " ".repeat(width - n);
    if start {
        format!("{fill}{s}")
    } else {
        format!("{s}{fill}")
    }
}
