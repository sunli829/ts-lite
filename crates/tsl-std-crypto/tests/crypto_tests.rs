use ts_lite::{Vm, VmConfig};

fn run_both_modes(src: &str) {
    for jit in [false, true] {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            ..VmConfig::default()
        });
        tsl_std_crypto::register(&mut vm).unwrap();
        vm.load("test.ts", src)
            .and_then(|()| vm.block_on_idle())
            .unwrap_or_else(|e| panic!("failed (jit={jit}): {e}"));
    }
}

#[test]
fn crypto_node_vectors_parity() {
    run_both_modes(
        r#"
import crypto, {
  createHash,
  createHmac,
  hash,
  createCipheriv,
  createDecipheriv,
  pbkdf2Sync,
  pbkdf2,
  hkdfSync,
  randomBytes,
  randomUUID,
  randomInt,
  timingSafeEqual,
} from "node:crypto";
import { Buffer } from "node:buffer";
import assert from "node:assert/strict";

// Exact Node.js v22.12.0 hash vectors
assert.strictEqual(createHash("md5").update("hello ").update("world").digest("hex"), "5eb63bbbe01eeed093cb22bb8f5acdc3");
assert.strictEqual(createHash("sha1").update("hello world").digest("hex"), "2aae6c35c94fcfb415dbe95f408b9ce91ee846ed");
assert.strictEqual(createHash("sha256").update("hello world").digest("hex"), "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9");
assert.strictEqual(hash("sha256", "hello world"), "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9");
assert.strictEqual(createHash("sha384").update("hello world").digest("hex"), "fdbd8e75a67f29f701a4e040385e2e23986303ea10239211af907fcbb83578b3e417cb71ce646efd0819dd8c088de1bd");
assert.strictEqual(createHash("sha512").update("hello world").digest("hex"), "309ecc489c12d6eb4cc40f50c902f2b4d0ed77ee511a7c7a9bcd3ca86d4cd86f989dd35bc5ff499670da34255b45b0cfd830e81f605dcf7dc5542e93ae9cd76f");

// Hash copy
const h1 = createHash("sha256").update("hello");
const h2 = h1.copy().update(" world");
assert.strictEqual(h2.digest("hex"), "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9");

// HMAC, PBKDF2, HKDF
assert.strictEqual(createHmac("sha256", "secret").update("message").digest("hex"), "8b5f48702995c1598c573db1e21866a9b825d4a794d169d7060a03605796360b");
assert.strictEqual(pbkdf2Sync("password", "salt", 100, 32, "sha256").toString("hex"), "07e6997180cf7f12904f04100d405d34888fdf62af6d506a0ecc23b196fe99d8");
assert.strictEqual(hkdfSync("sha256", "ikm", "salt", "info", 32).toString("hex"), "fe8f9615d2374c0d17f77d1aeaf408c2e75fe0466073d0def23c733e2f862dfd");

// AES-128-CBC
const key16 = Buffer.from("00112233445566778899aabbccddeeff", "hex");
const key32 = Buffer.from("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f", "hex");
const iv16 = Buffer.from("0102030405060708090a0b0c0d0e0f10", "hex");
const iv12 = Buffer.from("000102030405060708090a0b", "hex");

const cbc = createCipheriv("aes-128-cbc", key16, iv16);
const cbcCt = Buffer.concat([cbc.update("Hello AES-CBC!"), cbc.final()]);
assert.strictEqual(cbcCt.toString("hex"), "3828cc59fe8a025f462d7c2cd1939e46");
const cbcDec = createDecipheriv("aes-128-cbc", key16, iv16);
const cbcPt = Buffer.concat([cbcDec.update(cbcCt), cbcDec.final()]).toString("utf8");
assert.strictEqual(cbcPt, "Hello AES-CBC!");

// AES-256-CTR
const ctr = createCipheriv("aes-256-ctr", key32, iv16);
const ctrCt = Buffer.concat([ctr.update("Hello AES-CTR 1234567890!"), ctr.final()]);
assert.strictEqual(ctrCt.toString("hex"), "deeb4aabe4f029ad96fab6203529f466babb1eecdd8aa56949");
const ctrDec = createDecipheriv("aes-256-ctr", key32, iv16);
const ctrPt = Buffer.concat([ctrDec.update(ctrCt), ctrDec.final()]).toString("utf8");
assert.strictEqual(ctrPt, "Hello AES-CTR 1234567890!");

// AES-256-GCM with AAD + tag verification + tamper rejection
const gcm = createCipheriv("aes-256-gcm", key32, iv12);
gcm.setAAD(Buffer.from("aad-header"));
const gcmCt = Buffer.concat([gcm.update("Hello AES-GCM authenticated!"), gcm.final()]);
const gcmTag = gcm.getAuthTag();
assert.strictEqual(gcmCt.toString("hex"), "0f67ba77aac5835ede6cd0c8fcc91918f7bee25a84123c1d4c0281a4");
assert.strictEqual(gcmTag.toString("hex"), "ef6db49647a85c5ba2e964487ab74464");

const gcmDec = createDecipheriv("aes-256-gcm", key32, iv12);
gcmDec.setAAD(Buffer.from("aad-header"));
gcmDec.setAuthTag(gcmTag);
const gcmPt = Buffer.concat([gcmDec.update(gcmCt), gcmDec.final()]).toString("utf8");
assert.strictEqual(gcmPt, "Hello AES-GCM authenticated!");

// Tampered tag must fail
const badDec = createDecipheriv("aes-256-gcm", key32, iv12);
badDec.setAAD(Buffer.from("aad-header"));
badDec.setAuthTag(Buffer.alloc(16, 0));
assert.throws(() => {
  badDec.update(gcmCt);
  badDec.final();
});

// Random + UUID + timingSafeEqual
const rb = randomBytes(32);
assert.strictEqual(rb.length, 32);
const u1 = randomUUID();
const u2 = randomUUID();
assert.strictEqual(u1.length, 36);
assert.notStrictEqual(u1, u2);
assert.match(u1, /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
const ri = randomInt(10, 20);
assert.ok(ri >= 10 && ri < 20);
assert.strictEqual(timingSafeEqual(Buffer.from("abcd"), Buffer.from("abcd")), true);
assert.strictEqual(timingSafeEqual(Buffer.from("abcd"), Buffer.from("abce")), false);
assert.ok(crypto.getHashes().includes("sha256"));

// Async pbkdf2
async function testAsync(): Promise<void> {
  const dk = await pbkdf2("password", "salt", 100, 32, "sha256");
  assert.strictEqual(dk.toString("hex"), "07e6997180cf7f12904f04100d405d34888fdf62af6d506a0ecc23b196fe99d8");
}
testAsync();
"#,
    );
}
