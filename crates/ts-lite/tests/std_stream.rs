use ts_lite::{Vm, VmConfig};

fn run_both_modes(src: &str) {
    for jit in [false, true] {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            ..VmConfig::default()
        });
        // Built-in stream & core modules are pre-registered by
        // `Vm::with_config`.
        vm.load("test.ts", src)
            .and_then(|()| vm.block_on_idle())
            .unwrap_or_else(|e| panic!("failed (jit={jit}): {e}"));
    }
}

#[test]
fn stream_string_decoder_and_readline_parity() {
    run_both_modes(
        r#"
import { Readable, Writable, Transform, PassThrough } from "stream";
import { pipeline } from "stream/promises";
import { StringDecoder } from "string_decoder";
import readline from "readline";
import { Buffer } from "buffer";
import assert from "assert";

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
  transform(chunk: unknown, _enc: string, cb: (err?: Error | null, data?: unknown) => void) {
    cb(null, String(chunk).toUpperCase());
  },
});
const pass = new PassThrough();
const sink = new Writable({
  write(chunk: unknown, _enc: string, cb: (err?: Error | null) => void) {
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

#[test]
fn stream_consumers_web_streams_backpressure_and_readline_promises() {
    run_both_modes(
        r#"
import { Readable, Writable } from "stream";
import * as consumers from "stream/consumers";
import { ReadableStream, WritableStream, TransformStream } from "stream/web";
import rlPromises from "readline/promises";
import assert from "assert";

async function runAll(): Promise<void> {
  // 1. stream/consumers (text, json, buffer)
  assert.strictEqual(await consumers.text(Readable.from(["foo", "-", "bar"])), "foo-bar");
  const buf = await consumers.buffer(Readable.from(["abc", "def"]));
  assert.strictEqual(buf.toString("utf8"), "abcdef");
  const obj = await consumers.json<{ ok: boolean }>(Readable.from(['{"ok":', "true}"]));
  assert.strictEqual(obj.ok, true);

  // 2. Writable highWaterMark + "drain" backpressure + _final hook
  let drained = false;
  let finalized = false;
  const written: string[] = [];
  const slowSink = new Writable({
    highWaterMark: 4,
    write(chunk: unknown, _enc: string, cb: (err?: Error | null) => void) {
      written.push(String(chunk));
      Promise.resolve(undefined).then(() => cb(null));
    },
    final(cb: (err?: Error | null) => void) {
      finalized = true;
      cb(null);
    },
  });
  slowSink.on("drain", () => {
    drained = true;
  });
  const ok1 = slowSink.write("123456"); // exceeds highWaterMark=4
  assert.strictEqual(ok1, false);
  assert.strictEqual(slowSink.writableNeedDrain, true);
  await new Promise<void>((resolve) => {
    slowSink.on("finish", () => resolve(undefined));
    slowSink.end();
  });
  // (As in Node: no "drain" once the stream is ending.)
  assert.strictEqual(drained, false);
  assert.strictEqual(finalized, true);
  assert.deepStrictEqual(written, ["123456"]);

  // 3. WHATWG Web Streams: ReadableStream -> TransformStream -> WritableStream
  const webSrc = new ReadableStream<string>({
    start: (ctrl) => {
      ctrl.enqueue("alpha");
      ctrl.enqueue("beta");
      ctrl.close();
    },
  });
  const webTx = new TransformStream<string, string>({
    transform: (chunk, ctrl) => {
      ctrl.enqueue(chunk.toUpperCase());
    },
    flush: (ctrl) => {
      ctrl.enqueue("END");
    },
  });
  const webOut: string[] = [];
  const webDst = new WritableStream<string>({
    write: (chunk) => {
      webOut.push(chunk);
    },
  });
  await webSrc.pipeThrough(webTx).pipeTo(webDst);
  assert.deepStrictEqual(webOut, ["ALPHA", "BETA", "END"]);

  // 4. readline/promises question()
  const prompts: string[] = [];
  const outStream = new Writable({
    write(chunk: unknown, _enc: string, cb: (err?: Error | null) => void) {
      prompts.push(String(chunk));
      cb(null);
    },
  });
  const inStream = new Readable();
  const rl = rlPromises.createInterface({ input: inStream, output: outStream });
  const qPromise = rl.question("Name? ");
  inStream.push("Alice\n");
  const answer = await qPromise;
  assert.strictEqual(answer, "Alice");
  assert.deepStrictEqual(prompts, ["Name? "]);
  rl.close();
}

runAll();
"#,
    );
}
