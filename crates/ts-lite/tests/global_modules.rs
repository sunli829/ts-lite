//! Global files the embedder registers as TypeScript modules
//! (`Project::global_files` naming a `Vm::register_ts_module`): their
//! declarations are global, and their code runs (a host's web globals,
//! `requestAnimationFrame`).

use std::{cell::RefCell, rc::Rc};

use ts_lite::{Project, Vm};

#[test]
fn registered_global_module() {
    let mut vm = Vm::new();
    vm.register_ts_module(
        "host:globals",
        "let frames: (() => void)[] = [];\n\
         function requestFrame(f: () => void): number { frames.push(f); return frames.length; }\n\
         function runFrames(): void { const fs = frames; frames = []; for (const f of fs) f(); }\n",
    )
    .unwrap();
    vm.set_project(Project {
        global_files: vec!["host:globals".into()],
        ..Default::default()
    });
    let out = Rc::new(RefCell::new(Vec::<String>::new()));
    let sink = out.clone();
    vm.set_console(move |_, line| sink.borrow_mut().push(line.to_owned()));
    vm.load(
        "main.ts",
        "const a = requestFrame(() => console.log(\"one\"));\n\
         const b = requestFrame(() => console.log(\"two\"));\n\
         console.log(a, b);\n\
         runFrames();\n",
    )
    .unwrap();
    assert_eq!(*out.borrow(), ["1 2", "one", "two"]);
}
