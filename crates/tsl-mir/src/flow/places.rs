//! The places values are stored in, and what becomes of them in the hands of
//! code that is not followed.

use tsl_diagnostics::names::MemberName;

use super::{
    types::{array_elements, element},
    Cell, Flow, Origin, Place, Set, Sets, Source,
};
use crate::{CastTarget, ClassKind, DynParam, ElemKind, TypeTest, ABSENT_FIELD, NO_CLASS};

impl<'p> Flow<'p> {
    fn cell(&mut self, c: Cell) -> u32 {
        if let Some(&i) = self.cells.get(&c) {
            return i;
        }
        let i = self.places.len() as u32;
        self.cells.insert(c, i);
        // (Places in something lost.)
        let owner = match c {
            Cell::Field(class, _) | Cell::Absent(class, _) => {
                self.fields[class as usize].push((c, i));
                Some(Origin::Class(class))
            }
            Cell::Elem(ty) => Some(Origin::Array(ty)),
            Cell::Boxed(b) => Some(Origin::Box(b)),
            Cell::Param(..)
            | Cell::Ret(_)
            | Cell::Global(_)
            | Cell::Capture(..)
            | Cell::Lost(..) => None,
        };
        let set = match owner {
            Some(_) => self.unseen(c),
            None => Sets::EMPTY,
        };
        self.places.push(Place {
            set,
            readers: Vec::new(),
        });
        i
    }

    /// What `c` holds, for function `f`, which is gone through again when
    /// it changes.
    pub(super) fn read(&mut self, c: Cell, f: u32) -> Set {
        let i = self.cell(c);
        let p = &mut self.places[i as usize];
        if p.readers.last() != Some(&f) && !p.readers.contains(&f) {
            p.readers.push(f);
        }
        p.set
    }

    /// The index of property name `name`.
    pub(super) fn name(&mut self, name: &str) -> u32 {
        if let Some(&i) = self.names.get(name) {
            return i;
        }
        let i = self.names.len() as u32;
        self.names.insert(name.to_string(), i);
        i
    }

    /// What code that is not followed may have written to `c`, a field or
    /// an absent property.
    fn unseen(&mut self, c: Cell) -> Set {
        let (class, off) = match c {
            Cell::Field(class, off) => (class, off),
            Cell::Absent(class, name) => {
                return if self.may_have(class, Some(name)) {
                    self.sets.any(Source::Named)
                } else {
                    Sets::EMPTY
                };
            }
            Cell::Elem(t) if self.handed[t as usize] => return self.sets.any(Source::Shared),
            Cell::Elem(t) if self.lost.contains(&Origin::Array(t)) => {
                return self.strayed(t);
            }
            Cell::Boxed(b) if self.lost.contains(&Origin::Box(b)) => {
                return self.sets.any(Source::Shared);
            }
            _ => return Sets::EMPTY,
        };
        let k = class as usize;
        let lost = self.lost.contains(&Origin::Class(class));
        if self.made[k] {
            return self.sets.any(Source::Runtime);
        }
        let layout = &self.prog.classes[k];
        let Some(i) = layout.fields.iter().position(|f| f.0 == off) else {
            return self.sets.any(Source::Runtime);
        };
        let named = || {
            let name = self.names.get(&layout.field_names[i]);
            name.is_some_and(|n| self.named.contains(n))
        };
        if self.rewritten[k] || lost && (self.rewrites_lost || named()) {
            let by_name = layout.field_casts.get(i) != Some(&DynParam::Unsupported)
                && !layout.field_names[i].is_compiler_field();
            if by_name {
                if let Some(cast) = layout.field_casts.get(i) {
                    self.run_cast(cast);
                }
                return self.sets.any(Source::Named);
            }
        }
        if lost {
            let field = self.families.get(class, off).expect("a field");
            if layout.assigned[i] || self.ctor_strays.contains(&field) {
                let mut all = Sets::EMPTY;
                for (site, v) in self.strays.get(&field).cloned().unwrap_or_default() {
                    if self.same_field(site, class, off) {
                        all = self.join(all, v);
                    }
                }
                return all;
            }
        }
        Sets::EMPTY
    }

