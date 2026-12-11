use ts_lite::{Vm, VmConfig};

fn run_both_modes(src: &str) {
    for jit in [false, true] {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            ..VmConfig::default()
        });
        tsl_std_zlib::register(&mut vm).unwrap();
        vm.load("test.ts", src)
            .and_then(|()| vm.block_on_idle())
            .unwrap_or_else(|e| panic!("failed (jit={jit}): {e}"));
    }
}

#[test]
fn zlib_node_interop_and_roundtrip() {
    run_both_modes(
        r#"
import zlib, {
  gzipSync,
  gunzipSync,
  deflateSync,
  inflateSync,
  deflateRawSync,
  inflateRawSync,
  unzipSync,
  crc32,
  gzip,
  gunzip,
} from "node:zlib";
import { Buffer } from "node:buffer";
import assert from "node:assert/strict";

const sample = "The quick brown fox jumps over the lazy dog. ".repeat(10);

// Exact Node.js v22.12.0 CRC-32
assert.strictEqual(crc32("hello world"), 222957957);
assert.strictEqual(crc32(" world", crc32("hello")), 222957957);

// Decompress exact payloads produced by Node.js v22.12.0!
const nodeGzip = Buffer.from(
  "1f8b080000000000000a0bc94855282ccd4cce56482aca2fcf5348cbaf50c82acd2d2856c82f4b2d5228c94855c849acaa5448c94fd7530819553cf81403008b1809e8c2010000",
  "hex"
);
const nodeDeflate = Buffer.from(
  "789c0bc94855282ccd4cce56482aca2fcf5348cbaf50c82acd2d2856c82f4b2d5228c94855c849acaa5448c94fd7530819553cf8140300a4b3a187",
  "hex"
);
const nodeDeflateRaw = Buffer.from(
  "0bc94855282ccd4cce56482aca2fcf5348cbaf50c82acd2d2856c82f4b2d5228c94855c849acaa5448c94fd7530819553cf8140300",
  "hex"
);

assert.strictEqual(gunzipSync(nodeGzip).toString("utf8"), sample);
assert.strictEqual(inflateSync(nodeDeflate).toString("utf8"), sample);
assert.strictEqual(inflateRawSync(nodeDeflateRaw).toString("utf8"), sample);
assert.strictEqual(unzipSync(nodeGzip).toString("utf8"), sample);
assert.strictEqual(unzipSync(nodeDeflate).toString("utf8"), sample);

// Compress & roundtrip (confirming real compression ratio!)
const gz = gzipSync(sample);
assert.ok(gz.length < sample.length / 3);
assert.strictEqual(gunzipSync(gz).toString("utf8"), sample);

const df = deflateSync(sample);
assert.ok(df.length < sample.length / 3);
assert.strictEqual(inflateSync(df).toString("utf8"), sample);

const raw = deflateRawSync(sample);
assert.strictEqual(inflateRawSync(raw).toString("utf8"), sample);

// Empty input
assert.strictEqual(gunzipSync(gzipSync("")).toString("utf8"), "");
assert.strictEqual(inflateSync(deflateSync("")).toString("utf8"), "");

// Async callback API
let asyncDone = false;
gzip("async zlib test payload ".repeat(8), (err: Error | null, compressed: Buffer) => {
  assert.strictEqual(err, null);
  gunzip(compressed, (err2: Error | null, plain: Buffer) => {
    assert.strictEqual(err2, null);
    assert.strictEqual(plain.toString("utf8"), "async zlib test payload ".repeat(8));
    asyncDone = true;
  });
});

setTimeout(() => {
  assert.strictEqual(asyncDone, true);
}, 50);
assert.strictEqual(zlib.constants.Z_BEST_COMPRESSION, 9);
"#,
    );
}
