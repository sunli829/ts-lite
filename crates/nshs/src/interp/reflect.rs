//! The functions of the prelude that look into objects by their runtime
//! representation, using the program's class metadata: `Object.keys`, `in`,
//! `Object.defineProperty`, `delete` on `any` values, `console.log`, ….

use crate::{
    bytecode::{Class, Program},
    diagnostics::names::{
        array_index, getter, is_symbol, own_method, setter, MemberName, NAMESPACE_MEMBER,
    },
    interp::{
        dynamic::dyn_get_field,
        functions::{class_value_name, function_info},
        inspect::Inspector,
        json,
        own::{
            arrange, arrange_as, each_own_field, fixed_member, has_own_field, instance_own_are,
            note_written, property_of, unlist_added, with_added, Field,
        },
        views::View,
    },
    mir::{ClassKind, PrimKind},
    runtime::{
        array_get, array_len, array_move, dyn_slots, str_ref, type_id_of, DynProp, ErrorKind, Heap,
        Intrinsic, Raw, RuntimeError, ValueKind, GETTER_KEY, HIDDEN_KEY, LOCKED_KEY, NULL,
        OWN_IF_DEFINED, READONLY_KEY, SETTER_KEY, UNDEFINED,
    },
};

/// Whether the elements of array `arr` may take each other's places: it is
/// not a tuple, each of whose elements has a type of its own.
///
/// # Safety
///
/// `arr` must be a live array of `heap`.
unsafe fn elems_alike(heap: &Heap, prog: &Program, arr: Raw) -> bool {
    // SAFETY: guaranteed by the caller.
    let types = unsafe { heap.array_types_of(arr) };
    let checks = |k: u32| &prog.array_checks[k as usize];
    types.into_iter().all(|k| checks(k).by_index.is_empty())
}