    /// Whether objects of `class` may have got property `name` (`None`: one
    /// not seen yet) though it does not declare it.
    pub(super) fn may_have(&self, class: u32, name: Option<u32>) -> bool {
        let k = class as usize;
        let lost = || self.lost.contains(&Origin::Class(class));
        self.made[k]
            || self.extended[k]
            || (self.extends_lost || name.is_some_and(|n| self.named.contains(&n))) && lost()
    }

    /// Field `off` of lost class `k` got `s`.
    fn write_lost(&mut self, k: u32, off: u32, s: Set) {
        let Some(field) = self.families.get(k, off) else {
            return;
        };
        for n in 0..self.lost_reads.get(&field).map_or(0, Vec::len) {
            let class = self.lost_reads[&field][n];
            if self.same_field(class, k, off) {
                let i = self.cell(Cell::Lost(class, off));
                self.write_place(i, s);
            }
        }
    }

    /// Writes to the fields of `class` seen so far what is not followed.
    fn write_unseen(&mut self, class: u32) {
        for (c, i) in self.fields[class as usize].clone() {
            self.write_unseen_place(class, c, i);
        }
    }

    /// The same for place `c` (`i`) of an object of `class`.
    fn write_unseen_place(&mut self, class: u32, c: Cell, i: u32) {
        let s = self.unseen(c);
        self.write_place(i, s);
        if self.lost.contains(&Origin::Class(class)) {
            let s = self.places[i as usize].set;
            self.lose(s);
            if let Cell::Field(k, off) = c {
                self.write_lost(k, off, s);
            }
        }
    }

    /// Properties are written by name to the objects of `s`.
    pub(super) fn rewrite(&mut self, s: Set) {
        if self.sets.unknown(s) && !std::mem::replace(&mut self.rewrites_lost, true) {
            self.extends_lost = true;
            self.write_unseen_of_lost();
        }
        for &o in self.sets.get(s).iter() {
            if let Origin::Func(f) = o {
                self.extended_funcs.insert(f);
            }
            if let Origin::Class(k) = o {
                if !std::mem::replace(&mut self.rewritten[k as usize], true) {
                    self.extended[k as usize] = true;
                    self.write_unseen(k);
                }
            }
        }
    }

    /// Properties are added to the objects of `s`.
    pub(super) fn extend(&mut self, s: Set) {
        if self.sets.unknown(s) && !std::mem::replace(&mut self.extends_lost, true) {
            self.write_unseen_of_lost();
        }
        for &o in self.sets.get(s).iter() {
            if let Origin::Func(f) = o {
                self.extended_funcs.insert(f);
            }
            if let Origin::Class(k) = o {
                if !std::mem::replace(&mut self.extended[k as usize], true) {
                    self.write_unseen(k);
                }
            }
        }
    }

    fn write_unseen_of_lost(&mut self) {
        for k in 0..self.prog.classes.len() as u32 {
            if self.lost.contains(&Origin::Class(k)) {
                self.write_unseen(k);
            }
        }
    }

    /// Property `name` of an unknown object is written.
    pub(super) fn write_named(&mut self, name: &str) {
        let name = self.name(name);
        if self.named.insert(name) {
            self.write_unseen_of_lost();
        }
    }

    /// `v` is written to the field that a class has at an offset, of an
    /// unknown object (`ctor`: in a constructor).
    pub(super) fn stray(&mut self, (class, off): (u32, u32), v: Set, ctor: bool) {
        let Some(field) = self.families.get(class, off) else {
            return;
        };
        let all = ctor && self.ctor_strays.insert(field);
        let of = self.strays.entry(field).or_default();
        let at = of.iter().position(|s| s.0 == class).unwrap_or(of.len());
        if at == of.len() {
            of.push((class, Sets::EMPTY));
        }
        let old = of[at].1;
        let new = self.join(old, v);
        if new != old || all {
            self.strays.get_mut(&field).expect("made above")[at].1 = new;
            for n in 0..self.families.members[field as usize].len() {
                let k = self.families.members[field as usize][n];
                let c = Cell::Field(k, off);
                if self.lost.contains(&Origin::Class(k)) {
                    if let Some(&i) = self.cells.get(&c) {
                        self.write_unseen_place(k, c, i);
                    }
                }
            }
        }
    }

