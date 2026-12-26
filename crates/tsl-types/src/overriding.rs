//! Calls of methods that subclasses override.
//!
//! A class's vtable has a slot per method, and an override takes the slot
//! of what it overrides, when both take and return values the same way.
//! When they do not (`m(): number` overriding `m(): number | null`, an
//! optional parameter more), the override gets a slot of its own, for calls
//! made with its signature, and the old slot an [`MethodAdapter`]
//! converting calls made with the overridden one.
//!
//! Some slots are only added when a call needs them ([`LateSlot`]): those
//! of the instances of generic methods, and those of calls that leave out
//! arguments the method has default values for, which each class computes
//! itself.
//!
//! Every call goes through the vtable here: only when the whole program is
//! checked are all the subclasses known, and the calls that run one
//! function made direct (`Lowerer::devirtualize` in `tsl-mir`).

use tsl_diagnostics::{codes, Diagnostic, Span};
use tsl_hir::{self as hir, ExprKind, FuncId, Ty};

use crate::{
    defaults::Given,
    hir_build::mk,
    prelude::PreludeClass,
    synth::{return_call, Params, SynthFunc},
    CheckState, Checker,
};

/// Which method of a class: by name, and by type arguments when generic.
#[derive(Clone, PartialEq)]
struct MethodKey {
    name: String,
    type_args: Option<Vec<Ty>>,
}

/// A vtable slot added for a call, of the class declaring the method first
/// with the signature the call uses, and the same in all its subclasses.
#[derive(Clone)]
pub(crate) struct LateSlot {
    method: MethodKey,
    /// The arguments its calls pass, when not all of them.
    given: Option<Given>,
    slot: u32,
}

/// The method a call names, as the receiver's class has it.
#[derive(Clone, Copy)]
pub(crate) struct MethodRef<'a> {
    pub name: &'a str,
    /// Of a generic method.
    pub type_args: Option<&'a [Ty]>,
    pub slot: u32,
    pub func: FuncId,
}

/// Function `id`, taking calls of `func` of class `class` made with the
/// signature of `base`, which it overrides. Its body is built after
/// checking, when the inferred return types are known.
pub(crate) struct MethodAdapter {
    id: FuncId,
    class: usize,
    method: MethodKey,
    base: FuncId,
    func: FuncId,
    /// The arguments the calls pass, when not all of them.
    given: Option<Given>,
    /// The slot of `func`, which subclasses may override in turn. `None`
    /// for an adapter in a late slot: they have their own.
    slot: Option<u32>,
}

/// A function's parameters: how many before the rest parameter, and
/// whether it has one.
struct Shape {
    fixed: usize,
    rest: bool,
}

fn may_be_undefined(t: Ty) -> bool {
    t.has_member(Ty::Undefined) || t.is_dynamic()
}

fn accepts_undefined(t: Ty) -> bool {
    t.is_nullable() || t.is_dynamic()
}