/// The functions that need the program, and those on ranges of bytes: `None`
/// for the others.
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
            Intrinsic::AnyKeys | Intrinsic::AnySymbols => {
                let mut keys = own_keys(heap, prog, class_of(heap, a[0]), a[0], false);
                let symbols = op == Intrinsic::AnySymbols;
                keys.retain(|k| is_symbol(k) == symbols);
                Ok(string_array(heap, keys))
            }
            Intrinsic::AnyNames => {
                let mut keys = own_keys(heap, prog, class_of(heap, a[0]), a[0], true);
                keys.retain(|k| is_symbol(k) == (a[1] & 1 != 0));
                Ok(string_array(heap, keys))
            }
            Intrinsic::FnName => {
                let name = match function_info(heap, prog, first_class, a[0]) {
                    Some(info) => info.name.clone(),
                    None => class_of(heap, a[0])
                        .and_then(class_value_name)
                        .unwrap_or("")
                        .to_string(),
                };
                Ok(heap.alloc_str(name))
            }
            Intrinsic::FnBound => Ok(heap.bound_object(a[0])),
            Intrinsic::FnLength => {
                let info = function_info(heap, prog, first_class, a[0]);
                Ok(info.map_or(0.0, |i| f64::from(i.length)).to_bits())
            }
            Intrinsic::AnyHas => {
                let class = class_of(heap, a[0]);
                if class.is_some_and(|c| &*c.name == PROTOTYPE) {
                    return Some(Ok(u64::from(prototype_has(
                        heap,
                        prog,
                        first_class,
                        a[0],
                        a[1],
                    ))));
                }
                let own = has_own(heap, prog, class, a[0], a[1]);
                Ok(u64::from(own || class.is_some_and(|c| has_method(c, a[1]))))
            }
            Intrinsic::AnyHasOwn => {
                Ok(has_own(heap, prog, class_of(heap, a[0]), a[0], a[1]) as u64)
            }
            Intrinsic::AnyDefine => define(heap, prog, first_class, class_of(heap, a[0]), a),
            Intrinsic::AnyAccessor => Ok(accessor(heap, class_of(heap, a[0]), a[0], a[1])),
            Intrinsic::AnyAttributes => {
                let are = attributes(heap, prog, class_of(heap, a[0]), a[0], a[1]);
                Ok(are as u32 as u64)
            }
            Intrinsic::ArrayAtAny => {
                let element = super::dynamic::dyn_element(heap, a[0], a[1] as u32);
                element.unwrap_or(Ok(crate::runtime::UNDEFINED))
            }
            Intrinsic::AnySpread => {
                let given = spread(heap, prog, first_class, a[0], a[1]);
                given.map(|n| n as u32 as u64)
            }
            Intrinsic::ArraySortText => {
                // (The quicker test first: it fails for most other arrays.)
                let sorts = heap.array_is_text(a[0]) && elems_alike(heap, prog, a[0]);
                if sorts {
                    heap.array_sort_text(a[0]);
                }
                Ok(u64::from(sorts))
            }
            Intrinsic::HashFind => {
                let at = super::hash_table::find_value(heap, [a[0], a[1], a[2]], a[3]);
                Ok(at as u32 as u64)
            }
            Intrinsic::HashFindNum => {
                let key = f64::from_bits(a[3]);
                let at = super::hash_table::find_num(heap, [a[0], a[1], a[2]], key);
                Ok(at as u32 as u64)
            }
            Intrinsic::HashFindWeak => {
                let at = super::hash_table::find_weak(heap, [a[0], a[1], a[2]], a[3]);
                Ok(at as u32 as u64)
            }
            Intrinsic::HashAdd => {
                let table = [a[0], a[1], a[2]];
                let left = super::hash_table::add_all(heap, table, a[3], a[4] as u32 as i32);
                left.map(|i| i as u32 as u64)
            }
            Intrinsic::HashFill => {
                super::hash_table::fill(heap, a[0], a[1], a[2] as u32);
                Ok(0)
            }
            Intrinsic::BytesCopy | Intrinsic::BytesRepeat | Intrinsic::BytesGrow => {
                crate::runtime::bytes::range_op(heap, op, a)
            }
            Intrinsic::ArrayMove => {
                let [array, to, from, count] = [a[0], a[1], a[2], a[3]];
                let alike = elems_alike(heap, prog, array);
                Ok(u64::from(
                    alike && { array_move(array, to as u32, from as u32, count as u32) },
                ))
            }
            Intrinsic::ArrayAppend => {
                let [array, other, from, end] = [a[0], a[1], a[2], a[3]];
                let ty = type_id_of(array);
                let alike = ty != crate::runtime::ARRAY_TY
                    && ty == type_id_of(other)
                    && heap.array_type_index(ty) != Some(crate::mir::MIXED_ARRAYS)
                    && elems_alike(heap, prog, array);
                if alike {
                    heap.array_append(array, other, from as u32, end as u32)
                        .map(u64::from)
                } else {
                    Ok(0)
                }
            }
            Intrinsic::ClassNames => {
                let function = function_info(heap, prog, first_class, a[0]).is_some();
                let names = if function {
                    vec!["Function".into(), "Object".into()]
                } else {
                    class_names(prog, class_of(heap, a[0]), heap.kind_of(a[0]))
                };
                Ok(string_array(heap, names))
            }
            Intrinsic::ClassMethods => {
                let name = str_ref(a[0]);
                let mut classes = (0..prog.classes.len()).map(|i| &prog.classes[i]);
                let class = classes.find(|c| c.name.split('<').next() == Some(&*name));
                let names = class.map_or_else(Vec::new, |c| {
                    c.own_methods.iter().map(|n| n.to_string()).collect()
                });
                Ok(string_array(heap, names))
            }
            Intrinsic::AnyBlank => {
                Ok(blank(heap, prog, first_class, &str_ref(a[0]), a[1]).unwrap_or(NULL))
            }
            Intrinsic::AnyDelete => delete(heap, prog, class_of(heap, a[0]), a[0], a[1]),
            Intrinsic::AnyOwnAre => Ok(u64::from(own_are(heap, prog, first_class, a[0], a[1]))),
            Intrinsic::OwnWritten => {
                note_written(heap, prog, first_class, a[0], a[1]);
                Ok(0)
            }
            Intrinsic::AnyArrangeAs => {
                let class = class_of(heap, a[0]).filter(|_| !heap.is_dyn(a[0]));
                let done = class.is_some_and(|class| {
                    arrange_as(heap, prog, first_class, class, a[0], a[1], a[2])
                });
                Ok(u64::from(done))
            }
            Intrinsic::AnyArrange => {
                if let Some(class) = class_of(heap, a[0]).filter(|_| !heap.is_dyn(a[0])) {
                    let name = |i| str_ref(array_get(a[1], i).unwrap_or(0)).into_owned();
                    let names: Vec<String> = (0..array_len(a[1]) as i64).map(name).collect();
                    arrange(heap, class, a[0], &names);
                }
                Ok(0)
            }
            _ => return None,
        })
    }
}

