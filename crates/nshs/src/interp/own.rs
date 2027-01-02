//! The own properties of class instances among the fields of their class
//! (see `crate::runtime::OwnLists`).

use crate::{
    bytecode::{Class, OwnFields, Program},
    diagnostics::names::{getter, is_hidden_field, is_symbol, MemberName, BUILTIN_MEMBER},
    mir::{items::Name, ClassKind, DynParam, ElemKind},
    runtime::{
        array_get, array_index, array_len, sort_index_names, str_ref, ErrorKind, Heap,
        OwnKnown as Known, OwnSpread, Raw, RuntimeError, ValueKind, EXT_BIT, OWN_ADDED,
        OWN_IF_DEFINED,
    },
};

/// Whether `raw`, a field of kind `elem`, holds `undefined`.
pub(crate) fn is_undefined(elem: ElemKind, raw: Raw) -> bool {
    crate::runtime::missing_value(elem.prim_tag(), false) == Some(raw)
}

/// The name of the property field `name` of an object is: its own, that of
/// a method or an accessor of an object literal (fields `m#fn`, `get#x#fn`),
/// that of the method an object has its own function for (`m#own`); none for
/// private and other hidden fields.
pub(crate) fn property_of(name: &str) -> Option<&str> {
    if let Some(m) = name.own_method_of() {
        return Some(m);
    }
    match name.method_of() {
        Some(m) => Some(m.accessor_of().unwrap_or(m)),
        None => (!is_hidden_field(name)).then_some(name),
    }
}

/// [`property_of`] a field, but for the methods and accessors of object
/// literals: these are listed only where they are told from others.
pub(crate) fn listed_property(name: &str) -> Option<&str> {
    property_of(name).filter(|_| name.method_of().is_none())
}

/// The classes (`prelude/object.ts`) of the prototypes of classes, and of
/// what `x.constructor` is.
const OF_CLASSES: [&str; 2] = ["__Prototype", CLASS_OBJECT];

/// The class of what `x.constructor` is for a built-in class that is no value
/// in the program.
pub(crate) const CLASS_OBJECT: &str = "__ClassObject";

/// The error for giving an instance of `class` another property `name`, or
/// taking it away, when that is a method or an accessor of its own: calls
/// and reads were compiled for the one it has, and would go on using it.
pub(crate) fn fixed_member(class: &Class, name: &str) -> Option<RuntimeError> {
    // (What its objects inherit, too, was compiled for the methods declared.)
    if OF_CLASSES.contains(&&*class.name) {
        let text = format!("cannot set `{name}`: a class cannot be modified through its prototype or `constructor`");
        return Some(RuntimeError::new(ErrorKind::TypeError, text));
    }
    let accessor = getter(name);
    let is_method = class.methods.iter().any(|m| m.0 == name || m.0 == accessor);
    let of_literal = |f: &Field| f.0.is_compiler_field() && property_of(&f.0) == Some(name);
    (is_method || class.fields.iter().any(of_literal)).then(|| {
        let text = format!(
            "cannot replace or delete `{name}`, a method or an accessor of the object: declare it as a property holding a function"
        );
        RuntimeError::new(ErrorKind::TypeError, text)
    })
}

/// The methods of arrays: calls of them use the built-in ones, which is what
/// they were compiled for.
const OF_ARRAYS: [&str; 37] = [
    "at",
    "concat",
    "copyWithin",
    "entries",
    "every",
    "fill",
    "filter",
    "find",
    "findIndex",
    "findLast",
    "findLastIndex",
    "flat",
    "flatMap",
    "forEach",
    "includes",
    "indexOf",
    "join",
    "keys",
    "lastIndexOf",
    "map",
    "pop",
    "push",
    "reduce",
    "reduceRight",
    "reverse",
    "shift",
    "slice",
    "some",
    "sort",
    "splice",
    "toReversed",
    "toSorted",
    "toSpliced",
    "toString",
    "unshift",
    "values",
    "with",
];

