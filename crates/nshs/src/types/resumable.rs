//! The state machine of a generator or async function, built from its
//! checked HIR (C7b).
//!
//! The function is checked once, like any other, with `await` / `yield` as
//! HIR expressions ([`hir::ExprKind::Await`] / [`hir::ExprKind::Yield`])
//! that carry the code the checker built for them (`temp.onSettled(#self)`
//! and `temp.unwrap()`; `#g.value = temp`). [`lower`] then splits its body
//! into states and returns two functions:
//!
//! ```text
//! outer(params) {                       // the function itself
//!   let <variables used in several states> = 0;   // boxed
//!   #s = 0; #h = -1;
//!   <prologue>                           // async: #p = new Promise<T>()
//!   <epilogue with the step closure>     // gen: return new Generator<T>(step)
//! }                                      // async: #self = step; #self(); return #p
//! step(#g?) {                            // a closure over those variables
//!   [try {]                              // async: failures reject #p
//!   #dispatch: loop {
//!     [try {]                            // with split `try`s: errors go to #h
//!       if (#s == 0) { .. } else if (#s == 1) { .. } .. else return [false];
//!     [} catch (#e) { if (#h < 0) throw #e; #err = #e; #s = #h; }]
//!   }
//!   [} catch (#x) { #s = -1; #p.fail(#x); }]
//! }
//! ```
//!
//! A state is straight-line code that ends by jumping to another state
//! (`#s = k; continue #dispatch;`) or by suspending (`#s = k; return`).
//! Statements without a suspension point stay as they are (their jumps
//! to split loops and their `return`s are rewritten). Expressions with a
//! suspension point are evaluated in order: the operands before it go into
//! temporaries, the parts that may not run (`&&` / `||` right operands,
//! `?:` branches) become `if` statements assigning a temporary of the
//! expression's (known) type. Variables used in a single state stay local
//! to the step function; the others are captured in boxes.

use crate::{
    diagnostics::{
        map::{HashMap, HashSet},
        Span,
    },
    hir::{self as hir, CmpOp, Const, ExprKind, FuncId, LabelId, LocalId, Place, Stmt, Ty},
    types::{
        hir_build::{mk, seq},
        hirwalk::{expr_suspends, stmt_suspends},
    },
};

/// Generator, async function, or async generator.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mode {
    Gen,
    Async,
    AsyncGen,
}

impl Mode {
    /// What a message calls such a function.
    pub fn noun(self) -> &'static str {
        match self {
            Mode::Gen => "generator function",
            Mode::Async => "async function",
            Mode::AsyncGen => "async generator function",
        }
    }
}

/// Generator resume checks for `gen.return(v)`, `gen.__close()`, and
/// `gen.throw(e)`.
#[derive(Clone)]
pub(crate) struct GenResume {
    /// (Nothing of the others.)
    pub is_next: hir::Expr,
    pub is_return: hir::Expr,
    pub is_close: hir::Expr,
    pub is_throw: hir::Expr,
    pub clear_mode: Stmt,
    pub ret_val: Option<hir::Expr>,
    pub throw_err: Stmt,
}

/// The code around the state machine, built by the checker.
pub(crate) struct Glue {
    pub mode: Mode,
    pub span: Span,
    /// `#s: i32`, the state (-1: finished).
    pub state: LocalId,
    /// `#h: i32`, the catch state of the enclosing split `try` (-1: none).
    pub handler: LocalId,
    /// `#err`, the error caught for that state.
    pub error: LocalId,
    pub error_ty: Ty,
    /// Async: `#p.fulfill(#rv)` and `#rv` (`None` for a `Promise<void>`,
    /// whose template already has the argument).
    pub fulfill: Option<(Option<LocalId>, hir::Expr)>,
    /// Async: `#p.fail(#x)` and `#x`.
    pub fail: Option<(LocalId, hir::Expr)>,
    /// Generator: `#g`, the parameter of the step function.
    pub gen: Option<LocalId>,
    /// Async / AsyncGen: `#self`, the step closure itself (mapped to
    /// `LocalId(0)`).
    pub self_local: Option<LocalId>,
    /// Async: `#p`, the returned promise (for zero-await fast path).
    pub promise: Option<LocalId>,
    /// Generator: checks emitted right after every `yield` resume for
    /// `gen.return(v)` and `gen.throw(e)`.
    pub gen_resume: Option<GenResume>,
    /// Statements of the outer function before the step closure exists.
    pub prologue: Vec<Stmt>,
    /// Statements of the outer function reading `step_var`, which is
    /// replaced by the step closure.
    pub epilogue: Vec<Stmt>,
    pub step_var: LocalId,
    /// The type of the step closure.
    pub step_ty: Ty,
    /// The label of the dispatch loop.
    pub dispatch: LabelId,
}

/// A split loop or labeled statement.
struct Target {
    label: LabelId,
    brk: usize,
    /// `None` for a labeled block.
    cont: Option<usize>,
    /// The catch state in effect there.
    handler: i64,
    /// The number of split `finally`s around it.
    fins: usize,
}

/// A split `try` with `finally`: the code leaving its `try` and `catch`
/// blocks records how (`kind`: 0 normal, 1 throw, 2 return, 3 jump) and
/// runs the `finally` state, which then continues that way.
struct Fin {
    entry: usize,
    kind: LocalId,
    /// Which of `jumps` is taken.
    jump: LocalId,
    /// Jumps leaving the `try`: state, catch state, `finally`s around it.
    jumps: Vec<(usize, i64, usize)>,
}

const NORMAL: i64 = 0;
const THROW: i64 = 1;
const RETURN: i64 = 2;
const JUMP: i64 = 3;

struct Lower<'g> {
    glue: &'g Glue,
    states: Vec<Vec<Stmt>>,
    cur: usize,
    targets: Vec<Target>,
    fins: Vec<Fin>,
    /// The value of a `return` running the `finally`s first.
    ret_value: Option<LocalId>,
    handler: i64,
    uses_try: bool,
    locals: Vec<hir::Local>,
}

fn int(n: i64, span: Span) -> hir::Expr {
    mk(ExprKind::Const(Const::I32(n as i32)), Ty::I32, span)
}

fn load(l: LocalId, ty: Ty, span: Span) -> hir::Expr {
    mk(ExprKind::Load(Place::Local(l)), ty, span)
}

fn assign(l: LocalId, ty: Ty, value: hir::Expr) -> Stmt {
    let span = value.span;
    Stmt::Expr(mk(
        ExprKind::Assign {
            place: Place::Local(l),
            value: Box::new(value),
        },
        ty,
        span,
    ))
}

/// `e` with reads of `local` replaced by `value`.
fn subst(mut e: hir::Expr, local: LocalId, value: &hir::Expr) -> hir::Expr {
    crate::types::hirwalk::visit_expr_mut(&mut e, &mut |x| {
        if matches!(x.kind, ExprKind::Load(Place::Local(l)) if l == local) {
            *x = value.clone();
        }
    });
    e
}