/// The names of the class of a value of kind `kind` and of its base
/// classes, without type arguments; `class` is that of an object (not a
/// function).
fn class_names(prog: &Program, class: Option<&Class>, kind: ValueKind) -> Vec<String> {
    let builtin = match (kind, class.map(|c| c.kind)) {
        (ValueKind::Undefined | ValueKind::Null, _) => return Vec::new(),
        (ValueKind::Str, _) => "String",
        (ValueKind::Prim(p), _) if p == PrimKind::Bool.tag() => "Boolean",
        (ValueKind::Prim(_), _) => "Number",
        (ValueKind::Array, _) | (_, Some(ClassKind::Tuple)) => "Array",
        (_, Some(ClassKind::ClassValue)) => "Function",
        (_, None | Some(ClassKind::ObjectLiteral)) => "Object",
        (_, Some(_)) => "",
    };
    let mut names = Vec::new();
    if builtin.is_empty() {
        let mut class = class;
        while let Some(c) = class {
            names.push(c.name.split('<').next().unwrap_or(&c.name).to_string());
            class = c.parent.map(|p| &prog.classes[p as usize]);
        }
    } else if builtin != "Object" {
        names.push(builtin.into());
    }
    names.push("Object".into());
    names
}

/// The class of the prototypes of classes (`prelude/object.ts`).
const PROTOTYPE: &str = "__Prototype";

/// Whether `prototype`, that of a class, has a property called `name`, a
/// string: a method or an accessor of the class or of one it extends.
///
/// # Safety
///
/// `prototype` must be a live object of `heap`, `name` a live string.
unsafe fn prototype_has(
    heap: &mut Heap,
    prog: &Program,
    first_class: u32,
    prototype: Raw,
    name: Raw,
) -> bool {
    // SAFETY: guaranteed by the caller; what is read is live as its object is.
    unsafe {
        let name = str_ref(name);
        let mut read = |of, field| dyn_get_field(heap, prog, first_class, of, field, u32::MAX);
        let key = read(prototype, "of").and_then(|of| read(of, "key"));
        let Some(key) = key.map(|k| str_ref(k)) else {
            return false;
        };
        let mut classes = (0..prog.classes.len()).map(|i| &prog.classes[i]);
        let mut class = classes.find(|c| c.name.split('<').next() == Some(&*key));
        while let Some(c) = class {
            if (c.own_methods.iter()).any(|m| m.accessor_of().unwrap_or(m) == &*name) {
                return true;
            }
            class = c.parent.map(|p| &prog.classes[p as usize]);
        }
        *name == *"constructor"
    }
}

/// `Intrinsic::AnyBlank`.
///
/// # Safety
///
/// `like` must be 0 or a live object of `heap`.
unsafe fn blank(
    heap: &mut Heap,
    prog: &Program,
    first_class: u32,
    name: &str,
    like: Raw,
) -> Option<Raw> {
    let is = |c: &Class| c.name.split('<').next() == Some(name) && c.kind == ClassKind::Plain;
    // SAFETY: guaranteed by the caller.
    let kind = unsafe { heap.kind_of(like) };
    let same = match kind {
        ValueKind::Object(t) => prog.class_of_type(t, first_class).filter(|c| is(c)),
        _ => None,
    };
    let at = (0..prog.classes.len()).find(|&i| match same {
        Some(class) => std::ptr::eq(&prog.classes[i], class),
        None => is(&prog.classes[i]),
    })?;
    let object = crate::interp::machine::alloc_new(heap, prog, first_class, at as u32);
    // (A property once it holds something, however it is written.)
    let fields = 0..prog.classes[at].fields.len() as u32;
    let own: Vec<u32> = fields.map(|i| i | OWN_IF_DEFINED).collect();
    // SAFETY: a new object of the class.
    unsafe { heap.set_own_list(object, &own) };
    Some(object)
}

/// A new `string[]`.
fn string_array(heap: &mut Heap, items: Vec<String>) -> Raw {
    let layout = crate::runtime::ElemLayout::REFS;
    let arr = heap.alloc_array(layout, items.len() as u32);
    for (i, s) in items.into_iter().enumerate() {
        let s = heap.alloc_str(s);
        // SAFETY: `arr` was just allocated with this length.
        unsafe { crate::runtime::array_set(arr, i as i64, s) };
    }
    arr
}

/// The properties of dynamic object `d`: accessors by their names, those
/// that are not enumerable only with `hidden`.
unsafe fn dyn_keys(heap: &Heap, d: Raw, hidden: bool) -> impl Iterator<Item = String> {
    // SAFETY: `d` is a live dynamic object.
    let props = unsafe { heap.dyn_props(d, hidden) };
    props.into_iter().map(|(name, _)| name)
}

unsafe fn dict_keys(heap: &mut Heap, dict: Raw) -> Vec<String> {
    // SAFETY: `dict` is a live dictionary.
    unsafe {
        let keys = heap.dict_keys(dict, true);
        (0..array_len(keys) as i64)
            .map(|i| str_ref(array_get(keys, i).unwrap_or(0)).to_string())
            .collect()
    }
}