/// The error for giving an array the function `name` of its own when it has
/// a method of that name.
pub(crate) fn fixed_array_method(name: &str) -> Option<RuntimeError> {
    OF_ARRAYS.contains(&name).then(|| {
        let text = format!("cannot replace `{name}`, a method of arrays");
        RuntimeError::new(ErrorKind::TypeError, text)
    })
}

/// A field of a class: its name, offset, representation and conversion.
pub(crate) type Field = (Name, u32, ElemKind, DynParam);

/// Whether field `i` of `raw`, an instance of `class`, is what the standard
/// library keeps in it: no property that JS lists. (The `name` of an error
/// is one once it is not that of its class.)
///
/// # Safety
///
/// `raw` must be a live instance of `class`.
unsafe fn is_internal(class: &Class, raw: Raw, i: usize) -> bool {
    if class.internal.get(i) != Some(&true) {
        return false;
    }
    let (field, off, elem, _) = &class.fields[i];
    let of = class.error.as_ref().filter(|_| **field == *"name");
    of.is_none_or(|class| {
        // SAFETY: guaranteed by the caller; the field is a string.
        let name = unsafe { crate::interp::read::read(raw, *off, *elem) };
        // SAFETY: as above.
        name == 0 || **class == *"DOMException" || unsafe { *str_ref(name) == **class }
    })
}

/// Calls `f` with the fields of `raw`, an instance of `class`, that are
/// properties of it, in the order of the properties, and their values.
///
/// # Safety
///
/// `raw` must be a live instance of `class` of `heap`.
pub(crate) unsafe fn each_own_field<'c>(
    heap: &Heap,
    class: &'c Class,
    raw: Raw,
    f: &mut dyn FnMut(&'c Field, Raw),
) {
    // SAFETY: guaranteed by the caller.
    unsafe { each_own_index(heap, class, raw, &mut |i, v| f(&class.fields[i], v)) }
}

/// [`each_own_field`] by the fields' indices.
///
/// # Safety
///
/// As for [`each_own_field`].
pub(crate) unsafe fn each_own_index(
    heap: &Heap,
    class: &Class,
    raw: Raw,
    f: &mut dyn FnMut(usize, Raw),
) {
    if class.fields.first().is_some_and(|f| f.0 == BUILTIN_MEMBER) {
        return;
    }
    // (An error's constructor sets its `name` after its fields have their
    // first values.)
    let mut error_name = None;
    let functions = scan_of(class).functions;
    let mut each = |i: usize, v: Raw| {
        // SAFETY: guaranteed by the caller.
        if i == ADDED || unsafe { is_internal(class, raw, i) } {
            return;
        }
        // (No function of its own: it has that of its class.)
        if functions
            && class.fields[i].0.own_method_of().is_some()
            && is_undefined(class.fields[i].2, v)
        {
            return;
        }
        match class.internal.get(i) {
            Some(true) => error_name = Some((i, v)),
            _ => f(i, v),
        }
    };
    // SAFETY: guaranteed by the caller.
    unsafe { each_field(heap, class, raw, &mut each) };
    if let Some((i, v)) = error_name {
        f(i, v);
    }
}

/// The index [`each_field`] gives for a property of the dynamic area.
const ADDED: usize = OWN_ADDED as usize;

/// The properties of `raw`, an instance of `class`: those of its fields,
/// `declared` (some of [`each_own_field`], in its order), and those of its
/// dynamic area, `added` (in their order there), as they were written.
///
/// # Safety
///
/// As for [`each_own_field`].
#[inline(always)]
pub(crate) unsafe fn with_added<T>(
    heap: &Heap,
    class: &Class,
    raw: Raw,
    declared: Vec<T>,
    added: Vec<T>,
    name: impl Fn(&T) -> &str,
) -> Vec<T> {
    // SAFETY: guaranteed by the caller.
    let list = unsafe { heap.own_list(raw) };
    let mut out = Vec::with_capacity(declared.len() + added.len());
    let mut declared = declared.into_iter().peekable();
    let mut added = added.into_iter();
    if list.is_some_and(|l| l.contains(&OWN_ADDED)) {
        let mut each = |i: usize, _| {
            if i == ADDED {
                out.extend(added.next());
                return;
            }
            let field = property_of(&class.fields[i].0);
            out.extend(declared.next_if(|d| field == Some(name(d))));
        };
        // SAFETY: as above.
        unsafe { each_field(heap, class, raw, &mut each) };
    }
    out.extend(declared);
    out.extend(added);
    sort_index_names(&mut out, |t| array_index(name(t)));
    out
}

