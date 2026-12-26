//! Compiled JSX run against a stand-in renderer (`tests/rt.ts`, which
//! builds a tree of plain nodes), its result printed.

use std::{cell::RefCell, rc::Rc, sync::Arc};

use nsh_jsx::NshJsx;
use ts_lite::{Project, Transforms, Vm};

/// Runs `app` (a `.tsx` module) and returns what it logs.
fn run(app: &str) -> Result<String, String> {
    let dir = env!("CARGO_MANIFEST_DIR").replace('\\', "/");
    let mut vm = Vm::new();
    vm.set_project(Project {
        paths: vec![
            ("nsh".into(), vec![format!("{dir}/tests/nsh.ts")]),
            ("nsh-rt".into(), vec![format!("{dir}/tests/rt.ts")]),
            ("nsh/base".into(), vec![format!("{dir}/tests/base.ts")]),
        ],
        transforms: Transforms(vec![Arc::new(NshJsx {
            runtime: "nsh-rt".into(),
            ..Default::default()
        })]),
        ..Default::default()
    });
    let out = Rc::new(RefCell::new(String::new()));
    let sink = out.clone();
    vm.set_console(move |_, line| {
        sink.borrow_mut().push_str(line);
        sink.borrow_mut().push('\n');
    });
    vm.load("app.tsx", app).map_err(|e| e.to_string())?;
    let s = out.borrow().clone();
    Ok(s)
}

const HEAD: &str = r#"import { View, Text, List } from "nsh";
import { dump, Node } from "nsh-rt";
"#;

fn check(body: &str, want: &str) {
    match run(&format!("{HEAD}{body}")) {
        Ok(got) => assert_eq!(got.trim_end(), want, "for:\n{body}"),
        Err(e) => panic!("{e}\nfor:\n{body}"),
    }
}

#[test]
fn host_elements_props_and_children() {
    check(
        r#"
let n = 0;
const root: Node = <View id="a" flag count={n} label={String(n)} onPress={() => n + 1}>
  <Text>hi {n}</Text>
</View>;
console.log(dump(root));
"#,
        r#"<view id="a" flag=true count=0 label=bound:"0" onPress=fn:1><text>"hi "{0}</text></view>"#,
    );
}

#[test]
fn components_get_getters_and_children() {
    check(
        r#"
function Card(props: { title: string; n: number; children?: any }): Node {
  const out = new Node("card");
  out.props.push(props.title + ":" + props.n);
  return out;
}
const t = { s: "x" };
let k = 2;
const c: Node = <Card title={t.s} n={k}>a</Card>;
console.log(dump(c));
const v: Node = <View><Card title="y" n={1} /><Text>z</Text></View>;
console.log(dump(v));
"#,
        "<card x:2></card>\n<view><card y:1></card>template:[\"text\",null,\"z\"]</view>",
    );
}

#[test]
fn control_flow() {
    check(
        r#"
const items = ["a", "b"];
let on = true;
const v: Node = <View>
  <Each of={items}>{(item: string) => <Text>{item}</Text>}</Each>
  <If when={on} else={<Text>no</Text>}><Text>yes</Text></If>
  <If when={!on}><Text>hidden</Text></If>
</View>;
console.log(dump(v));
"#,
        // (One insert for the run of three; `undefined` shows as nothing.)
        "<view>{[[<text>{\"a\"}</text>, <text>{\"b\"}</text>], template:[\"text\",null,\"yes\"], ]}</view>",
    );
}

#[test]
fn static_subtrees_become_templates() {
    check(
        r#"
const v: Node = <View><View style={{ flex: 1 }}><Text>hi</Text></View></View>;
console.log(dump(v));
"#,
        r#"template:["view",null,["view",{"style":{"flex":1}},["text",null,"hi"]]]"#,
    );
}

#[test]
fn local_bindings_shadow_tags() {
    check(
        r#"
function Item(props: { n: number }): Node {
  return new Node("item" + props.n);
}
function wrap(View: (props: { n: number }) => Node): Node {
  return <View n={3} />;
}
console.log(dump(wrap(Item)), dump(<Item n={1} />));
"#,
        "<item3></item3> <item1></item1>",
    );
}

#[test]
fn props_keep_the_narrowing_around_them() {
    // (`p.icon` is narrowed in the getter the prop becomes, as tsc reads
    // the source.)
    check(
        r#"
function Label(props: { name: string; size: "s" | "l" }): Node {
  const out = new Node("label");
  out.props.push(props.name + ":" + props.size);
  return out;
}
const SIZES = { small: "s", large: "l" } as const;
function Row(p: { icon?: string; size: "small" | "large" | "none" }): Node {
  return (
    <View>
      {p.icon && p.size !== "none" ? <Label name={p.icon} size={SIZES[p.size]} /> : null}
    </View>
  );
}
console.log(dump(Row({ icon: "x", size: "large" })), dump(Row({ size: "small" })));
"#,
        "<view>{fn:<label x:l></label>}</view> <view>{fn:null}</view>",
    );
}

#[test]
fn if_function_child_gets_when_type() {
    // (`entry` is `() => Entry`: `when`'s value without `null`.)
    check(
        r#"
interface Entry { emoji: string }
function Preview(p: { entry: Entry | null }): any {
  return <If when={p.entry} else={"none"}>{(entry) => entry().emoji}</If>;
}
console.log(Preview({ entry: { emoji: "x" } }), Preview({ entry: null }));
"#,
        "x none",
    );
}

fn error(body: &str) -> String {
    run(&format!("{HEAD}{body}")).unwrap_err()
}

#[test]
fn reports_what_is_wrong() {
    let e = error("const v = <view />;");
    assert!(
        e.contains("lowercase tag <view>") && e.contains("write <View>"),
        "{e}"
    );
    let e = error("const v = <Missing />;");
    assert!(e.contains("<Missing> names nothing in scope"), "{e}");
    let e = error("const v = <View>hello</View>;");
    assert!(e.contains("text in <View> is not shown"), "{e}");
    let e = error("const v = <Each of={[1]} />;");
    assert!(e.contains("<Each> takes one child"), "{e}");
}

#[test]
fn errors_in_attribute_types_point_at_the_attribute() {
    // (The checks of the props' types are generated code: their errors
    // point into the element, so a `typeof` of a constant naming the
    // function is not left unknown and the error is not lost.)
    let e = error(
        r#"import { Input } from "nsh/base";
function Find() {
  const q = () => "x";
  return <Input testID={q()} missing={q()} />;
}
const TABS = [{ value: "x", body: Find }] as const;
type Tab = (typeof TABS)[number]["value"];
function demo(): string {
  let t: Tab = "x";
  return t;
}
console.log(demo());
"#,
    );
    assert!(e.contains("no property `missing`"), "{e}");
    assert!(e.contains("app.tsx:6:"), "{e}");
    assert!(!e.contains("not known yet"), "{e}");
}
