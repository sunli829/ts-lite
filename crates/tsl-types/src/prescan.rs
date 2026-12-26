//! The names of properties that are accessors, found before anything is
//! resolved.

use tsl_diagnostics::{map::HashSet, names::MemberName};
use tsl_syntax::ast;

use super::Checker;

impl<'a> Checker<'a> {
    /// Pre-populates `accessor_names` with every property name that has a
    /// getter/setter (in any class, local class, or object literal) or is an
    /// optional method in any interface/object type, so interfaces can emit
    /// accessor-backed `get#`/`set#` dispatch before any interface is resolved.
    pub(super) fn pre_scan_accessors(&mut self, module: &ast::Module) {
        fn scan_type(te: &ast::TypeExpr, names: &mut HashSet<String>) {
            match te {
                ast::TypeExpr::Object(sigs, _) => scan_sigs(sigs, names),
                ast::TypeExpr::Array(e, _)
                | ast::TypeExpr::ReadonlyArray(e, _)
                | ast::TypeExpr::KeyOf(e, _) => scan_type(e, names),
                ast::TypeExpr::Generic { args, .. }
                | ast::TypeExpr::Union(args, _)
                | ast::TypeExpr::Intersection(args, _)
                | ast::TypeExpr::TemplateLiteral { types: args, .. } => {
                    for a in args {
                        scan_type(a, names);
                    }
                }
                ast::TypeExpr::Tuple(elems, _) => {
                    for e in elems {
                        scan_type(e.ty(), names);
                    }
                }
                ast::TypeExpr::Func { params, ret, .. }
                | ast::TypeExpr::Ctor { params, ret, .. } => {
                    for p in params {
                        scan_type(p, names);
                    }
                    scan_type(ret, names);
                }
                ast::TypeExpr::Index { object, index, .. } => {
                    scan_type(object, names);
                    scan_type(index, names);
                }
                ast::TypeExpr::Conditional {
                    check,
                    extends,
                    then,
                    else_,
                    ..
                } => {
                    scan_type(check, names);
                    scan_type(extends, names);
                    scan_type(then, names);
                    scan_type(else_, names);
                }
                ast::TypeExpr::Mapped {
                    keys,
                    as_name,
                    value,
                    ..
                } => {
                    scan_type(keys, names);
                    if let Some(a) = as_name {
                        scan_type(a, names);
                    }
                    scan_type(value, names);
                }
                ast::TypeExpr::Infer { constraint, .. } => {
                    if let Some(c) = constraint {
                        scan_type(c, names);
                    }
                }
                ast::TypeExpr::Predicate(p) => {
                    if let Some(t) = &p.ty {
                        scan_type(t, names);
                    }
                }
                ast::TypeExpr::Named(_)
                | ast::TypeExpr::Literal(..)
                | ast::TypeExpr::TypeOf(_)
                | ast::TypeExpr::TypeOfGeneric { .. }
                | ast::TypeExpr::Internal(..) => {}
            }
        }
        fn scan_sigs(sigs: &[ast::MemberSig], names: &mut HashSet<String>) {
            for sig in sigs {
                match sig {
                    ast::MemberSig::Property {
                        name, ty, optional, ..
                    } => {
                        if *optional && matches!(ty, ast::TypeExpr::Func { .. }) {
                            names.insert(name.name.clone());
                        }
                        scan_type(ty, names);
                    }
                    ast::MemberSig::Method { params, ret, .. }
                    | ast::MemberSig::Ctor { params, ret, .. } => {
                        for p in params {
                            if let Some(t) = &p.ty {
                                scan_type(t, names);
                            }
                        }
                        scan_type(ret, names);
                    }
                }
            }
        }
        fn scan_expr(e: &ast::Expr, names: &mut HashSet<String>) {
            use ast::ExprKind as E;
            match &e.kind {
                E::Object(props) => {
                    for (k, v) in props {
                        if let Some(p) = k.name.accessor_of() {
                            names.insert(p.to_string());
                        }
                        scan_expr(v, names);
                    }
                }
                E::ObjectComputed(entries) => {
                    for entry in entries {
                        match entry {
                            ast::ObjEntry::Named(k, v) => {
                                if let Some(p) = k.name.accessor_of() {
                                    names.insert(p.to_string());
                                }
                                scan_expr(v, names);
                            }
                            ast::ObjEntry::Computed(k, v) => {
                                scan_expr(k, names);
                                scan_expr(v, names);
                            }
                            ast::ObjEntry::Spread(v) => scan_expr(v, names),
                        }
                    }
                }
                E::Mapped { source, value, .. } => {
                    scan_expr(source, names);
                    scan_expr(value, names);
                }
                E::Array(xs) | E::Comma(xs) | E::Template { exprs: xs, .. } => {
                    xs.iter().for_each(|x| scan_expr(x, names));
                }
                E::Lambda(l) => match &l.body {
                    ast::LambdaBody::Expr(x) => scan_expr(x, names),
                    ast::LambdaBody::Block(b) => scan_stmts(&b.stmts, names),
                },
                E::Unary { expr: x, .. }
                | E::NonNull(x)
                | E::Chain(x)
                | E::Spread(x)
                | E::Await(x)
                | E::ConstAssert(x)
                | E::Jsx(x, _)
                | E::Instantiation { expr: x, .. }
                | E::InstanceOf { expr: x, .. }
                | E::Member { object: x, .. } => scan_expr(x, names),
                // (Compiled when parsed, see `tsl_syntax::jsx`.)
                E::JsxElement(_) => {}
                E::As { expr: x, ty } | E::Satisfies { expr: x, ty } => {
                    scan_expr(x, names);
                    scan_type(ty, names);
                }
                E::Yield { arg, .. } => {
                    if let Some(x) = arg {
                        scan_expr(x, names);
                    }
                }
                E::Binary { lhs, rhs, .. }
                | E::Logical { lhs, rhs, .. }
                | E::Assign {
                    target: lhs,
                    value: rhs,
                    ..
                }
                | E::Index {
                    object: lhs,
                    index: rhs,
                    ..
                }
                | E::InstanceOfExpr { expr: lhs, rhs } => {
                    scan_expr(lhs, names);
                    scan_expr(rhs, names);
                }
                E::Update { target, .. } => scan_expr(target, names),
                E::Call { callee, args, .. } | E::NewExpr { callee, args, .. } => {
                    scan_expr(callee, names);
                    args.iter().for_each(|x| scan_expr(x, names));
                }
                E::New { args, .. } => args.iter().for_each(|x| scan_expr(x, names)),
                E::Cond { cond, then, else_ } => {
                    scan_expr(cond, names);
                    scan_expr(then, names);
                    scan_expr(else_, names);
                }
                E::AssignPattern { value, .. } => scan_expr(value, names),
                E::Number { .. }
                | E::Bool(_)
                | E::Str(_)
                | E::BigInt(_)
                | E::Ident(_)
                | E::This
                | E::Super
                | E::Null
                | E::ClassExpr { .. } => {}
            }
        }
        fn scan_class(c: &ast::ClassDecl, names: &mut HashSet<String>) {
            for m in &c.methods {
                if let Some(p) = m.name.name.accessor_of() {
                    names.insert(p.to_string());
                }
                if let Some(b) = &m.body {
                    scan_stmts(&b.stmts, names);
                }
            }
            for f in &c.fields {
                if let Some(e) = &f.init {
                    scan_expr(e, names);
                }
            }
            if let Some(ct) = &c.ctor {
                scan_stmts(&ct.body.stmts, names);
            }
            for (_, b) in &c.static_blocks {
                scan_stmts(&b.stmts, names);
            }
        }
        fn scan_stmts(stmts: &[ast::Stmt], names: &mut HashSet<String>) {
            use ast::StmtKind as S;
            for s in stmts {
                match &s.kind {
                    S::Let { ty, init, .. } => {
                        if let Some(t) = ty {
                            scan_type(t, names);
                        }
                        if let Some(e) = init {
                            scan_expr(e, names);
                        }
                    }
                    S::LetPattern { ty, init, .. } | S::Using { ty, init, .. } => {
                        if let Some(t) = ty {
                            scan_type(t, names);
                        }
                        scan_expr(init, names);
                    }
                    S::Expr(e) | S::Throw(e) => scan_expr(e, names),
                    S::Return(Some(e)) => scan_expr(e, names),
                    S::Return(None) | S::Break(_) | S::Continue(_) | S::Empty => {}
                    S::Block(b) => scan_stmts(&b.stmts, names),
                    S::If { cond, then, else_ } => {
                        scan_expr(cond, names);
                        scan_stmts(std::slice::from_ref(then), names);
                        if let Some(el) = else_ {
                            scan_stmts(std::slice::from_ref(el), names);
                        }
                    }
                    S::While { cond, body } | S::DoWhile { body, cond } => {
                        scan_expr(cond, names);
                        scan_stmts(std::slice::from_ref(body), names);
                    }
                    S::For {
                        init,
                        cond,
                        update,
                        body,
                    } => {
                        if let Some(i) = init {
                            scan_stmts(std::slice::from_ref(i), names);
                        }
                        if let Some(c) = cond {
                            scan_expr(c, names);
                        }
                        if let Some(u) = update {
                            scan_expr(u, names);
                        }
                        scan_stmts(std::slice::from_ref(body), names);
                    }
                    S::ForOf { iterable, body, .. } => {
                        scan_expr(iterable, names);
                        scan_stmts(std::slice::from_ref(body), names);
                    }
                    S::ForIn { object, body, .. } => {
                        scan_expr(object, names);
                        scan_stmts(std::slice::from_ref(body), names);
                    }
                    S::Switch { disc, cases } => {
                        scan_expr(disc, names);
                        for c in cases {
                            if let Some(t) = &c.test {
                                scan_expr(t, names);
                            }
                            scan_stmts(&c.body, names);
                        }
                    }
                    S::Try {
                        body,
                        catch,
                        finally,
                    } => {
                        scan_stmts(&body.stmts, names);
                        if let Some(c) = catch {
                            scan_stmts(&c.body.stmts, names);
                        }
                        if let Some(f) = finally {
                            scan_stmts(&f.stmts, names);
                        }
                    }
                    S::Labeled { body, .. } => scan_stmts(std::slice::from_ref(body), names),
                    S::Function(f) => scan_stmts(&f.body.stmts, names),
                    S::LocalClass { .. } | S::LocalGenericFn { .. } | S::LocalType { .. } => {}
                }
            }
        }
        let mut names = HashSet::default();
        for item in &module.items {
            match item {
                ast::Item::Class(c) => scan_class(c, &mut names),
                ast::Item::Interface(d) => scan_sigs(&d.members, &mut names),
                ast::Item::TypeAlias { ty, .. } => scan_type(ty, &mut names),
                ast::Item::Function(f) => {
                    for p in &f.params {
                        if let Some(t) = &p.ty {
                            scan_type(t, &mut names);
                        }
                    }
                    if let Some(t) = &f.ret {
                        scan_type(t, &mut names);
                    }
                    scan_stmts(&f.body.stmts, &mut names);
                }
                ast::Item::Stmt(s) => scan_stmts(std::slice::from_ref(s), &mut names),
                _ => {}
            }
        }
        self.accessor_names.extend(names);
    }
}