/// [`each_own_field`] by the fields' indices, also of the internal ones, and
/// [`ADDED`] where a property of the dynamic area is.
///
/// # Safety
///
/// As for [`each_own_field`].
unsafe fn each_field(heap: &Heap, class: &Class, raw: Raw, f: &mut dyn FnMut(usize, Raw)) {
    let fields = &class.fields;
    let scan = scan_of(class);
    // SAFETY: guaranteed by the caller; the offsets are of its class.
    let value = |i: usize| match fields.get(i) {
        Some(f) => unsafe { crate::interp::read::read(raw, f.1, f.2) },
        None => 0,
    };
    let defined = |i: usize| !is_undefined(fields[i].2, value(i));
    // SAFETY: guaranteed by the caller.
    let list = unsafe { heap.own_list_and_split(raw) };
    let mut own = Indices::default();
    match list {
        None if !scan.indexed => {
            for i in 0..fields.len() {
                f(i, value(i));
            }
            return;
        }
        None => (0..fields.len()).for_each(|i| own.push(i)),
        Some((list, split)) => {
            for &entry in &list[..split] {
                let i = (entry & !OWN_IF_DEFINED) as usize;
                if entry & OWN_IF_DEFINED == 0 || defined(i) {
                    own.push(i);
                }
            }
            let listed = own.len();
            let mut add = |i: &u32| {
                let i = *i as usize;
                if !own[..listed].contains(&i) && defined(i) {
                    own.push(i);
                }
            };
            // (By eight words: most are as they were.)
            for (k, new) in scan.new.chunks(8).enumerate() {
                let first = k * 8;
                let off = scan.start + first as u32 * 8;
                // SAFETY: guaranteed by the caller; words of its class.
                let now = unsafe { crate::interp::read::words(raw, off, new.len()) };
                if now == new {
                    continue;
                }
                for w in (0..new.len()).filter(|&w| now[w] != new[w]) {
                    let held = scan.at[first + w] as usize..scan.at[first + w + 1] as usize;
                    scan.fields[held].iter().for_each(&mut add);
                }
            }
            scan.others.iter().for_each(&mut add);
            // (In the order of the list, then of the class.)
            let place = |i: usize| {
                let of = |e: &u32| (e & !OWN_IF_DEFINED) as usize == i;
                let at = list[split..].iter().position(of);
                at.unwrap_or(list.len() + i)
            };
            if own.len() - listed > 1 {
                own[listed..].sort_by_cached_key(|&i| place(i));
            }
        }
    }
    if scan.indexed {
        sort_index_names(&mut own, |&i| fields.get(i).and_then(|f| index_name(&f.0)));
    }
    for &i in own.iter() {
        f(i, value(i));
    }
}

/// A list of fields: nearly always few.
#[derive(Default)]
struct Indices {
    few: [usize; 16],
    len: usize,
    /// All of them once there are more.
    many: Vec<usize>,
}

impl Indices {
    fn push(&mut self, i: usize) {
        if let Some(place) = self.few.get_mut(self.len) {
            *place = i;
        } else {
            if self.many.is_empty() {
                self.many.extend(self.few);
            }
            self.many.push(i);
        }
        self.len += 1;
    }
}

impl std::ops::Deref for Indices {
    type Target = [usize];

    fn deref(&self) -> &[usize] {
        match self.many.is_empty() {
            true => &self.few[..self.len],
            false => &self.many,
        }
    }
}

impl std::ops::DerefMut for Indices {
    fn deref_mut(&mut self) -> &mut [usize] {
        match self.many.is_empty() {
            true => &mut self.few[..self.len],
            false => &mut self.many,
        }
    }
}