/// Sets the properties `source` has on `target` in the order of the keys
/// (`AnySpread`): how many, or -1 for all. It ends before one that only code
/// of the program reads or writes.
///
/// # Safety
///
/// Both must be 0 or live objects of `heap`.
#[inline(never)]
unsafe fn spread(
    heap: &mut Heap,
    prog: &Program,
    first_class: u32,
    target: Raw,
    source: Raw,
) -> Result<i32, RuntimeError> {
    use super::dynamic::{dyn_get_field, dyn_set, ext_data, SetOutcome, NO_IC};
    // SAFETY: guaranteed by the caller.
    unsafe {
        let objects = [target, source].map(|x| matches!(heap.kind_of(x), ValueKind::Object(_)));
        if objects != [true, true] {
            return Ok(0);
        }
        let class = prog.class_of_type(type_id_of(source), first_class);
        // (These would end it, and the keys are collected again then.)
        let getters = match class {
            Some(class) => class.methods.iter().any(|m| m.0.getter_of().is_some()),
            None => heap.is_dyn(source) && heap.has_dyn_accessors(source),
        };
        if getters || heap.is_dict(source) {
            return Ok(0);
        }
        let mut keys = own_keys(heap, prog, class, source, false);
        // (Those that are symbols last.)
        keys.sort_by_key(|k| is_symbol(k));
        let names = keys.iter().take_while(|k| !is_symbol(k)).count();
        for (i, key) in keys.iter().enumerate() {
            let value = match dyn_get_field(heap, prog, first_class, source, key, NO_IC) {
                None => ext_data(heap, source, key),
                value => value,
            };
            let set = match value {
                Some(value) => dyn_set(heap, prog, first_class, target, key, value)?,
                None => return Ok(i.min(names) as i32),
            };
            if !matches!(set, SetOutcome::Done) {
                return Ok(i.min(names) as i32);
            }
        }
        Ok(-1)
    }
}

/// The names of the own enumerable properties of `raw`, an instance of
/// `class` if any: what a spread copies. (`Object.keys(raw)` and `for...in`
/// leave out those whose keys are symbols.) With `hidden`, also those that
/// are not enumerable.
///
/// # Safety
///
/// `raw` must be 0 or a live object of `heap`.
pub(crate) unsafe fn own_keys(
    heap: &mut Heap,
    prog: &Program,
    class: Option<&Class>,
    raw: Raw,
    hidden: bool,
) -> Vec<String> {
    // SAFETY: guaranteed by the caller.
    unsafe {
        match heap.kind_of(raw) {
            // The indices of an array and of a string.
            // (Then the properties given to it besides.)
            ValueKind::Array => {
                let mut keys: Vec<String> = (0..array_len(raw)).map(|i| i.to_string()).collect();
                keys.extend(hidden.then(|| "length".into()));
                if let Some(d) = heap.ext_area(raw) {
                    keys.extend(dyn_keys(heap, d, hidden));
                }
                return keys;
            }
            ValueKind::Str => {
                let len = heap.units(raw).len();
                let mut keys: Vec<String> = (0..len).map(|i| i.to_string()).collect();
                keys.extend(hidden.then(|| "length".into()));
                return keys;
            }
            ValueKind::Object(_) if heap.is_dyn(raw) => {
                return dyn_keys(heap, raw, hidden).collect()
            }
            ValueKind::Object(_) if heap.is_dict(raw) => return dict_keys(heap, raw),
            _ => {}
        }
        let mut keys: Vec<String> = Vec::new();
        if let (None, ValueKind::Object(_)) = (class, heap.kind_of(raw)) {
            // A function: the properties given to it.
            if let Some(d) = heap.ext_area(raw) {
                keys.extend(dyn_keys(heap, d, hidden));
            }
        }
        if let Some(class) = class.filter(|c| c.kind == ClassKind::ClassValue) {
            let fields = class.methods.iter().filter_map(|m| m.0.static_of());
            keys.extend(fields.map(str::to_owned));
        }
        if let Some(class) = class {
            // (The fields of a built-in class are none.)
            match View::of(prog, class, raw) {
                Some(view) => keys.extend((0..view.len).map(|i| i.to_string())),
                None if matches!(class.kind, ClassKind::ArrayBuffer | ClassKind::DataView) => {}
                None => each_own_field(heap, class, raw, &mut |(field, ..), _| {
                    // (A property may have both a getter and a setter.)
                    let name = property_of(field).filter(|n| !keys.iter().any(|k| k == n));
                    keys.extend(name.map(str::to_string));
                }),
            }
            // (Then the properties of its dynamic area, design doc 11.17.)
            if let Some(d) = heap.ext_area(raw) {
                let added = dyn_keys(heap, d, hidden).filter(|name| !keys.contains(name));
                let added = added.collect();
                keys = with_added(heap, class, raw, keys, added, |k| k);
            }
        }
        keys
    }
}

