//! Expressions.

use oxc_ast::ast as o;
use oxc_span::GetSpan;
use tsl_diagnostics::{
    codes,
    names::{getter, setter},
    Span,
};

use super::{
    names::{dotted, well_known_symbol},
    Lowerer,
};
use crate::ast::*;

impl Lowerer {
    fn boxed(&mut self, e: &o::Expression<'_>) -> Option<Box<Expr>> {
        self.expr(e).map(Box::new)
    }

    pub(super) fn expr(&mut self, e: &o::Expression<'_>) -> Option<Expr> {
        let span = self.span(e.span());
        let kind = match e {
            o::Expression::NumericLiteral(n) => {
                let raw = n.raw.as_ref().map(|r| r.as_str()).unwrap_or("");
                let is_int =
                    n.value.fract() == 0.0 && n.value.is_finite() && !raw.contains(['.', 'e', 'E'])
                        || raw.starts_with("0x")
                        || raw.starts_with("0X")
                        || raw.starts_with("0b")
                        || raw.starts_with("0B")
                        || raw.starts_with("0o")
                        || raw.starts_with("0O");
                ExprKind::Number {
                    value: n.value,
                    is_int,
                }
            }
            o::Expression::BooleanLiteral(b) => ExprKind::Bool(b.value),
            o::Expression::StringLiteral(s) => match s.value.as_str() {
                Some(v) => ExprKind::Str(v.to_string()),
                None => {
                    self.not_implemented("strings with lone surrogates", s.span);
                    return None;
                }
            },
            o::Expression::TemplateLiteral(t) => self.lower_template(t)?,
            // ``tag<T>`a${x}b` `` calls `tag<T>(new
            // TemplateStringsArray(cooked, raw), x)`.
            o::Expression::TaggedTemplateExpression(t) => self.lower_tagged_template(t)?,
            o::Expression::Identifier(id) => {
                if id.name.as_str() == "arguments" {
                    self.arguments(id.span);
                    return None;
                }
                ExprKind::Ident(self.ident(id.name.as_str(), id.span))
            }
            o::Expression::ParenthesizedExpression(p) => return self.expr(&p.expression),
            o::Expression::UnaryExpression(u) => self.lower_unary(u)?,
            o::Expression::BinaryExpression(b) => {
                return self.lower_binary(b, span);
            }
            o::Expression::LogicalExpression(l) => {
                let op = match l.operator {
                    o::LogicalOperator::And => LogicalOp::And,
                    o::LogicalOperator::Or => LogicalOp::Or,
                    o::LogicalOperator::Coalesce => LogicalOp::Coalesce,
                };
                ExprKind::Logical {
                    op,
                    lhs: self.boxed(&l.left)?,
                    rhs: self.boxed(&l.right)?,
                }
            }
            o::Expression::ConditionalExpression(c) => ExprKind::Cond {
                cond: self.boxed(&c.test)?,
                then: self.boxed(&c.consequent)?,
                else_: self.boxed(&c.alternate)?,
            },
            o::Expression::AssignmentExpression(a) => {
                return self.lower_assign(a, span);
            }
            o::Expression::UpdateExpression(u) => self.lower_update(u)?,
            o::Expression::CallExpression(c) => self.call_expr(c)?,
            o::Expression::NewExpression(n) => self.lower_new(n)?,
            o::Expression::ThisExpression(t) if self.this_param => {
                ExprKind::Ident(self.ident("#this", t.span))
            }
            o::Expression::ThisExpression(_) => ExprKind::This,
            o::Expression::Super(_) => ExprKind::Super,
            o::Expression::PrivateFieldExpression(m) => return self.private_member(m),
            o::Expression::StaticMemberExpression(m) => self.static_member(m)?,
            o::Expression::ComputedMemberExpression(m) => return self.computed_member(m),
            o::Expression::ArrowFunctionExpression(a) => self.lower_arrow(a, span)?,
            o::Expression::FunctionExpression(f) => self.lower_function_expr(f, span)?,
            o::Expression::ClassExpression(c) => self.lower_class_expr(c)?,
            o::Expression::NullLiteral(_) => ExprKind::Null,
            // `import.meta`: the module's `{ url }`.
            o::Expression::ImportMeta(_) => ExprKind::Object(vec![(
                Ident {
                    name: "url".into(),
                    span,
                },
                Expr {
                    kind: ExprKind::Str(self.module_url.clone()),
                    span,
                },
            )]),
            // `import("./m")`: a promise of the module's namespace object, the
            // module loaded with the program (a hidden namespace import).
            o::Expression::ImportExpression(i)
                if i.options.is_none()
                    && i.phase.is_none()
                    && matches!(&i.source, o::Expression::StringLiteral(s) if s.value.as_str().is_some()) =>
            {
                let o::Expression::StringLiteral(src) = &i.source else {
                    unreachable!("a string")
                };
                let source = src.value.as_str().unwrap_or_default().to_string();
                let alias = self.import_alias(&source, src.span);
                let ident = |name: &str| Ident {
                    name: name.to_string(),
                    span,
                };
                ExprKind::Call {
                    optional: false,
                    callee: Box::new(Expr {
                        kind: ExprKind::Member {
                            object: Box::new(Expr {
                                kind: ExprKind::Ident(ident("Promise")),
                                span,
                            }),
                            property: ident("resolve"),
                            optional: false,
                        },
                        span,
                    }),
                    type_args: Vec::new(),
                    args: vec![Expr {
                        kind: ExprKind::Ident(ident(&alias)),
                        span,
                    }],
                }
            }
            o::Expression::TSNonNullExpression(n) => ExprKind::NonNull(self.boxed(&n.expression)?),
            // `x as const` preserves tuple shape on array literals.
            o::Expression::TSAsExpression(a)
                if matches!(&a.type_annotation, o::TSType::TSTypeReference(r)
                    if matches!(&r.type_name, o::TSTypeName::IdentifierReference(i) if i.name == "const")) =>
            {
                ExprKind::ConstAssert(self.boxed(&a.expression)?)
            }
            o::Expression::TSAsExpression(a) => ExprKind::As {
                expr: self.boxed(&a.expression)?,
                ty: self.type_expr(&a.type_annotation)?,
            },
            o::Expression::TSTypeAssertion(a) => ExprKind::As {
                expr: self.boxed(&a.expression)?,
                ty: self.type_expr(&a.type_annotation)?,
            },
            o::Expression::TSSatisfiesExpression(a) => ExprKind::Satisfies {
                expr: self.boxed(&a.expression)?,
                ty: self.type_expr(&a.type_annotation)?,
            },
            o::Expression::ChainExpression(c) => self.lower_chain(c, span)?,
            o::Expression::ArrayExpression(a) => self.lower_array(a)?,
            o::Expression::ObjectExpression(a) if self.mapped_key(a).is_some() => {
                self.lower_mapped_object(a)?
            }
            o::Expression::ObjectExpression(a) => {
                let has_computed = a.properties.iter().any(|p| match p {
                    o::ObjectPropertyKind::ObjectProperty(p) => {
                        self.static_property_key(&p.key).is_none()
                    }
                    _ => false,
                });
                if has_computed {
                    self.lower_object_computed(a)?
                } else {
                    self.lower_object_plain(a)?
                }
            }
            o::Expression::BigIntLiteral(b) => ExprKind::BigInt(b.value.to_string()),
            // `/p/f` is `new RegExp("p", "f")` (a new object each time, as in
            // JavaScript; the compiled expression is shared, C6b).
            o::Expression::RegExpLiteral(r) => {
                let str_expr = |text: String| Expr {
                    kind: ExprKind::Str(text),
                    span: self.span(r.span),
                };
                ExprKind::New {
                    class: Ident::prelude("RegExp", self.span(r.span)),
                    type_args: Vec::new(),
                    args: vec![
                        str_expr(r.regex.pattern.text.to_string()),
                        str_expr(r.regex.flags.to_string()),
                    ],
                }
            }
            o::Expression::AwaitExpression(a) => ExprKind::Await(self.boxed(&a.argument)?),
            o::Expression::YieldExpression(y) => ExprKind::Yield {
                arg: match &y.argument {
                    Some(a) => Some(self.boxed(a)?),
                    None => None,
                },
                delegate: y.delegate,
            },
            o::Expression::SequenceExpression(q) => {
                let mut items = Vec::new();
                for e in &q.expressions {
                    items.push(self.expr(e)?);
                }
                ExprKind::Comma(items)
            }
            o::Expression::TSInstantiationExpression(i) => ExprKind::Instantiation {
                expr: self.boxed(&i.expression)?,
                type_args: self.type_args(Some(&i.type_arguments))?,
            },
            o::Expression::JSXElement(el) => return self.jsx_element(el),
            o::Expression::JSXFragment(f) => return self.jsx_fragment(f),
            other => {
                self.not_implemented("this expression", other.span());
                return None;
            }
        };
        Some(Expr { kind, span })
    }