/// An expression that is never evaluated for its value (a void `?:` whose
/// branches became statements).
fn nothing(span: Span) -> hir::Expr {
    seq(
        Vec::new(),
        mk(ExprKind::Const(Const::Undefined), Ty::Undefined, span),
        Ty::Void,
        span,
    )
}

fn is_nothing(e: &hir::Expr) -> bool {
    e.ty == Ty::Void
        && matches!(&e.kind, ExprKind::Seq { stmts, value }
            if stmts.is_empty() && matches!(value.kind, ExprKind::Const(Const::Undefined)))
}

impl Lower<'_> {
    fn span(&self) -> Span {
        self.glue.span
    }

    fn new_state(&mut self) -> usize {
        self.states.push(Vec::new());
        self.states.len() - 1
    }

    fn emit(&mut self, s: Stmt) {
        self.states[self.cur].push(s);
    }

    fn temp(&mut self, ty: Ty) -> LocalId {
        self.locals.push(hir::Local {
            name: format!("#t{}", self.locals.len()),
            ty,
            boxed: false,
        });
        LocalId(self.locals.len() as u32 - 1)
    }

    fn set_state(&self, k: i64) -> Stmt {
        assign(self.glue.state, Ty::I32, int(k, self.span()))
    }

    fn set_handler(&self, k: i64) -> Stmt {
        assign(self.glue.handler, Ty::I32, int(k, self.span()))
    }

    /// `#s = k; continue #dispatch;`
    fn goto(&self, k: usize) -> Stmt {
        Stmt::Block(vec![
            self.set_state(k as i64),
            Stmt::Continue(self.glue.dispatch),
        ])
    }

    /// A jump to state `k`, where catch state `handler` is in effect and
    /// `fins` split `finally`s are around: through the `finally`s left.
    fn jump(&mut self, k: usize, handler: i64, fins: usize) -> Stmt {
        if self.fins.len() > fins {
            let span = self.span();
            let fin = self.fins.last_mut().expect("finally");
            fin.jumps.push((k, handler, fins));
            let code = fin.jumps.len() as i64 - 1;
            let (entry, kind, jump) = (fin.entry, fin.kind, fin.jump);
            return Stmt::Block(vec![
                assign(kind, Ty::I32, int(JUMP, span)),
                assign(jump, Ty::I32, int(code, span)),
                self.goto(entry),
            ]);
        }
        let mut stmts = Vec::new();
        if handler != self.handler {
            stmts.push(self.set_handler(handler));
        }
        stmts.push(self.goto(k));
        Stmt::Block(stmts)
    }

    /// `return value`: through the split `finally`s first.
    fn ret(&mut self, value: Option<hir::Expr>) -> Stmt {
        let Some(fin) = self.fins.last() else {
            return self.finish(value);
        };
        let (entry, kind) = (fin.entry, fin.kind);
        let span = self.span();
        let mut stmts = Vec::new();
        if let Some(v) = value {
            match &self.glue.fulfill {
                Some((Some(rv), _)) => {
                    let ty = self.locals[rv.0 as usize].ty;
                    let t = match self.ret_value {
                        Some(t) => t,
                        None => {
                            let t = self.temp(ty);
                            self.ret_value = Some(t);
                            t
                        }
                    };
                    stmts.push(assign(t, ty, v));
                }
                _ => stmts.push(Stmt::Expr(v)),
            }
        }
        stmts.push(assign(kind, Ty::I32, int(RETURN, span)));
        stmts.push(self.goto(entry));
        Stmt::Block(stmts)
    }

    fn step_return(&self) -> Stmt {
        Stmt::Return(match self.glue.mode {
            Mode::Gen => Some(mk(
                ExprKind::Const(Const::Bool(false)),
                Ty::Bool,
                self.span(),
            )),
            Mode::Async | Mode::AsyncGen => None,
        })
    }

    /// The end of the function: `#s = -1; return false;` in a generator
    /// (after evaluating `value`); `#p.fulfill(value); #s = -1; return;` in
    /// an async function.
    fn finish(&self, value: Option<hir::Expr>) -> Stmt {
        let mut stmts = Vec::new();
        match (&self.glue.fulfill, value) {
            (Some((Some(rv), template)), Some(v)) => {
                stmts.push(Stmt::Expr(subst(template.clone(), *rv, &v)))
            }
            (Some((None, template)), v) => {
                if let Some(v) = v {
                    stmts.push(Stmt::Expr(v));
                }
                stmts.push(Stmt::Expr(template.clone()));
            }
            (_, Some(v)) => stmts.push(Stmt::Expr(v)),
            (_, None) => {}
        }
        stmts.push(self.set_state(-1));
        stmts.push(self.step_return());
        Stmt::Block(stmts)
    }

    // ----- statements -----

    fn seq(&mut self, stmts: Vec<Stmt>) {
        for s in stmts {
            self.stmt(s);
        }
    }

    fn stmt(&mut self, s: Stmt) {
        if !stmt_suspends(&s) {
            let s = self.jumps(s);
            self.emit(s);
            return;
        }
        match s {
            Stmt::Block(b) => self.seq(b),
            Stmt::Let { local, init } => {
                let init = self.expr(init);
                self.emit(Stmt::Let { local, init });
            }
            Stmt::InitGlobal { global, init } => {
                let init = self.expr(init);
                self.emit(Stmt::InitGlobal { global, init });
            }
            Stmt::Expr(x) => {
                let x = self.expr(x);
                if !is_nothing(&x) {
                    self.emit(Stmt::Expr(x));
                }
            }
            Stmt::Throw(x) => {
                let x = self.expr(x);
                self.emit(Stmt::Throw(x));
            }
            Stmt::Return(x) => {
                let x = x.map(|x| self.expr(x));
                let f = self.ret(x);
                self.emit(f);
                self.cur = self.new_state();
            }
            Stmt::If { cond, then, else_ } => {
                let cond = self.expr(cond);
                if !then.iter().chain(&else_).any(stmt_suspends) {
                    let s = self.jumps(Stmt::If { cond, then, else_ });
                    self.emit(s);
                    return;
                }
                let (t, f, end) = (self.new_state(), self.new_state(), self.new_state());
                self.emit(Stmt::If {
                    cond,
                    then: vec![self.goto(t)],
                    else_: vec![self.goto(f)],
                });
                self.cur = t;
                self.seq(then);
                self.emit(self.goto(end));
                self.cur = f;
                self.seq(else_);
                self.emit(self.goto(end));
                self.cur = end;
            }
            Stmt::Loop {
                label,
                pre_cond,
                body,
                update,
                post_cond,
            } => {
                let (head, next, end) = (self.new_state(), self.new_state(), self.new_state());
                self.emit(self.goto(head));
                self.cur = head;
                if let Some(c) = pre_cond {
                    let c = self.expr(c);
                    self.exit_unless(c, end);
                }
                self.targets.push(Target {
                    label,
                    brk: end,
                    cont: Some(next),
                    handler: self.handler,
                    fins: self.fins.len(),
                });
                self.seq(body);
                self.targets.pop();
                self.emit(self.goto(next));
                self.cur = next;
                if let Some(u) = update {
                    let u = self.expr(*u);
                    self.emit(Stmt::Expr(u));
                }
                if let Some(c) = post_cond {
                    let c = self.expr(*c);
                    self.exit_unless(c, end);
                }
                self.emit(self.goto(head));
                self.cur = end;
            }
            Stmt::Labeled { label, body } => {
                let end = self.new_state();
                self.targets.push(Target {
                    label,
                    brk: end,
                    cont: None,
                    handler: self.handler,
                    fins: self.fins.len(),
                });
                self.seq(body);
                self.targets.pop();
                self.emit(self.goto(end));
                self.cur = end;
            }
            // try { A } catch (e) { B }: A runs with `#h` = the catch state,
            // to which the dispatch loop sends caught errors.
            Stmt::Try {
                body,
                catch: Some((param, cbody)),
                finally: None,
            } => {
                let (cs, end) = (self.new_state(), self.new_state());
                let outer = self.handler;
                self.uses_try = true;
                self.emit(self.set_handler(cs as i64));
                self.handler = cs as i64;
                self.seq(body);
                self.handler = outer;
                self.emit(self.set_handler(outer));
                self.emit(self.goto(end));
                self.cur = cs;
                self.emit(self.set_handler(outer));
                if let Some(p) = param {
                    let err = load(self.glue.error, self.glue.error_ty, self.span());
                    self.emit(Stmt::Let {
                        local: p,
                        init: err,
                    });
                }
                self.seq(cbody);
                self.emit(self.goto(end));
                self.cur = end;
            }
            Stmt::Try {
                body,
                catch,
                finally: Some(fbody),
            } => self.try_finally(body, catch, fbody),
            Stmt::Try {
                body,
                catch: None,
                finally: None,
            } => self.seq(body),
            Stmt::Break(_) | Stmt::Continue(_) | Stmt::Exhausted => unreachable!("no suspension"),
        }
    }

    /// `try { A } catch (e) { B } finally { F }`: `A` runs with `#h` = the
    /// catch state (or the state recording a throw), `B` with `#h` = the
    /// latter; `F` runs in state `entry` and continues as recorded.
    fn try_finally(
        &mut self,
        body: Vec<Stmt>,
        catch: Option<(Option<LocalId>, Vec<Stmt>)>,
        fbody: Vec<Stmt>,
    ) {
        let span = self.span();
        let cs = catch.as_ref().map(|_| self.new_state());
        let (thrown, entry, end) = (self.new_state(), self.new_state(), self.new_state());
        let kind = self.temp(Ty::I32);
        let error = self.temp(self.glue.error_ty);
        let jump = self.temp(Ty::I32);
        let outer = self.handler;
        self.uses_try = true;
        self.fins.push(Fin {
            entry,
            kind,
            jump,
            jumps: Vec::new(),
        });
        let normal = |lw: &Self| {
            Stmt::Block(vec![
                assign(kind, Ty::I32, int(NORMAL, span)),
                lw.goto(entry),
            ])
        };
        let first = cs.unwrap_or(thrown) as i64;
        self.emit(self.set_handler(first));
        self.handler = first;
        self.seq(body);
        self.emit(normal(self));
        if let (Some(cs), Some((param, cbody))) = (cs, catch) {
            self.cur = cs;
            self.emit(self.set_handler(thrown as i64));
            self.handler = thrown as i64;
            if let Some(p) = param {
                let err = load(self.glue.error, self.glue.error_ty, span);
                self.emit(Stmt::Let {
                    local: p,
                    init: err,
                });
            }
            self.seq(cbody);
            self.emit(normal(self));
        }
        self.handler = outer;
        self.cur = thrown;
        self.emit(assign(kind, Ty::I32, int(THROW, span)));
        let err = load(self.glue.error, self.glue.error_ty, span);
        self.emit(assign(error, self.glue.error_ty, err));
        self.emit(self.goto(entry));
        let fin = self.fins.pop().expect("finally");

        self.cur = entry;
        self.emit(self.set_handler(outer));
        self.seq(fbody);
        let is = |k: i64| {
            mk(
                ExprKind::Compare {
                    op: CmpOp::Eq,
                    lhs: Box::new(load(kind, Ty::I32, span)),
                    rhs: Box::new(int(k, span)),
                },
                Ty::Bool,
                span,
            )
        };
        self.emit(Stmt::If {
            cond: is(THROW),
            then: vec![Stmt::Throw(load(error, self.glue.error_ty, span))],
            else_: Vec::new(),
        });
        let value = self
            .ret_value
            .map(|t| load(t, self.locals[t.0 as usize].ty, span));
        let ret = self.ret(value);
        self.emit(Stmt::If {
            cond: is(RETURN),
            then: vec![ret],
            else_: Vec::new(),
        });
        for (code, (k, handler, fins)) in fin.jumps.into_iter().enumerate() {
            let cond = mk(
                ExprKind::Compare {
                    op: CmpOp::Eq,
                    lhs: Box::new(load(jump, Ty::I32, span)),
                    rhs: Box::new(int(code as i64, span)),
                },
                Ty::Bool,
                span,
            );
            let go = self.jump(k, handler, fins);
            self.emit(Stmt::If {
                cond: mk(
                    ExprKind::Logical {
                        and: true,
                        lhs: Box::new(is(JUMP)),
                        rhs: Box::new(cond),
                    },
                    Ty::Bool,
                    span,
                ),
                then: vec![go],
                else_: Vec::new(),
            });
        }
        self.emit(self.goto(end));
        self.cur = end;
    }

    /// `if (!c) goto end;`
    fn exit_unless(&mut self, c: hir::Expr, end: usize) {
        let span = c.span;
        let not = mk(
            ExprKind::Unary {
                op: hir::UnOp::Not,
                expr: Box::new(c),
            },
            Ty::Bool,
            span,
        );
        let s = Stmt::If {
            cond: not,
            then: vec![self.goto(end)],
            else_: Vec::new(),
        };
        self.emit(s);
    }

    /// The state and catch state of `break` / `continue` to `label`, when
    /// it is a split statement.
    fn jump_target(&self, label: LabelId, is_break: bool) -> Option<(usize, i64, usize)> {
        let t = self.targets.iter().rev().find(|t| t.label == label)?;
        let k = if is_break { t.brk } else { t.cont? };
        Some((k, t.handler, t.fins))
    }

    /// `s` (without suspension points) with its jumps to split statements
    /// and its `return`s rewritten.
    fn jumps(&mut self, s: Stmt) -> Stmt {
        match s {
            Stmt::Break(l) => match self.jump_target(l, true) {
                Some((k, h, f)) => self.jump(k, h, f),
                None => Stmt::Break(l),
            },
            Stmt::Continue(l) => match self.jump_target(l, false) {
                Some((k, h, f)) => self.jump(k, h, f),
                None => Stmt::Continue(l),
            },
            Stmt::Return(v) => self.ret(v),
            Stmt::Exhausted => Stmt::Exhausted,
            Stmt::If { cond, then, else_ } => Stmt::If {
                cond,
                then: self.jumps_all(then),
                else_: self.jumps_all(else_),
            },
            Stmt::Loop {
                label,
                pre_cond,
                body,
                update,
                post_cond,
            } => Stmt::Loop {
                label,
                pre_cond,
                body: self.jumps_all(body),
                update,
                post_cond,
            },
            Stmt::Labeled { label, body } => Stmt::Labeled {
                label,
                body: self.jumps_all(body),
            },
            Stmt::Block(b) => Stmt::Block(self.jumps_all(b)),
            Stmt::Try {
                body,
                catch,
                finally,
            } => Stmt::Try {
                body: self.jumps_all(body),
                catch: catch.map(|(p, b)| (p, self.jumps_all(b))),
                finally: finally.map(|b| self.jumps_all(b)),
            },
            s @ (Stmt::Let { .. } | Stmt::InitGlobal { .. } | Stmt::Expr(_) | Stmt::Throw(_)) => s,
        }
    }

    fn jumps_all(&mut self, stmts: Vec<Stmt>) -> Vec<Stmt> {
        stmts.into_iter().map(|s| self.jumps(s)).collect()
    }

    // ----- expressions -----

    /// `e` evaluated in the current state: code up to its last suspension
    /// point is emitted (in states), the rest is returned.
    fn expr(&mut self, mut e: hir::Expr) -> hir::Expr {
        if !expr_suspends(&e) {
            return e;
        }
        let span = e.span;
        let ty = e.ty;
        match e.kind {
            ExprKind::Await {
                temp,
                operand,
                subscribe,
                result,
            } => {
                let operand = self.expr(*operand);
                let tty = self.locals[temp.0 as usize].ty;
                self.emit(assign(temp, tty, operand));
                let next = self.new_state();
                self.emit(self.set_state(next as i64));
                self.emit(Stmt::Expr(*subscribe));
                self.emit(self.step_return());
                self.cur = next;
                *result
            }
            ExprKind::Yield {
                temp,
                value,
                store,
                resume,
            } => {
                if let (Some(t), Some(v)) = (temp, value) {
                    let v = self.expr(*v);
                    let tty = self.locals[t.0 as usize].ty;
                    self.emit(assign(t, tty, v));
                }
                let next = self.new_state();
                self.emit(self.set_state(next as i64));
                if let Some(s) = store {
                    self.emit(Stmt::Expr(*s));
                }
                self.emit(match self.glue.mode {
                    Mode::Gen => {
                        Stmt::Return(Some(mk(ExprKind::Const(Const::Bool(true)), Ty::Bool, span)))
                    }
                    Mode::AsyncGen => Stmt::Return(None),
                    Mode::Async => unreachable!("yield in async function"),
                });
                self.cur = next;
                if let Some(gr) = self.glue.gen_resume.clone() {
                    let ret_stmt = self.ret(gr.ret_val);
                    let close_stmt = self.ret(None);
                    let left = |cond, then| Stmt::If {
                        cond,
                        then,
                        else_: Vec::new(),
                    };
                    self.emit(Stmt::If {
                        cond: gr.is_next,
                        then: Vec::new(),
                        else_: vec![
                            left(gr.is_return, vec![gr.clear_mode.clone(), ret_stmt]),
                            left(gr.is_close, vec![gr.clear_mode.clone(), close_stmt]),
                            left(gr.is_throw, vec![gr.clear_mode, gr.throw_err]),
                        ],
                    });
                }
                *resume
            }
            ExprKind::Seq { stmts, value } => {
                self.seq(stmts);
                self.expr(*value)
            }
            ExprKind::Logical { and, lhs, rhs } => {
                let lhs = self.expr(*lhs);
                if !expr_suspends(&rhs) {
                    return mk(
                        ExprKind::Logical {
                            and,
                            lhs: Box::new(lhs),
                            rhs,
                        },
                        ty,
                        span,
                    );
                }
                // t = lhs; if (and ? t : !t) { t = rhs }
                let t = self.temp(ty);
                self.emit(assign(t, ty, lhs));
                let mut cond = load(t, ty, span);
                if !and {
                    cond = mk(
                        ExprKind::Unary {
                            op: hir::UnOp::Not,
                            expr: Box::new(cond),
                        },
                        Ty::Bool,
                        span,
                    );
                }
                self.stmt(Stmt::If {
                    cond,
                    then: vec![assign(t, ty, *rhs)],
                    else_: Vec::new(),
                });
                load(t, ty, span)
            }
            ExprKind::Cond { cond, then, else_ } => {
                let cond = self.expr(*cond);
                if !expr_suspends(&then) && !expr_suspends(&else_) {
                    return mk(
                        ExprKind::Cond {
                            cond: Box::new(cond),
                            then,
                            else_,
                        },
                        ty,
                        span,
                    );
                }
                if ty == Ty::Void {
                    self.stmt(Stmt::If {
                        cond,
                        then: vec![Stmt::Expr(*then)],
                        else_: vec![Stmt::Expr(*else_)],
                    });
                    return nothing(span);
                }
                let t = self.temp(ty);
                self.stmt(Stmt::If {
                    cond,
                    then: vec![assign(t, ty, *then)],
                    else_: vec![assign(t, ty, *else_)],
                });
                load(t, ty, span)
            }
            // `place op= value`: the place's old value is read first.
            ExprKind::CompoundAssign {
                mut place,
                op,
                value,
            } if expr_suspends(&value) => {
                for x in crate::types::hirwalk::place_exprs_mut(&mut place) {
                    let v = std::mem::replace(x, nothing(span));
                    *x = self.spill(v);
                }
                let old = self.temp(ty);
                self.emit(assign(old, ty, mk(ExprKind::Load(place.clone()), ty, span)));
                let value = self.expr(*value);
                let old = load(old, ty, span);
                let combined = match op {
                    hir::CompoundOp::Arith(op) => mk(
                        ExprKind::Binary {
                            op,
                            lhs: Box::new(old),
                            rhs: Box::new(value),
                        },
                        ty,
                        span,
                    ),
                    hir::CompoundOp::Concat => mk(ExprKind::Concat(vec![old, value]), ty, span),
                };
                mk(
                    ExprKind::Assign {
                        place,
                        value: Box::new(combined),
                    },
                    ty,
                    span,
                )
            }
            _ => {
                // Operands before the last one that suspends are evaluated
                // first, into temporaries.
                let children: Vec<_> = crate::types::hirwalk::children_mut(&mut e).collect();
                let last = children
                    .iter()
                    .rposition(|c| expr_suspends(c))
                    .expect("a suspending operand");
                for (i, c) in children.into_iter().enumerate().take(last + 1) {
                    let v = std::mem::replace(c, nothing(span));
                    *c = if i == last {
                        self.expr(v)
                    } else {
                        self.spill(v)
                    };
                }
                e
            }
        }
    }

    /// `e` evaluated now into a temporary (constants stay as they are).
    fn spill(&mut self, e: hir::Expr) -> hir::Expr {
        let e = self.expr(e);
        if matches!(
            e.kind,
            ExprKind::Const(_) | ExprKind::BoxOf(_) | ExprKind::CaptureBoxOf(_)
        ) || e.ty == Ty::Void
        {
            return e;
        }
        let (ty, span) = (e.ty, e.span);
        let t = self.temp(ty);
        self.emit(assign(t, ty, e));
        load(t, ty, span)
    }
}

