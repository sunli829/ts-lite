use ts_lite::{Vm, VmConfig};

fn run_both_modes(src: &str) {
    for jit in [false, true] {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            ..VmConfig::default()
        });
        tsl_std_core::register(&mut vm).unwrap();
        // Idempotent second call must succeed cleanly.
        tsl_std_core::register(&mut vm).unwrap();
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