/// The array index that field `name` is the property of, if any.
fn index_name(name: &str) -> Option<u32> {
    property_of(name).and_then(array_index)
}

fn scan_of(class: &Class) -> &OwnFields {
    class.own.fields.get_or_init(|| own_fields_of(class))
}

/// [`OwnCache::fields`](crate::bytecode::OwnCache) of `class`.
fn own_fields_of(class: &Class) -> OwnFields {
    let word = |i: u32| class.fields[i as usize].1 / 8;
    let mut order: Vec<u32> = (0..class.fields.len() as u32).collect();
    order.sort_by_key(|&i| word(i));
    let first = order.first().map_or(0, |&i| word(i));
    let count = order.last().map_or(0, |&i| word(i) - first + 1);
    let mut out = OwnFields {
        start: first * 8,
        new: vec![0; count as usize],
        at: Vec::with_capacity(count as usize + 1),
        fields: Vec::new(),
        others: Vec::new(),
        indexed: class.fields.iter().any(|f| index_name(&f.0).is_some()),
        functions: class.fields.iter().any(|f| f.0.own_method_of().is_some()),
    };
    let mut order = order.into_iter().peekable();
    for w in first..first + count {
        out.at.push(out.fields.len() as u32);
        while let Some(i) = order.next_if(|&i| word(i) == w) {
            let elem = class.fields[i as usize].2;
            // (An integer field is never `undefined`.)
            match crate::runtime::missing_value(elem.prim_tag(), false) {
                Some(missing) => {
                    let shift = class.fields[i as usize].1 % 8 * 8;
                    out.new[(w - first) as usize] |= missing << shift;
                    out.fields.push(i);
                }
                None => out.others.push(i),
            }
        }
    }
    out.at.push(out.fields.len() as u32);
    out
}

/// Whether field `field` of `raw` is a property of it (see
/// [`each_own_field`]).
///
/// # Safety
///
/// As for [`each_own_field`].
pub(crate) unsafe fn has_own_field(heap: &Heap, class: &Class, raw: Raw, field: usize) -> bool {
    let (name, off, elem, _) = &class.fields[field];
    // SAFETY: guaranteed by the caller; the offset is of its class.
    unsafe {
        let defined = || !is_undefined(*elem, crate::interp::read::read(raw, *off, *elem));
        // (The `cause` of an error that has none; a function the object may
        // have of its own.)
        if class.internal.get(field) == Some(&true) || name.own_method_of().is_some() {
            return defined();
        }
        let Some(list) = heap.own_list(raw) else {
            return true;
        };
        list.contains(&(field as u32)) || defined()
    }
}

/// Marks of the names of `Intrinsic::AnyOwnAre`.
fn marked(names: &str) -> impl Iterator<Item = (u8, &str)> {
    let each = names.split_terminator('\0');
    each.map(|n| (n.as_bytes()[0], &n[1..]))
}

fn is_marked(names: &str, mark: u8, name: &str) -> bool {
    marked(names).any(|n| n == (mark, name))
}

/// Whether it does not matter that property `name` is `undefined`.
fn may_be_undefined(names: &str, name: &str) -> bool {
    is_marked(names, b'!', name) || is_marked(names, b'-', name)
}

/// Whether `own` (names, and whether each is certain to be one) are those
/// of `names`, in their order.
fn match_names<'a>(own: impl Iterator<Item = (&'a str, bool)>, names: &str) -> bool {
    let mut left = marked(names).filter(|n| n.0 != b'-');
    for (name, certain) in own.filter(|o| !is_marked(names, b'-', o.0)) {
        loop {
            match left.next() {
                Some((mark, n)) if n == name => {
                    if mark != b'?' && !certain {
                        return false;
                    }
                    break;
                }
                Some((b'?', _)) => {}
                _ => return false,
            }
        }
    }
    left.all(|(mark, _)| mark == b'?')
}