/// The locals an expression or statement refers to.
fn uses(s: &Stmt, out: &mut HashSet<LocalId>) {
    match s {
        Stmt::Let { local, .. } => {
            out.insert(*local);
        }
        Stmt::Try {
            catch: Some((Some(p), _)),
            ..
        } => {
            out.insert(*p);
        }
        _ => {}
    }
    let (stmts, exprs) = crate::types::hirwalk::stmt_parts(s);
    for x in exprs {
        expr_uses(x, out);
    }
    for st in stmts {
        uses(st, out);
    }
}

fn expr_uses(e: &hir::Expr, out: &mut HashSet<LocalId>) {
    for s in crate::types::hirwalk::seq_stmts(e) {
        uses(s, out);
    }
    for c in crate::types::hirwalk::children(e) {
        expr_uses(c, out);
    }
    match &e.kind {
        ExprKind::Load(Place::Local(l))
        | ExprKind::Assign {
            place: Place::Local(l),
            ..
        }
        | ExprKind::CompoundAssign {
            place: Place::Local(l),
            ..
        }
        | ExprKind::Update {
            place: Place::Local(l),
            ..
        }
        | ExprKind::BoxOf(l) => {
            out.insert(*l);
        }
        _ => {}
    }
}

/// The locals declared (by `let`) in `s`.
fn decls(s: &Stmt, out: &mut HashSet<LocalId>) {
    if let Stmt::Let { local, .. } = s {
        out.insert(*local);
    }
    let (stmts, exprs) = crate::types::hirwalk::stmt_parts(s);
    for x in exprs {
        expr_decls(x, out);
    }
    for st in stmts {
        decls(st, out);
    }
}

