//! Functions the checker builds itself: adapters of functions, entries of
//! vtables and itables, conversions.

use tsl_diagnostics::Span;
use tsl_hir::{self as hir, ExprKind, FuncId, LocalId, Place, Ty};

use crate::{hir_build::mk, CheckState, Checker, FuncInfo, FuncSource};

/// A function already checked, with no source of its own.
pub(crate) struct SynthFunc {
    pub name: String,
    pub params: Vec<Ty>,
    pub ret: Option<Ty>,
    pub hir: Option<hir::Function>,
    pub this_class: Option<usize>,
    pub class_scope: Option<usize>,
}

/// What a function being built gets before its arguments.
enum Receiver {
    None,
    /// The closure itself, as every function called as a value.
    Closure,
    /// `this`, of a class.
    This(usize),
}

/// The parameters of a function being built.
pub(crate) struct Params {
    receiver: Receiver,
    locals: Vec<hir::Local>,
    span: Span,
}

impl Params {
    /// Those of a function called directly.
    pub fn function(params: &[Ty], span: Span) -> Params {
        Params::new(Receiver::None, None, params, span)
    }

    /// Those of a method of a built-in type, a function called directly
    /// whose first argument is `this`. (By its name `this` is known not to
    /// be `null`.)
    pub fn proto_method(this: Ty, params: &[Ty]) -> Params {
        let this = Some(("this", this));
        Params::new(Receiver::None, this, params, Span::default())
    }

    /// Those of a function of type `fty` called as a value.
    pub fn closure(fty: Ty, span: Span) -> Params {
        let (params, _) = fty.signature().expect("a function type");
        let closure = ("<closure>", fty);
        Params::new(Receiver::Closure, Some(closure), &params, span)
    }

    /// Those of a method of `class`, whose objects are of type `this`.
    pub fn method(class: usize, this: Ty, params: &[Ty]) -> Params {
        let receiver = Receiver::This(class);
        Params::new(receiver, Some(("this", this)), params, Span::default())
    }

    fn new(receiver: Receiver, first: Option<(&str, Ty)>, params: &[Ty], span: Span) -> Params {
        let args = (params.iter().enumerate()).map(|(i, &ty)| (format!("<arg{i}>"), ty));
        let locals = (first.map(|(name, ty)| (name.to_string(), ty)).into_iter())
            .chain(args)
            .map(|(name, ty)| hir::Local {
                name,
                ty,
                boxed: false,
            })
            .collect();
        Params {
            receiver,
            locals,
            span,
        }
    }

    /// The same, of a function written at `span`.
    pub fn at(self, span: Span) -> Params {
        Params { span, ..self }
    }

    /// The function `name` with these parameters. `captures`: what a
    /// closure captures.
    pub fn into_function(
        self,
        name: String,
        ret: Ty,
        body: Vec<hir::Stmt>,
        captures: &[Ty],
    ) -> hir::Function {
        let captures = captures.iter().map(|&ty| hir::Capture { ty, boxed: false });
        hir::Function {
            name,
            params: (0..self.locals.len() as u32).map(LocalId).collect(),
            ret,
            body,
            span: self.span,
            captures: matches!(self.receiver, Receiver::Closure).then(|| captures.collect()),
            locals: self.locals,
        }
    }

    fn first_arg(&self) -> usize {
        !matches!(self.receiver, Receiver::None) as usize
    }

    fn load(&self, local: usize) -> hir::Expr {
        let place = Place::Local(LocalId(local as u32));
        mk(ExprKind::Load(place), self.locals[local].ty, self.span)
    }

    /// `this` of a method.
    pub fn this(&self) -> hir::Expr {
        debug_assert!(matches!(self.receiver, Receiver::This(_)));
        self.load(0)
    }

    /// Argument `i`.
    pub fn arg(&self, i: usize) -> hir::Expr {
        self.load(self.first_arg() + i)
    }

    /// Argument `i` as a value of type `ty`, which has the same
    /// representation.
    pub fn arg_as(&self, i: usize, ty: Ty) -> hir::Expr {
        let mut arg = self.arg(i);
        arg.ty = ty;
        arg
    }