/// `Intrinsic::AnyOwnAre` of any value. (Nothing is allocated.)
///
/// # Safety
///
/// As for [`own_keys`]; `names` must be a text of the program.
pub(crate) unsafe fn own_are(
    heap: &mut Heap,
    prog: &Program,
    first_class: u32,
    raw: Raw,
    names: Raw,
) -> bool {
    // SAFETY: guaranteed by the caller.
    unsafe {
        if !crate::runtime::is_nullish(raw) {
            if let Some(are) = heap.own_are(raw, names) {
                return are;
            }
        }
        let class = match heap.kind_of(raw) {
            ValueKind::Object(t) => prog.class_of_type(t, first_class),
            _ => None,
        };
        match class {
            Some(class)
                if !heap.is_dyn(raw)
                    && !heap.is_dict(raw)
                    && View::of(prog, class, raw).is_none()
                    && heap.ext_area(raw).is_none() =>
            {
                instance_own_are(heap, class, raw, names)
            }
            _ => {
                let keys = own_keys(heap, prog, class, raw, false);
                let lacks = |n: &str| !n.starts_with(['!', '*']);
                keys.is_empty() && str_ref(names).split_terminator('\0').all(lacks)
            }
        }
    }
}

/// Whether objects of `class` have method or accessor `key` of it.
///
/// # Safety
///
/// `key` must be a live string.
unsafe fn has_method(class: &Class, key: Raw) -> bool {
    // SAFETY: guaranteed by the caller.
    let name = unsafe { str_ref(key) };
    let (getter, setter) = (getter(&name), setter(&name));
    (class.methods.iter()).any(|(m, _)| *m == *name || *m == getter || *m == setter)
        // (An object literal has its functions as properties of its own; one
        // may have its own function for a method of its class.)
        && !(class.fields.iter())
            .any(|f| f.0.own_method_of().is_none() && property_of(&f.0) == Some(&*name))
}

/// Whether `raw` itself has property `key`.
///
/// # Safety
///
/// As for [`own_keys`]; `key` must be a live string.
unsafe fn has_own(
    heap: &mut Heap,
    prog: &Program,
    class: Option<&Class>,
    raw: Raw,
    key: Raw,
) -> bool {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let name = str_ref(key);
        let name = name.as_ref();
        match heap.kind_of(raw) {
            // `length` and an index below it.
            ValueKind::Array => {
                return matches!(name, "length" | "@@iterator")
                    || name
                        .parse::<u32>()
                        .is_ok_and(|i| i.to_string() == name && i < array_len(raw))
                    || (heap.ext_area(raw)).is_some_and(|d| heap.dyn_prop(d, name).is_some());
            }
            ValueKind::Str => {
                let len = heap.units(raw).len();
                return name == "length" || array_index(name).is_some_and(|i| (i as usize) < len);
            }
            ValueKind::Object(_) if heap.is_dyn(raw) => {
                return heap.dyn_prop(raw, name).is_some();
            }
            ValueKind::Object(_) if heap.is_dict(raw) => {
                return crate::runtime::dict_get(raw, heap.units(key)).is_some();
            }
            _ => {}
        }
        let Some(class) = class else {
            // (A function: the properties given to it.)
            return matches!(heap.kind_of(raw), ValueKind::Object(_))
                && (heap.ext_area(raw)).is_some_and(|d| heap.dyn_prop(d, name).is_some());
        };
        if let Some((view, i)) = crate::interp::dynamic::view_element(prog, class, raw, name) {
            return i < view.len;
        }
        if (class.methods.iter()).any(|m| m.0.static_of() == Some(name)) {
            return true;
        }
        let is_own = |(i, f): (usize, &Field)| {
            property_of(&f.0) == Some(name) && has_own_field(heap, class, raw, i)
        };
        class.fields.iter().enumerate().any(is_own)
            // (A property of its dynamic area, design doc 11.17.)
            || heap
                .ext_area(raw)
                .is_some_and(|d| heap.dyn_prop(d, name).is_some())
    }
}