fn expr_decls(e: &hir::Expr, out: &mut HashSet<LocalId>) {
    for s in crate::types::hirwalk::seq_stmts(e) {
        decls(s, out);
    }
    for c in crate::types::hirwalk::children(e) {
        expr_decls(c, out);
    }
}

/// Where a local of the original function lives in the step function.
#[derive(Clone, Copy)]
enum Home {
    /// A local of the step function.
    Local(LocalId),
    /// Captured by value (read-only in step; no heap box).
    Val(u32),
    /// Mutable inline slot in the step closure (only accessed by step; no heap
    /// box).
    Slot(u32),
    /// Captured box `index`.
    Box(u32),
    /// The box held by captured box `index` (see [`Place::CaptureCell`]).
    Cell(u32),
}

struct Remap {
    homes: HashMap<LocalId, Home>,
    /// Index of the first of the original closure's own captures.
    capture_base: u32,
}

impl Remap {
    fn place(&self, p: &mut Place) {
        match p {
            Place::Local(l) => {
                *p = match self.homes[l] {
                    Home::Local(n) => Place::Local(n),
                    Home::Val(i) => Place::Capture(i),
                    Home::Slot(i) => Place::CaptureSlot(i),
                    Home::Box(i) => Place::CaptureBox(i),
                    Home::Cell(i) => Place::CaptureCell(i),
                }
            }
            Place::Capture(i) | Place::CaptureSlot(i) | Place::CaptureBox(i) => {
                *i += self.capture_base
            }
            _ => {}
        }
    }

