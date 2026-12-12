use ts_lite::{Vm, VmConfig};

fn run_both_modes(src: &str) {
    for jit in [false, true] {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            ..VmConfig::default()
        });
        vm.register_extension(tsl_std_core::entry).unwrap();
        // Idempotent second call must succeed cleanly.
        vm.register_extension(tsl_std_core::entry).unwrap();
        vm.load("test.ts", src)
            .and_then(|()| vm.block_on_idle())
            .unwrap_or_else(|e| panic!("failed (jit={jit}): {e}"));
    }
}

#[test]
fn buffer_full_parity() {
    run_both_modes(
        r#"
import { Buffer, atob, btoa } from "node:buffer";
import bufMod from "buffer";
import assert from "node:assert/strict";

assert.strictEqual(Buffer === bufMod.Buffer, true);
assert.strictEqual(Buffer.isEncoding("utf8"), true);
assert.strictEqual(Buffer.isEncoding("base64url"), true);
assert.strictEqual(Buffer.isEncoding("nope"), false);

const b1 = Buffer.from("Hello, 世界!");
assert.strictEqual(Buffer.isBuffer(b1), true);
assert.strictEqual(Buffer.isBuffer("nope"), false);
assert.strictEqual(b1.length, 14);
assert.strictEqual(Buffer.byteLength("Hello, 世界!", "utf8"), 14);
assert.strictEqual(b1.toString("utf8"), "Hello, 世界!");
assert.strictEqual(b1.toString("utf8", 0, 5), "Hello");
assert.strictEqual(b1.toString("hex"), "48656c6c6f2c20e4b896e7958c21");
assert.strictEqual(Buffer.from(b1.toString("hex"), "hex").toString("utf8"), "Hello, 世界!");

const b64 = b1.toString("base64");
assert.strictEqual(b64, "SGVsbG8sIOS4lueVjCE=");
assert.strictEqual(Buffer.from(b64, "base64").equals(b1), true);

const b64u = Buffer.from([251, 255, 254]).toString("base64url");
assert.strictEqual(b64u, "-__-");
assert.strictEqual(Buffer.from(b64u, "base64url").toString("hex"), "fbfffe");

assert.strictEqual(btoa("hello world"), "aGVsbG8gd29ybGQ=");
assert.strictEqual(atob("aGVsbG8gd29ybGQ="), "hello world");

// Alloc, fill, concat, slice, copy, indexOf
const a = Buffer.alloc(6, "ab");
assert.strictEqual(a.toString("utf8"), "ababab");
const c = Buffer.concat([Buffer.from("foo"), Buffer.from("bar")]);
assert.strictEqual(c.toString(), "foobar");
assert.strictEqual(c.slice(2, 5).toString(), "oba");
assert.strictEqual(c.indexOf("ba"), 3);
assert.strictEqual(c.lastIndexOf("o"), 2);
assert.strictEqual(c.includes("oob"), true);
assert.strictEqual(c.includes("xyz"), false);

const dst = Buffer.alloc(6);
assert.strictEqual(c.copy(dst, 1, 1, 5), 4);
assert.strictEqual(dst.toString("utf8", 1, 5), "ooba");

// Numeric reads/writes & endianness & swaps
const num = Buffer.alloc(24);
num.writeUInt8(255, 0);
num.writeInt8(-42, 1);
num.writeUInt16LE(0x1234, 2);
num.writeUInt16BE(0x1234, 4);
num.writeInt16LE(-12345, 6);
num.writeUInt32LE(0xdeadbeef, 8);
num.writeInt32BE(-123456789, 12);
num.writeDoubleBE(3.141592653589793, 16);

assert.strictEqual(num.readUInt8(0), 255);
assert.strictEqual(num.readInt8(1), -42);
assert.strictEqual(num.readUInt16LE(2), 0x1234);
assert.strictEqual(num.readUInt16BE(4), 0x1234);
assert.strictEqual(num.readInt16LE(6), -12345);
assert.strictEqual(num.readUInt32LE(8), 0xdeadbeef);
assert.strictEqual(num.readInt32BE(12), -123456789);
assert.strictEqual(num.readDoubleBE(16), 3.141592653589793);

const sw = Buffer.from([1, 2, 3, 4]);
sw.swap16();
assert.strictEqual(sw.toString("hex"), "02010403");
sw.swap32();
assert.strictEqual(sw.toString("hex"), "03040102");

// Compare
assert.strictEqual(Buffer.compare(Buffer.from("abc"), Buffer.from("abd")), -1);
assert.strictEqual(Buffer.compare(Buffer.from("abc"), Buffer.from("abc")), 0);
assert.strictEqual(Buffer.compare(Buffer.from("abd"), Buffer.from("abc")), 1);
"#,
    );
}