    /// `v` is written to field `member` of interface `iface` of an unknown
    /// object.
    pub(super) fn iface_stray(&mut self, iface: u32, member: u32, v: Set) {
        if !self.iface_strays.insert((iface, member, v)) {
            return;
        }
        let prog = self.prog;
        // (Objects without the field, or the itable: by its name.)
        if let Some(f) = prog.ifaces[iface as usize].fields.get(member as usize) {
            self.write_named(&f.name);
        }
        for t in prog.itables.iter().filter(|t| t.iface == iface) {
            if (t.class as usize) < prog.classes.len() {
                match t.fields.get(member as usize) {
                    Some(&(off, _)) if off != ABSENT_FIELD => {
                        self.write(Cell::Field(t.class, off), v);
                    }
                    _ => {}
                }
            }
        }
    }

    pub(super) fn write(&mut self, c: Cell, s: Set) {
        let i = self.cell(c);
        self.write_place(i, s);
        // (Code reads it from what is lost.)
        let owner = match c {
            Cell::Field(k, _) => Origin::Class(k),
            Cell::Elem(t) => Origin::Array(t),
            Cell::Boxed(b) => Origin::Box(b),
            _ => return self.write_result(c, s),
        };
        if self.lost.contains(&owner) {
            self.lose(s);
            if let Cell::Field(k, off) = c {
                self.write_lost(k, off, s);
            }
        }
        if let Cell::Elem(t) = c {
            if self.handed[t as usize] {
                self.hand(s);
            }
        }
    }

    /// `c` got `s`: lost when it is the result of a lost function.
    fn write_result(&mut self, c: Cell, s: Set) {
        if let Cell::Ret(f) = c {
            if self.ret_lost[f as usize] {
                self.lose(s);
            }
            if self.handed_funcs.contains(&f) {
                self.hand(s);
            }
        }
    }

    fn write_place(&mut self, i: u32, s: Set) {
        let old = self.places[i as usize].set;
        let new = self.join(old, s);
        if new == old {
            return;
        }
        let p = &mut self.places[i as usize];
        p.set = new;
        for k in 0..p.readers.len() {
            let f = self.places[i as usize].readers[k];
            if !std::mem::replace(&mut self.queued[f as usize], true) {
                self.work.push_back(f);
            }
        }
    }

    /// The union; what is in one too large is lost.
    pub(super) fn join(&mut self, a: Set, b: Set) -> Set {
        let s = self.sets.join(a, b);
        if s == Sets::FULL {
            self.lose(a);
            self.lose(b);
        }
        s
    }

    pub(super) fn lose(&mut self, s: Set) {
        if !matches!(s, Sets::EMPTY | Sets::FULL) && self.lost_sets.insert(s) {
            self.losing.push(s);
        }
    }

    /// Function `f` is called by code that is not followed, with any
    /// arguments (the first: `this`, when given).
    pub(super) fn open_function(&mut self, f: u32, this: Option<Set>) {
        self.reach(f);
        for i in 0..self.prog.funcs[f as usize].params.len() as u32 {
            let s = match this {
                Some(this) if i == 0 => this,
                _ => self.sets.any(Source::Caller),
            };
            self.write(Cell::Param(f, i), s);
        }
        if !std::mem::replace(&mut self.ret_lost[f as usize], true) {
            // (Called through `any`.)
            for p in &self.prog.funcs[f as usize].dyn_sig.params {
                self.run_cast(p);
            }
            let ret = self.cell(Cell::Ret(f));
            self.lose(self.places[ret as usize].set);
        }
    }

    /// Function `f` is called.
    pub(super) fn reach(&mut self, f: u32) {
        let live = &mut self.live[f as usize];
        if live.is_none() {
            let mut blocks = vec![false; self.prog.funcs[f as usize].blocks.len()];
            blocks[0] = true;
            *live = Some(blocks);
            if !std::mem::replace(&mut self.queued[f as usize], true) {
                self.work.push_back(f);
            }
        }
    }

    /// What lost array or box holds `c` is lost, and code that is not
    /// followed writes to it.
    fn lose_held(&mut self, c: Cell) {
        let i = self.cell(c);
        self.lose(self.places[i as usize].set);
        let s = self.unseen(c);
        self.write_place(i, s);
        self.lose(s);
    }

