use ts_lite::{Vm, VmConfig};

#[test]
fn register_all_end_to_end_pipeline() {
    let src = r#"
import { Buffer } from "node:buffer";
import { createHash } from "node:crypto";
import { gzipSync, gunzipSync } from "node:zlib";
import { mkdtempSync, writeFileSync, readFileSync, rmSync } from "node:fs";
import path from "node:path";
import os from "node:os";
import { URL } from "node:url";
import { EventEmitter } from "node:events";
import assert from "node:assert/strict";

const dir = mkdtempSync(path.join(os.tmpdir(), "tsl-all-std-"));
try {
  const u = new URL("https://example.com/archive?fmt=gz");
  const payload = `url=${u.href}&platform=${os.platform()}&repeat=${"abc123".repeat(20)}`;
  const gz = gzipSync(payload);
  const file = path.join(dir, "blob.gz");
  writeFileSync(file, gz);
  const disk: Buffer = readFileSync(file);
  const restored = gunzipSync(disk).toString("utf8");
  assert.strictEqual(restored, payload);
  assert.strictEqual(
    createHash("sha256").update(restored).digest("hex"),
    createHash("sha256").update(payload).digest("hex")
  );
  const ee = new EventEmitter();
  let seen = "";
  ee.once("done", (v: string) => {
    seen = v;
  });
  ee.emit("done", "ok");
  assert.strictEqual(seen, "ok");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
"#;
    for jit in [false, true] {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            ..VmConfig::default()
        });
        tsl_std::register_all(&mut vm).unwrap();
        vm.load("end_to_end.ts", src)
            .and_then(|()| vm.block_on_idle())
            .unwrap_or_else(|e| panic!("failed (jit={jit}): {e}"));
    }
}