/// `Intrinsic::AnyOwnAre` of `raw`, an instance of `class` without a dynamic
/// area.
///
/// # Safety
///
/// `raw` must be a live instance of `class` of `heap`, `names` a text of the
/// program.
pub(crate) unsafe fn instance_own_are(
    heap: &mut Heap,
    class: &Class,
    raw: Raw,
    names: Raw,
) -> bool {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let list = crate::runtime::aux_of(raw);
        let key = (names, crate::runtime::type_id_of(raw), list);
        if !heap.own_names().contains_key(&key) {
            let found = know(heap, class, raw, &str_ref(names));
            heap.own_names().insert(key, found);
        }
        if let Known::Are(defined) = &heap.own_names()[&key] {
            let field = |&i: &u32| (class.fields[i as usize].1, class.fields[i as usize].2);
            let defined: Vec<_> = defined.iter().map(field).collect();
            heap.note_alike(raw, names, defined.into_iter());
        }
        match &heap.own_names()[&key] {
            Known::Are(defined) => defined.iter().all(|&i| {
                let (_, off, elem, _) = &class.fields[i as usize];
                !is_undefined(*elem, crate::interp::read::read(raw, *off, *elem))
            }),
            Known::AreNot => false,
            Known::Unknown => {
                let text = str_ref(names);
                let mut own: Vec<&str> = Vec::new();
                let mut defined = true;
                each_own_field(heap, class, raw, &mut |(field, _, elem, _), v| {
                    let Some(name) = property_of(field).filter(|n| !own.contains(n)) else {
                        return;
                    };
                    defined &= !is_undefined(*elem, v) || may_be_undefined(&text, name);
                    own.push(name);
                });
                defined && match_names(own.into_iter().map(|n| (n, true)), &text)
            }
        }
    }
}

/// What is known of the objects like `raw` (see [`instance_own_are`]).
///
/// # Safety
///
/// As for [`instance_own_are`].
unsafe fn know(heap: &Heap, class: &Class, raw: Raw, names: &str) -> Known {
    let fields = &class.fields;
    // (Their order depends on their names; the `name` of an error; a function
    // the object may have of its own.)
    let varies = |f: &Field| index_name(&f.0).is_some() || f.0.own_method_of().is_some();
    if fields.iter().any(varies) || class.error.is_some() {
        return Known::Unknown;
    }
    // SAFETY: guaranteed by the caller.
    let list = unsafe { heap.own_list(raw) };
    let mut own: Vec<(&str, bool)> = Vec::new();
    let mut defined = Vec::new();
    for (i, certain) in listed(class, list) {
        if class.internal.get(i as usize) == Some(&true) {
            continue;
        }
        let field = &fields[i as usize];
        let Some(name) = property_of(&field.0).filter(|n| !own.iter().any(|o| o.0 == *n)) else {
            continue;
        };
        own.push((name, certain));
        let missing = crate::runtime::missing_value(field.2.prim_tag(), false);
        if certain && missing.is_some() && !may_be_undefined(names, name) {
            defined.push(i);
        }
    }
    let fixed = own.iter().all(|o| o.1);
    match match_names(own.into_iter(), names) {
        true => Known::Are(defined.into()),
        false if fixed => Known::AreNot,
        false => Known::Unknown,
    }
}

/// `Intrinsic::AnyArrange`: makes `names` the properties of `raw`, an
/// instance of `class`.
///
/// # Safety
///
/// `raw` must be a live instance of `class` of `heap`.
pub(crate) unsafe fn arrange(heap: &mut Heap, class: &Class, raw: Raw, names: &[String]) {
    let mut own: Vec<u32> = Vec::with_capacity(names.len());
    for name in names {
        let fields = class.fields.iter().zip(0..);
        let of = |(f, i): (&Field, u32)| (property_of(&f.0) == Some(name)).then_some(i);
        let before = own.len();
        own.extend(fields.filter_map(of));
        if own.len() == before {
            own.push(OWN_ADDED);
        }
    }
    trim_added(&mut own, class);
    // SAFETY: guaranteed by the caller; the offsets are of its class.
    unsafe {
        for ((field, off, elem, _), i) in class.fields.iter().zip(0..) {
            let is_property = property_of(field).is_some();
            if is_property && !own.contains(&i) && class.internal.get(i as usize) != Some(&true) {
                if let Some(missing) = crate::runtime::missing_value(elem.prim_tag(), false) {
                    crate::interp::json::write_field(raw, *off, *elem, missing);
                }
            }
        }
        heap.set_own_list(raw, &own);
    }
}