    /// The host gets `s`: besides what it can do with lost values, it may
    /// write to arrays (native extensions), those in them and those that
    /// functions it calls return.
    pub(super) fn hand(&mut self, s: Set) {
        self.lose(s);
        for &o in self.sets.get(s).iter() {
            match o {
                Origin::Array(t) => {
                    if !std::mem::replace(&mut self.handed[t as usize], true) {
                        self.lose_held(Cell::Elem(t));
                        let i = self.cell(Cell::Elem(t));
                        self.hand(self.places[i as usize].set);
                    }
                }
                Origin::Func(f) if self.handed_funcs.insert(f) => {
                    let i = self.cell(Cell::Ret(f));
                    self.hand(self.places[i as usize].set);
                }
                _ => {}
            }
        }
    }

    /// `v` is written to an element of an unknown array, at a site of array
    /// type `site`.
    pub(super) fn stray_elem(&mut self, site: u32, v: Set) {
        let old = self.elem_strays.get(&site).copied().unwrap_or(Sets::EMPTY);
        let new = self.join(old, v);
        if new != old {
            self.elem_strays.insert(site, new);
            self.write_strayed();
        }
    }

    fn write_strayed(&mut self) {
        for t in 0..self.prog.array_types.len() as u32 {
            if self.lost.contains(&Origin::Array(t)) {
                self.lose_held(Cell::Elem(t));
            }
        }
    }

    /// What [`Self::stray_elem`] may have put in arrays of type `t`.
    fn strayed(&mut self, t: u32) -> Set {
        let mut all = Sets::EMPTY;
        let mut sites: Vec<(u32, Set)> = self.elem_strays.iter().map(|(&s, &v)| (s, v)).collect();
        sites.sort_unstable();
        for (site, v) in sites {
            if site == t || self.seen_as(t, site) {
                let v = self.held(v, self.elem_type(t));
                all = self.join(all, v);
            }
        }
        all
    }

    /// Whether an array of type `t` may be at a site of type `site`:
    /// `Dog[]` is an `Animal[]`, and a cast (of `any`) leaves an array as it
    /// is when its elements pass.
    fn seen_as(&self, t: u32, site: u32) -> bool {
        // (A tuple's elements have types of their own.)
        let tuple = !self.prog.array_types[t as usize].index_checks.is_empty();
        if tuple || self.cast_arrays[site as usize] {
            return true;
        }
        let (Some(site), Some(t)) = (self.elem_type(site), self.elem_type(t)) else {
            return true;
        };
        match (element(site), element(t)) {
            (CastTarget::Class(of), CastTarget::Class(c)) => {
                self.types.passes(Origin::Class(*c), TypeTest::Class(*of)) != Some(false)
            }
            (CastTarget::Class(_), _) => false,
            (CastTarget::Func { .. }, t) => matches!(t, CastTarget::Func { .. }),
            (CastTarget::Str | CastTarget::StrIn(_), t) => {
                matches!(t, CastTarget::Str | CastTarget::StrIn(_))
            }
            (CastTarget::Array(_), t) => matches!(t, CastTarget::Array(_)),
            _ => true,
        }
    }

    /// Unknown values go through the cast that `to` says.
    pub(super) fn run_cast(&mut self, to: &DynParam) {
        if let DynParam::Cast(c) = to {
            if self.casts_run.insert(*c) {
                let mut elems = Vec::new();
                if let Some(t) = self.prog.casts.get(*c as usize) {
                    array_elements(self.prog, t, &mut elems);
                }
                for e in elems {
                    let arrays = self.arrays_of.get(&format!("{:?}", element(e)));
                    for &t in arrays.into_iter().flatten() {
                        self.reseen |= !std::mem::replace(&mut self.cast_arrays[t as usize], true);
                    }
                }
            }
        }
    }