    /// Lowers a template literal.
    fn lower_template(&mut self, t: &o::TemplateLiteral<'_>) -> Option<ExprKind> {
        let mut quasis = Vec::new();
        for q in &t.quasis {
            match q.value.cooked.and_then(|c| c.as_str()) {
                Some(v) => quasis.push(v.to_string()),
                None => {
                    self.not_implemented("this template string", q.span);
                    return None;
                }
            }
        }
        let mut exprs = Vec::new();
        for x in &t.expressions {
            exprs.push(self.expr(x)?);
        }
        Some(ExprKind::Template { quasis, exprs })
    }

    /// Lowers a tagged template to a call with a `TemplateStringsArray`.
    fn lower_tagged_template(&mut self, t: &o::TaggedTemplateExpression<'_>) -> Option<ExprKind> {
        let type_args = self.type_args(t.type_arguments.as_deref())?;
        let mut exprs = Vec::new();
        for x in &t.quasi.expressions {
            exprs.push(self.expr(x)?);
        }
        let mut cooked = Vec::new();
        let mut raw = Vec::new();
        for q in &t.quasi.quasis {
            let r = q
                .value
                .raw
                .as_str()
                .replace("\r\n", "\n")
                .replace('\r', "\n");
            let c = q
                .value
                .cooked
                .and_then(|c| c.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| r.clone());
            cooked.push(Expr {
                kind: ExprKind::Str(c),
                span: self.span(q.span),
            });
            raw.push(Expr {
                kind: ExprKind::Str(r),
                span: self.span(q.span),
            });
        }
        let qspan = self.span(t.quasi.span);
        let tsa = Expr {
            kind: ExprKind::New {
                class: Ident::prelude("TemplateStringsArray", qspan),
                type_args: Vec::new(),
                args: vec![
                    Expr {
                        kind: ExprKind::Array(cooked),
                        span: qspan,
                    },
                    Expr {
                        kind: ExprKind::Array(raw),
                        span: qspan,
                    },
                ],
            },
            span: qspan,
        };
        let mut args = vec![tsa];
        args.extend(exprs);
        Some(ExprKind::Call {
            optional: false,
            callee: self.boxed(&t.tag)?,
            type_args,
            args,
        })
    }