/// The getter and the setter of `raw`'s own property `key`, in a new array
/// (`null`: one that is no value of its own, an object literal's), or
/// `undefined` when it has neither.
///
/// # Safety
///
/// As for [`has_own`].
unsafe fn accessor(heap: &mut Heap, class: Option<&Class>, raw: Raw, key: Raw) -> Raw {
    // SAFETY: guaranteed by the caller; `pair` was just allocated with this
    // length, and allocating it moves nothing.
    unsafe {
        let name = str_ref(key);
        let area = match heap.kind_of(raw) {
            ValueKind::Object(_) if heap.is_dyn(raw) => Some(raw),
            ValueKind::Object(_) if heap.is_dict(raw) => None,
            ValueKind::Object(_) | ValueKind::Array => heap.ext_area(raw),
            _ => None,
        };
        let (get, set) = match area.map(|d| (d, heap.dyn_prop(d, &name))) {
            Some((d, Some(DynProp::Accessor { get, set }))) => {
                let slots = dyn_slots(d);
                let value = |slot: Option<u32>| {
                    let v = slot.and_then(|i| array_get(slots, i64::from(i)));
                    v.filter(|&v| v != NULL).unwrap_or(UNDEFINED)
                };
                (value(get), value(set))
            }
            _ => {
                let Some(class) = class else {
                    return UNDEFINED;
                };
                // Compare the borrowed names instead of building both
                // `get#name` and `set#name` even for ordinary data fields.
                let (mut get, mut set) = (false, false);
                for (i, field) in class.fields.iter().enumerate() {
                    let Some(method) = field.0.method_of() else {
                        continue;
                    };
                    if method.accessor_of() == Some(name.as_ref())
                        && has_own_field(heap, class, raw, i)
                    {
                        get |= method.is_getter();
                        set |= method.is_setter();
                        if get && set {
                            break;
                        }
                    }
                }
                if !get && !set {
                    return UNDEFINED;
                }
                let of = |has: bool| if has { NULL } else { UNDEFINED };
                (of(get), of(set))
            }
        };
        let pair = heap.alloc_array(crate::runtime::ElemLayout::REFS, 2);
        crate::runtime::array_set(pair, 0, get);
        crate::runtime::array_set(pair, 1, set);
        pair
    }
}

/// Whether the setter `key` of an instance of `class` sets a variable: a
/// static field of a class that is a value, or one of a namespace.
fn sets_variable(class: &Class, key: &str) -> bool {
    let setter = setter(key);
    match class.kind {
        ClassKind::ClassValue => class.methods.iter().any(|m| m.0 == setter),
        _ => {
            let is = |f: &str| f.method_of().unwrap_or(f) == setter;
            (class.fields.iter()).any(|f| f.0 == NAMESPACE_MEMBER)
                && class.fields.iter().any(|f| is(&f.0))
        }
    }
}