    fn expr(&self, x: &mut hir::Expr) {
        match &mut x.kind {
            ExprKind::Load(p)
            | ExprKind::Assign { place: p, .. }
            | ExprKind::CompoundAssign { place: p, .. }
            | ExprKind::Update { place: p, .. } => self.place(p),
            ExprKind::BoxOf(l) => {
                x.kind = match self.homes[l] {
                    Home::Local(n) => ExprKind::BoxOf(n),
                    Home::Val(_) | Home::Slot(_) => {
                        unreachable!("unboxed capture cannot be boxed")
                    }
                    Home::Box(i) => ExprKind::CaptureBoxOf(i),
                    Home::Cell(i) => ExprKind::CaptureCellOf(i),
                }
            }
            ExprKind::CaptureBoxOf(i) => *i += self.capture_base,
            ExprKind::Seq { stmts, .. } => {
                for s in stmts.iter_mut() {
                    self.stmt(s);
                }
            }
            _ => {}
        }
        for c in crate::types::hirwalk::children_mut(x) {
            self.expr(c);
        }
    }

    /// Rewrites the declarations of `s` itself (not nested statements).
    fn decl(&self, s: &mut Stmt) {
        match s {
            Stmt::Let { local, init } => match self.homes[local] {
                Home::Local(n) => *local = n,
                Home::Val(_) => unreachable!("read-only capture cannot be declared in step"),
                Home::Cell(index) => {
                    let init = std::mem::replace(
                        init,
                        mk(ExprKind::Const(Const::Undefined), Ty::Undefined, init.span),
                    );
                    let span = init.span;
                    *s = Stmt::Expr(mk(
                        ExprKind::CellLet {
                            index,
                            value: Box::new(init),
                        },
                        Ty::Void,
                        span,
                    ));
                }
                Home::Slot(i) => {
                    let init = std::mem::replace(
                        init,
                        mk(ExprKind::Const(Const::Undefined), Ty::Undefined, init.span),
                    );
                    let (ty, span) = (init.ty, init.span);
                    *s = Stmt::Expr(mk(
                        ExprKind::Assign {
                            place: Place::CaptureSlot(i),
                            value: Box::new(init),
                        },
                        ty,
                        span,
                    ));
                }
                Home::Box(i) => {
                    let init = std::mem::replace(
                        init,
                        mk(ExprKind::Const(Const::Undefined), Ty::Undefined, init.span),
                    );
                    let (ty, span) = (init.ty, init.span);
                    *s = Stmt::Expr(mk(
                        ExprKind::Assign {
                            place: Place::CaptureBox(i),
                            value: Box::new(init),
                        },
                        ty,
                        span,
                    ));
                }
            },
            Stmt::Try {
                catch: Some((Some(p), _)),
                ..
            } => match self.homes[p] {
                Home::Local(n) => *p = n,
                Home::Val(_) | Home::Slot(_) | Home::Box(_) | Home::Cell(_) => {
                    unreachable!("catch parameters are made step locals")
                }
            },
            _ => {}
        }
    }

