use ts_lite::{Vm, VmConfig};

fn run_both_modes(src: &str) {
    for jit in [false, true] {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            ..VmConfig::default()
        });
        tsl_std_fs::register(&mut vm).unwrap();
        tsl_std_os::register(&mut vm).unwrap();
        tsl_std_path::register(&mut vm).unwrap();
        vm.load("test.ts", src)
            .and_then(|()| vm.block_on_idle())
            .unwrap_or_else(|e| panic!("failed (jit={jit}): {e}"));
    }
}

#[test]
fn fs_sync_and_promises_parity() {
    run_both_modes(
        r#"
import fs, {
  readFileSync,
  writeFileSync,
  appendFileSync,
  existsSync,
  statSync,
  mkdirSync,
  readdirSync,
  renameSync,
  copyFileSync,
  unlinkSync,
  rmSync,
  mkdtempSync,
  realpathSync,
  truncateSync,
  openSync,
  readSync,
  writeSync,
  fstatSync,
  closeSync,
  constants,
} from "node:fs";
import * as fsp from "node:fs/promises";
import path from "node:path";
import os from "node:os";
import { Buffer } from "node:buffer";
import assert from "node:assert/strict";

const base = mkdtempSync(path.join(os.tmpdir(), "tsl-fs-test-"));
try {
  // Sync write / read (string + Buffer) / append / stat
  const f1 = path.join(base, "hello.txt");
  writeFileSync(f1, "hello");
  appendFileSync(f1, " world!");
  assert.strictEqual(existsSync(f1), true);
  assert.strictEqual(readFileSync(f1, "utf8"), "hello world!");
  const rawBuf: Buffer = readFileSync(f1);
  assert.strictEqual(Buffer.isBuffer(rawBuf), true);
  assert.strictEqual(rawBuf.toString("utf8"), "hello world!");

  const st = statSync(f1);
  assert.strictEqual(st.isFile(), true);
  assert.strictEqual(st.isDirectory(), false);
  assert.strictEqual(st.size, 12);
  assert.ok(st.mtimeMs > 0);

  // Nested mkdir, copy, rename, readdir + withFileTypes
  const sub = path.join(base, "a", "b");
  mkdirSync(sub, { recursive: true });
  const f2 = path.join(sub, "copy.txt");
  copyFileSync(f1, f2, constants.COPYFILE_EXCL);
  assert.throws(() => copyFileSync(f1, f2, constants.COPYFILE_EXCL));

  const f3 = path.join(sub, "moved.txt");
  renameSync(f2, f3);
  assert.strictEqual(existsSync(f2), false);
  assert.strictEqual(readFileSync(f3, "utf8"), "hello world!");

  const entries: string[] = readdirSync(base);
  assert.deepStrictEqual(entries, ["a", "hello.txt"]);
  const dirents = readdirSync(base, { withFileTypes: true });
  assert.strictEqual(dirents.length, 2);
  assert.strictEqual(dirents[0].name, "a");
  assert.strictEqual(dirents[0].isDirectory(), true);
  assert.strictEqual(dirents[1].name, "hello.txt");
  assert.strictEqual(dirents[1].isFile(), true);

  // Truncate & realpath
  truncateSync(f3, 5);
  assert.strictEqual(readFileSync(f3, "utf8"), "hello");
  assert.ok(realpathSync(f3).endsWith("moved.txt"));

  // Low-level file descriptors
  const fd = openSync(path.join(base, "fd.bin"), "w+");
  const written = writeSync(fd, Buffer.from("abcdef"), 0, 6, 0);
  assert.strictEqual(written, 6);
  assert.strictEqual(fstatSync(fd).size, 6);
  const dst = Buffer.alloc(4);
  const readN = readSync(fd, dst, 0, 4, 2);
  assert.strictEqual(readN, 4);
  assert.strictEqual(dst.toString("utf8"), "cdef");
  closeSync(fd);

  // Async promises API
  async function testAsync(): Promise<void> {
    const af = path.join(base, "async.txt");
    await fsp.writeFile(af, "async-1");
    await fs.promises.appendFile(af, "-2");
    const content: string = await fsp.readFile(af, "utf8");
    assert.strictEqual(content, "async-1-2");
    const ast = await fsp.stat(af);
    assert.strictEqual(ast.size, 9);
    await fsp.unlink(af);
    assert.strictEqual(existsSync(af), false);

    // ENOENT rejection
    await assert.rejects(() => fsp.readFile(path.join(base, "missing.txt"), "utf8"), /ENOENT/);
  }

  testAsync().then(() => {
    unlinkSync(f1);
    rmSync(base, { recursive: true, force: true });
    assert.strictEqual(existsSync(base), false);
  });
} catch (e) {
  rmSync(base, { recursive: true, force: true });
  throw e;
}
"#,
    );
}
