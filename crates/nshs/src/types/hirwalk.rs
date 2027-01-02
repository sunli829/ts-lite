//! Walking HIR expressions and statements (not looking into other
//! functions: closures are separate functions).

use crate::hir::{self as hir, ExprKind, Place};

/// Defines the walks over expressions that may be changed, and over others.
macro_rules! walks {
    ($place_exprs:ident, $children:ident, $stmt_parts:ident, $iter:ident, $as_opt:ident
     $(, $mut:tt)?) => {
        /// The expressions of a place, in evaluation order.
        pub(crate) fn $place_exprs(p: &$($mut)? Place) -> impl Iterator<Item = &$($mut)? hir::Expr> {
            let exprs = match p {
                Place::Elem { array, index } => {
                    [Some(&$($mut)? **array), Some(&$($mut)? **index)]
                }
                Place::Field { object, .. } | Place::IfaceField { object, .. } => {
                    [Some(&$($mut)? **object), None]
                }
                Place::Local(_)
                | Place::Global(_)
                | Place::Capture(_)
                | Place::CaptureSlot(_)
                | Place::CaptureBox(_)
                | Place::CaptureCell(_) => [None, None],
            };
            exprs.into_iter().flatten()
        }

        /// The direct subexpressions of `e` in evaluation order (the
        /// statements of a `Seq` are not included: see [`seq_stmts`]).
        pub(crate) fn $children(e: &$($mut)? hir::Expr) -> impl Iterator<Item = &$($mut)? hir::Expr> {
            use ExprKind as E;
            // (What is evaluated first, of a place and others, and then in a
            // list.)
            let mut place = None;
            let mut first = [None, None, None];
            let mut list = [].$iter();
            let mut fields = [].$iter();
            let mut named = [].$iter();
            match &$($mut)? e.kind {
                E::Const(_)
                | E::BoxOf(_)
                | E::CaptureBoxOf(_)
                | E::CaptureCellOf(_)
                | E::NewCell(_) => {}
                E::Load(p) | E::Update { place: p, .. } => place = Some(p),
                E::Assign { place: p, value } | E::CompoundAssign { place: p, value, .. } => {
                    place = Some(p);
                    first[0] = Some(value);
                }
                E::Unary { expr: x, .. }
                | E::Convert(x)
                | E::StrLen(x)
                | E::ArrayLen(x)
                | E::ArrayPop(x)
                | E::InstanceOf { expr: x, .. }
                | E::BoxValue(x)
                | E::UnboxValue(x)
                | E::CheckedCast(x)
                | E::Impossible(x)
                | E::DictKeys { dict: x, .. }
                | E::TypeTest { expr: x, .. }
                | E::TypeOf(x)
                | E::NonNull(x)
                | E::Deref { expr: x, .. }
                | E::Seq { value: x, .. }
                | E::CellLet { value: x, .. } => first[0] = Some(x),
                E::Binary { lhs: a, rhs: b, .. }
                | E::Compare { lhs: a, rhs: b, .. }
                | E::Logical { lhs: a, rhs: b, .. }
                | E::ValueEq { lhs: a, rhs: b, .. }
                | E::IfOpen { open: a, closed: b, .. }
                | E::StrCodePointStr { string: a, index: b }
                | E::StrCharLen { string: a, index: b }
                | E::StrIndex { string: a, index: b }
                | E::DictGet { dict: a, key: b, .. }
                | E::DictDelete { dict: a, key: b, .. }
                | E::DictHas { dict: a, key: b, .. } => first = [Some(a), Some(b), None],
                E::Cond { cond: a, then: b, else_: c }
                | E::DictSet { dict: a, key: b, value: c, .. }
                | E::Await { operand: a, subscribe: b, result: c, .. } => {
                    first = [Some(a), Some(b), Some(c)];
                }
                E::Yield { value, store, resume, .. } => {
                    first = [value.$as_opt(), store.$as_opt(), Some(resume)];
                }
                E::Concat(xs)
                | E::Call { args: xs, .. }
                | E::CallHost { args: xs, .. }
                | E::ArrayLit(xs)
                | E::New { args: xs, .. }
                | E::CallVirtual { args: xs, .. }
                | E::CallIface { args: xs, .. }
                | E::Closure { captures: xs, .. }
                | E::Math { args: xs, .. }
                | E::Intrinsic { args: xs, .. }
                | E::InstPrim { args: xs, .. } => list = xs.$iter(),
                E::ArrayPush { array: x, values: xs } | E::CallClosure { callee: x, args: xs } => {
                    first[0] = Some(x);
                    list = xs.$iter();
                }
                E::ObjectLit { fields: xs, .. } => fields = xs.$iter(),
                E::DictNew(xs) => named = xs.$iter(),
            }
            (place.into_iter().flat_map($place_exprs))
                .chain(first.into_iter().flatten().map(|x| &$($mut)? **x))
                .chain(list)
                .chain(fields.map(|f| &$($mut)? f.1))
                .chain(named.map(|f| &$($mut)? f.1))
        }

        /// The statements nested directly in `s` (bodies of `if`, loops,
        /// ...), and its expressions.
        pub(crate) fn $stmt_parts(
            s: &$($mut)? hir::Stmt,
        ) -> (
            impl Iterator<Item = &$($mut)? hir::Stmt>,
            impl Iterator<Item = &$($mut)? hir::Expr>,
        ) {
            use hir::Stmt as S;
            let mut stmts = [None, None, None];
            let mut exprs = [None, None, None];
            match s {
                S::Let { init: x, .. }
                | S::InitGlobal { init: x, .. }
                | S::Expr(x)
                | S::Throw(x)
                | S::Return(Some(x)) => exprs[0] = Some(x),
                S::If { cond, then, else_ } => {
                    exprs[0] = Some(cond);
                    stmts = [Some(then), Some(else_), None];
                }
                S::Loop { pre_cond, body, update, post_cond, .. } => {
                    exprs = [pre_cond.$as_opt(), update.$as_opt().map(|x| &$($mut)? **x), post_cond.$as_opt().map(|x| &$($mut)? **x)];
                    stmts[0] = Some(body);
                }
                S::Labeled { body, .. } | S::Block(body) => stmts[0] = Some(body),
                S::Return(None) | S::Break(_) | S::Continue(_) | S::Exhausted => {}
                S::Try { body, catch, finally } => {
                    stmts = [
                        Some(body),
                        catch.$as_opt().map(|c| &$($mut)? c.1),
                        finally.$as_opt(),
                    ];
                }
            }
            (
                stmts.into_iter().flatten().flatten(),
                exprs.into_iter().flatten(),
            )
        }
    };
}