/// How many [`Heap::own_spreads`] keeps.
const SPREADS: usize = 4096;

/// `Intrinsic::AnyArrangeAs` of `raw`, an instance of `class`.
///
/// # Safety
///
/// `raw` must be a live instance of `class` of `heap`, `sources` a live array
/// of values and `parts` one of texts of the program.
pub(crate) unsafe fn arrange_as(
    heap: &mut Heap,
    prog: &Program,
    first_class: u32,
    class: &Class,
    raw: Raw,
    sources: Raw,
    parts: Raw,
) -> bool {
    // SAFETY: guaranteed by the caller; the offsets are of its class.
    unsafe {
        let items =
            |array| (0..array_len(array) as i64).map(move |i| array_get(array, i).unwrap_or(0));
        // The type of the object and how many sources there are, the sources,
        // the parts and, by values, the fields defined.
        let mut key = [0u64; 24];
        let n = array_len(sources) as usize;
        let len = 1 + n + array_len(parts) as usize;
        if len + n > key.len() || crate::runtime::aux_of(raw) & EXT_BIT != 0 {
            return false;
        }
        key[0] = (n as u64) << 32 | u64::from(crate::runtime::type_id_of(raw));
        for (of, source) in key[1..=n].iter_mut().zip(items(sources)) {
            match heap.kind_of(source) {
                ValueKind::Undefined | ValueKind::Null => {}
                ValueKind::Object(t) if crate::runtime::aux_of(source) & EXT_BIT == 0 => {
                    *of = u64::from(t) << 32 | u64::from(crate::runtime::aux_of(source));
                }
                _ => return false,
            }
        }
        key[1 + n..len]
            .iter_mut()
            .zip(items(parts))
            .for_each(|(of, part)| *of = part);
        let know = |heap: &mut Heap, key: &[u64], by_values: bool| {
            if !heap.own_spreads().contains_key(key) {
                let sources: Vec<Raw> = items(sources).collect();
                let parts: Vec<String> = items(parts).map(|p| str_ref(p).into_owned()).collect();
                let order =
                    spread_order(heap, prog, first_class, class, &sources, &parts, by_values);
                let found = order.map(|order| {
                    let all = 0..class.fields.len() as u32;
                    let is_none = |i: &u32| {
                        let property = property_of(&class.fields[*i as usize].0).is_some();
                        property && !order.iter().any(|e| e & !OWN_IF_DEFINED == *i)
                    };
                    OwnSpread {
                        none: all.clone().filter(is_none).collect(),
                        list: match order.iter().copied().eq(all) {
                            true => 0,
                            false => heap.own_list_of(&order),
                        },
                    }
                });
                if heap.own_spreads().len() >= SPREADS {
                    heap.own_spreads().clear();
                }
                heap.own_spreads().insert(key.into(), found);
            }
            heap.own_spreads()[key].is_some()
        };
        let mut used = len;
        if !know(heap, &key[..len], false) {
            for (of, source) in key[len..].iter_mut().zip(items(sources)) {
                let ValueKind::Object(t) = heap.kind_of(source) else {
                    continue;
                };
                let Some(of_source) = prog.class_of_type(t, first_class) else {
                    return false;
                };
                if of_source.fields.len() > 64 {
                    return false;
                }
                for (i, (_, off, elem, _)) in of_source.fields.iter().enumerate() {
                    let v = crate::interp::read::read(source, *off, *elem);
                    *of |= u64::from(!is_undefined(*elem, v)) << i;
                }
            }
            key[0] |= 1 << 63;
            used = len + n;
            if !know(heap, &key[..used], true) {
                return false;
            }
        }
        let Some(found) = &heap.own_spreads()[&key[..used]] else {
            return false;
        };
        for &i in &found.none {
            let (_, off, elem, _) = &class.fields[i as usize];
            if let Some(missing) = crate::runtime::missing_value(elem.prim_tag(), false) {
                crate::interp::json::write_field(raw, *off, *elem, missing);
            }
        }
        let list = found.list;
        heap.set_own_list_number(raw, list);
        true
    }
}

