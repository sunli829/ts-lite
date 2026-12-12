use std::{path::PathBuf, process::Command, sync::OnceLock};

use ts_lite::{Vm, VmConfig};

const END_TO_END_SRC: &str = r#"
import { Buffer } from "node:buffer";
import { createHash } from "node:crypto";
import { gzipSync, gunzipSync } from "node:zlib";
import { mkdtempSync, writeFileSync, readFileSync, rmSync } from "node:fs";
import fsp from "node:fs/promises";
import path from "node:path";
import os from "node:os";
import process from "node:process";
import { URL } from "node:url";
import { EventEmitter } from "node:events";
import http, { IncomingMessage, ServerResponse } from "node:http";
import { fetch } from "node:fetch";
import assert from "node:assert/strict";

assert.deepStrictEqual(process.argv, ["tsl", "end_to_end.ts", "--ok"]);

const dir = mkdtempSync(path.join(os.tmpdir(), "tsl-all-std-"));
async function main(): Promise<void> {
  try {
    const u = new URL("https://example.com/archive?fmt=gz");
    const payload = `url=${u.href}&platform=${os.platform()}&repeat=${"abc123".repeat(20)}`;
    const gz = gzipSync(payload);
    const file = path.join(dir, "blob.gz");
    writeFileSync(file, gz);
    const disk: Buffer = readFileSync(file);
    const restored = gunzipSync(disk).toString("utf8");
    assert.strictEqual(restored, payload);

    // Async tokio::fs across static & dynamic ABI boundaries
    const asyncFile = path.join(dir, "async.txt");
    await fsp.writeFile(asyncFile, "async-abi-ok");
    const readBack = await fsp.readFile(asyncFile, "utf8");
    assert.strictEqual(readBack, "async-abi-ok");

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

    // Async Tokio + hyper HTTP server + fetch across static & dynamic ABI boundaries
    const server = http.createServer((req: IncomingMessage, res: ServerResponse) => {
      res.writeHead(200, { "content-type": "text/plain" });
      res.end("pong:" + req.url);
    });
    await new Promise<void>((resolve) => {
      server.listen(0, "127.0.0.1", () => resolve());
    });
    const addr = server.address();
    assert.ok(addr !== null);
    try {
      const resp = await fetch(`http://127.0.0.1:${addr!.port}/ping`);
      assert.strictEqual(resp.status, 200);
      assert.strictEqual(await resp.text(), "pong:/ping");
    } finally {
      await new Promise<void>((resolve) => {
        server.close(() => resolve());
      });
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}
main();
"#;

fn std_cdylib() -> &'static PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let target = workspace.join("target").join("std-dylib-tests");
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let status = Command::new(cargo)
            .args(["build", "-q", "-p", "tsl-std", "--target-dir"])
            .arg(&target)
            .current_dir(&workspace)
            .status()
            .expect("run cargo");
        assert!(status.success(), "building tsl-std cdylib failed");
        target.join("debug").join(format!(
            "{}tsl_std{}",
            std::env::consts::DLL_PREFIX,
            std::env::consts::DLL_SUFFIX
        ))
    })
}

#[test]
fn static_std_extension_end_to_end_pipeline() {
    for jit in [false, true] {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            ..VmConfig::default()
        });
        vm.set_args(vec!["tsl".into(), "end_to_end.ts".into(), "--ok".into()]);
        assert_eq!(vm.register_extension(tsl_std::entry).unwrap(), "tsl-std");
        vm.load("end_to_end.ts", END_TO_END_SRC)
            .and_then(|()| vm.block_on_idle())
            .unwrap_or_else(|e| panic!("static failed (jit={jit}): {e}"));
    }
}

#[test]
fn dynamic_std_cdylib_end_to_end_pipeline() {
    let path = std_cdylib();
    for jit in [false, true] {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            ..VmConfig::default()
        });
        vm.set_args(vec!["tsl".into(), "end_to_end.ts".into(), "--ok".into()]);
        assert_eq!(vm.load_native(path).unwrap(), "tsl-std");
        vm.load("end_to_end.ts", END_TO_END_SRC)
            .and_then(|()| vm.block_on_idle())
            .unwrap_or_else(|e| panic!("dynamic failed (jit={jit}): {e}"));
    }
}