    /// The type of the elements of arrays of type `t`, when it says what
    /// they are.
    pub(super) fn elem_type(&self, t: u32) -> Option<&'p CastTarget> {
        let check = self.prog.array_types[t as usize].check?;
        self.prog.casts.get(check as usize)
    }

    /// The origins of `s` that a place of type `ty` may hold: others only
    /// come from values of another type in the same variables.
    pub(super) fn held(&mut self, s: Set, ty: Option<&CastTarget>) -> Set {
        let Some(ty) = ty else { return s };
        let all = self.sets.get(s);
        let left: Vec<Origin> = (all.iter().copied())
            .filter(|&o| self.types.held(o, ty))
            .collect();
        if s == Sets::FULL || left.len() == all.len() {
            s
        } else {
            self.sets.make(left)
        }
    }

    /// Follows what was lost to all that is reached from it.
    pub(super) fn settle_lost(&mut self) {
        while !self.losing.is_empty() || self.reseen {
            if std::mem::take(&mut self.reseen) {
                self.write_strayed();
            }
            let Some(s) = self.losing.pop() else { continue };
            for &o in self.sets.get(s).iter() {
                if !self.lost.insert(o) {
                    continue;
                }
                let this = self.sets.one(o);
                match o {
                    Origin::Any(_) | Origin::Str | Origin::Num | Origin::Int | Origin::Bool => {}
                    Origin::Class(c) => {
                        // (Those already read of unknown objects.)
                        for n in 0..self.families.of[c as usize].len() {
                            let (off, field) = self.families.of[c as usize][n];
                            if self.lost_reads.contains_key(&field) {
                                self.cell(Cell::Field(c, off));
                            }
                        }
                        self.write_unseen(c);
                        let prog = self.prog;
                        let tables = self.of_class[c as usize].clone();
                        let methods = (prog.classes[c as usize].vtable.iter())
                            .chain(tables.iter().flat_map(|&t| &prog.itables[t].methods));
                        for f in methods {
                            self.open_function(f.0, Some(this));
                        }
                    }
                    Origin::Func(f) => self.open_function(f, Some(this)),
                    Origin::Array(t) => self.lose_held(Cell::Elem(t)),
                    Origin::Box(b) => self.lose_held(Cell::Boxed(b)),
                }
            }
        }
    }

    /// Whether an object the program's types take for a `class` may be a `k`,
    /// and `offset` that of a field: `k` is `class` or a subclass (instances
    /// of a generic class do not stand for each other).
    pub(super) fn same_field(&self, class: u32, k: u32, offset: u32) -> bool {
        let there = self.families.get(k, offset);
        if there.is_none() || class == NO_CLASS {
            return there.is_some();
        }
        let literal = |k: u32| self.prog.classes[k as usize].kind == ClassKind::ObjectLiteral;
        self.types.instances[class as usize].binary_search(&k).is_ok()
            // (Object types are told apart by their fields.)
            || literal(class) && literal(k) && there == self.families.get(class, offset)
    }

    /// What reading field `off` of an unknown object that is a `class` gives,
    /// for function `f`.
    pub(super) fn read_lost(&mut self, class: u32, off: u32, f: u32) -> Set {
        let Some(field) = self.families.get(class, off) else {
            return self.sets.any(Source::Runtime);
        };
        let c = Cell::Lost(class, off);
        if !self.cells.contains_key(&c) {
            let i = self.cell(c);
            self.lost_reads.entry(field).or_default().push(class);
            for n in 0..self.families.members[field as usize].len() {
                let k = self.families.members[field as usize][n];
                if self.lost.contains(&Origin::Class(k)) && self.same_field(class, k, off) {
                    let at = self.cell(Cell::Field(k, off));
                    let s = self.places[at as usize].set;
                    self.write_place(i, s);
                }
            }
        }
        self.read(c, f)
    }

    /// The type of the field of class `k` ([`NO_CLASS`]: not known) at
    /// `offset`, when it says what it holds.
    pub(super) fn field_type(&self, k: u32, offset: u32) -> Option<&'p CastTarget> {
        let class = self.prog.classes.get(k as usize)?;
        let i = class.fields.iter().position(|f| f.0 == offset)?;
        match class.field_casts.get(i)? {
            DynParam::Cast(c) => self.prog.casts.get(*c as usize),
            DynParam::Any | DynParam::Unsupported => None,
        }
    }

    /// Where objects of origin `o` have field `member` of interface
    /// `iface`: their class, the offset and the representation.
    pub(super) fn member(
        &self,
        o: Origin,
        iface: u32,
        member: u32,
    ) -> Option<(u32, u32, ElemKind)> {
        let Origin::Class(k) = o else { return None };
        let t = *self.itables.get(&(k, iface))?;
        let &(off, elem) = self.prog.itables[t].fields.get(member as usize)?;
        Some((k, off, elem))
    }

    /// Whether members of interface `iface` may be read by their names in
    /// values of `s`.
    pub(super) fn by_name(&self, s: Set, iface: u32) -> bool {
        self.sets.get(s).iter().any(|&o| match o {
            Origin::Class(k) => !self.itables.contains_key(&(k, iface)),
            _ => true,
        })
    }
}