walks!(place_exprs, children, stmt_parts, iter, as_ref);
walks!(
    place_exprs_mut,
    children_mut,
    stmt_parts_mut,
    iter_mut,
    as_mut,
    mut
);

/// The statements of a `Seq` expression.
pub(crate) fn seq_stmts(e: &hir::Expr) -> &[hir::Stmt] {
    match &e.kind {
        ExprKind::Seq { stmts, .. } => stmts,
        _ => &[],
    }
}

/// See [`seq_stmts`].
pub(crate) fn seq_stmts_mut(e: &mut hir::Expr) -> &mut [hir::Stmt] {
    match &mut e.kind {
        ExprKind::Seq { stmts, .. } => stmts,
        _ => &mut [],
    }
}

/// Whether `e` contains an `await` or `yield` (in this function).
pub(crate) fn expr_suspends(e: &hir::Expr) -> bool {
    matches!(e.kind, ExprKind::Await { .. } | ExprKind::Yield { .. })
        || seq_stmts(e).iter().any(stmt_suspends)
        || children(e).any(expr_suspends)
}

/// Whether `e` may run other code or write state: a call, an assignment, a
/// mutation of an array or dictionary, an intrinsic, `await` or `yield`
/// (see `FnCtx::fresh`).
pub(crate) fn expr_has_effect(e: &hir::Expr) -> bool {
    matches!(
        e.kind,
        ExprKind::Assign { .. }
            | ExprKind::CompoundAssign { .. }
            | ExprKind::Update { .. }
            | ExprKind::Call { .. }
            | ExprKind::CallHost { .. }
            | ExprKind::New { .. }
            | ExprKind::CallVirtual { .. }
            | ExprKind::CallIface { .. }
            | ExprKind::CallClosure { .. }
            | ExprKind::Intrinsic { .. }
            | ExprKind::InstPrim { .. }
            | ExprKind::DictSet { .. }
            | ExprKind::DictDelete { .. }
            | ExprKind::ArrayPush { .. }
            | ExprKind::ArrayPop { .. }
            | ExprKind::Await { .. }
            | ExprKind::Yield { .. }
    ) || seq_stmts(e).iter().any(stmt_has_effect)
        || children(e).any(expr_has_effect)
}

/// Whether `e` only makes a new value of constants and functions.
pub(crate) fn only_makes_value(e: &hir::Expr) -> bool {
    let makes = match &e.kind {
        ExprKind::Closure { captures, .. } => captures.is_empty(),
        ExprKind::Const(_)
        | ExprKind::ObjectLit { .. }
        | ExprKind::ArrayLit(_)
        | ExprKind::DictNew(_)
        | ExprKind::BoxValue(_) => true,
        _ => false,
    };
    makes && children(e).all(only_makes_value)
}

fn stmt_has_effect(s: &hir::Stmt) -> bool {
    let (mut stmts, mut exprs) = stmt_parts(s);
    stmts.any(stmt_has_effect) || exprs.any(expr_has_effect)
}

/// Whether `s` contains an `await` or `yield` (in this function).
pub(crate) fn stmt_suspends(s: &hir::Stmt) -> bool {
    let (mut stmts, mut exprs) = stmt_parts(s);
    stmts.any(stmt_suspends) || exprs.any(expr_suspends)
}

/// Calls `f` on every expression of `e` (pre-order, including `e` and the
/// expressions of nested statements).
pub(crate) fn visit_expr_mut(e: &mut hir::Expr, f: &mut dyn FnMut(&mut hir::Expr)) {
    f(e);
    for s in seq_stmts_mut(e) {
        visit_stmt_mut(s, f);
    }
    children_mut(e).for_each(|c| visit_expr_mut(c, f));
}

/// Calls `f` on every expression of `s` (see [`visit_expr_mut`]).
pub(crate) fn visit_stmt_mut(s: &mut hir::Stmt, f: &mut dyn FnMut(&mut hir::Expr)) {
    let (stmts, exprs) = stmt_parts_mut(s);
    for x in exprs {
        visit_expr_mut(x, f);
    }
    for st in stmts {
        visit_stmt_mut(st, f);
    }
}

/// Calls `f` on every expression of `s` (pre-order, with those of nested
/// statements).
pub(crate) fn visit_stmt(s: &hir::Stmt, f: &mut dyn FnMut(&hir::Expr)) {
    let (stmts, exprs) = stmt_parts(s);
    for x in exprs {
        visit_expr(x, f);
    }
    for st in stmts {
        visit_stmt(st, f);
    }
}

fn visit_expr(e: &hir::Expr, f: &mut dyn FnMut(&hir::Expr)) {
    f(e);
    for s in seq_stmts(e) {
        visit_stmt(s, f);
    }
    children(e).for_each(|c| visit_expr(c, f));
}
