use ts_lite::{Vm, VmConfig};

fn run_both_modes(src: &str) {
    for jit in [false, true] {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            ..VmConfig::default()
        });
        vm.register_extension(tsl_std_path::entry).unwrap();
        vm.load("test.ts", src)
            .and_then(|()| vm.block_on_idle())
            .unwrap_or_else(|e| panic!("failed (jit={jit}): {e}"));
    }
}

#[test]
fn path_posix_and_win32_parity() {
    run_both_modes(
        r#"
import path, { posix, win32 } from "path";
import posixMod from "path/posix";
import win32Mod from "path/win32";
import assert from "assert";

// POSIX
assert.strictEqual(posix.sep, "/");
assert.strictEqual(posix.delimiter, ":");
assert.strictEqual(posixMod.join("/foo", "bar", "baz/asdf", "quux", ".."), "/foo/bar/baz/asdf");
assert.strictEqual(posix.normalize("/foo/bar//baz/asdf/quux/.."), "/foo/bar/baz/asdf");
assert.strictEqual(posix.isAbsolute("/foo/bar"), true);
assert.strictEqual(posix.isAbsolute("foo/bar"), false);
assert.strictEqual(posix.dirname("/foo/bar/baz/asdf/quux"), "/foo/bar/baz/asdf");
assert.strictEqual(posix.basename("/foo/bar/baz/asdf/quux.html"), "quux.html");
assert.strictEqual(posix.basename("/foo/bar/baz/asdf/quux.html", ".html"), "quux");
assert.strictEqual(posix.extname("index.html"), ".html");
assert.strictEqual(posix.extname("index.coffee.md"), ".md");
assert.strictEqual(posix.extname(".index"), "");
assert.strictEqual(posix.relative("/data/orandea/test/aaa", "/data/orandea/impl/bbb"), "../../impl/bbb");

const pParsed = posix.parse("/home/user/dir/file.txt");
assert.strictEqual(pParsed.root, "/");
assert.strictEqual(pParsed.dir, "/home/user/dir");
assert.strictEqual(pParsed.base, "file.txt");
assert.strictEqual(pParsed.ext, ".txt");
assert.strictEqual(pParsed.name, "file");
assert.strictEqual(posix.format({ ...pParsed }), "/home/user/dir/file.txt");

// WIN32
assert.strictEqual(win32.sep, "\\");
assert.strictEqual(win32.delimiter, ";");
assert.strictEqual(win32Mod.join("C:\\foo", "bar", "..", "baz.txt"), "C:\\foo\\baz.txt");
assert.strictEqual(win32.isAbsolute("C:\\foo"), true);
assert.strictEqual(win32.isAbsolute("\\\\server\\share"), true);
assert.strictEqual(win32.isAbsolute("foo\\bar"), false);
assert.strictEqual(win32.dirname("C:\\foo\\bar\\baz.txt"), "C:\\foo\\bar");
assert.strictEqual(win32.basename("C:\\foo\\bar\\baz.txt", ".txt"), "baz");
assert.strictEqual(win32.extname("C:\\foo\\bar\\baz.txt"), ".txt");
assert.strictEqual(win32.relative("C:\\orandea\\test\\aaa", "C:\\orandea\\impl\\bbb"), "..\\..\\impl\\bbb");

// Platform default
assert.ok(path.sep === "/" || path.sep === "\\");
assert.ok(path.isAbsolute(path.resolve("foo")));
"#,
    );
}

#[test]
fn private_native_modules_are_enforced_and_hidden_from_dts() {
    // 1. User scripts cannot import private `native:path` or `native:core`.
    for bad_import in [
        r#"import * as p from "native:path"; print(p.cwd());"#,
        r#"import { isWindows } from "native:path"; print("" + isWindows());"#,
        r#"import * as c from "native:core"; print("" + c.btoa("hi"));"#,
        r#"export * from "native:path";"#,
    ] {
        let mut vm = Vm::new();
        vm.register_extension(tsl_std_path::entry).unwrap();
        let err = vm
            .load("user.ts", bad_import)
            .expect_err("private native module import must be rejected");
        let rendered = err.to_string();
        assert!(
            rendered.contains("TSL2022"),
            "expected TSL2022 for `{bad_import}`, got:\n{rendered}"
        );
    }

    // 2. Unrelated virtual TS modules also cannot import `native:path`.
    {
        let mut vm = Vm::new();
        vm.register_extension(tsl_std_path::entry).unwrap();
        vm.register_ts_module(
            "rogue",
            r#"import * as p from "native:path"; export function leak(): string { return p.cwd(); }"#,
        )
        .unwrap();
        let err = vm
            .load("main.ts", r#"import { leak } from "rogue"; leak();"#)
            .expect_err("unrelated virtual module must not import native:path");
        assert!(
            err.to_string().contains("TSL2022"),
            "expected TSL2022, got:\n{err}"
        );
    }

    // 3. Private native modules are omitted from public host declarations (`tsl
    //    dts`).
    {
        let mut vm = Vm::new();
        vm.register_extension(tsl_std_path::entry).unwrap();
        let dts = vm.host_declarations();
        assert!(
            !dts.contains("native:path"),
            "native:path leaked into dts:\n{dts}"
        );
        assert!(
            !dts.contains("native:core"),
            "native:core leaked into dts:\n{dts}"
        );
    }
}
