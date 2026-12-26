//! The members of classes, by offset and by name.

use tsl_diagnostics::{
    map::{HashMap, HashSet},
    names::MemberName,
};

use crate::{ClassKind, ClassLayout, ElemKind, Program};

/// The fields of the program's classes: a class's and the same ones of its
/// subclasses count as one, and those of the instances of a generic class.
pub(super) struct Families {
    /// By class, the offsets and numbers of its fields.
    pub(super) of: Vec<Vec<(u32, u32)>>,
    /// By field, the classes that have it.
    pub(super) members: Vec<Vec<u32>>,
}

impl Families {
    pub(super) fn new(prog: &Program) -> Self {
        let mut numbers: HashMap<(u32, &str, &str), u32> = HashMap::default();
        let mut members: Vec<Vec<u32>> = Vec::new();
        let field = |k: u32, offset: u32| {
            let class = &prog.classes[k as usize];
            let i = class.fields.iter().position(|f| f.0 == offset)?;
            Some(class.field_names[i].as_str())
        };
        let mut of = Vec::with_capacity(prog.classes.len());
        for (k, class) in prog.classes.iter().enumerate() {
            let mut fields = Vec::with_capacity(class.fields.len());
            for ((offset, _), name) in class.fields.iter().zip(&class.field_names) {
                let mut at = k as u32;
                while let Some(p) = prog.classes[at as usize].parent {
                    if field(p, *offset) != Some(name) {
                        break;
                    }
                    at = p;
                }
                let first = &prog.classes[at as usize];
                let owner = match first.kind {
                    ClassKind::ObjectLiteral => "",
                    _ => first.name.split('<').next().unwrap_or_default(),
                };
                let n = *numbers.entry((*offset, name, owner)).or_insert_with(|| {
                    members.push(Vec::new());
                    members.len() as u32 - 1
                });
                members[n as usize].push(k as u32);
                fields.push((*offset, n));
            }
            of.push(fields);
        }
        Self { of, members }
    }

    pub(super) fn get(&self, class: u32, offset: u32) -> Option<u32> {
        let fields = self.of.get(class as usize)?;
        fields.iter().find(|f| f.0 == offset).map(|f| f.1)
    }
}

/// The names of the fields, accessors and methods of `class`.
pub(super) fn member_names(class: &ClassLayout) -> HashSet<&str> {
    let fields = class.field_names.iter();
    (fields.map(|n| n.method_of().unwrap_or(n)))
        .chain(class.methods.iter().map(|(n, _)| n.as_str()))
        .flat_map(|n| [Some(n), n.split_once('#').map(|(_, n)| n)])
        .flatten()
        .collect()
}

/// The properties every object has.
pub(super) const OBJECT_MEMBERS: [&str; 7] = [
    "constructor",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
];

/// The properties functions have.
pub(super) const FUNCTION_MEMBERS: [&str; 8] = [
    "apply",
    "arguments",
    "bind",
    "call",
    "caller",
    "length",
    "name",
    "prototype",
];

/// The accessor of class `k` that reads property `name`.
pub(super) fn named_getter(prog: &Program, k: u32, name: &str) -> Option<u32> {
    let class = &prog.classes[k as usize];
    let get = |m: &&(String, u32)| m.0.getter_of() == Some(name);
    let (_, slot) = class.methods.iter().find(get)?;
    if class.field_names.iter().any(|n| n == name) {
        return None;
    }
    class.vtable.get(*slot as usize).map(|f| f.0)
}

/// Field `name` of class `k`, by offset and representation.
pub(super) fn named_field(prog: &Program, k: u32, name: &str) -> Option<(u32, ElemKind)> {
    let class = &prog.classes[k as usize];
    let i = class.field_names.iter().position(|n| n == name)?;
    class.fields.get(i).copied()
}
