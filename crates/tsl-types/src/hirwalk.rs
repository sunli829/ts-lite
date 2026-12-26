//! Walking HIR expressions and statements (not looking into other
//! functions: closures are separate functions).

use tsl_hir::{self as hir, ExprKind, Place};

/// The expressions of a place, in evaluation order.
pub(crate) fn place_exprs_mut(p: &mut Place) -> Vec<&mut hir::Expr> {
    match p {
        Place::Elem { array, index } => vec![&mut **array, &mut **index],
        Place::Field { object, .. } | Place::IfaceField { object, .. } => vec![&mut **object],
        Place::Local(_)
        | Place::Global(_)
        | Place::Capture(_)
        | Place::CaptureSlot(_)
        | Place::CaptureBox(_)
        | Place::CaptureCell(_) => Vec::new(),
    }
}

fn place_exprs(p: &Place) -> Vec<&hir::Expr> {
    match p {
        Place::Elem { array, index } => vec![&**array, &**index],
        Place::Field { object, .. } | Place::IfaceField { object, .. } => vec![&**object],
        Place::Local(_)
        | Place::Global(_)
        | Place::Capture(_)
        | Place::CaptureSlot(_)
        | Place::CaptureBox(_)
        | Place::CaptureCell(_) => Vec::new(),
    }
}

/// The direct subexpressions of `e` in evaluation order (the statements of
/// a `Seq` are not included: see [`seq_stmts_mut`]).
pub(crate) fn children_mut(e: &mut hir::Expr) -> Vec<&mut hir::Expr> {
    use ExprKind as E;
    match &mut e.kind {
        E::Const(_) | E::BoxOf(_) | E::CaptureBoxOf(_) | E::CaptureCellOf(_) | E::NewCell(_) => {
            Vec::new()
        }
        E::Load(p) => place_exprs_mut(p),
        E::Binary { lhs, rhs, .. }
        | E::Compare { lhs, rhs, .. }
        | E::Logical { lhs, rhs, .. }
        | E::ValueEq { lhs, rhs, .. } => vec![&mut **lhs, &mut **rhs],
        E::Unary { expr: x, .. }
        | E::Convert(x)
        | E::StrLen(x)
        | E::ArrayLen(x)
        | E::ArrayPop(x)
        | E::InstanceOf { expr: x, .. }
        | E::BoxValue(x)
        | E::UnboxValue(x)
        | E::CheckedCast(x)
        | E::DictKeys(x)
        | E::TypeTest { expr: x, .. }
        | E::TypeOf(x)
        | E::NonNull(x)
        | E::Deref { expr: x, .. } => vec![&mut **x],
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
        | E::InstPrim { args: xs, .. } => xs.iter_mut().collect(),
        E::Assign { place, value } | E::CompoundAssign { place, value, .. } => {
            let mut v = place_exprs_mut(place);
            v.push(&mut **value);
            v
        }
        E::Update { place, .. } => place_exprs_mut(place),
        E::Cond { cond, then, else_ } => vec![&mut **cond, &mut **then, &mut **else_],
        E::StrCodePointStr { string, index }
        | E::StrCharLen { string, index }
        | E::StrIndex { string, index } => vec![&mut **string, &mut **index],
        E::ArrayPush { array, values } => {
            let mut v = vec![&mut **array];
            v.extend(values.iter_mut());
            v
        }
        E::CallClosure { callee, args } => {
            let mut v = vec![&mut **callee];
            v.extend(args.iter_mut());
            v
        }
        E::DictNew(fields) => fields.iter_mut().map(|f| &mut f.1).collect(),
        E::DictGet { dict, key } | E::DictDelete { dict, key } | E::DictHas { dict, key } => {
            vec![&mut **dict, &mut **key]
        }
        E::DictSet { dict, key, value } => vec![&mut **dict, &mut **key, &mut **value],
        E::Seq { value, .. } => vec![&mut **value],
        E::CellLet { value, .. } => vec![&mut **value],
        E::ObjectLit { fields, .. } => fields.iter_mut().map(|f| &mut f.1).collect(),
        E::Await {
            operand,
            subscribe,
            result,
            ..
        } => vec![&mut **operand, &mut **subscribe, &mut **result],
        E::Yield {
            value,
            store,
            resume,
            ..
        } => value
            .iter_mut()
            .chain(store.iter_mut())
            .chain(std::iter::once(resume))
            .map(|x| &mut **x)
            .collect(),
    }
}

