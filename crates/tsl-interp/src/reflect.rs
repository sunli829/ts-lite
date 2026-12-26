//! The functions of the prelude that look into objects by their runtime
//! representation, using the program's class metadata: `Object.keys`, `in`,
//! `Object.defineProperty`, `delete` on `any` values, `console.log`, ….

use tsl_bytecode::{Class, Program};
use tsl_diagnostics::names::{getter, is_hidden_field, method_field, MemberName};
use tsl_runtime::{
    array_get, array_len, str_ref, ErrorKind, Heap, Intrinsic, Raw, RuntimeError, ValueKind,
    GETTER_KEY, HIDDEN_KEY, NULL, SETTER_KEY, UNDEFINED,
};

use crate::{inspect::Inspector, json};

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
        let class_of = |heap: &Heap, raw| match heap.kind_of(raw) {
            ValueKind::Object(t) => prog.class_of_type(t, first_class),
            _ => None,
        };
        Some(match op {
            Intrinsic::JsonStringify => {
                json::stringify(heap, prog, first_class, a[0], a[1], a.get(2).copied())
            }
            Intrinsic::JsonParse => json::parse_into(heap, prog, first_class, a[0], a[1] as u32),
            Intrinsic::Inspect => {
                let text = Inspector::new(&mut *heap, prog, first_class).top(a[0]);
                Ok(heap.alloc_str(text))
            }
            Intrinsic::ReflectDeepEqual => {
                let strict = a[2] & 1 != 0;
                let mut inspector = Inspector::new(&mut *heap, prog, first_class);
                Ok(inspector.deep_equal(a[0], a[1], strict) as u64)
            }
            Intrinsic::AnyKeys => {
                let keys = any_keys(heap, class_of(heap, a[0]), a[0]);
                Ok(string_array(heap, keys))
            }
            Intrinsic::OwnKeys => {
                let keys = own_keys(heap, class_of(heap, a[0]), a[0]);
                Ok(string_array(heap, keys))
            }
            Intrinsic::AnyHas => Ok(has(heap, class_of(heap, a[0]), a[0], a[1]) as u64),
            Intrinsic::AnyDefine => define(heap, class_of(heap, a[0]), a),
            Intrinsic::AnyDelete => Ok(delete(heap, class_of(heap, a[0]), a[0], a[1]) as u64),
            _ => return None,
        })
    }
}

/// A new `string[]`.
fn string_array(heap: &mut Heap, items: Vec<String>) -> Raw {
    let layout = tsl_runtime::ElemLayout::REFS;
    let arr = heap.alloc_array(layout, items.len() as u32);
    for (i, s) in items.into_iter().enumerate() {
        let s = heap.alloc_str(s);
        // SAFETY: `arr` was just allocated with this length.
        unsafe { tsl_runtime::array_set(arr, i as i64, s) };
    }
    arr
}

/// The enumerable properties of dynamic object `d`: accessors by their
/// names, not those marked hidden.
unsafe fn dyn_keys(heap: &Heap, d: Raw) -> impl Iterator<Item = String> {
    // SAFETY: `d` is a live dynamic object.
    let props = unsafe { heap.dyn_props(d, false) };
    props.into_iter().map(|(name, _)| name)
}

unsafe fn dict_keys(heap: &mut Heap, dict: Raw) -> Vec<String> {
    // SAFETY: `dict` is a live dictionary.
    unsafe {
        let keys = heap.dict_keys(dict);
        (0..array_len(keys) as i64)
            .map(|i| str_ref(array_get(keys, i).unwrap_or(0)).to_string())
            .collect()
    }
}

/// `Object.keys(raw)` and `for...in` for an `any` value, an instance of
/// `class` if any.
///
/// # Safety
///
/// `raw` must be 0 or a live object of `heap`.
unsafe fn any_keys(heap: &mut Heap, class: Option<&Class>, raw: Raw) -> Vec<String> {
    // SAFETY: guaranteed by the caller.
    unsafe {
        match heap.kind_of(raw) {
            // An array's indices.
            ValueKind::Array => return (0..array_len(raw)).map(|i| i.to_string()).collect(),
            ValueKind::Object(_) if heap.is_dyn(raw) => return dyn_keys(heap, raw).collect(),
            ValueKind::Object(_) if heap.is_dict(raw) => return dict_keys(heap, raw),
            _ => {}
        }
        let Some(class) = class else {
            return Vec::new();
        };
        let mut keys = Vec::new();
        for (name, ..) in &class.fields {
            // An object literal's accessor property (its `get#x#fn` /
            // `set#x#fn` fields), as in JS.
            let accessor = || {
                let n = name.method_of()?;
                n.getter_of().or_else(|| {
                    let p = n.setter_of()?;
                    let getter = method_field(&getter(p));
                    (!class.fields.iter().any(|f| f.0 == getter)).then_some(p)
                })
            };
            if !is_hidden_field(name) {
                keys.push(name.clone());
            } else if let Some(p) = accessor() {
                keys.push(p.to_string());
            }
        }
        // (Then the properties of its dynamic area, design doc 11.17.)
        if let Some(d) = heap.ext_area(raw) {
            keys.extend(dyn_keys(heap, d));
        }
        keys
    }
}