    /// Lowers a unary expression.
    fn lower_unary(&mut self, u: &o::UnaryExpression<'_>) -> Option<ExprKind> {
        let op = match u.operator {
            o::UnaryOperator::UnaryNegation => UnaryOp::Neg,
            o::UnaryOperator::UnaryPlus => UnaryOp::Plus,
            o::UnaryOperator::LogicalNot => UnaryOp::Not,
            o::UnaryOperator::BitwiseNot => UnaryOp::BitNot,
            o::UnaryOperator::Typeof => UnaryOp::TypeOf,
            o::UnaryOperator::Void => UnaryOp::Void,
            o::UnaryOperator::Delete => UnaryOp::Delete,
        };
        Some(ExprKind::Unary {
            op,
            expr: self.boxed(&u.argument)?,
        })
    }

    /// Lowers a binary expression (`instanceof` included).
    fn lower_binary(&mut self, b: &o::BinaryExpression<'_>, span: Span) -> Option<Expr> {
        let kind = {
            let op = match b.operator {
                o::BinaryOperator::Addition => BinaryOp::Add,
                o::BinaryOperator::Subtraction => BinaryOp::Sub,
                o::BinaryOperator::Multiplication => BinaryOp::Mul,
                o::BinaryOperator::Division => BinaryOp::Div,
                o::BinaryOperator::Remainder => BinaryOp::Rem,
                o::BinaryOperator::Exponential => BinaryOp::Exp,
                o::BinaryOperator::ShiftLeft => BinaryOp::Shl,
                o::BinaryOperator::ShiftRight => BinaryOp::Shr,
                o::BinaryOperator::ShiftRightZeroFill => BinaryOp::UShr,
                o::BinaryOperator::BitwiseAnd => BinaryOp::BitAnd,
                o::BinaryOperator::BitwiseOR => BinaryOp::BitOr,
                o::BinaryOperator::BitwiseXOR => BinaryOp::BitXor,
                o::BinaryOperator::StrictEquality => BinaryOp::Eq,
                o::BinaryOperator::StrictInequality => BinaryOp::Ne,
                o::BinaryOperator::Equality => BinaryOp::LooseEq,
                o::BinaryOperator::Inequality => BinaryOp::LooseNe,
                o::BinaryOperator::LessThan => BinaryOp::Lt,
                o::BinaryOperator::LessEqualThan => BinaryOp::Le,
                o::BinaryOperator::GreaterThan => BinaryOp::Gt,
                o::BinaryOperator::GreaterEqualThan => BinaryOp::Ge,
                o::BinaryOperator::In => BinaryOp::In,
                o::BinaryOperator::Instanceof => {
                    let expr = self.boxed(&b.left)?;
                    if let Some(class) = dotted(&b.right) {
                        return Some(Expr {
                            kind: ExprKind::InstanceOf {
                                expr,
                                class: self.ident(&class, b.right.span()),
                            },
                            span,
                        });
                    }
                    return Some(Expr {
                        kind: ExprKind::InstanceOfExpr {
                            expr,
                            rhs: self.boxed(&b.right)?,
                        },
                        span,
                    });
                }
            };
            ExprKind::Binary {
                op,
                lhs: self.boxed(&b.left)?,
                rhs: self.boxed(&b.right)?,
            }
        };
        Some(Expr { kind, span })
    }