#[test]
fn events_full_parity() {
    run_both_modes(
        r#"
import { EventEmitter, once } from "node:events";
import DefaultEE from "events";
import assert from "node:assert/strict";

assert.strictEqual(EventEmitter === DefaultEE, true);

class Counter extends EventEmitter {
  total: number = 0;
}

const ee = new Counter();
const log: string[] = [];
const l1 = (x: any) => {
  log.push(`l1:${x}`);
  ee.total += Number(x);
};
const l2 = (x: any) => {
  log.push(`l2:${x}`);
};

ee.on("add", l1);
ee.prependListener("add", l2);
ee.once("add", (x: any) => log.push(`once:${x}`));

assert.strictEqual(ee.listenerCount("add"), 3);
assert.strictEqual(ee.emit("add", 5), true);
assert.strictEqual(ee.emit("add", 7), true);
assert.strictEqual(ee.emit("missing"), false);
assert.strictEqual(ee.total, 12);
assert.deepStrictEqual(log, ["l2:5", "l1:5", "once:5", "l2:7", "l1:7"]);

ee.off("add", l1);
assert.strictEqual(ee.listenerCount("add"), 1);
ee.removeAllListeners("add");
assert.strictEqual(ee.listenerCount("add"), 0);

// Unhandled error throws
assert.throws(() => {
  ee.emit("error", new TypeError("boom"));
}, TypeError);

// Async once()
async function testOnce(): Promise<void> {
  const p = once(ee, "ready");
  ee.emit("ready", "ok", 42);
  const res = await p;
  assert.deepStrictEqual(res, ["ok", 42]);
}
testOnce();
"#,
    );
}

#[test]
fn url_and_querystring_parity() {
    run_both_modes(
        r##"
import { URL, URLSearchParams, fileURLToPath, pathToFileURL, resolve } from "node:url";
import * as qs from "node:querystring";
import assert from "node:assert/strict";

const u = new URL("https://user:pass@Example.COM:443/a/b/../c?x=1&y=hello+world#frag");
assert.strictEqual(u.protocol, "https:");
assert.strictEqual(u.username, "user");
assert.strictEqual(u.password, "pass");
assert.strictEqual(u.hostname, "example.com");
assert.strictEqual(u.port, ""); // default 443 elided
assert.strictEqual(u.host, "example.com");
assert.strictEqual(u.origin, "https://example.com");
assert.strictEqual(u.pathname, "/a/c");
assert.strictEqual(u.search, "?x=1&y=hello+world");
assert.strictEqual(u.hash, "#frag");
assert.strictEqual(u.searchParams.get("x"), "1");
assert.strictEqual(u.searchParams.get("y"), "hello world");

// Live search <-> searchParams sync
u.searchParams.append("x", "2");
u.searchParams.sort();
assert.deepStrictEqual(u.searchParams.getAll("x"), ["1", "2"]);
assert.strictEqual(u.search, "?x=1&x=2&y=hello+world");

// Relative URL resolution
const rel = new URL("../d?k=v", "https://example.com:8080/a/b/c");
assert.strictEqual(rel.href, "https://example.com:8080/a/d?k=v");
assert.strictEqual(resolve("https://example.com/one/two", "three"), "https://example.com/one/three");

assert.strictEqual(URL.canParse("https://example.com"), true);
assert.strictEqual(URL.canParse("not a url"), false);
assert.throws(() => new URL("not a url"), TypeError);

// pathToFileURL <-> fileURLToPath round-trip
const fUrl = pathToFileURL("foo/bar.txt");
assert.strictEqual(fUrl.protocol, "file:");
const roundTrip = fileURLToPath(fUrl);
assert.ok(roundTrip.endsWith("bar.txt"));

// querystring
const parsed = qs.parse("foo=bar&abc=xyz&abc=123&sp=a+b");
assert.strictEqual(parsed["foo"], "bar");
assert.deepStrictEqual(parsed["abc"], ["xyz", "123"]);
assert.strictEqual(parsed["sp"], "a b");
assert.strictEqual(
  qs.stringify({ foo: "bar", baz: ["qux", "quux"], corge: "" }),
  "foo=bar&baz=qux&baz=quux&corge="
);
assert.strictEqual(qs.stringify({ a: 1, b: 2 }, ";", ":"), "a:1;b:2");
"##,
    );
}

