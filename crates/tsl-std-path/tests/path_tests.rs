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
import path, { posix, win32 } from "node:path";
import posixMod from "node:path/posix";
import win32Mod from "node:path/win32";
import assert from "node:assert/strict";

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
assert.strictEqual(posix.format(pParsed), "/home/user/dir/file.txt");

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