/// `Object.defineProperty(a[0], a[1], …)`: the value `a[2]`, or the getter
/// `a[3]` and the setter `a[4]`; flags `a[5]` (see [`Intrinsic::AnyDefine`]).
/// `false` when the value is still to be set, by name: as an entry of a
/// dictionary or an element of an array, which are of its type only.
///
/// # Safety
///
/// As for [`has_own`], for `a[..5]`.
unsafe fn define(
    heap: &mut Heap,
    prog: &Program,
    first_class: u32,
    class: Option<&Class>,
    a: &[Raw],
) -> Result<Raw, RuntimeError> {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let (obj, key) = (a[0], str_ref(a[1]).into_owned());
        let flag = |bit: u64| a[5] & bit != 0;
        let (accessor, enumerable) = (flag(1), flag(2));
        let type_error = |m: String| RuntimeError::new(ErrorKind::TypeError, m);
        let kind = heap.kind_of(obj);
        let is_dyn = matches!(kind, ValueKind::Object(_)) && heap.is_dyn(obj);
        if matches!(kind, ValueKind::Object(_)) && heap.is_dict(obj) {
            if accessor {
                return Err(type_error(format!(
                    "a `Record<string, V>` holds values, not accessors (`{key}`): give the object the type `any`"
                )));
            }
            mark(heap, obj, &key, false, a[5])?;
            return Ok(0);
        }
        let is_length = kind == ValueKind::Array && key == "length";
        let is_element = match kind {
            ValueKind::Array => is_length || array_index(&key).is_some(),
            _ if is_dyn => false,
            _ => class.is_some_and(|c| {
                crate::interp::dynamic::view_element(prog, c, obj, &key).is_some()
            }),
        };
        if is_element {
            if accessor {
                return Err(type_error(format!(
                    "an array holds values, not accessors (`{key}`)"
                )));
            }
            if !enumerable && !is_length {
                return Err(type_error(format!(
                    "the elements of an array are enumerable (`{key}`): define it with `enumerable: true`"
                )));
            }
            mark(heap, obj, &key, false, a[5])?;
            return Ok(0);
        }
        let own = class.and_then(|c| {
            let name = own_method(&key);
            (c.fields.iter().position(|f| f.0 == name)).map(|i| (c, i))
        });
        if let Some((class, i)) = own.filter(|_| enumerable && !accessor) {
            // SAFETY: a field of the object's class, a reference.
            crate::interp::own::written(heap, class, obj, &class.fields[i].0);
            crate::interp::dynamic::set_class_field(
                heap,
                prog,
                first_class,
                obj,
                class,
                &class.fields[i],
                a[2],
            )?;
            mark(heap, obj, &key, false, a[5])?;
            return Ok(1);
        }
        let area = match kind {
            _ if is_dyn => Some(obj),
            // (A variable of a class or of a namespace that is a value.)
            _ if !accessor && class.is_some_and(|c| sets_variable(c, &key)) => return Ok(0),
            // (A property its layout has: what it is stays, or its value is
            // written as its type.)
            _ if class.is_some_and(|c| c.fields.iter().any(|f| f.0 == key)) => {
                if accessor || !enumerable {
                    return Err(type_error(format!(
                        "cannot redefine property `{key}` declared by the class"
                    )));
                }
                mark(heap, obj, &key, false, a[5])?;
                return Ok(0);
            }
            ValueKind::Object(_) | ValueKind::Array => {
                if let Some(err) = class.and_then(|c| fixed_member(c, &key)) {
                    return Err(err);
                }
                heap.ext_area_or_new(obj)
            }
            _ => None,
        };
        let Some(d) = area else {
            return Err(type_error(
                "properties can only be defined on objects".into(),
            ));
        };
        let (get, set) = (a[3], a[4]);
        match heap.dyn_prop(d, &key) {
            // (It stays where it is, and so does what is not given.)
            Some(DynProp::Data(_)) if !accessor => heap.dyn_put(d, &key, a[2])?,
            Some(DynProp::Accessor { .. }) if accessor => {
                if get != UNDEFINED {
                    heap.dyn_put(d, &format!("{GETTER_KEY}{key}"), get)?;
                }
                if set != UNDEFINED {
                    heap.dyn_put(d, &format!("{SETTER_KEY}{key}"), set)?;
                }
            }
            is => {
                if is.is_some() {
                    heap.dyn_delete(d, &key);
                }
                if accessor {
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
            }
        }
        mark(heap, obj, &key, true, a[5])?;
        Ok(1)
    }
}

/// Marks own property `key` of `obj` as the `flags` of
/// [`Intrinsic::AnyDefine`] say; whether it is enumerable only with `hides`
/// (when it is a property of its dynamic area).
///
/// # Safety
///
/// `obj` must be a live object of `heap`.
unsafe fn mark(
    heap: &mut Heap,
    obj: Raw,
    key: &str,
    hides: bool,
    flags: u64,
) -> Result<(), RuntimeError> {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let marks = [
            (HIDDEN_KEY, hides && flags & 2 == 0),
            (READONLY_KEY, flags & 4 != 0),
            (LOCKED_KEY, flags & 8 != 0),
        ];
        let any = marks.iter().any(|m| m.1);
        let area = match heap.is_dyn(obj) {
            true => Some(obj),
            false if any => heap.ext_area_or_new(obj),
            false => heap.ext_area(obj),
        };
        if let Some(d) = area {
            for (mark, marked) in marks {
                heap.dyn_mark(d, mark, key, marked)?;
            }
        }
        Ok(())
    }
}

/// `Intrinsic::AnyAttributes` of `raw`'s property `key`.
///
/// # Safety
///
/// As for [`has_own`].
unsafe fn attributes(
    heap: &mut Heap,
    prog: &Program,
    class: Option<&Class>,
    raw: Raw,
    key: Raw,
) -> i32 {
    // SAFETY: guaranteed by the caller.
    unsafe {
        if !has_own(heap, prog, class, raw, key) {
            return -1;
        }
        let name = str_ref(key).into_owned();
        let kind = heap.kind_of(raw);
        if kind == ValueKind::Str {
            return if name == "length" { 0 } else { 2 };
        }
        let is_dyn = heap.is_dyn(raw);
        let area = if is_dyn {
            Some(raw)
        } else {
            heap.ext_area(raw)
        };
        let marked = |mark| area.is_some_and(|d| heap.dyn_marked(d, mark, &name));
        let (readonly, locked) = (marked(READONLY_KEY), marked(LOCKED_KEY));
        if kind == ValueKind::Array && name == "length" {
            return i32::from(!readonly);
        }
        let in_area = area.is_some_and(|d| heap.dyn_prop(d, &name).is_some());
        let enumerable = match kind {
            _ if in_area => !marked(HIDDEN_KEY),
            ValueKind::Array => array_index(&name).is_some(),
            _ if heap.is_dict(raw) => true,
            _ => own_keys(heap, prog, class, raw, false).contains(&name),
        };
        i32::from(!readonly) | i32::from(enumerable) << 1 | i32::from(!locked) << 2
    }
}