    /// Lowers an assignment: plain, compound, logical or to a pattern.
    fn lower_assign(&mut self, a: &o::AssignmentExpression<'_>, span: Span) -> Option<Expr> {
        use o::AssignmentOperator as A;
        let op = match a.operator {
            A::Assign => None,
            A::Addition => Some(AssignOp::Binary(BinaryOp::Add)),
            A::Subtraction => Some(AssignOp::Binary(BinaryOp::Sub)),
            A::Multiplication => Some(AssignOp::Binary(BinaryOp::Mul)),
            A::Division => Some(AssignOp::Binary(BinaryOp::Div)),
            A::Remainder => Some(AssignOp::Binary(BinaryOp::Rem)),
            A::Exponential => Some(AssignOp::Binary(BinaryOp::Exp)),
            A::ShiftLeft => Some(AssignOp::Binary(BinaryOp::Shl)),
            A::ShiftRight => Some(AssignOp::Binary(BinaryOp::Shr)),
            A::ShiftRightZeroFill => Some(AssignOp::Binary(BinaryOp::UShr)),
            A::BitwiseOR => Some(AssignOp::Binary(BinaryOp::BitOr)),
            A::BitwiseXOR => Some(AssignOp::Binary(BinaryOp::BitXor)),
            A::BitwiseAnd => Some(AssignOp::Binary(BinaryOp::BitAnd)),
            A::LogicalAnd => Some(AssignOp::Logical(LogicalOp::And)),
            A::LogicalOr => Some(AssignOp::Logical(LogicalOp::Or)),
            A::LogicalNullish => Some(AssignOp::Logical(LogicalOp::Coalesce)),
        };
        let target = match self.assign_target(&a.left)? {
            Pattern::Target(t) => t,
            pattern => {
                if op.is_some() {
                    self.not_implemented("compound assignment to a pattern", a.span);
                    return None;
                }
                return Some(Expr {
                    kind: ExprKind::AssignPattern {
                        pattern: Box::new(pattern),
                        value: self.boxed(&a.right)?,
                    },
                    span,
                });
            }
        };
        let value = self.boxed(&a.right)?;
        let (op, value) = match op {
            // `a ||= b` is `a = a || b`.
            Some(AssignOp::Logical(op)) if is_path(&target) => {
                let lhs = Box::new(target.clone());
                let kind = ExprKind::Logical {
                    op,
                    lhs,
                    rhs: value,
                };
                (None, Box::new(Expr { kind, span }))
            }
            _ => (op, value),
        };
        let kind = ExprKind::Assign {
            op,
            target: Box::new(target),
            value,
        };
        Some(Expr { kind, span })
    }