/// The list of own properties that `parts` (see `__spreadAll` of
/// `prelude/object.ts`) and `sources` give an instance of `class`, if it is
/// the same for all objects with the types and lists of the `sources` (and,
/// `by_values`, the same fields that are not `undefined`).
///
/// # Safety
///
/// The `sources` must be `null`, `undefined` or live objects of `heap` without
/// dynamic areas.
unsafe fn spread_order(
    heap: &Heap,
    prog: &Program,
    first_class: u32,
    class: &Class,
    sources: &[Raw],
    parts: &[String],
    by_values: bool,
) -> Option<Vec<u32>> {
    // (See `know`; and symbols come after the others.)
    let plain = |c: &Class| {
        let varies =
            |f: &Field| index_name(&f.0).is_some() || f.0.is_compiler_field() || is_symbol(&f.0);
        matches!(c.kind, ClassKind::Plain | ClassKind::ObjectLiteral)
            && c.error.is_none()
            && !c.internal.contains(&true)
            && c.fields.first().is_none_or(|f| f.0 != BUILTIN_MEMBER)
            && !c.fields.iter().any(varies)
    };
    if !plain(class) {
        return None;
    }
    let mut order: Vec<u32> = Vec::new();
    let mut add = |name: &str, certain: bool| {
        let i = (class.fields.iter()).position(|f| property_of(&f.0) == Some(name))? as u32;
        match order.iter().find(|e| *e & !OWN_IF_DEFINED == i) {
            Some(&e) if e == i => {}
            // (It comes where the first object that has it is spread.)
            Some(_) => return None,
            None => order.push(if certain { i } else { i | OWN_IF_DEFINED }),
        }
        Some(())
    };
    let mut sources = sources.iter();
    for part in parts {
        let Some(names) = part.strip_prefix('*') else {
            add(&part[1..], true)?;
            continue;
        };
        let source = *sources.next()?;
        // SAFETY: guaranteed by the caller.
        let of = match unsafe { heap.kind_of(source) } {
            ValueKind::Object(t) => prog.class_of_type(t, first_class).filter(|c| plain(c))?,
            _ => continue,
        };
        // SAFETY: guaranteed by the caller.
        let list = unsafe { heap.own_list(source) };
        if list.is_some_and(|l| l.contains(&OWN_ADDED)) {
            return None;
        }
        for (i, mut certain) in listed(of, list) {
            let (field, off, elem, _) = &of.fields[i as usize];
            let Some(name) = property_of(field) else {
                continue;
            };
            if by_values && !certain {
                // SAFETY: guaranteed by the caller; a field of its class.
                let v = unsafe { crate::interp::read::read(source, *off, *elem) };
                certain = !is_undefined(*elem, v);
                if !certain {
                    continue;
                }
            }
            if is_marked(names, b'-', name) {
                continue;
            }
            marked(names).find(|n| n.1 == name)?;
            add(name, certain)?;
        }
    }
    Some(order)
}

/// The fields of the objects of `class` whose own properties are `list`, in
/// the order of these, and whether each is certain to be one.
fn listed(class: &Class, list: Option<&[u32]>) -> Vec<(u32, bool)> {
    let mut all: Vec<(u32, bool)> = Vec::with_capacity(class.fields.len());
    for &entry in list.into_iter().flatten() {
        all.push((entry & !OWN_IF_DEFINED, entry & OWN_IF_DEFINED == 0));
    }
    let certain = list.is_none();
    for i in 0..class.fields.len() as u32 {
        if !all.iter().any(|a| a.0 == i) {
            all.push((i, certain));
        }
    }
    all
}

