use ts_lite::{Vm, VmConfig};

fn run_both_modes(src: &str) {
    for jit in [false, true] {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            ..VmConfig::default()
        });
        tsl_std_stream::register(&mut vm).unwrap();
        vm.load("test.ts", src)
            .and_then(|()| vm.block_on_idle())
            .unwrap_or_else(|e| panic!("failed (jit={jit}): {e}"));
    }
}

#[test]
fn stream_string_decoder_and_readline_parity() {
    run_both_modes(
        r#"
import { Readable, Writable, Transform, PassThrough } from "node:stream";
import { pipeline } from "node:stream/promises";
import { StringDecoder } from "node:string_decoder";
import readline from "node:readline";
import { Buffer } from "node:buffer";
import assert from "node:assert/strict";

// StringDecoder splitting a 3-byte UTF-8 character (€ = E2 82 AC) across chunks
const sd = new StringDecoder("utf8");
assert.strictEqual(sd.write(Buffer.from([0xe2])), "");
assert.strictEqual(sd.write(Buffer.from([0x82])), "");
assert.strictEqual(sd.write(Buffer.from([0xac])), "€");
assert.strictEqual(sd.end(), "");

// Readable -> Transform -> PassThrough -> Writable pipeline
const chunks: string[] = [];
const src = Readable.from(["hello", " ", "world"]);
const upper = new Transform({
  transform(chunk: any, _enc: string, cb: (err?: Error | null, data?: any) => void) {
    cb(null, String(chunk).toUpperCase());
  },
});
const pass = new PassThrough();
const sink = new Writable({
  write(chunk: any, _enc: string, cb: (err?: Error | null) => void) {
    chunks.push(String(chunk));
    cb(null);
  },
});

async function runStreams(): Promise<void> {
  await pipeline(src, upper, pass, sink);
  assert.strictEqual(chunks.join(""), "HELLO WORLD");

  // readline over Readable stream
  const lines: string[] = [];
  let closed = false;
  const lineSrc = Readable.from(["first\r\nsec", "ond\nthird"]);
  const rl = readline.createInterface({ input: lineSrc });
  rl.on("line", (line: string) => lines.push(line));
  await new Promise<void>((resolve) => {
    rl.on("close", () => {
      closed = true;
      resolve(undefined);
    });
  });
  assert.strictEqual(closed, true);
  assert.deepStrictEqual(lines, ["first", "second", "third"]);
}
runStreams();
"#,
    );
}