    fn stmt(&self, s: &mut Stmt) {
        // Expressions first: a `let` of a captured variable becomes an
        // assignment expression that must not be rewritten twice.
        {
            let (_, exprs) = crate::types::hirwalk::stmt_parts_mut(s);
            for x in exprs {
                self.expr(x);
            }
        }
        self.decl(s);
        let (stmts, _) = crate::types::hirwalk::stmt_parts_mut(s);
        for st in stmts {
            self.stmt(st);
        }
    }
}

/// Catch parameters of captured variables are received in a fresh step
/// local first (`catch (#c) { x = #c; ... }`).
fn fresh_catch_params(
    s: &mut Stmt,
    captured: &HashSet<LocalId>,
    locals: &mut Vec<hir::Local>,
    span: Span,
) {
    if let Stmt::Try {
        catch: Some((Some(p), body)),
        ..
    } = s
    {
        if captured.contains(p) {
            let ty = locals[p.0 as usize].ty;
            locals.push(hir::Local {
                name: "#c".into(),
                ty,
                boxed: false,
            });
            let fresh = LocalId(locals.len() as u32 - 1);
            body.insert(0, assign(*p, ty, load(fresh, ty, span)));
            *p = fresh;
        }
    }
    let (stmts, exprs) = crate::types::hirwalk::stmt_parts_mut(s);
    for x in exprs {
        fresh_catch_params_expr(x, captured, locals, span);
    }
    for st in stmts {
        fresh_catch_params(st, captured, locals, span);
    }
}

fn fresh_catch_params_expr(
    e: &mut hir::Expr,
    captured: &HashSet<LocalId>,
    locals: &mut Vec<hir::Local>,
    span: Span,
) {
    for st in crate::types::hirwalk::seq_stmts_mut(e) {
        fresh_catch_params(st, captured, locals, span);
    }
    for c in crate::types::hirwalk::children_mut(e) {
        fresh_catch_params_expr(c, captured, locals, span);
    }
}

/// Locals written (or boxed for an inner closure) inside `s`.
fn writes(s: &Stmt, out: &mut HashSet<LocalId>) {
    match s {
        Stmt::Let { local, .. } => {
            out.insert(*local);
        }
        Stmt::Try {
            catch: Some((Some(p), _)),
            ..
        } => {
            out.insert(*p);
        }
        _ => {}
    }
    let (stmts, exprs) = crate::types::hirwalk::stmt_parts(s);
    for x in exprs {
        expr_writes(x, out);
    }
    for st in stmts {
        writes(st, out);
    }
}

fn expr_writes(e: &hir::Expr, out: &mut HashSet<LocalId>) {
    for s in crate::types::hirwalk::seq_stmts(e) {
        writes(s, out);
    }
    for c in crate::types::hirwalk::children(e) {
        expr_writes(c, out);
    }
    match &e.kind {
        ExprKind::Assign {
            place: Place::Local(l),
            ..
        }
        | ExprKind::CompoundAssign {
            place: Place::Local(l),
            ..
        }
        | ExprKind::Update {
            place: Place::Local(l),
            ..
        }
        | ExprKind::BoxOf(l) => {
            out.insert(*l);
        }
        _ => {}
    }
}

fn stmt_has_finally(s: &Stmt) -> bool {
    if matches!(
        s,
        Stmt::Try {
            finally: Some(_),
            ..
        }
    ) {
        return true;
    }
    let (mut stmts, mut exprs) = crate::types::hirwalk::stmt_parts(s);
    stmts.any(stmt_has_finally) || exprs.any(expr_has_finally)
}

fn expr_has_finally(e: &hir::Expr) -> bool {
    crate::types::hirwalk::seq_stmts(e)
        .iter()
        .any(stmt_has_finally)
        || crate::types::hirwalk::children(e).any(expr_has_finally)
}

fn rewrite_sync_returns(
    stmts: Vec<Stmt>,
    fulfill: &(Option<LocalId>, hir::Expr),
    p_local: LocalId,
    ret_ty: Ty,
    span: Span,
) -> Vec<Stmt> {
    stmts
        .into_iter()
        .map(|s| rewrite_sync_return(s, fulfill, p_local, ret_ty, span))
        .collect()
}

fn fulfill_and_return(
    value: Option<hir::Expr>,
    fulfill: &(Option<LocalId>, hir::Expr),
    p_local: LocalId,
    ret_ty: Ty,
    span: Span,
) -> Stmt {
    let mut out = Vec::new();
    match (fulfill, value) {
        ((Some(rv), template), Some(v)) => out.push(Stmt::Expr(subst(template.clone(), *rv, &v))),
        ((None, template), v) => {
            if let Some(v) = v {
                out.push(Stmt::Expr(v));
            }
            out.push(Stmt::Expr(template.clone()));
        }
        ((Some(_), _), None) => {}
    }
    out.push(Stmt::Return(Some(load(p_local, ret_ty, span))));
    Stmt::Block(out)
}

fn rewrite_sync_return(
    s: Stmt,
    fulfill: &(Option<LocalId>, hir::Expr),
    p_local: LocalId,
    ret_ty: Ty,
    span: Span,
) -> Stmt {
    match s {
        Stmt::Return(v) => fulfill_and_return(v, fulfill, p_local, ret_ty, span),
        Stmt::Block(b) => Stmt::Block(rewrite_sync_returns(b, fulfill, p_local, ret_ty, span)),
        Stmt::If { cond, then, else_ } => Stmt::If {
            cond,
            then: rewrite_sync_returns(then, fulfill, p_local, ret_ty, span),
            else_: rewrite_sync_returns(else_, fulfill, p_local, ret_ty, span),
        },
        Stmt::Loop {
            label,
            pre_cond,
            body,
            update,
            post_cond,
        } => Stmt::Loop {
            label,
            pre_cond,
            body: rewrite_sync_returns(body, fulfill, p_local, ret_ty, span),
            update,
            post_cond,
        },
        Stmt::Labeled { label, body } => Stmt::Labeled {
            label,
            body: rewrite_sync_returns(body, fulfill, p_local, ret_ty, span),
        },
        Stmt::Try {
            body,
            catch,
            finally,
        } => Stmt::Try {
            body: rewrite_sync_returns(body, fulfill, p_local, ret_ty, span),
            catch: catch.map(|(p, b)| (p, rewrite_sync_returns(b, fulfill, p_local, ret_ty, span))),
            finally: finally.map(|b| rewrite_sync_returns(b, fulfill, p_local, ret_ty, span)),
        },
        other => other,
    }
}

