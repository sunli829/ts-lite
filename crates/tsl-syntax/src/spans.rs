//! Replacing the spans of nodes.

use tsl_diagnostics::Span;

use crate::{ast, visit, visit::VisitMut};

/// Gives every node of `e` (expressions, statements, names, functions)
/// the span `span`: for nodes a [`SyntaxTransform`] made, whose errors
/// then point at the code they were made for.
pub fn set_spans(e: &mut ast::Expr, span: Span) {
    SetSpans(span).visit_expr(e);
}

struct SetSpans(Span);

impl VisitMut for SetSpans {
    fn visit_expr(&mut self, e: &mut ast::Expr) {
        e.span = self.0;
        match &mut e.kind {
            ast::ExprKind::Ident(i)
            | ast::ExprKind::Member { property: i, .. }
            | ast::ExprKind::InstanceOf { class: i, .. } => i.span = self.0,
            ast::ExprKind::Object(props) => {
                for (k, _) in props {
                    k.span = self.0;
                }
            }
            ast::ExprKind::ObjectComputed(entries) => {
                for entry in entries {
                    if let ast::ObjEntry::Named(k, _) = entry {
                        k.span = self.0;
                    }
                }
            }
            ast::ExprKind::JsxElement(el) => {
                el.span = self.0;
                el.type_args.iter_mut().for_each(|t| type_spans(t, self.0));
                type_spans(&mut el.elem_ty, self.0);
            }
            ast::ExprKind::As { ty, .. }
            | ast::ExprKind::Satisfies { ty, .. }
            | ast::ExprKind::Jsx(_, ty) => type_spans(ty, self.0),
            ast::ExprKind::Instantiation { type_args, .. }
            | ast::ExprKind::Call { type_args, .. }
            | ast::ExprKind::NewExpr { type_args, .. } => {
                type_args.iter_mut().for_each(|t| type_spans(t, self.0))
            }
            ast::ExprKind::New {
                class, type_args, ..
            } => {
                class.span = self.0;
                type_args.iter_mut().for_each(|t| type_spans(t, self.0));
            }
            ast::ExprKind::Mapped { param, as_name, .. } => {
                param.span = self.0;
                if let Some(t) = as_name {
                    type_spans(t, self.0);
                }
            }
            _ => {}
        }
        visit::walk_expr(self, e);
    }
    fn visit_lambda(&mut self, l: &mut ast::Lambda) {
        l.span = self.0;
        if let Some(n) = &mut l.name {
            n.span = self.0;
        }
        if let Some(t) = &mut l.ret {
            type_spans(t, self.0);
        }
        visit::walk_lambda(self, l);
    }
    fn visit_param(&mut self, p: &mut ast::Param) {
        p.span = self.0;
        p.name.span = self.0;
        if let Some(t) = &mut p.ty {
            type_spans(t, self.0);
        }
        visit::walk_param(self, p);
    }
    fn visit_block(&mut self, b: &mut ast::Block) {
        b.span = self.0;
        visit::walk_block(self, b);
    }
    fn visit_stmt(&mut self, s: &mut ast::Stmt) {
        s.span = self.0;
        match &mut s.kind {
            ast::StmtKind::Let { name, ty, .. } | ast::StmtKind::Using { name, ty, .. } => {
                name.span = self.0;
                if let Some(t) = ty {
                    type_spans(t, self.0);
                }
            }
            ast::StmtKind::LetPattern { ty: Some(t), .. } => type_spans(t, self.0),
            _ => {}
        }
        visit::walk_stmt(self, s);
    }
}

/// Gives a type expression and everything in it `span` (see [`set_spans`]).
fn type_spans(t: &mut ast::TypeExpr, span: Span) {
    use ast::TypeExpr as T;
    let all = |ts: &mut Vec<ast::TypeExpr>| ts.iter_mut().for_each(|t| type_spans(t, span));
    let params = |ps: &mut Vec<ast::TypeParam>| {
        for p in ps {
            p.name.span = span;
            for t in p.constraint.iter_mut().chain(p.default.iter_mut()) {
                type_spans(t, span);
            }
        }
    };
    let sig_params = |ps: &mut Vec<ast::Param>| {
        for p in ps {
            p.span = span;
            p.name.span = span;
            if let Some(t) = &mut p.ty {
                type_spans(t, span);
            }
        }
    };
    match t {
        T::Named(id) | T::TypeOf(id) => id.span = span,
        T::Array(e, s) | T::ReadonlyArray(e, s) | T::KeyOf(e, s) => {
            *s = span;
            type_spans(e, span);
        }
        T::Generic {
            name,
            args,
            span: s,
        }
        | T::TypeOfGeneric {
            name,
            args,
            span: s,
        } => {
            name.span = span;
            *s = span;
            all(args);
        }
        T::Object(members, s) => {
            *s = span;
            for m in members {
                match m {
                    ast::MemberSig::Property { name, ty, .. } => {
                        name.span = span;
                        type_spans(ty, span);
                    }
                    ast::MemberSig::Method {
                        name,
                        type_params,
                        params: ps,
                        ret,
                    } => {
                        name.span = span;
                        params(type_params);
                        sig_params(ps);
                        type_spans(ret, span);
                    }
                    ast::MemberSig::Ctor {
                        params: ps,
                        ret,
                        span: s,
                    } => {
                        *s = span;
                        sig_params(ps);
                        type_spans(ret, span);
                    }
                }
            }
        }
        T::Union(ts, s) | T::Intersection(ts, s) => {
            *s = span;
            all(ts);
        }
        T::Func {
            type_params,
            params: ps,
            ret,
            span: s,
            ..
        } => {
            *s = span;
            params(type_params);
            all(ps);
            type_spans(ret, span);
        }
        T::Ctor {
            params: ps,
            ret,
            span: s,
            ..
        } => {
            *s = span;
            all(ps);
            type_spans(ret, span);
        }
        T::Literal(_, s) | T::Internal(_, s) => *s = span,
        T::Tuple(elems, s) => {
            *s = span;
            for e in elems {
                match e {
                    ast::TupleElem::Required(t)
                    | ast::TupleElem::Optional(t)
                    | ast::TupleElem::Rest(t) => type_spans(t, span),
                }
            }
        }
        T::Index {
            object,
            index,
            span: s,
        } => {
            *s = span;
            type_spans(object, span);
            type_spans(index, span);
        }
        T::Conditional {
            check,
            extends,
            then,
            else_,
            span: s,
        } => {
            *s = span;
            for t in [check, extends, then, else_] {
                type_spans(t, span);
            }
        }
        T::Mapped {
            param,
            keys,
            as_name,
            value,
            span: s,
            ..
        } => {
            *s = span;
            param.span = span;
            type_spans(keys, span);
            if let Some(t) = as_name {
                type_spans(t, span);
            }
            type_spans(value, span);
        }
        T::TemplateLiteral { types, span: s, .. } => {
            *s = span;
            all(types);
        }
        T::Infer {
            name,
            constraint,
            span: s,
        } => {
            *s = span;
            name.span = span;
            if let Some(t) = constraint {
                type_spans(t, span);
            }
        }
        T::Predicate(p) => {
            p.span = span;
            p.param.span = span;
            if let Some(t) = &mut p.ty {
                type_spans(t, span);
            }
        }
    }
}
