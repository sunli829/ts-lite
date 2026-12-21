//! Project loading: tsconfig `paths` mapping, global declaration files and
//! `/// <reference path>` directives (design doc 11.16 stage 2).

use tsl_diagnostics::SourceMap;
use tsl_driver::Project;

/// A fresh directory with the given files; returns its path (with `/`).
fn tree(name: &str, files: &[(&str, &str)]) -> String {
    let dir = std::env::temp_dir().join(format!("tsl-project-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (path, text) in files {
        let p = dir.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    dir.to_string_lossy().replace('\\', "/")
}

fn check(dir: &str, main: &str, project: &Project) -> Vec<String> {
    let path = format!("{dir}/main.ts");
    let mut sources = SourceMap::new();
    let file = sources.add(path, main);
    let diags =
        tsl_driver::check_project(&mut sources, file, &tsl_driver::builtin_hosts(), project);
    diags.iter().map(|d| d.message.clone()).collect()
}

#[test]
fn paths_map_bare_modules() {
    let dir = tree(
        "paths",
        &[
            (
                "lib/core/index.ts",
                "export function one(): number { return 1; }",
            ),
            ("lib/extra.tsx", "export const two: number = 2;"),
        ],
    );
    let project = Project {
        paths: vec![
            ("core".into(), vec![format!("{dir}/lib/core")]),
            ("core/*".into(), vec![format!("{dir}/lib/*")]),
        ],
        global_files: vec![],
        ..Default::default()
    };
    let main = r#"
import { one } from "core";
import { two } from "core/extra";
const n: number = one() + two;
"#;
    assert_eq!(check(&dir, main, &project), Vec::<String>::new());
    let errs = check(&dir, r#"import { one } from "nope";"#, &project);
    assert_eq!(errs.len(), 1, "{errs:?}");
}

#[test]
fn global_files_and_references() {
    let dir = tree(
        "globals",
        &[
            (
                "types/a.ts",
                "/// <reference path=\"./b.ts\" />\nfunction fromA(): number { return fromB() + 1; }",
            ),
            ("types/b.ts", "function fromB(): number { return 1; }"),
        ],
    );
    let project = Project {
        paths: vec![],
        global_files: vec![format!("{dir}/types/a.ts")],
        ..Default::default()
    };
    let main = "const n: number = fromA() + fromB();";
    assert_eq!(check(&dir, main, &project), Vec::<String>::new());
    let missing = Project {
        paths: vec![],
        global_files: vec![format!("{dir}/types/missing.ts")],
        ..Default::default()
    };
    assert_eq!(check(&dir, "const n = 1;", &missing).len(), 1);
}

#[test]
fn ambient_declarations() {
    let decls = r#"
declare function hello(name: string): string;
declare function over(a: number): number;
declare function over(a: string): string;
declare const VERSION: string;
declare class Widget {
  constructor(id: number);
  constructor(name: string);
  readonly id: number;
  get label(): string;
  set label(v: string);
  render(): void;
  static create(): Widget;
}
declare namespace util {
  function twice(n: number): number;
  const pi: number;
}
declare module "*.png" {
  const src: string;
  export default src;
}
declare module "lib" {
  export function add(a: number, b: number): number;
  export interface Point { x: number; y: number }
}
interface Loose { id: number; [key: string]: unknown }
declare const loose: Loose;
declare function untyped(x: any, ...rest: any[]): any;
declare class Phase {
  static readonly NONE: 0;
  static level: number;
  readonly NONE: 0;
}
interface Tagged extends Phase {
  tag: string;
}
declare const tagged: Tagged;
declare class Failure extends Error {
  constructor(message?: string);
  readonly name: string;
  readonly code: number;
}
"#;
    let dir = tree(
        "ambient",
        &[
            ("types/g.d.ts", decls),
            ("types/m.d.ts", "export declare function m(): number;"),
        ],
    );
    let project = Project {
        paths: vec![("m".into(), vec![format!("{dir}/types/m.d.ts")])],
        global_files: vec![format!("{dir}/types/g.d.ts")],
        ..Default::default()
    };
    let main = r#"
import logo from "./logo.png";
import { add, type Point } from "lib";
import { m } from "m";
const s: string = hello("x");
const n: number = over(1) + m();
const t: string = over("a");
const w: Widget = Widget.create();
const l: string = w.label;
const v: string = VERSION;
const k: number = util.twice(2) + util.pi;
const p: Point = { x: add(1, 2), y: 0 };
const img: string = logo;
const id: number = loose.id;
const u: unknown = untyped(1, "a", [2]);
const none: 0 = Phase.NONE;
Phase.level = 2;
const f: Error = new Failure("x");
const code: number = new Failure().code + new Phase().NONE;
const tag: string = tagged.tag;
const tagNone: 0 = tagged.NONE;
"#;
    assert_eq!(check(&dir, main, &project), Vec::<String>::new());
    let errs = check(
        &dir,
        "const a: number = hello(\"x\");\nconst w = new Widget(1);\nw.id = 2;",
        &project,
    );
    assert_eq!(errs.len(), 2, "{errs:?}");
}

#[test]
fn class_interface_merging() {
    let decls = r#"
interface PathMethods {
  moveTo(x: number, y: number): void;
}
interface Path extends PathMethods {
  closePath(): void;
}
export declare class Context {
  #private;
  readonly width: number;
}
export interface Context extends Path {
  lineWidth: number;
  arc(x: number, y: number, r: number): void;
  arc(x: number, y: number, r: number, ccw: boolean): void;
}
"#;
    let dir = tree("class_iface", &[("types/c.d.ts", decls)]);
    let project = Project {
        paths: vec![("c".into(), vec![format!("{dir}/types/c.d.ts")])],
        ..Default::default()
    };
    let main = r#"
import type { Context } from "c";
function draw(cx: Context): number {
  cx.moveTo(0, 0);
  cx.arc(1, 2, 3);
  cx.arc(1, 2, 3, true);
  cx.closePath();
  cx.lineWidth = 2;
  return cx.width + cx.lineWidth;
}
"#;
    assert_eq!(check(&dir, main, &project), Vec::<String>::new());
    let errs = check(
        &dir,
        "import type { Context } from \"c\";
function f(cx: Context): void { cx.moveTo(\"a\", 0); cx.lineTo(1, 2); }",
        &project,
    );
    assert_eq!(errs.len(), 2, "{errs:?}");
}

#[test]
fn typeof_imports() {
    // `typeof import("m").x` naming a declaration that comes later, a
    // property of an `export =` value, and a variable merged with a
    // namespace of types.
    let decls = r#"
declare module "buffer" {
  export { atob } from "@x/plain";
  const d: {
    atob: typeof import("buffer").atob;
    base: typeof import("@x/path").basename;
  };
  export default d;
}
declare module "@x/plain" {
  function atob(s: string): string;
  export { atob };
}
declare module "@x/path" {
  namespace path {
    interface PlatformPath {
      basename(p: string): string;
      sep: string;
    }
  }
  const path: path.PlatformPath;
  export = path;
}
declare module "pathx" {
  export type { PlatformPath } from "@x/path";
}
declare module "bytes" {
  export { Bytes } from "@x/bytes";
  const d: { Bytes: typeof import("bytes").Bytes };
  export default d;
}
declare module "@x/bytes" {
  interface Bytes { size: number }
  interface BytesConstructor { alloc(n: number): Bytes }
  var Bytes: BytesConstructor;
  export { Bytes };
}
"#;
    let dir = tree("typeof_imports", &[("types/g.d.ts", decls)]);
    let project = Project {
        global_files: vec![format!("{dir}/types/g.d.ts")],
        ..Default::default()
    };
    let main = r#"
import d from "buffer";
import path from "@x/path";
const s: string = d.atob("x") + d.base("y") + path.sep;
import bytes, { Bytes } from "bytes";
const b: Bytes = bytes.Bytes.alloc(1);
const n: number = Bytes.alloc(2).size + b.size;
import type { PlatformPath } from "pathx";
const pp: PlatformPath = path;
"#;
    assert_eq!(check(&dir, main, &project), Vec::<String>::new());
}

#[test]
fn import_types() {
    let dir = tree(
        "import-types",
        &[
            (
                "types/a.ts",
                "export interface Point { x: number; y: number }\n\
                 export namespace Shapes { export interface Circle { r: number } }\n\
                 export function area(r: number): number { return r * r * 3; }\n\
                 export interface Box<T> { v: T }",
            ),
            (
                "types/g.d.ts",
                "declare const origin: import(\"./a\").Point;\n\
                 declare namespace J { type Elem = import(\"./a\").Shapes.Circle; }\n\
                 declare module \"lib2\" {\n\
                   export const f: typeof import(\"./a\").area;\n\
                   export const b: import(\"./a\").Box<string>;\n\
                 }",
            ),
        ],
    );
    let project = Project {
        paths: vec![],
        global_files: vec![format!("{dir}/types/g.d.ts")],
        ..Default::default()
    };
    let main = r#"
import { f, b } from "lib2";
const p: import("./types/a").Point = { x: origin.x, y: 1 };
const c: J.Elem = { r: 2 };
const n: number = f(2);
const s: string = b.v;
"#;
    assert_eq!(check(&dir, main, &project), Vec::<String>::new());
    let errs = check(&dir, "const s: string = origin.x;", &project);
    assert_eq!(errs.len(), 1, "{errs:?}");
}

#[test]
fn reexports_in_import_types() {
    let decls = r#"
declare module "inner" {
  function createHash(a: string): number;
  interface Opts { x: number }
}
declare module "outer" {
  export { createHash } from "inner";
  export type * from "inner";
}
declare const h: typeof import("outer").createHash;
"#;
    let dir = tree("reexports", &[("types/g.d.ts", decls)]);
    let project = Project {
        paths: vec![],
        global_files: vec![format!("{dir}/types/g.d.ts")],
        ..Default::default()
    };
    let main = r#"
import { createHash, type Opts } from "outer";
const n: number = createHash("x") + h("y");
const o: Opts = { x: 1 };
"#;
    assert_eq!(check(&dir, main, &project), Vec::<String>::new());
}

#[test]
fn skip_lib_check() {
    let dir = tree(
        "skip_lib_check",
        &[(
            "types/g.d.ts",
            "declare const broken: Missing;\ndeclare const fine: number;\n",
        )],
    );
    let mut project = Project {
        global_files: vec![format!("{dir}/types/g.d.ts")],
        ..Default::default()
    };
    let main = "const n: number = fine;\n";
    assert_eq!(check(&dir, main, &project).len(), 1);
    project.skip_lib_check = true;
    assert_eq!(check(&dir, main, &project), Vec::<String>::new());
    // Errors in the program itself are still reported.
    assert_eq!(check(&dir, "const s: string = fine;\n", &project).len(), 1);
}

#[test]
fn typeof_imported_function_in_signatures() {
    let dir = tree(
        "typeof_imported_fn",
        &[(
            "types/t.d.ts",
            "export declare function open(entry: string): Promise<number>;\n",
        )],
    );
    let project = Project {
        paths: vec![("t".into(), vec![format!("{dir}/types/t.d.ts")])],
        ..Default::default()
    };
    // `App` is resolved while functions are declared, before imported
    // functions are otherwise linked.
    let main = r#"
import { open } from "t";
type App = Awaited<ReturnType<typeof open>>;
function twice(app: App): number {
  return app * 2;
}
"#;
    assert_eq!(check(&dir, main, &project), Vec::<String>::new());
}

#[test]
fn imports_hide_globals() {
    let dir = tree(
        "imports_hide_globals",
        &[
            ("types/g.d.ts", "declare var proc: { pid: number };\n"),
            (
                "types/proc.d.ts",
                "declare const p: { run(cmd: string): string };\nexport default p;\n",
            ),
        ],
    );
    let project = Project {
        paths: vec![("proc".into(), vec![format!("{dir}/types/proc.d.ts")])],
        global_files: vec![format!("{dir}/types/g.d.ts")],
        ..Default::default()
    };
    let main = "import proc from \"proc\";\nconst out: string = proc.run(\"ls\");\n";
    assert_eq!(check(&dir, main, &project), Vec::<String>::new());
}

#[test]
fn directory_imports() {
    let dir = tree(
        "directory_imports",
        &[("index.ts", "export const answer: number = 42;\n")],
    );
    std::fs::create_dir_all(format!("{dir}/sub")).unwrap();
    let main = "import { answer } from \"..\";\nimport { answer as again } from \"../\";\nconst n: number = answer + again;\n";
    let sub = format!("{dir}/sub");
    assert_eq!(check(&sub, main, &Project::default()), Vec::<String>::new());
}

#[test]
fn module_declarations_hide_globals() {
    let dir = tree(
        "module_hides_globals",
        &[(
            "types/g.d.ts",
            "declare class Thing {\n  constructor(s: string);\n}\n",
        )],
    );
    let project = Project {
        global_files: vec![format!("{dir}/types/g.d.ts")],
        ..Default::default()
    };
    let main = "export {};\nconst Thing = \"https://example.com\";\nconst t: string = Thing;\n";
    assert_eq!(check(&dir, main, &project), Vec::<String>::new());
}

/// A signature naming `typeof f` of a function without a declared result
/// whose body uses imports and module variables: resolved once they are
/// known.
#[test]
fn typeof_inferred_function_in_signature() {
    let dir = tree(
        "typeof_inferred_sig",
        &[(
            "lib.ts",
            "export class App { texts(): string[] { return [\"a\", \"bb\"]; } }\nexport async function open(path: string): Promise<App> { return new App(); }\n",
        )],
    );
    let main = "import { open } from \"./lib\";\nconst ITEM = \"item\";\nasync function openDemo(desktop = false) {\n  const app = await open(desktop ? ITEM : \"x\");\n  return app;\n}\nasync function count(app: Awaited<ReturnType<typeof openDemo>>) {\n  return app.texts().filter((t) => t.length > 1).length;\n}\nopenDemo().then(async (a) => console.log(await count(a)));\n";
    assert_eq!(check(&dir, main, &Project::default()), Vec::<String>::new());
}