/// `delete obj[key]`: whether `obj` is now without it. A declared field is
/// `undefined` then, and no property of the object any more: a `TypeError`
/// when it cannot be `undefined`.
///
/// # Safety
///
/// As for [`has_own`].
unsafe fn delete(
    heap: &mut Heap,
    prog: &Program,
    class: Option<&Class>,
    obj: Raw,
    key: Raw,
) -> Result<Raw, RuntimeError> {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let name = str_ref(key).into_owned();
        let kind = heap.kind_of(obj);
        if matches!(kind, ValueKind::Object(_) | ValueKind::Array) {
            let is_dyn = heap.is_dyn(obj);
            let area = if is_dyn {
                Some(obj)
            } else {
                heap.ext_area(obj)
            };
            if let Some(d) = area {
                if heap.dyn_marked(d, LOCKED_KEY, &name) {
                    let text = format!("Cannot delete property '{name}' of the object");
                    return Err(RuntimeError::new(ErrorKind::TypeError, text));
                }
                if !is_dyn {
                    // (What its layout has is as any other when written again.)
                    heap.dyn_mark(d, READONLY_KEY, &name, false)?;
                }
            }
        }
        match kind {
            ValueKind::Object(_) if heap.is_dyn(obj) => {
                heap.dyn_delete(obj, &name);
            }
            ValueKind::Object(_) if heap.is_dict(obj) => {
                crate::runtime::dict_delete(obj, heap.units(key));
            }
            _ if class.is_some_and(|c| c.fields.iter().any(|f| f.0 == name)) => {
                delete_field(heap, class.expect("a class"), obj, &name)?;
            }
            // (The object has the method of its class again.)
            _ if class.is_some_and(|c| c.fields.iter().any(|f| f.0 == own_method(&name))) => {
                delete_field(heap, class.expect("a class"), obj, &own_method(&name))?;
            }
            ValueKind::Array if array_index(&name).is_some() => {
                let i = i64::from(array_index(&name).expect("an index"));
                if i < i64::from(array_len(obj)) {
                    let Some(missing) =
                        crate::runtime::missing_elem(crate::runtime::layout_of(obj).prim)
                    else {
                        let text =
                            format!("Cannot delete property '{name}' of an array of integers");
                        return Err(RuntimeError::new(ErrorKind::TypeError, text));
                    };
                    heap.array_set_shaded(obj, i, missing);
                }
            }
            ValueKind::Object(_) | ValueKind::Array => {
                // (A method of a class is no property of its objects.)
                let own = has_own(heap, prog, class, obj, key);
                if let Some(err) = class.filter(|_| own).and_then(|c| fixed_member(c, &name)) {
                    return Err(err);
                }
                if let Some(d) = heap.ext_area(obj) {
                    let at = dyn_keys(heap, d, false).position(|n| n == name);
                    if heap.dyn_delete(d, &name) {
                        if let Some(at) = at.filter(|_| class.is_some()) {
                            unlist_added(heap, obj, at);
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(1)
    }
}

/// Deletes field `name` of `obj`, an instance of `class` (see [`delete`]).
///
/// # Safety
///
/// `obj` must be a live instance of `class` of `heap`.
unsafe fn delete_field(
    heap: &mut Heap,
    class: &Class,
    obj: Raw,
    name: &str,
) -> Result<(), RuntimeError> {
    let position = class.fields.iter().position(|f| f.0 == name);
    let field = position.expect("a field of the class");
    // SAFETY: guaranteed by the caller.
    unsafe {
        let member = &class.fields[field];
        // (A number or boolean read after it is `undefined` too.)
        let (_, offset, elem, _) = *member;
        let prim = elem.prim().map_or(crate::runtime::PRIM_REF, |p| p.tag());
        let Some(missing) = crate::runtime::missing_value(prim, false) else {
            let text = format!("Cannot delete property '{name}' of #<Object>");
            return Err(RuntimeError::new(ErrorKind::TypeError, text));
        };
        crate::interp::json::write_field(obj, offset, elem, missing);
        let mut own: Vec<u32> = match heap.own_list(obj) {
            Some(list) => list.to_vec(),
            None => (0..class.fields.len() as u32).collect(),
        };
        own.retain(|e| e & !OWN_IF_DEFINED != field as u32);
        heap.set_own_list(obj, &own);
    }
    Ok(())
}
