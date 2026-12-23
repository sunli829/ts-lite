//! Syntax transforms of the embedder (`Project::transforms`): run on each
//! source file's AST, before the default JSX transform.

use std::sync::Arc;

use ts_lite::{
    syntax::{
        ast::{Expr, ExprKind, JsxAttr, JsxName, Module},
        parse_expr, set_spans,
        visit::{walk_expr, VisitMut},
        SyntaxTransform,
    },
    Diagnostics, Error, FileId, Project, Transforms, Vm,
};

/// Compiles `<Shout text={e} />` to `(e).toUpperCase() + "!"`: the code is
/// parsed with a hole, given the element's span, and the app's own
/// expression is moved into the hole (keeping its span). Other elements are
/// left to the default transform.
struct Shout;

impl SyntaxTransform for Shout {
    fn transform(&self, _path: &str, _text: &str, module: &mut Module) -> Diagnostics {
        struct V(FileId);
        impl VisitMut for V {
            fn visit_expr(&mut self, e: &mut Expr) {
                walk_expr(self, e);
                let ExprKind::JsxElement(el) = &mut e.kind else {
                    return;
                };
                if !matches!(&el.name, Some(JsxName::Ident(i)) if i.name == "Shout") {
                    return;
                }
                let Some(JsxAttr::Named {
                    value: Some(text), ..
                }) = el.attrs.pop()
                else {
                    return;
                };
                let mut out = parse_expr(self.0, "(__hole).toUpperCase() + \"!\"").unwrap();
                set_spans(&mut out, el.span);
                let mut fill = Fill(Some(text));
                fill.visit_expr(&mut out);
                *e = out;
            }
        }
        struct Fill(Option<Expr>);
        impl VisitMut for Fill {
            fn visit_expr(&mut self, e: &mut Expr) {
                if matches!(&e.kind, ExprKind::Ident(i) if i.name == "__hole") {
                    if let Some(x) = self.0.take() {
                        *e = x;
                    }
                    return;
                }
                walk_expr(self, e);
            }
        }
        V(module.file).visit_module(module);
        Diagnostics::new()
    }
}

fn vm() -> Vm {
    let mut vm = Vm::new();
    vm.set_project(Project {
        transforms: Transforms(vec![Arc::new(Shout)]),
        ..Default::default()
    });
    vm
}

const PRELUDE: &str = r#"
declare namespace JSX {
  type Element = string;
}
function Box(props: { n: number }): JSX.Element {
  return "box" + props.n;
}
"#;

#[test]
fn transforms_elements_and_leaves_the_rest_to_the_default() {
    let mut vm = vm();
    let src = format!(
        "{PRELUDE}\nexport function render(name: string): string {{\n  return <Shout text={{name + \"?\"}} /> + \" \" + <Box n={{2}} />;\n}}\n"
    );
    vm.load("app.tsx", &src).unwrap();
    let render = vm.get_func::<(String,), String>("render").unwrap();
    assert_eq!(render.call(&mut vm, ("hi".into(),)).unwrap(), "HI?! box2");
}

#[test]
fn errors_in_moved_code_point_at_the_source() {
    let mut vm = vm();
    let src = format!("{PRELUDE}\nexport const s: string = <Shout text={{1 - true}} />;\n");
    let Err(Error::Compile { rendered, .. }) = vm.load("app.tsx", &src) else {
        panic!("expected a compile error");
    };
    assert!(rendered.contains("1 - true"), "{rendered}");
}