/// The direct subexpressions of `e` (see [`children_mut`]).
pub(crate) fn children(e: &hir::Expr) -> Vec<&hir::Expr> {
    use ExprKind as E;
    match &e.kind {
        E::Const(_) | E::BoxOf(_) | E::CaptureBoxOf(_) | E::CaptureCellOf(_) | E::NewCell(_) => {
            Vec::new()
        }
        E::Load(p) => place_exprs(p),
        E::Binary { lhs, rhs, .. }
        | E::Compare { lhs, rhs, .. }
        | E::Logical { lhs, rhs, .. }
        | E::ValueEq { lhs, rhs, .. } => vec![&**lhs, &**rhs],
        E::Unary { expr: x, .. }
        | E::Convert(x)
        | E::StrLen(x)
        | E::ArrayLen(x)
        | E::ArrayPop(x)
        | E::InstanceOf { expr: x, .. }
        | E::BoxValue(x)
        | E::UnboxValue(x)
        | E::CheckedCast(x)
        | E::DictKeys(x)
        | E::TypeTest { expr: x, .. }
        | E::TypeOf(x)
        | E::NonNull(x)
        | E::Deref { expr: x, .. } => vec![&**x],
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
        | E::InstPrim { args: xs, .. } => xs.iter().collect(),
        E::Assign { place, value } | E::CompoundAssign { place, value, .. } => {
            let mut v = place_exprs(place);
            v.push(&**value);
            v
        }
        E::Update { place, .. } => place_exprs(place),
        E::Cond { cond, then, else_ } => vec![&**cond, &**then, &**else_],
        E::StrCodePointStr { string, index }
        | E::StrCharLen { string, index }
        | E::StrIndex { string, index } => vec![&**string, &**index],
        E::ArrayPush { array, values } => {
            let mut v = vec![&**array];
            v.extend(values.iter());
            v
        }
        E::CallClosure { callee, args } => {
            let mut v = vec![&**callee];
            v.extend(args.iter());
            v
        }
        E::DictNew(fields) => fields.iter().map(|f| &f.1).collect(),
        E::DictGet { dict, key } | E::DictDelete { dict, key } | E::DictHas { dict, key } => {
            vec![&**dict, &**key]
        }
        E::DictSet { dict, key, value } => vec![&**dict, &**key, &**value],
        E::Seq { value, .. } => vec![&**value],
        E::CellLet { value, .. } => vec![&**value],
        E::ObjectLit { fields, .. } => fields.iter().map(|f| &f.1).collect(),
        E::Await {
            operand,
            subscribe,
            result,
            ..
        } => vec![&**operand, &**subscribe, &**result],
        E::Yield {
            value,
            store,
            resume,
            ..
        } => value
            .iter()
            .chain(store.iter())
            .chain(std::iter::once(resume))
            .map(|x| &**x)
            .collect(),
    }
}

/// The statements nested directly in `s` (bodies of `if`, loops, ...),
/// and its expressions.
pub(crate) fn stmt_parts_mut(s: &mut hir::Stmt) -> (Vec<&mut hir::Stmt>, Vec<&mut hir::Expr>) {
    use hir::Stmt as S;
    match s {
        S::Let { init, .. } | S::InitGlobal { init, .. } => (Vec::new(), vec![init]),
        S::Expr(x) | S::Throw(x) => (Vec::new(), vec![x]),
        S::Return(x) => (Vec::new(), x.iter_mut().collect()),
        S::If { cond, then, else_ } => (
            then.iter_mut().chain(else_.iter_mut()).collect(),
            vec![cond],
        ),
        S::Loop {
            pre_cond,
            body,
            update,
            post_cond,
            ..
        } => (
            body.iter_mut().collect(),
            pre_cond
                .iter_mut()
                .chain(update.iter_mut())
                .chain(post_cond.iter_mut())
                .collect(),
        ),
        S::Labeled { body, .. } | S::Block(body) => (body.iter_mut().collect(), Vec::new()),
        S::Break(_) | S::Continue(_) | S::Exhausted => (Vec::new(), Vec::new()),
        S::Try {
            body,
            catch,
            finally,
        } => (
            body.iter_mut()
                .chain(catch.iter_mut().flat_map(|c| c.1.iter_mut()))
                .chain(finally.iter_mut().flatten())
                .collect(),
            Vec::new(),
        ),
    }
}

/// See [`stmt_parts_mut`].
pub(crate) fn stmt_parts(s: &hir::Stmt) -> (Vec<&hir::Stmt>, Vec<&hir::Expr>) {
    use hir::Stmt as S;
    match s {
        S::Let { init, .. } | S::InitGlobal { init, .. } => (Vec::new(), vec![init]),
        S::Expr(x) | S::Throw(x) => (Vec::new(), vec![x]),
        S::Return(x) => (Vec::new(), x.iter().collect()),
        S::If { cond, then, else_ } => (then.iter().chain(else_.iter()).collect(), vec![cond]),
        S::Loop {
            pre_cond,
            body,
            update,
            post_cond,
            ..
        } => (
            body.iter().collect(),
            pre_cond
                .iter()
                .chain(update.iter())
                .chain(post_cond.iter())
                .collect(),
        ),
        S::Labeled { body, .. } | S::Block(body) => (body.iter().collect(), Vec::new()),
        S::Break(_) | S::Continue(_) | S::Exhausted => (Vec::new(), Vec::new()),
        S::Try {
            body,
            catch,
            finally,
        } => (
            body.iter()
                .chain(catch.iter().flat_map(|c| c.1.iter()))
                .chain(finally.iter().flatten())
                .collect(),
            Vec::new(),
        ),
    }
}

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
        || children(e).into_iter().any(expr_suspends)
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
        || children(e).into_iter().any(expr_has_effect)
}

fn stmt_has_effect(s: &hir::Stmt) -> bool {
    let (stmts, exprs) = stmt_parts(s);
    stmts.into_iter().any(stmt_has_effect) || exprs.into_iter().any(expr_has_effect)
}

/// Whether `s` contains an `await` or `yield` (in this function).
pub(crate) fn stmt_suspends(s: &hir::Stmt) -> bool {
    let (stmts, exprs) = stmt_parts(s);
    stmts.into_iter().any(stmt_suspends) || exprs.into_iter().any(expr_suspends)
}

/// Calls `f` on every expression of `e` (pre-order, including `e` and the
/// expressions of nested statements).
pub(crate) fn visit_expr_mut(e: &mut hir::Expr, f: &mut dyn FnMut(&mut hir::Expr)) {
    f(e);
    for s in seq_stmts_mut(e) {
        visit_stmt_mut(s, f);
    }
    for c in children_mut(e) {
        visit_expr_mut(c, f);
    }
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
    for c in children(e) {
        visit_expr(c, f);
    }
}