#[test]
fn util_and_assert_parity() {
    run_both_modes(
        r#"
import * as util from "node:util";
import assert, { AssertionError, throws, rejects, match, doesNotMatch } from "node:assert";
import { Buffer } from "node:buffer";

assert.strictEqual(util.format("%s:%d:%i:%%", "foo", 3.5, 3.9, "extra"), "foo:3.5:3:% extra");
assert.strictEqual(util.format("%j", { a: 1 }), '{"a":1}');
assert.strictEqual(util.stripVTControlCharacters("\x1b[31mred\x1b[0m"), "red");

assert.strictEqual(util.isDeepStrictEqual({ a: [1, 2], b: NaN }, { a: [1, 2], b: NaN }), true, "obj deep eq");
assert.strictEqual(util.isDeepStrictEqual({ a: [1, 2] }, { a: [1, 3] }), false, "obj deep neq");
assert.strictEqual(util.isDeepStrictEqual(0, -0), false, "zero neg zero");
assert.strictEqual(util.isDeepStrictEqual(Buffer.from("hi"), Buffer.from("hi")), true, "buf eq");
assert.strictEqual(util.isDeepStrictEqual(Buffer.from("hi"), Buffer.from("no")), false, "buf neq");

const enc = new util.TextEncoder();
const dec = new util.TextDecoder();
assert.strictEqual(dec.decode(enc.encode("你好世界")), "你好世界", "textcodec");

assert.strictEqual(util.types.isArray([1]), true, "isArray");
assert.strictEqual(util.types.isDate(new Date()), true, "isDate");
assert.strictEqual(util.types.isRegExp(/abc/), true, "isRegExp");
assert.strictEqual(util.types.isMap(new Map<string, number>()), true, "isMap");
assert.strictEqual(util.types.isSet(new Set<number>()), true, "isSet");

match("hello world", /world$/);
doesNotMatch("hello world", /^world/);

throws(() => {
  assert.strictEqual(1, 2);
}, AssertionError);

async function testRejects(): Promise<void> {
  await rejects(async () => {
    throw new RangeError("bad range");
  }, RangeError);
}
testRejects();
"#,
    );
}

#[test]
fn buffer_bigint_varint_and_blob_parity() {
    run_both_modes(
        r#"
import { Buffer, Blob } from "node:buffer";
import assert from "node:assert/strict";

// 64-bit BigInt LE/BE signed & unsigned
const b = Buffer.alloc(16);
b.writeBigInt64BE(-1234567890123456789n, 0);
assert.ok(b.readBigInt64BE(0) === -1234567890123456789n);
b.writeBigInt64LE(-987654321098765432n, 8);
assert.ok(b.readBigInt64LE(8) === -987654321098765432n);

b.writeBigUInt64BE(18446744073709551615n, 0);
assert.ok(b.readBigUInt64BE(0) === 18446744073709551615n);
b.writeBigUInt64LE(0x0102030405060708n, 8);
assert.ok(b.readBigUInt64LE(8) === 0x0102030405060708n);
assert.strictEqual(b.at(8), 0x08);
assert.strictEqual(b.at(15), 0x01);

// Variable-length signed/unsigned 1..6 byte LE/BE
const v = Buffer.alloc(12);
v.writeUIntBE(0x123456, 0, 3);
assert.strictEqual(v.readUIntBE(0, 3), 0x123456);
v.writeUIntLE(0xabcdef123456, 3, 6);
assert.strictEqual(v.readUIntLE(3, 6), 0xabcdef123456);
v.writeIntBE(-100000, 0, 3);
assert.strictEqual(v.readIntBE(0, 3), -100000);
v.writeIntLE(-123456789012, 3, 6);
assert.strictEqual(v.readIntLE(3, 6), -123456789012);

// Blob API
async function testBlob(): Promise<void> {
  const blob = new Blob(["hello ", Buffer.from("world!")], { type: "TEXT/PLAIN" });
  assert.strictEqual(blob.size, 12);
  assert.strictEqual(blob.type, "text/plain");
  assert.strictEqual(await blob.text(), "hello world!");
  const sliced = blob.slice(6, 11, "text/x-sub");
  assert.strictEqual(sliced.size, 5);
  assert.strictEqual(sliced.type, "text/x-sub");
  assert.strictEqual(await sliced.text(), "world");
  const raw = await sliced.bytes();
  assert.strictEqual(raw.length, 5);
  assert.strictEqual(new Buffer(raw).toString("utf8"), "world");
}
testBlob();
"#,
    );
}