/// Fast path for `async` functions without any `await` or `finally`: fulfills
/// or rejects `#p` synchronously without allocating boxes or a step closure.
pub(crate) fn try_lower_sync_async(f: &mut hir::Function, glue: &Glue) -> bool {
    if glue.mode != Mode::Async {
        return false;
    }
    let (Some(p_local), Some(fulfill), Some((x, fail))) = (glue.promise, &glue.fulfill, &glue.fail)
    else {
        return false;
    };
    if f.body.iter().any(stmt_suspends) || f.body.iter().any(stmt_has_finally) {
        return false;
    }
    let span = glue.span;
    let ret = f.ret;
    let body = std::mem::take(&mut f.body);
    let can_throw = body.iter().any(stmt_may_throw);
    let mut try_body = rewrite_sync_returns(body, fulfill, p_local, ret, span);
    try_body.push(fulfill_and_return(None, fulfill, p_local, ret, span));
    let mut outer_body = vec![Stmt::Let {
        local: p_local,
        init: crate::types::stmt::zero_value(ret, span),
    }];
    outer_body.extend(glue.prologue.iter().cloned());
    if can_throw {
        let failed = locals_push(&mut f.locals, "#x", glue.error_ty);
        let fail_expr = subst(fail.clone(), *x, &load(failed, glue.error_ty, span));
        outer_body.push(Stmt::Try {
            body: try_body,
            catch: Some((
                Some(failed),
                vec![
                    Stmt::Expr(fail_expr),
                    Stmt::Return(Some(load(p_local, ret, span))),
                ],
            )),
            finally: None,
        });
    } else {
        outer_body.extend(try_body);
    }
    outer_body.push(Stmt::Return(Some(load(p_local, ret, span))));
    f.body = outer_body;
    true
}

/// Conservatively reports whether `s` could possibly throw a runtime exception.
fn stmt_may_throw(s: &Stmt) -> bool {
    match s {
        Stmt::Break(_) | Stmt::Continue(_) | Stmt::Exhausted => false,
        Stmt::Let { init, .. } => expr_may_throw(init),
        Stmt::Expr(e) => expr_may_throw(e),
        Stmt::Return(e) => e.as_ref().is_some_and(expr_may_throw),
        Stmt::If { cond, then, else_ } => {
            expr_may_throw(cond)
                || then.iter().any(stmt_may_throw)
                || else_.iter().any(stmt_may_throw)
        }
        Stmt::Block(ss) | Stmt::Labeled { body: ss, .. } => ss.iter().any(stmt_may_throw),
        _ => true,
    }
}

fn expr_may_throw(e: &hir::Expr) -> bool {
    match &e.kind {
        ExprKind::Const(_) | ExprKind::Load(_) => false,
        ExprKind::Unary { expr, .. } | ExprKind::Convert(expr) => expr_may_throw(expr),
        ExprKind::Binary { op, lhs, rhs } => {
            matches!(op, hir::BinOp::Div | hir::BinOp::Rem)
                && matches!(e.ty, Ty::I32 | Ty::I64 | Ty::U8)
                || expr_may_throw(lhs)
                || expr_may_throw(rhs)
        }
        ExprKind::Compare { lhs, rhs, .. } => expr_may_throw(lhs) || expr_may_throw(rhs),
        ExprKind::Cond { cond, then, else_ } => {
            expr_may_throw(cond) || expr_may_throw(then) || expr_may_throw(else_)
        }
        _ => true,
    }
}