impl Checker<'_> {
    fn shape(&self, f: FuncId) -> Shape {
        let params = self.funcs[f.0 as usize].params.len();
        let decls = self.param_decls(f);
        let rest = decls.len() == params && decls.last().is_some_and(|p| p.rest);
        let fixed = params - rest as usize;
        Shape { fixed, rest }
    }

    /// Whether method `func` overriding `base` takes or returns values
    /// another way, so calls made with `base`'s signature need converting:
    /// other parameter types or another number of parameters, or a return
    /// type that is not the same or a subclass. (One not inferred yet may
    /// turn out so.)
    fn override_changes_abi(&self, base: FuncId, func: FuncId) -> bool {
        if base == func {
            return false;
        }
        let b = &self.funcs[base.0 as usize];
        let f = &self.funcs[func.0 as usize];
        if b.params != f.params || self.shape(base).rest != self.shape(func).rest {
            return true;
        }
        match (b.ret, f.ret) {
            (Some(br), Some(fr)) if br == fr => false,
            (Some(br), Some(fr)) => match (self.class_index(br), self.class_index(fr)) {
                (Some(bc), Some(fc)) => !self.is_subclass(fc, bc),
                _ => true,
            },
            // (An abstract method without a return type has none.)
            (None, _) if b.state == CheckState::Done => false,
            _ => true,
        }
    }

    /// Puts method `func` of class `class`, which overrides `base`, in
    /// `vtable`. Returns its slot.
    pub(crate) fn override_method(
        &mut self,
        class: usize,
        vtable: &mut Vec<FuncId>,
        base: MethodRef,
        func: FuncId,
    ) -> u32 {
        if !self.override_changes_abi(base.func, func) {
            vtable[base.slot as usize] = func;
            return base.slot;
        }
        let own = vtable.len() as u32;
        vtable.push(func);
        let method = MethodKey {
            name: base.name.to_string(),
            type_args: None,
        };
        vtable[base.slot as usize] =
            self.declare_adapter(class, method, base.func, func, None, Some(own));
        own
    }

    fn declare_adapter(
        &mut self,
        class: usize,
        method: MethodKey,
        base: FuncId,
        func: FuncId,
        given: Option<Given>,
        slot: Option<u32>,
    ) -> FuncId {
        let name = format!("{}#override", self.funcs[func.0 as usize].name);
        let params = self.given_params(base, given);
        let id = self.push_synth_func(SynthFunc {
            name,
            params,
            ret: self.funcs[base.0 as usize].ret,
            hir: None,
            this_class: Some(class),
            class_scope: Some(class),
        });
        self.method_adapters.push(MethodAdapter {
            id,
            class,
            method,
            base,
            func,
            given,
            slot,
        });
        id
    }

    /// The function of class `class` for calls of its method `func` passing
    /// `given` with the signature of `base`: `func` itself, a filler of it,
    /// or an adapter.
    fn method_entry(
        &mut self,
        class: usize,
        method: &MethodKey,
        base: FuncId,
        func: FuncId,
        given: Option<Given>,
    ) -> FuncId {
        if self.override_changes_abi(base, func) {
            return self.declare_adapter(class, method.clone(), base, func, given, None);
        }
        let Some(given) = given else {
            return func;
        };
        let from = self.defaults_for(class, method, func, given);
        self.filler(func, given, from.unwrap_or(base))
    }

    /// The method whose default values a call of `func` of class `class`
    /// passing `given` uses: its own, or, when it does not declare the ones
    /// needed, those of the nearest method it overrides that does.
    fn defaults_for(
        &mut self,
        class: usize,
        method: &MethodKey,
        func: FuncId,
        given: Given,
    ) -> Option<FuncId> {
        let fixed = self.shape(func).fixed;
        let params = self.funcs[func.0 as usize].params.clone();
        let needed: Vec<usize> = (0..fixed)
            .filter(|&i| !given.passes(i) && !accepts_undefined(params[i]))
            .collect();
        let mut from = Some((class, func));
        while let Some((class, f)) = from {
            let decls = self.param_decls(f);
            if (needed.iter()).all(|&i| decls.get(i).is_some_and(|p| p.default.is_some())) {
                return Some(f);
            }
            from = self.overridden(class, method);
        }
        None
    }

    /// Method `method` of the parent of class `class`.
    fn overridden(&mut self, class: usize, method: &MethodKey) -> Option<(usize, FuncId)> {
        let parent = self.classes[class].parent?;
        Some((parent, self.class_method(parent, method)?))
    }

    /// Method `method` of class `class`, own or inherited.
    fn class_method(&mut self, class: usize, method: &MethodKey) -> Option<FuncId> {
        let Some(args) = &method.type_args else {
            return Some(self.classes[class].method(&method.name)?.func);
        };
        let methods = &self.classes[class].generic_methods;
        let g = methods
            .iter()
            .find(|g| g.name == method.name && !g.is_static)?;
        let (owner, mi) = (g.owner, g.mi);
        let span = self.class_decl(owner).methods[mi].name.span;
        self.instantiate_method(owner, mi, args.clone(), span)
    }

    /// The vtable slot of the instance of generic method `name` with type
    /// arguments `args`, for receivers of class `class`.
    pub(crate) fn generic_slot(&mut self, class: usize, name: &str, args: &[Ty]) -> u32 {
        let method = MethodKey {
            name: name.to_string(),
            type_args: Some(args.to_vec()),
        };
        self.late_slot(class, method, None)
    }

    /// The slot for calls of `method` on class `class` passing `given`:
    /// allocated in the whole hierarchy below the class declaring the
    /// method first with that signature, after every slot used there, and
    /// filled in every class of it.
    fn late_slot(&mut self, class: usize, method: MethodKey, given: Option<Given>) -> u32 {
        let func = self.class_method(class, &method);
        let mut root = class;
        while let Some((parent, base)) = self.overridden(root, &method) {
            if func.is_some_and(|f| self.override_changes_abi(base, f)) {
                break;
            }
            root = parent;
        }
        let known =
            (self.classes[root].late_slots.iter()).find(|s| s.method == method && s.given == given);
        if let Some(s) = known {
            return s.slot;
        }
        let tree = self.subclasses(root);
        let used = tree.iter().map(|&d| self.classes[d].vtable.len()).max();
        let slot = LateSlot {
            method,
            given,
            slot: used.unwrap_or(0) as u32,
        };
        self.classes[root].late_slots.push(slot.clone());
        for d in tree {
            self.fill_late_slot(d, root, &slot);
        }
        slot.slot
    }

    /// Puts class `class`'s method in `slot`, one of its base `root` (or
    /// its own), padding the vtable with it up to there.
    fn fill_late_slot(&mut self, class: usize, root: usize, slot: &LateSlot) {
        let base = self.class_method(root, &slot.method);
        let func = self.class_method(class, &slot.method);
        let (Some(base), Some(func)) = (base, func) else {
            return;
        };
        let f = self.method_entry(class, &slot.method, base, func, slot.given);
        let vtable = &mut self.classes[class].vtable;
        while vtable.len() <= slot.slot as usize {
            vtable.push(f);
        }
        vtable[slot.slot as usize] = f;
    }

    /// Fills the late slots the bases of class `idx` already have.
    pub(crate) fn fill_inherited_slots(&mut self, idx: usize, parent: Option<usize>) {
        let mut base = parent;
        while let Some(p) = base {
            for slot in self.classes[p].late_slots.clone() {
                self.fill_late_slot(idx, p, &slot);
            }
            base = self.classes[p].parent;
        }
    }

    /// Builds the bodies of the adapters declared so far. Returns whether
    /// there were any.
    pub(crate) fn build_method_adapters(&mut self) -> bool {
        let adapters = std::mem::take(&mut self.method_adapters);
        for a in &adapters {
            self.build_adapter(a);
        }
        // Those that turn out to convert nothing leave their slot to the
        // method. (Later ones first: theirs is the slot of a method an
        // earlier one calls.)
        for a in adapters.iter().rev() {
            let Some(own) = a.slot else { continue };
            if self.override_changes_abi(a.base, a.func) {
                continue;
            }
            for c in &mut self.classes {
                let Some(&func) = c.vtable.get(own as usize) else {
                    continue;
                };
                for f in c.vtable.iter_mut().filter(|f| **f == a.id) {
                    *f = func;
                }
            }
        }
        !adapters.is_empty()
    }

    fn build_adapter(&mut self, a: &MethodAdapter) {
        let span = match &self.funcs[a.func.0 as usize].source {
            crate::FuncSource::Method { class, method } => {
                self.class_decl(*class).methods[*method].name.span
            }
            _ => Span::default(),
        };
        let types = self.funcs[a.id.0 as usize].params.clone();
        let this = self.classes[a.class].ty;
        let params = Params::method(a.class, this, &types).at(span);
        let ret = self.funcs[a.base.0 as usize].ret.unwrap_or(Ty::Error);
        let mark = self.diags.len();
        let call = self.adapted_call(a, &params, span);
        let body = match call {
            Some(call) if ret == Ty::Void => return_call(call, ret),
            Some(call) => return_call(self.convert_result(call, ret), ret),
            None => Vec::new(),
        };
        // (Without the warnings about conversions from `any`.)
        let fits = !body.is_empty() && !self.has_errors_since(mark);
        self.diags.truncate(mark);
        if !fits {
            self.incompatible_override(a, span);
        }
        let name = self.funcs[a.id.0 as usize].name.clone();
        let info = &mut self.funcs[a.id.0 as usize];
        info.ret = Some(ret);
        info.hir = Some(params.into_function(name, ret, body, &[]));
    }

    /// `call`, of an overriding method, as the type `ret` the overridden one
    /// returns. (Promises too, which convert nowhere else: an `async` method
    /// returns one of whatever its body does.)
    fn convert_result(&mut self, call: hir::Expr, ret: Ty) -> hir::Expr {
        let span = call.span;
        let (from, to) = match (self.promise_elem(call.ty), self.promise_elem(ret)) {
            (Some(from), Some(to)) if !from.is_dynamic() && !to.is_dynamic() => (from, to),
            _ => return self.coerce(call, ret),
        };
        let fty = Ty::func(vec![from], to);
        let params = Params::closure(fty, span);
        let value = if to == Ty::Undefined {
            mk(ExprKind::Const(hir::Const::Undefined), to, span)
        } else {
            self.coerce(params.arg(0), to)
        };
        let name = "<promised value>".to_string();
        let convert = ExprKind::Closure {
            func: self.build_func(name, params, to, return_call(value, to), &[]),
            captures: Vec::new(),
        };
        let args = vec![call, mk(convert, fty, span)];
        self.call_prelude_static_hir(PreludeClass::Promise, "converted", &[from, to], args, span)
    }

    fn incompatible_override(&mut self, a: &MethodAdapter, span: Span) {
        let message = format!(
            "method `{}` is not compatible with `{}`, which it overrides",
            self.funcs[a.func.0 as usize].name, self.funcs[a.base.0 as usize].name
        );
        // (Once, whatever the arguments the adapters are for.)
        if !self.diags.iter().any(|d| d.message == message) {
            let error = Diagnostic::error(codes::TYPE_MISMATCH, message);
            self.diags.push(error.with_span(span));
        }
    }

    /// The call of `a.func` with the arguments `params` of adapter `a`,
    /// converted: `undefined` for the optional parameters it adds, default
    /// values computed. `None` when they do not fit.
    fn adapted_call(
        &mut self,
        a: &MethodAdapter,
        params: &Params,
        span: Span,
    ) -> Option<hir::Expr> {
        let info = &self.funcs[a.func.0 as usize];
        let (types, ret) = (info.params.clone(), info.ret.unwrap_or(Ty::Error));
        let decls = self.param_decls(a.func);
        let (base, own) = (self.shape(a.base), self.shape(a.func));
        if base.rest && (own.fixed > base.fixed || own.rest && own.fixed < base.fixed) {
            return None;
        }
        let count = a.given.map_or(base.fixed, |g| g.count);
        let mut given = Given::first(count.min(own.fixed));
        let mut args = vec![params.this()];
        for (i, &ty) in types[..given.count].iter().enumerate() {
            let arg = params.arg(i);
            let has_default = decls.get(i).is_some_and(|p| p.default.is_some());
            let may_lack = a.given.is_some_and(|g| g.maybe(i)) && !accepts_undefined(ty);
            let ty = if may_lack || has_default && may_be_undefined(arg.ty) {
                given.set_maybe(i);
                Ty::union([ty, Ty::Undefined])
            } else {
                ty
            };
            args.push(self.coerce(arg, ty));
        }
        let omitted = given.count..own.fixed;
        let optional = omitted.clone().all(|i| {
            accepts_undefined(types[i]) && !decls.get(i).is_some_and(|p| p.default.is_some())
        });
        if optional {
            args.extend(types[omitted].iter().map(|&t| {
                let undefined = ExprKind::Const(hir::Const::Undefined);
                mk(undefined, t, span)
            }));
            given.count = own.fixed;
        }
        if own.rest {
            let array = types[own.fixed];
            args.push(if base.rest {
                self.coerce(params.arg(count), array)
            } else {
                let elem = array.elem()?;
                let items = (own.fixed..count).map(|i| self.coerce(params.arg(i), elem));
                mk(ExprKind::ArrayLit(items.collect()), array, span)
            });
        }
        let callee = if given == Given::first(own.fixed) {
            a.func
        } else {
            let from = self.defaults_for(a.class, &a.method, a.func, given)?;
            self.filler(a.func, given, from)
        };
        let kind = match a.slot {
            Some(slot) => {
                let method = MethodRef {
                    name: &a.method.name,
                    type_args: a.method.type_args.as_deref(),
                    slot,
                    func: a.func,
                };
                self.virtual_call(a.class, method, callee, args)
            }
            None => ExprKind::Call { func: callee, args },
        };
        Some(mk(kind, ret, span))
    }

    /// The call of `method` of class `class`, `callee` being what takes the
    /// arguments given: the method, or the filler that computes the ones
    /// left out. The receiver's class fills them in, with its own default
    /// values: through a slot of its own.
    pub(crate) fn virtual_call(
        &mut self,
        class: usize,
        method: MethodRef,
        callee: FuncId,
        args: Vec<hir::Expr>,
    ) -> ExprKind {
        let slot = match self.filler_given(callee) {
            None => method.slot,
            Some(given) => {
                let key = MethodKey {
                    name: method.name.to_string(),
                    type_args: method.type_args.map(<[Ty]>::to_vec),
                };
                self.late_slot(class, key, Some(given))
            }
        };
        ExprKind::CallVirtual { slot, args }
    }
}