/// The names of the properties that spreading `raw` copies, methods of
/// object literals too.
///
/// # Safety
///
/// As for [`any_keys`].
unsafe fn own_keys(heap: &mut Heap, class: Option<&Class>, raw: Raw) -> Vec<String> {
    // SAFETY: guaranteed by the caller.
    unsafe {
        if !matches!(heap.kind_of(raw), ValueKind::Object(_)) {
            return Vec::new();
        }
        if heap.is_dyn(raw) {
            return dyn_keys(heap, raw).collect();
        }
        if heap.is_dict(raw) {
            return dict_keys(heap, raw);
        }
        let mut keys: Vec<String> = Vec::new();
        for (name, ..) in class.iter().flat_map(|c| &c.fields) {
            // (An object literal's getter `get#x#fn` and method `m#fn`: own
            // properties `x`, `m`.)
            let own = match name.method_of() {
                Some(m) if m.is_setter() => None,
                Some(m) => Some(m.getter_of().unwrap_or(m)),
                None if is_hidden_field(name) => None,
                None => Some(name.as_str()),
            };
            if let Some(n) = own.filter(|n| !keys.iter().any(|k| k == n)) {
                keys.push(n.to_string());
            }
        }
        if let Some(d) = class.and_then(|_| heap.ext_area(raw)) {
            let declared = keys.len();
            for name in dyn_keys(heap, d) {
                if !keys[..declared].contains(&name) {
                    keys.push(name);
                }
            }
        }
        keys
    }
}

/// `key in raw`.
///
/// # Safety
///
/// As for [`any_keys`]; `key` must be a live string.
unsafe fn has(heap: &mut Heap, class: Option<&Class>, raw: Raw, key: Raw) -> bool {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let name = str_ref(key);
        let name = name.as_ref();
        match heap.kind_of(raw) {
            // `length` and an index below it.
            ValueKind::Array => {
                return name == "length"
                    || name
                        .parse::<u32>()
                        .is_ok_and(|i| i.to_string() == name && i < array_len(raw));
            }
            ValueKind::Object(_) if heap.is_dyn(raw) => {
                return heap.dyn_prop(raw, name).is_some();
            }
            ValueKind::Object(_) if heap.is_dict(raw) => {
                return tsl_runtime::dict_get(raw, heap.units(key)).is_some();
            }
            _ => {}
        }
        let Some(class) = class else {
            return false;
        };
        let (method, getter) = (method_field(name), getter(name));
        let field = |f: &str| (!is_hidden_field(f) && f == name) || f == method;
        class.fields.iter().any(|f| field(&f.0))
            || class.methods.iter().any(|(m, _)| m == name || *m == getter)
            // (A property of its dynamic area, design doc 11.17.)
            || heap
                .ext_area(raw)
                .is_some_and(|d| heap.dyn_prop(d, name).is_some())
    }
}

/// `Object.defineProperty(a[0], a[1], …)`: the value `a[2]`, or the getter
/// `a[3]` and the setter `a[4]`; flags `a[5]`: 1 for an accessor, 2 for
/// enumerable.
///
/// # Safety
///
/// As for [`has`], for `a[..5]`.
unsafe fn define(heap: &mut Heap, class: Option<&Class>, a: &[Raw]) -> Result<Raw, RuntimeError> {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let (obj, key) = (a[0], str_ref(a[1]).into_owned());
        let (accessor, enumerable) = (a[5] & 1 != 0, a[5] & 2 != 0);
        let type_error = |m: String| RuntimeError::new(ErrorKind::TypeError, m);
        let area = match heap.kind_of(obj) {
            ValueKind::Object(_) if heap.is_dyn(obj) => Some(obj),
            _ if class.is_some_and(|c| c.fields.iter().any(|f| f.0 == key)) => {
                return Err(type_error(format!(
                    "cannot redefine property `{key}` declared by the class"
                )));
            }
            ValueKind::Object(_) | ValueKind::Array => heap.ext_area_or_new(obj),
            _ => None,
        };
        let Some(d) = area else {
            return Err(type_error(
                "properties can only be defined on objects".into(),
            ));
        };
        heap.dyn_delete(d, &key);
        if accessor {
            let (get, set) = (a[3], a[4]);
            // (An accessor without functions reads `undefined`.)
            if get != UNDEFINED || set == UNDEFINED {
                let get = if get == UNDEFINED { NULL } else { get };
                heap.dyn_put(d, &format!("{GETTER_KEY}{key}"), get)?;
            }
            if set != UNDEFINED {
                heap.dyn_put(d, &format!("{SETTER_KEY}{key}"), set)?;
            }
        } else {
            heap.dyn_put(d, &key, a[2])?;
        }
        if !enumerable {
            heap.dyn_put(d, &format!("{HIDDEN_KEY}{key}"), NULL)?;
        }
        Ok(0)
    }
}

/// `delete obj[key]`: whether `obj` is now without it (a field its class
/// declares stays).
///
/// # Safety
///
/// As for [`has`].
unsafe fn delete(heap: &mut Heap, class: Option<&Class>, obj: Raw, key: Raw) -> bool {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let name = str_ref(key).into_owned();
        match heap.kind_of(obj) {
            ValueKind::Object(_) if heap.is_dyn(obj) => {
                heap.dyn_delete(obj, &name);
            }
            _ if class.is_some_and(|c| c.fields.iter().any(|f| f.0 == name)) => return false,
            ValueKind::Object(_) | ValueKind::Array => {
                if let Some(d) = heap.ext_area(obj) {
                    heap.dyn_delete(d, &name);
                }
            }
            _ => {}
        }
        true
    }
}