/// Splits the checked function `f` into the outer function and the step
/// closure `step_id` (see the module documentation).
pub(crate) fn lower(
    f: hir::Function,
    glue: &Glue,
    step_id: FuncId,
) -> (hir::Function, hir::Function) {
    let span = glue.span;
    let mut lw = Lower {
        glue,
        states: vec![Vec::new()],
        cur: 0,
        targets: Vec::new(),
        fins: Vec::new(),
        ret_value: None,
        handler: -1,
        uses_try: false,
        locals: f.locals,
    };
    lw.seq(f.body);
    let end = lw.finish(None);
    lw.emit(end);
    let Lower {
        mut states,
        uses_try,
        mut locals,
        ..
    } = lw;
    // The errors caught by the dispatch loop and by the async wrapper.
    let caught = uses_try.then(|| locals_push(&mut locals, "#e", glue.error_ty));
    let failed = glue
        .fail
        .is_some()
        .then(|| locals_push(&mut locals, "#x", glue.error_ty));

    // Which locals are used in several states (or by the outer function).
    let mut seen: HashMap<LocalId, usize> = HashMap::default();
    let mut captured: HashSet<LocalId> = f.params.iter().copied().collect();
    captured.insert(glue.state);
    if uses_try {
        captured.insert(glue.handler);
        captured.insert(glue.error);
    }
    let mut outer_uses = HashSet::default();
    for s in glue.prologue.iter().chain(&glue.epilogue) {
        uses(s, &mut outer_uses);
    }
    captured.extend(outer_uses.iter().copied().filter(|l| *l != glue.step_var));
    for (k, body) in states.iter_mut().enumerate() {
        let mut u = HashSet::default();
        for s in body.iter_mut() {
            uses(s, &mut u);
        }
        for l in u {
            match seen.get(&l) {
                Some(&k0) if k0 != k => {
                    captured.insert(l);
                }
                _ => {
                    seen.insert(l, k);
                }
            }
        }
    }
    if let Some(g) = glue.gen {
        captured.remove(&g);
    }
    if let Some(self_local) = glue.self_local {
        captured.remove(&self_local);
    }
    // Parameters that are never used inside the step function do not need to be
    // captured at all.
    let mut step_used = HashSet::default();
    for body in &states {
        for s in body {
            uses(s, &mut step_used);
        }
    }
    if let Some((_, ref fail_expr)) = glue.fail {
        expr_uses(fail_expr, &mut step_used);
    }
    for &p in &f.params {
        if !step_used.contains(&p) && !outer_uses.contains(&p) {
            captured.remove(&p);
        }
    }
    for body in states.iter_mut() {
        for s in body.iter_mut() {
            fresh_catch_params(s, &captured, &mut locals, span);
        }
    }

    // The step function's locals: the closure object, `#g`, then those
    // used in one state only.
    let mut step_locals = vec![hir::Local {
        name: "<closure>".into(),
        ty: glue.step_ty,
        boxed: false,
    }];
    let mut step_params = vec![LocalId(0)];
    let mut homes: HashMap<LocalId, Home> = HashMap::default();
    if let Some(self_local) = glue.self_local {
        homes.insert(self_local, Home::Local(LocalId(0)));
    }
    if let Some(g) = glue.gen {
        step_locals.push(locals[g.0 as usize].clone());
        homes.insert(g, Home::Local(LocalId(1)));
        step_params.push(LocalId(1));
    }
    let mut boxes: Vec<LocalId> = captured.iter().copied().collect();
    boxes.sort_by_key(|l| l.0);
    // Variables captured by closures and declared in a state (perhaps
    // again on each loop iteration, each time in a new box): cells.
    let mut declared = HashSet::default();
    for body in &states {
        for s in body {
            decls(s, &mut declared);
        }
    }

    // The dispatch loop (built before deciding read-only captures so `writes`
    // sees every write in the step function).
    let ret_false = match glue.mode {
        Mode::Gen => Stmt::Return(Some(mk(
            ExprKind::Const(Const::Bool(false)),
            Ty::Bool,
            span,
        ))),
        Mode::Async | Mode::AsyncGen => Stmt::Return(None),
    };
    let mut chain = vec![ret_false.clone()];
    for (k, body) in states.into_iter().enumerate().rev() {
        chain = vec![Stmt::If {
            cond: mk(
                ExprKind::Compare {
                    op: CmpOp::Eq,
                    lhs: Box::new(load(glue.state, Ty::I32, span)),
                    rhs: Box::new(int(k as i64, span)),
                },
                Ty::Bool,
                span,
            ),
            then: body,
            else_: chain,
        }];
    }
    if let Some(caught) = caught {
        chain = vec![Stmt::Try {
            body: chain,
            catch: Some((
                Some(caught),
                vec![
                    Stmt::If {
                        cond: mk(
                            ExprKind::Compare {
                                op: CmpOp::Lt,
                                lhs: Box::new(load(glue.handler, Ty::I32, span)),
                                rhs: Box::new(int(0, span)),
                            },
                            Ty::Bool,
                            span,
                        ),
                        then: vec![Stmt::Throw(load(caught, glue.error_ty, span))],
                        else_: Vec::new(),
                    },
                    assign(glue.error, glue.error_ty, load(caught, glue.error_ty, span)),
                    assign(glue.state, Ty::I32, load(glue.handler, Ty::I32, span)),
                ],
            )),
            finally: None,
        }];
    }
    let mut body = vec![
        Stmt::Loop {
            label: glue.dispatch,
            pre_cond: None,
            body: chain,
            update: None,
            post_cond: None,
        },
        ret_false,
    ];
    if let (Some((x, fail)), Some(failed)) = (&glue.fail, failed) {
        let fail = subst(fail.clone(), *x, &load(failed, glue.error_ty, span));
        body = vec![
            Stmt::Try {
                body,
                catch: Some((
                    Some(failed),
                    vec![assign(glue.state, Ty::I32, int(-1, span)), Stmt::Expr(fail)],
                )),
                finally: None,
            },
            Stmt::Return(None),
        ];
    }

    let mut written = HashSet::default();
    for s in &body {
        writes(s, &mut written);
    }

    let params: HashSet<LocalId> = f.params.iter().copied().collect();
    let cells: HashSet<LocalId> = boxes
        .iter()
        .copied()
        .filter(|l| locals[l.0 as usize].boxed && declared.contains(l) && !params.contains(l))
        .collect();
    let by_value: HashSet<LocalId> = boxes
        .iter()
        .copied()
        .filter(|l| !cells.contains(l) && !written.contains(l) && !locals[l.0 as usize].boxed)
        .collect();
    let in_slot: HashSet<LocalId> = boxes
        .iter()
        .copied()
        .filter(|l| {
            !cells.contains(l)
                && !by_value.contains(l)
                && !locals[l.0 as usize].boxed
                && !outer_uses.contains(l)
        })
        .collect();
    for (i, &l) in boxes.iter().enumerate() {
        let home = if cells.contains(&l) {
            Home::Cell(i as u32)
        } else if by_value.contains(&l) {
            Home::Val(i as u32)
        } else if in_slot.contains(&l) {
            Home::Slot(i as u32)
        } else {
            Home::Box(i as u32)
        };
        homes.insert(l, home);
    }
    for (i, l) in locals.iter().enumerate() {
        let id = LocalId(i as u32);
        if homes.contains_key(&id) {
            continue;
        }
        step_locals.push(l.clone());
        homes.insert(id, Home::Local(LocalId(step_locals.len() as u32 - 1)));
    }
    let own_captures = f.captures.clone().unwrap_or_default();
    let remap = Remap {
        homes,
        capture_base: boxes.len() as u32,
    };

    for s in body.iter_mut() {
        remap.stmt(s);
    }

    // The step closure's captures.
    let mut captures: Vec<hir::Capture> = boxes
        .iter()
        .map(|l| hir::Capture {
            ty: locals[l.0 as usize].ty,
            boxed: !by_value.contains(l) && !in_slot.contains(l),
        })
        .collect();
    let mut values: Vec<hir::Expr> = boxes
        .iter()
        .map(|&l| {
            let kind = if cells.contains(&l) {
                ExprKind::NewCell(l)
            } else if by_value.contains(&l) || in_slot.contains(&l) {
                ExprKind::Load(Place::Local(l))
            } else {
                ExprKind::BoxOf(l)
            };
            mk(kind, locals[l.0 as usize].ty, span)
        })
        .collect();
    for (j, c) in own_captures.iter().enumerate() {
        captures.push(*c);
        values.push(if c.boxed {
            mk(ExprKind::CaptureBoxOf(j as u32), c.ty, span)
        } else {
            mk(ExprKind::Load(Place::Capture(j as u32)), c.ty, span)
        });
    }
    let step = hir::Function {
        name: format!("{} <step>", f.name),
        params: step_params,
        ret: match glue.mode {
            Mode::Gen => Ty::Bool,
            Mode::Async | Mode::AsyncGen => Ty::Void,
        },
        locals: step_locals,
        body,
        span,
        captures: Some(captures),
    };

    // The outer function: boxes for the captured variables, then the glue.
    let mut outer_body = Vec::new();
    for &l in &boxes {
        if !by_value.contains(&l) && !in_slot.contains(&l) {
            locals[l.0 as usize].boxed = true;
        }
        if params.contains(&l) {
            continue;
        }
        let ty = locals[l.0 as usize].ty;
        let init = if l == glue.handler {
            int(-1, span)
        } else {
            crate::types::stmt::zero_value(ty, span)
        };
        outer_body.push(Stmt::Let { local: l, init });
    }
    outer_body.extend(glue.prologue.iter().cloned());
    let closure = mk(
        ExprKind::Closure {
            func: step_id,
            captures: values,
        },
        glue.step_ty,
        span,
    );
    for s in &glue.epilogue {
        let mut s = s.clone();
        crate::types::hirwalk::visit_stmt_mut(&mut s, &mut |e| {
            if matches!(e.kind, ExprKind::Load(Place::Local(l)) if l == glue.step_var) {
                *e = closure.clone();
            }
        });
        outer_body.push(s);
    }
    let outer = hir::Function {
        name: f.name,
        params: f.params,
        ret: f.ret,
        locals,
        body: outer_body,
        span: f.span,
        captures: f.captures,
    };
    (outer, step)
}

fn locals_push(locals: &mut Vec<hir::Local>, name: &str, ty: Ty) -> LocalId {
    locals.push(hir::Local {
        name: name.into(),
        ty,
        boxed: false,
    });
    LocalId(locals.len() as u32 - 1)
}