    /// Lowers `++x` / `x--`.
    fn lower_update(&mut self, u: &o::UpdateExpression<'_>) -> Option<ExprKind> {
        let target = match &u.argument {
            o::SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => Expr {
                kind: ExprKind::Ident(self.ident(id.name.as_str(), id.span)),
                span: self.span(id.span),
            },
            o::SimpleAssignmentTarget::ComputedMemberExpression(m) => self.computed_member(m)?,
            o::SimpleAssignmentTarget::StaticMemberExpression(m) => self.member_target(m)?,
            o::SimpleAssignmentTarget::PrivateFieldExpression(m) => self.private_member(m)?,
            other => {
                self.not_implemented("this update target", other.span());
                return None;
            }
        };
        Some(ExprKind::Update {
            op: match u.operator {
                o::UpdateOperator::Increment => UpdateOp::Inc,
                o::UpdateOperator::Decrement => UpdateOp::Dec,
            },
            prefix: u.prefix,
            target: Box::new(target),
        })
    }

    /// Lowers `new C(args)`.
    fn lower_new(&mut self, n: &o::NewExpression<'_>) -> Option<ExprKind> {
        if let o::Expression::Identifier(id) = &n.callee {
            match id.name.as_str() {
                "Function" => {
                    self.unsupported(
                        codes::NEW_FUNCTION,
                        "`new Function` is not supported",
                        "write the code as a normal function; to load scripts at run \
                                 time, let the Rust host call `vm.load`",
                        n.span,
                    );
                    return None;
                }
                "Proxy" => {
                    self.unsupported(
                        codes::REFLECTION,
                        "`Proxy` is not supported",
                        "use getters/setters or an explicit wrapper class",
                        n.span,
                    );
                    return None;
                }
                _ => {}
            }
        }
        let type_args = self.type_args(n.type_arguments.as_deref())?;
        let mut args = Vec::new();
        for a in &n.arguments {
            match a {
                o::Argument::SpreadElement(s) => args.push(Expr {
                    kind: ExprKind::Spread(self.boxed(&s.argument)?),
                    span: self.span(s.span),
                }),
                other => args.push(self.expr(other.to_expression())?),
            }
        }
        Some(if let Some(class) = dotted(&n.callee) {
            ExprKind::New {
                class: self.ident(&class, n.callee.span()),
                type_args,
                args,
            }
        } else {
            ExprKind::NewExpr {
                callee: self.boxed(&n.callee)?,
                type_args,
                args,
            }
        })
    }

    /// Lowers an optional chain `a?.b`.
    fn lower_chain(&mut self, c: &o::ChainExpression<'_>, span: Span) -> Option<ExprKind> {
        let inner = match &c.expression {
            o::ChainElement::CallExpression(call) => Expr {
                kind: self.call_expr(call)?,
                span,
            },
            o::ChainElement::TSNonNullExpression(n) => Expr {
                kind: ExprKind::NonNull(self.boxed(&n.expression)?),
                span,
            },
            o::ChainElement::StaticMemberExpression(m) => Expr {
                kind: self.static_member(m)?,
                span,
            },
            o::ChainElement::ComputedMemberExpression(m) => self.computed_member(m)?,
            o::ChainElement::PrivateFieldExpression(m) => self.private_member(m)?,
        };
        Some(ExprKind::Chain(Box::new(inner)))
    }

    /// Lowers an array literal.
    fn lower_array(&mut self, a: &o::ArrayExpression<'_>) -> Option<ExprKind> {
        let mut items = Vec::new();
        for el in &a.elements {
            match el {
                o::ArrayExpressionElement::SpreadElement(s) => items.push(Expr {
                    kind: ExprKind::Spread(self.boxed(&s.argument)?),
                    span: self.span(s.span),
                }),
                o::ArrayExpressionElement::Elision(e) => {
                    self.not_implemented("holes in array literals", e.span);
                    return None;
                }
                other => items.push(self.expr(other.to_expression())?),
            }
        }
        Some(ExprKind::Array(items))
    }

    /// Lowers a value-level mapped object `{ [P in keyof x]: e }`.
    fn lower_mapped_object(&mut self, a: &o::ObjectExpression<'_>) -> Option<ExprKind> {
        let (p, param, source, as_name) = self.mapped_key(a)?;
        let param = self.ident(&param.name, param.span);
        let source = Box::new(self.expr(source)?);
        let as_name = match as_name {
            Some(t) => Some(self.type_expr(t)?),
            None => None,
        };
        let value = Box::new(self.expr(&p.value)?);
        Some(ExprKind::Mapped {
            param,
            source,
            as_name,
            value,
        })
    }