/// `Intrinsic::OwnWritten`: see [`written`]; for objects of any kind.
///
/// # Safety
///
/// `raw` must be a live object of `heap`, `name` a text of the program.
pub(crate) unsafe fn note_written(
    heap: &mut Heap,
    prog: &Program,
    first_class: u32,
    raw: Raw,
    name: Raw,
) {
    // SAFETY: guaranteed by the caller.
    unsafe {
        // (Most objects have all properties of their class.)
        let list = crate::runtime::aux_of(raw);
        if list == 0 {
            return;
        }
        let of = crate::runtime::type_id_of(raw);
        if heap.own_lists.has_certainly(list, of, name) || heap.is_dyn(raw) {
            return;
        }
        if let Some(class) = prog.class_of_type(of, first_class) {
            written(heap, class, raw, &str_ref(name));
            if let Some(list) = heap.own_list_number(raw) {
                heap.own_lists.set_certainly(list, of, name);
            }
        }
    }
}

/// The declared property `name` of `raw`, an instance of `class`, is about to
/// be written: when the object does not have it yet, it comes after those it
/// has.
///
/// # Safety
///
/// `raw` must be a live instance of `class` of `heap`.
pub(crate) unsafe fn written(heap: &mut Heap, class: &Class, raw: Raw, name: &str) {
    // SAFETY: guaranteed by the caller; the offset is of its class.
    unsafe {
        let Some(from) = heap.own_list_number(raw) else {
            return;
        };
        let Some(field) = class.fields.iter().position(|f| *f.0 == *name) else {
            return;
        };
        let (_, off, elem, _) = &class.fields[field];
        let there = !is_undefined(*elem, crate::interp::read::read(raw, *off, *elem));
        let to = heap.own_lists.after_write(from, field as u32, there);
        heap.set_own_list_number(raw, to);
    }
}

/// Leaves out of `own`, a list for instances of `class`, the properties of
/// the dynamic area at its end when it has all fields: they come last
/// anyway.
pub(crate) fn trim_added(own: &mut Vec<u32>, class: &Class) {
    let added = own.iter().filter(|e| **e == OWN_ADDED).count();
    if own.len() - added == class.fields.len() {
        while own.last() == Some(&OWN_ADDED) {
            own.pop();
        }
    }
}

/// A property is added to the dynamic area of `raw`, an instance of `class`:
/// it comes before the declared ones the object does not have yet.
///
/// # Safety
///
/// `raw` must be a live instance of `class` of `heap`.
pub(crate) unsafe fn list_added(heap: &mut Heap, class: &Class, raw: Raw) {
    /// (Not for objects used as tables, whose lists would be many.)
    const MOST: usize = 32;
    // SAFETY: guaranteed by the caller; the offsets are of its class.
    unsafe {
        let Some(list) = heap.own_list(raw).filter(|l| l.len() < MOST) else {
            return;
        };
        let there = |&entry: &u32| {
            entry & OWN_IF_DEFINED == 0 || {
                let (_, off, elem, _) = &class.fields[(entry & !OWN_IF_DEFINED) as usize];
                !is_undefined(*elem, crate::interp::read::read(raw, *off, *elem))
            }
        };
        let mut own: Vec<u32> = list.iter().copied().filter(there).collect();
        own.push(OWN_ADDED);
        heap.set_own_list(raw, &own);
    }
}

/// Takes property `at` of the dynamic area of `raw`, a class instance, out
/// of its list.
///
/// # Safety
///
/// `raw` must be a live class instance of `heap`.
pub(crate) unsafe fn unlist_added(heap: &mut Heap, raw: Raw, at: usize) {
    // SAFETY: guaranteed by the caller.
    let mut own: Vec<u32> = unsafe { heap.own_list(raw) }.map_or(Vec::new(), <[u32]>::to_vec);
    let mut added = own.iter().enumerate().filter(|e| *e.1 == OWN_ADDED);
    if let Some((i, _)) = added.nth(at) {
        own.remove(i);
        // SAFETY: as above.
        unsafe { heap.set_own_list(raw, &own) };
    }
}
