use ts_lite::{Vm, VmConfig};

fn run_both_modes(src: &str) {
    for jit in [false, true] {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            ..VmConfig::default()
        });
        vm.register_extension(tsl_std_fs::entry).unwrap();
        vm.register_extension(tsl_std_os::entry).unwrap();
        vm.register_extension(tsl_std_path::entry).unwrap();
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
} from "fs";
import * as fsp from "fs/promises";
import path from "path";
import os from "os";
import { Buffer } from "buffer";
import assert from "assert";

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
    await assert.rejects(async () => {
      await fsp.readFile(path.join(base, "missing.txt"), "utf8");
    }, /ENOENT/);

    // cpSync recursive + linkSync + utimesSync
    const cpDir = path.join(base, "copied-a");
    fs.cpSync(path.join(base, "a"), cpDir, { recursive: true });
    assert.strictEqual(fs.readTextFileSync(path.join(cpDir, "b", "moved.txt")), "hello");
    const hardLink = path.join(base, "hard.txt");
    fs.linkSync(f1, hardLink);
    assert.strictEqual(fs.readTextFileSync(hardLink), "hello world!");
    fs.utimesSync(hardLink, 1700000000, 1700000100);
    assert.ok(Math.abs(fs.statSync(hardLink).mtimeMs - 1700000100000) < 2000);

    // fsp.open -> FileHandle
    const fh = await fsp.open(path.join(base, "fh.txt"), "w+");
    await fh.write("handle-data", 0);
    const fhb = Buffer.alloc(11);
    const r = await fh.read(fhb, 0, 11, 0);
    assert.strictEqual(r.bytesRead, 11);
    assert.strictEqual(fhb.toString("utf8"), "handle-data");
    await fh.close();

    // createWriteStream & createReadStream
    const streamFile = path.join(base, "streamed.txt");
    await new Promise<void>((resolve, reject) => {
      const ws = fs.createWriteStream(streamFile);
      ws.on("error", reject);
      ws.on("finish", () => resolve());
      ws.write("chunk-1:");
      ws.end("chunk-2");
    });
    const streamedContent = await new Promise<string>((resolve, reject) => {
      let acc = "";
      const rs = fs.createReadStream(streamFile, { encoding: "utf8", highWaterMark: 4 });
      rs.on("error", reject);
      rs.on("data", (c: unknown) => { acc += String(c); });
      rs.on("end", () => resolve(acc));
    });
    assert.strictEqual(streamedContent, "chunk-1:chunk-2");

    // fs.watch via notify
    const watchTarget = path.join(base, "watched.txt");
    writeFileSync(watchTarget, "v1");
    let sawEvent = false;
    await new Promise<void>((resolve) => {
      let done = false;
      let timer: number = 0;
      const watcher = fs.watch(base, {}, (_ev: string, _fn: string) => {
        sawEvent = true;
        if (!done) {
          done = true;
          if (timer !== 0) {
            clearTimeout(timer);
          }
          watcher.close();
          resolve();
        }
      });
      timer = setTimeout(() => {
        if (!done) {
          done = true;
          watcher.close();
          resolve();
        }
      }, 2000);
      // (Unless an event came before: macOS also reports the write of
      // "v1" just before the watch, and the directory is removed then.)
      setTimeout(() => {
        if (!done) {
          writeFileSync(watchTarget, "v2");
        }
      }, 30);
    });
    assert.strictEqual(sawEvent, true);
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