#[test]
fn url_idna_punycode_encoding_util_and_new_core_modules() {
    run_both_modes(
        r#"
import { URL, domainToASCII, domainToUnicode } from "node:url";
import punycode from "node:punycode";
import { TextDecoder, parseArgs, promisify, callbackify } from "node:util";
import utilTypes from "node:util/types";
import nodeConstants from "node:constants";
import { Console, ConsoleOutputStream } from "node:console";
import diagnosticsChannel from "node:diagnostics_channel";
import { AsyncLocalStorage } from "node:async_hooks";
import { Buffer } from "node:buffer";
import assert from "node:assert/strict";

// WHATWG URL + IDNA + punycode
const u = new URL("https://münchen.de/path?q=1#top");
assert.strictEqual(u.hostname, "xn--mnchen-3ya.de");
assert.strictEqual(domainToASCII("münchen.de"), "xn--mnchen-3ya.de");
assert.strictEqual(domainToUnicode("xn--mnchen-3ya.de"), "münchen.de");
assert.strictEqual(punycode.toASCII("bücher.example"), "xn--bcher-kva.example");
assert.strictEqual(punycode.toUnicode("xn--bcher-kva.example"), "bücher.example");
assert.strictEqual(punycode.decode(punycode.encode("münchen")), "münchen");

// Multi-encoding TextDecoder (encoding_rs)
const tdUtf8 = new TextDecoder("utf-8");
assert.strictEqual(tdUtf8.encoding, "utf-8");
assert.strictEqual(tdUtf8.decode(Buffer.from([0xef, 0xbb, 0xbf, 0x68, 0x69])), "hi");

const tdUtf16le = new TextDecoder("utf-16le");
assert.strictEqual(tdUtf16le.decode(Buffer.from([0x41, 0x00, 0x42, 0x00])), "AB");

const tdUtf16be = new TextDecoder("utf-16be");
assert.strictEqual(tdUtf16be.decode(Buffer.from([0x00, 0x41, 0x00, 0x42])), "AB");

// GBK for "你好" = C4 E3 BA C3
const tdGbk = new TextDecoder("gbk");
assert.strictEqual(tdGbk.decode(Buffer.from([0xc4, 0xe3, 0xba, 0xc3])), "你好");

// Fatal invalid UTF-8 throws TypeError
const tdFatal = new TextDecoder("utf-8", { fatal: true });
assert.throws(() => {
  tdFatal.decode(Buffer.from([0xff, 0xfe]));
});

// util.parseArgs
const parsed = parseArgs({
  args: ["-v", "--name=alice", "--tag", "a", "--tag", "b", "--", "pos1"],
  options: {
    verbose: { type: "boolean", short: "v" },
    name: { type: "string" },
    tag: { type: "string", multiple: true },
    mode: { type: "string", default: "prod" },
  },
  allowPositionals: true,
});
assert.strictEqual(parsed.values["verbose"], true);
assert.strictEqual(parsed.values["name"], "alice");
assert.strictEqual(parsed.values["mode"], "prod");
assert.deepStrictEqual(parsed.values["tag"], ["a", "b"]);
assert.deepStrictEqual(parsed.positionals, ["pos1"]);

assert.throws(() => {
  parseArgs({ args: ["--unknown"], strict: true });
});

// util.promisify & util.callbackify
const doubleCb = (n: number, cb: (err: Error | null, res: number) => void): void => {
  cb(null, n * 2);
};
const doubleAsync = promisify<number, number>(doubleCb);
const backToCb = callbackify<number, number>(doubleAsync);

async function testPromisifyCallbackify(): Promise<void> {
  assert.strictEqual(await doubleAsync(21), 42);
  const res = await new Promise<number>((resolve, reject) => {
    backToCb(15, (err: Error | null, v: number | undefined) => {
      if (err !== null) reject(err);
      else resolve(v!);
    });
  });
  assert.strictEqual(res, 30);
}
testPromisifyCallbackify();

// node:util/types
assert.strictEqual(utilTypes.isDate(new Date()), true);
assert.strictEqual(utilTypes.isRegExp(/abc/), true);
assert.strictEqual(utilTypes.isMap(new Map<string, number>()), true);
assert.strictEqual(utilTypes.isSet(new Set<number>()), true);
assert.strictEqual(utilTypes.isPromise(Promise.resolve(1)), true);
assert.strictEqual(utilTypes.isNativeError(new TypeError("x")), true);
assert.strictEqual(utilTypes.isBuffer(Buffer.from("x")), true);
assert.strictEqual(utilTypes.isArray([1, 2]), true);
assert.strictEqual(utilTypes.isDate("not-date"), false);

// node:constants
assert.strictEqual(nodeConstants.O_RDONLY, 0);
assert.strictEqual(nodeConstants.S_IFREG, 0o100000);
assert.strictEqual(nodeConstants.SIGINT, 2);
assert.ok(nodeConstants.ENOENT > 0);

// node:console (custom Console capturing stdout/stderr)
class CaptureStream implements ConsoleOutputStream {
  lines: string[] = [];
  write(chunk: string): boolean {
    this.lines.push(chunk);
    return true;
  }
}
const outCap = new CaptureStream();
const errCap = new CaptureStream();
const c = new Console(outCap, errCap);
c.log("hello %s %d", "world", 42);
c.warn("careful");
c.count("hits");
c.count("hits");
c.countReset("hits");
c.count("hits");
c.assert(false, "boom");
assert.deepStrictEqual(outCap.lines, ["hello world 42\n", "hits: 1\n", "hits: 2\n", "hits: 1\n"]);
assert.deepStrictEqual(errCap.lines, ["careful\n", "Assertion failed: boom\n"]);

// node:diagnostics_channel
const seenEvents: string[] = [];
const sub = (msg: any, name: string): void => {
  seenEvents.push(`${name}:${String(msg)}`);
};
assert.strictEqual(diagnosticsChannel.hasSubscribers("app:req"), false);
diagnosticsChannel.subscribe("app:req", sub);
assert.strictEqual(diagnosticsChannel.hasSubscribers("app:req"), true);
diagnosticsChannel.channel("app:req").publish("GET /");
diagnosticsChannel.unsubscribe("app:req", sub);
assert.strictEqual(diagnosticsChannel.hasSubscribers("app:req"), false);
diagnosticsChannel.channel("app:req").publish("ignored");
assert.deepStrictEqual(seenEvents, ["app:req:GET /"]);

// node:async_hooks AsyncLocalStorage<T>
const als = new AsyncLocalStorage<string>();
assert.strictEqual(als.getStore(), undefined);
const outer = als.run("req-1", (): string => {
  assert.strictEqual(als.getStore(), "req-1");
  const inner = als.run("req-2", (): string => {
    assert.strictEqual(als.getStore(), "req-2");
    const exited = als.exit((): string => {
      assert.strictEqual(als.getStore(), undefined);
      return "exited";
    });
    assert.strictEqual(exited, "exited");
    assert.strictEqual(als.getStore(), "req-2");
    return "inner-ok";
  });
  assert.strictEqual(inner, "inner-ok");
  assert.strictEqual(als.getStore(), "req-1");
  return "outer-ok";
});
assert.strictEqual(outer, "outer-ok");
assert.strictEqual(als.getStore(), undefined);
"#,
    );
}