    /// Lowers an object literal with computed keys.
    fn lower_object_computed(&mut self, a: &o::ObjectExpression<'_>) -> Option<ExprKind> {
        let mut entries = Vec::new();
        for p in &a.properties {
            match p {
                o::ObjectPropertyKind::ObjectProperty(p) => {
                    let value = self.expr(&p.value)?;
                    if self.static_property_key(&p.key).is_none() {
                        let Some(ke) = p.key.as_expression() else {
                            self.not_implemented("this computed property key", p.key.span());
                            return None;
                        };
                        entries.push(ObjEntry::Computed(self.expr(ke)?, value));
                    } else {
                        let name = self.property_key(&p.key)?;
                        entries.push(ObjEntry::Named(name, value));
                    }
                }
                o::ObjectPropertyKind::MethodProperty(m) => {
                    let f = &m.value;
                    if f.type_parameters.is_some() {
                        self.not_implemented("generic methods in object literals", m.span);
                        return None;
                    }
                    let mut name = self.property_key(&m.key)?;
                    match m.kind {
                        o::ObjectMethodKind::Get => name.name = getter(&name.name),
                        o::ObjectMethodKind::Set => name.name = setter(&name.name),
                        o::ObjectMethodKind::Method => {}
                    }
                    let params = self.params(&f.params)?;
                    let mut ret = match &f.return_type {
                        Some(t) => Some(self.type_expr(&t.type_annotation)?),
                        None => None,
                    };
                    if (f.r#async || f.generator) && ret.is_some() {
                        ret = self.resumable_ret(ret, f.generator, f.r#async, m.span)?;
                    }
                    let body = LambdaBody::Block(self.function_body(f.body.as_ref()?));
                    let lambda = Expr {
                        kind: ExprKind::Lambda(Box::new(Lambda {
                            name: None,
                            params,
                            ret,
                            body,
                            is_arrow: false,
                            is_async: f.r#async,
                            is_generator: f.generator,
                            span: self.span(m.span),
                        })),
                        span: self.span(m.span),
                    };
                    entries.push(ObjEntry::Named(name, lambda));
                }
                o::ObjectPropertyKind::SpreadProperty(s) => {
                    entries.push(ObjEntry::Spread(self.expr(&s.argument)?));
                }
            }
        }
        Some(ExprKind::ObjectComputed(entries))
    }

    /// Lowers an object literal with static keys.
    fn lower_object_plain(&mut self, a: &o::ObjectExpression<'_>) -> Option<ExprKind> {
        let mut props = Vec::new();
        for p in &a.properties {
            match p {
                o::ObjectPropertyKind::ObjectProperty(p) => {
                    let name = self.property_key(&p.key)?;
                    let value = self.expr(&p.value)?;
                    props.push((name, value));
                }
                // `m(x) { ... }`: a property holding a function.
                o::ObjectPropertyKind::MethodProperty(m) => {
                    let f = &m.value;
                    if f.type_parameters.is_some() {
                        self.not_implemented("generic methods in object literals", m.span);
                        return None;
                    }
                    // Accessors are recorded as `get#x` / `set#x`.
                    let mut name = self.property_key(&m.key)?;
                    match m.kind {
                        o::ObjectMethodKind::Get => name.name = getter(&name.name),
                        o::ObjectMethodKind::Set => name.name = setter(&name.name),
                        o::ObjectMethodKind::Method => {}
                    }
                    let params = self.params(&f.params)?;
                    let mut ret = match &f.return_type {
                        Some(t) => Some(self.type_expr(&t.type_annotation)?),
                        None => None,
                    };
                    if (f.r#async || f.generator) && ret.is_some() {
                        ret = self.resumable_ret(ret, f.generator, f.r#async, m.span)?;
                    }
                    let body = LambdaBody::Block(self.function_body(f.body.as_ref()?));
                    let lambda = Expr {
                        kind: ExprKind::Lambda(Box::new(Lambda {
                            name: None,
                            params,
                            ret,
                            body,
                            is_arrow: false,
                            is_async: f.r#async,
                            is_generator: f.generator,
                            span: self.span(m.span),
                        })),
                        span: self.span(m.span),
                    };
                    props.push((name, lambda));
                }
                // `...value`: recorded under the name `...`.
                o::ObjectPropertyKind::SpreadProperty(s) => {
                    let value = self.expr(&s.argument)?;
                    props.push((self.ident("...", s.span), value));
                }
            }
        }
        Some(ExprKind::Object(props))
    }

    fn call_expr(&mut self, c: &o::CallExpression<'_>) -> Option<ExprKind> {
        if let o::Expression::Identifier(id) = &c.callee {
            if id.name.as_str() == "eval" {
                self.unsupported(
                    codes::EVAL,
                    "`eval` is not supported",
                    "write the code as a normal function; to load scripts at run time, \
                         let the Rust host call `vm.load`",
                    c.span,
                );
                return None;
            }
        }
        if let o::Expression::StaticMemberExpression(m) = &c.callee {
            if self.check_reflection_call(m) {
                return None;
            }
        }
        let type_args = self.type_args(c.type_arguments.as_deref())?;
        let callee = match c.callee.without_parentheses() {
            o::Expression::ArrowFunctionExpression(a) if a.type_parameters.is_some() => {
                self.local_count += 1;
                let q = format!("#gfn#{}", self.local_count);
                let id = self.ident(&q, a.span);
                let decl = self.lower_generic_arrow(id.clone(), a, false)?;
                self.hoisted.push(Item::Function(decl));
                Box::new(Expr {
                    kind: ExprKind::Ident(id),
                    span: self.span(a.span),
                })
            }
            o::Expression::FunctionExpression(f)
                if f.type_parameters.is_some() && f.this_param.is_none() =>
            {
                self.local_count += 1;
                let q = format!("#gfn#{}", self.local_count);
                let id = self.ident(&q, f.span);
                let decl = self.lower_generic_fn_expr(id.clone(), f, false)?;
                self.hoisted.push(Item::Function(decl));
                Box::new(Expr {
                    kind: ExprKind::Ident(id),
                    span: self.span(f.span),
                })
            }
            _ => self.boxed(&c.callee)?,
        };
        let mut args = Vec::new();
        for a in &c.arguments {
            match a {
                o::Argument::SpreadElement(s) => args.push(Expr {
                    kind: ExprKind::Spread(self.boxed(&s.argument)?),
                    span: self.span(s.span),
                }),
                other => args.push(self.expr(other.to_expression())?),
            }
        }
        Some(ExprKind::Call {
            optional: c.optional,
            callee,
            type_args,
            args,
        })
    }

    fn static_member(&mut self, m: &o::StaticMemberExpression<'_>) -> Option<ExprKind> {
        if m.property.name.as_str() == "__proto__" {
            self.prototype(m.span);
            return None;
        }
        if let o::Expression::Identifier(id) = &m.object {
            if id.name.as_str() == "Reflect" {
                self.reflect(m.span);
                return None;
            }
        }
        Some(ExprKind::Member {
            object: self.boxed(&m.object)?,
            property: self.ident(m.property.name.as_str(), m.property.span),
            optional: m.optional,
        })
    }

    /// The parts of `{ [P in keyof x as N]: e }`: the property, `P`, `x`
    /// and `N` (see `mapped_rewrites`).
    #[allow(clippy::type_complexity)]
    fn mapped_key<'a, 'b>(
        &self,
        a: &'b o::ObjectExpression<'a>,
    ) -> Option<(
        &'b o::ObjectProperty<'a>,
        &'b o::IdentifierReference<'a>,
        &'b o::Expression<'a>,
        Option<&'b o::TSType<'a>>,
    )> {
        if self.mapped_keyof.is_empty() || a.properties.len() != 1 {
            return None;
        }
        let o::ObjectPropertyKind::ObjectProperty(p) = &a.properties[0] else {
            return None;
        };
        let key = p.key.as_expression()?;
        let (bin, as_name) = match key {
            o::Expression::TSAsExpression(t) => (&t.expression, Some(&t.type_annotation)),
            other => (other, None),
        };
        let o::Expression::BinaryExpression(b) = bin else {
            return None;
        };
        if b.operator != o::BinaryOperator::In {
            return None;
        }
        let o::Expression::Identifier(param) = &b.left else {
            return None;
        };
        let (right, as_name) = match (&b.right, as_name) {
            (o::Expression::TSAsExpression(t), None) => (&t.expression, Some(&t.type_annotation)),
            (r, n) => (r, n),
        };
        let o::Expression::UnaryExpression(u) = right else {
            return None;
        };
        if u.operator != o::UnaryOperator::Void || !self.mapped_keyof.contains(&u.span.start) {
            return None;
        }
        Some((p, param, &u.argument, as_name))
    }

    pub(super) fn computed_member(&mut self, m: &o::ComputedMemberExpression<'_>) -> Option<Expr> {
        // `o[Symbol.dispose]`, `o[Symbol.asyncDispose]`, `o[Symbol.iterator]`,
        // `o[Symbol.asyncIterator]`, `o[Symbol.toStringTag]`.
        if let o::Expression::StaticMemberExpression(sym) = &m.expression {
            if let Some(name) = well_known_symbol(sym) {
                return Some(Expr {
                    kind: ExprKind::Member {
                        object: self.boxed(&m.object)?,
                        property: self.ident(name, sym.span),
                        optional: m.optional,
                    },
                    span: self.span(m.span),
                });
            }
        }
        // `o["name"]` is `o.name` (also for names that are not identifiers).
        if let o::Expression::StringLiteral(s) = &m.expression {
            if let Some(name) = s.value.as_str() {
                return Some(Expr {
                    kind: ExprKind::Member {
                        object: self.boxed(&m.object)?,
                        property: self.ident(name, s.span),
                        optional: m.optional,
                    },
                    span: self.span(m.span),
                });
            }
        }
        Some(Expr {
            kind: ExprKind::Index {
                object: self.boxed(&m.object)?,
                index: self.boxed(&m.expression)?,
                optional: m.optional,
            },
            span: self.span(m.span),
        })
    }

    /// `obj.name` used as an assignment target.
    pub(super) fn member_target(&mut self, m: &o::StaticMemberExpression<'_>) -> Option<Expr> {
        let modifies_prototype = m.property.name.as_str() == "__proto__"
            || matches!(&m.object, o::Expression::StaticMemberExpression(inner)
                if inner.property.name.as_str() == "prototype");
        if modifies_prototype {
            self.prototype(m.span);
            return None;
        }
        if m.optional {
            self.not_implemented("optional chaining", m.span);
            return None;
        }
        Some(Expr {
            kind: ExprKind::Member {
                object: self.boxed(&m.object)?,
                property: self.ident(m.property.name.as_str(), m.property.span),
                optional: false,
            },
            span: self.span(m.span),
        })
    }

    /// `obj.#name` (including optional chaining `obj?.#name`).
    pub(super) fn private_member(&mut self, m: &o::PrivateFieldExpression<'_>) -> Option<Expr> {
        Some(Expr {
            kind: ExprKind::Member {
                object: self.boxed(&m.object)?,
                property: self.ident(&format!("#{}", m.field.name.as_str()), m.field.span),
                optional: m.optional,
            },
            span: self.span(m.span),
        })
    }

    /// Reports calls such as `Object.setPrototypeOf`. Returns true when a
    /// diagnostic was emitted.
    fn check_reflection_call(&mut self, m: &o::StaticMemberExpression<'_>) -> bool {
        let o::Expression::Identifier(obj) = &m.object else {
            return false;
        };
        match (obj.name.as_str(), m.property.name.as_str()) {
            ("Object", "setPrototypeOf") => self.prototype(m.span),
            _ => return false,
        }
        true
    }

    pub(super) fn prototype(&mut self, s: oxc_span::Span) {
        self.unsupported(
            codes::PROTOTYPE,
            "modifying a prototype at run time is not supported",
            "use inheritance or composition, or declare the behavior as a field of function type",
            s,
        );
    }

    fn reflect(&mut self, s: oxc_span::Span) {
        self.unsupported(
            codes::REFLECTION,
            "`Reflect` is not supported",
            "access the members directly",
            s,
        );
    }
}

/// Whether `e` is made of names, `a.b[0][k]`: evaluating it has no effects.
fn is_path(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Ident(_) | ExprKind::This | ExprKind::Str(_) | ExprKind::Number { .. } => true,
        ExprKind::Member { object, .. } => is_path(object),
        ExprKind::Index { object, index, .. } => is_path(object) && is_path(index),
        ExprKind::NonNull(x) => is_path(x),
        _ => false,
    }
}