    /// The leading arguments, as values of types `tys`, which have the same
    /// representations.
    pub fn args_as(&self, tys: &[Ty]) -> Vec<hir::Expr> {
        (tys.iter().enumerate())
            .map(|(i, &ty)| self.arg_as(i, ty))
            .collect()
    }

    /// Every argument.
    pub fn args(&self) -> Vec<hir::Expr> {
        (self.first_arg()..self.locals.len())
            .map(|i| self.load(i))
            .collect()
    }

    /// The value a closure captures.
    pub fn captured(&self, ty: Ty) -> hir::Expr {
        mk(ExprKind::Load(Place::Capture(0)), ty, self.span)
    }

    /// A call of the function, of type `fty`, a closure captures.
    pub fn call_captured(&self, fty: Ty, args: Vec<hir::Expr>) -> hir::Expr {
        let (_, ret) = fty.signature().expect("a function type");
        let callee = Box::new(self.captured(fty));
        mk(ExprKind::CallClosure { callee, args }, ret, self.span)
    }
}

/// The body of a function that returns the value of `call`, a function
/// returning `ret`.
pub(crate) fn return_call(call: hir::Expr, ret: Ty) -> Vec<hir::Stmt> {
    if ret == Ty::Void {
        vec![hir::Stmt::Expr(call), hir::Stmt::Return(None)]
    } else {
        vec![hir::Stmt::Return(Some(call))]
    }
}

/// [`return_call`] with a call whose result, of another type, is one of
/// type `ret` with the same representation.
pub(crate) fn return_call_as(mut call: hir::Expr, ret: Ty) -> Vec<hir::Stmt> {
    if ret != Ty::Void {
        call.ty = ret;
    }
    return_call(call, ret)
}

impl Checker<'_> {
    /// Adds a function the checker built.
    pub(crate) fn push_synth_func(&mut self, f: SynthFunc) -> FuncId {
        let id = FuncId(self.funcs.len() as u32);
        self.funcs.push(FuncInfo {
            name: f.name,
            source: FuncSource::Abstract,
            params: f.params,
            ret: f.ret,
            state: CheckState::Done,
            hir: f.hir,
            exported: false,
            this_class: f.this_class,
            class_scope: f.class_scope,
            type_params: Vec::new(),
            type_args: Vec::new(),
        });
        id
    }

    /// Adds the function `name` with parameters `params`, returning `ret`
    /// (see [`Params::into_function`]).
    pub(crate) fn build_func(
        &mut self,
        name: String,
        params: Params,
        ret: Ty,
        body: Vec<hir::Stmt>,
        captures: &[Ty],
    ) -> FuncId {
        let args = &params.locals[params.first_arg()..];
        let class = match params.receiver {
            Receiver::This(class) => Some(class),
            Receiver::None | Receiver::Closure => None,
        };
        self.push_synth_func(SynthFunc {
            name: name.clone(),
            params: args.iter().map(|l| l.ty).collect(),
            ret: Some(ret),
            hir: Some(params.into_function(name, ret, body, captures)),
            this_class: class,
            class_scope: class,
        })
    }

    /// A closure capturing `captured`: the function `name` with parameters
    /// `params` ([`Params::closure`]).
    pub(crate) fn build_closure(
        &mut self,
        name: &str,
        params: Params,
        captured: hir::Expr,
        body: Vec<hir::Stmt>,
    ) -> hir::Expr {
        let fty = params.locals[0].ty;
        let (_, ret) = fty.signature().expect("a function type");
        let span = params.span;
        let func = self.build_func(name.to_string(), params, ret, body, &[captured.ty]);
        let captures = vec![captured];
        mk(ExprKind::Closure { func, captures }, fty, span)
    }

    /// Whether a function with parameters of types `have` takes the
    /// arguments of a call made for ones of types `want`, as they are (of
    /// the leading ones, when their numbers differ).
    pub(crate) fn params_accept(&mut self, have: &[Ty], want: &[Ty]) -> bool {
        (want.iter().zip(have)).all(|(&w, &h)| w == h || self.same_repr_subtype(w, h))
    }
}
