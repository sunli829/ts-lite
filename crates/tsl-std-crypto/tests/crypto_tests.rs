use ts_lite::{Vm, VmConfig};

fn run_both_modes(src: &str) {
    for jit in [false, true] {
        let mut vm = Vm::with_config(VmConfig {
            jit,
            ..VmConfig::default()
        });
        vm.register_extension(tsl_std_crypto::entry).unwrap();
        vm.load("test.ts", src)
            .and_then(|()| vm.block_on_idle())
            .unwrap_or_else(|e| panic!("failed (jit={jit}): {e}"));
    }
}

#[test]
fn crypto_hashes_kdfs_and_ciphers_node_parity() {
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
  hkdf,
  scryptSync,
  scrypt,
  randomBytes,
  randomUUID,
  randomInt,
  timingSafeEqual,
  getHashes,
  getCiphers,
} from "node:crypto";
import { Buffer } from "node:buffer";
import assert from "node:assert/strict";

// All 52 Node.js v22.12.0 getHashes() names must be present and executable
const hashes = getHashes();
assert.strictEqual(hashes.length, 52);
for (let i = 0; i < hashes.length; i++) {
  const d = createHash(hashes[i]).update("test").digestBuffer();
  assert.ok(d.length >= 16);
}

// Exact Node.js v22.12.0 hash vectors
assert.strictEqual(createHash("md5").update("hello ").update("world").digest("hex"), "5eb63bbbe01eeed093cb22bb8f5acdc3");
assert.strictEqual(createHash("md5-sha1").update("hello world").digest("hex"), "5eb63bbbe01eeed093cb22bb8f5acdc32aae6c35c94fcfb415dbe95f408b9ce91ee846ed");
assert.strictEqual(createHash("sha1").update("hello world").digest("hex"), "2aae6c35c94fcfb415dbe95f408b9ce91ee846ed");
assert.strictEqual(createHash("sha256").update("hello world").digest("hex"), "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9");
assert.strictEqual(hash("sha256", "hello world"), "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9");
assert.strictEqual(createHash("sha384").update("hello world").digest("hex"), "fdbd8e75a67f29f701a4e040385e2e23986303ea10239211af907fcbb83578b3e417cb71ce646efd0819dd8c088de1bd");
assert.strictEqual(createHash("sha512").update("hello world").digest("hex"), "309ecc489c12d6eb4cc40f50c902f2b4d0ed77ee511a7c7a9bcd3ca86d4cd86f989dd35bc5ff499670da34255b45b0cfd830e81f605dcf7dc5542e93ae9cd76f");
assert.strictEqual(createHash("sha512-224").update("hello world").digest("hex"), "22e0d52336f64a998085078b05a6e37b26f8120f43bf4db4c43a64ee");
assert.strictEqual(createHash("sha512-256").update("hello world").digest("hex"), "0ac561fac838104e3f2e4ad107b4bee3e938bf15f2b15f009ccccd61a913f017");
assert.strictEqual(createHash("sha3-256").update("hello world").digest("hex"), "644bcc7e564373040999aac89e7622f3ca71fba1d972fd94a31c3bfbf24e3938");
assert.strictEqual(createHash("blake2b512").update("hello world").digest("hex"), "021ced8799296ceca557832ab941a50b4a11f83478cf141f51f933f653ab9fbcc05a037cddbed06e309bf334942c4e58cdf1a46e237911ccd7fcf9787cbc7fd0");
assert.strictEqual(createHash("blake2s256").update("hello world").digest("hex"), "9aec6806794561107e594b1f6a8a6b0c92a0cba9acf5e5e93cca06f781813b0b");
assert.strictEqual(createHash("ripemd160").update("hello world").digest("hex"), "98c615784ccb5fe5936fbc0cbe9dfdb408d92f0f");
assert.strictEqual(createHash("sm3").update("hello world").digest("hex"), "44f0061e69fa6fdfc290c494654a05dc0c053da7e5c52b84ef93a9d67d3fff88");
assert.strictEqual(createHash("shake128").update("hello").digestBuffer().length, 16);
assert.strictEqual(createHash("shake256").update("hello").digestBuffer().length, 32);
assert.strictEqual(createHash("shake128", { outputLength: 32 }).update("hello").digest("hex"), "8eb4b6a932f280335ee1a279f8c208a349e7bc65daf831d3021c213825292463");

// Hash copy
const h1 = createHash("sha256").update("hello");
const h2 = h1.copy().update(" world");
assert.strictEqual(h2.digest("hex"), "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9");

// HMAC, PBKDF2, HKDF, scrypt (all exact Node.js v22.12.0 vectors)
assert.strictEqual(createHmac("sha256", "secret").update("message").digest("hex"), "8b5f48702995c1598c573db1e21866a9b825d4a794d169d7060a03605796360b");
assert.strictEqual(createHmac("blake2s256", "secret").update("message").digestBuffer().length, 32);
assert.strictEqual(pbkdf2Sync("password", "salt", 100, 32, "sha256").toString("hex"), "07e6997180cf7f12904f04100d405d34888fdf62af6d506a0ecc23b196fe99d8");
assert.strictEqual(hkdfSync("sha256", "ikm", "salt", "info", 32).toString("hex"), "fe8f9615d2374c0d17f77d1aeaf408c2e75fe0466073d0def23c733e2f862dfd");
assert.strictEqual(scryptSync("password", "salt", 32, { N: 1024, r: 8, p: 1 }).toString("hex"), "16dbc8906763c7f048977a68f9d305f7710e068ca2cd95dab372125bb3f19608");

// Symmetric ciphers: exact Node.js v22.12.0 vectors across ALL families
assert.ok(getCiphers().length > 120);
const k16 = Buffer.from("00112233445566778899aabbccddeeff", "hex");
const k24 = Buffer.from("00112233445566778899aabbccddeeff0011223344556677", "hex");
const k32 = Buffer.from("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f", "hex");
const iv16 = Buffer.from("0102030405060708090a0b0c0d0e0f10", "hex");
const iv12 = Buffer.from("000102030405060708090a0b", "hex");
const iv8 = Buffer.from("0102030405060708", "hex");

function checkCipher(alg: string, key: Buffer, iv: Buffer, pt: string | Buffer, expectedHex: string): void {
  const enc = createCipheriv(alg, key, iv);
  const ct = Buffer.concat([enc.update(pt), enc.final()]);
  assert.strictEqual(ct.toString("hex"), expectedHex);
  const dec = createDecipheriv(alg, key, iv);
  const out = Buffer.concat([dec.update(ct), dec.final()]);
  const expectedPt = pt instanceof Buffer ? pt : Buffer.from(pt, "utf8");
  assert.strictEqual(out.toString("hex"), expectedPt.toString("hex"));
}

checkCipher("aes-128-cbc", k16, iv16, "Hello AES-CBC!", "3828cc59fe8a025f462d7c2cd1939e46");
checkCipher("aes-128-ecb", k16, Buffer.alloc(0), "Hello ECB!", "ea8b9bfa362ca13a9c9ae50aa20e2151");
checkCipher("aes-256-ctr", k32, iv16, "Hello AES-CTR 1234567890!", "deeb4aabe4f029ad96fab6203529f466babb1eecdd8aa56949");
checkCipher("aes-128-cfb", k16, iv16, "Hello CFB 1234567890!", "f70045d2025510eda594d17af56f0403f4dd886076");
checkCipher("aes-128-cfb8", k16, iv16, "Hello CFB8!", "f76d7c172026295cdeb13f");
checkCipher("aes-128-ofb", k16, iv16, "Hello OFB 1234567890!", "f70045d202551ceda594d17af56f04032b5afa21db");
checkCipher("aes-128-xts", k32, iv16, Buffer.alloc(32, 0x41), "c12b76a04e5ea0ae0059429239a7f0bfcdfe441fb5c154b201be856c703caac3");
checkCipher("id-aes128-wrap", k16, Buffer.from("a6a6a6a6a6a6a6a6", "hex"), Buffer.alloc(24, 0x42), "10063a53c4f1c2ad8145c81152a4a6bab57311331248c8dc31b7ef7d8f726de3");
checkCipher("id-aes128-wrap-pad", k16, Buffer.from("a65959a6", "hex"), "Hello KWP!", "72d092e1607b58c0193604409a0bd9314b91fa17c71efbc5");
checkCipher("chacha20", k32, iv16, "Hello ChaCha20!", "877b0bfe47b5b11872e39deb66b652");
checkCipher("sm4-cbc", k16, iv16, "Hello SM4!", "900fd99d8535d78dc00c584f9b1102c0");
checkCipher("camellia-128-cbc", k16, iv16, "Hello Camellia!", "b2d5b35fe2edff48f6253a439850746d");
checkCipher("des-ede3-cbc", k24, iv8, "Hello 3DES!", "7966d0608e07a4b9943ad6bcfd7055b1");
checkCipher("aria-128-cbc", k16, iv16, "Hello ARIA!", "4d4d419a1e505124a5eccc10810b5d49");

// setAutoPadding(false)
const noPadEnc = createCipheriv("aes-128-cbc", k16, iv16).setAutoPadding(false);
const noPadCt = Buffer.concat([noPadEnc.update(Buffer.alloc(16, 0x55)), noPadEnc.final()]);
assert.strictEqual(noPadCt.length, 16);
const noPadDec = createDecipheriv("aes-128-cbc", k16, iv16).setAutoPadding(false);
assert.strictEqual(Buffer.concat([noPadDec.update(noPadCt), noPadDec.final()]).toString("hex"), Buffer.alloc(16, 0x55).toString("hex"));

// AEAD: AES-256-GCM, ChaCha20-Poly1305, AES-128-CCM, AES-128-OCB
const gcm = createCipheriv("aes-256-gcm", k32, iv12);
gcm.setAAD(Buffer.from("aad-header"));
const gcmCt = Buffer.concat([gcm.update("Hello AES-GCM authenticated!"), gcm.final()]);
const gcmTag = gcm.getAuthTag();
assert.strictEqual(gcmCt.toString("hex"), "0f67ba77aac5835ede6cd0c8fcc91918f7bee25a84123c1d4c0281a4");
assert.strictEqual(gcmTag.toString("hex"), "ef6db49647a85c5ba2e964487ab74464");
const gcmDec = createDecipheriv("aes-256-gcm", k32, iv12).setAAD(Buffer.from("aad-header")).setAuthTag(gcmTag);
assert.strictEqual(Buffer.concat([gcmDec.update(gcmCt), gcmDec.final()]).toString("utf8"), "Hello AES-GCM authenticated!");
assert.throws(() => {
  const bad = createDecipheriv("aes-256-gcm", k32, iv12).setAAD(Buffer.from("aad-header")).setAuthTag(Buffer.alloc(16, 0));
  bad.update(gcmCt);
  bad.final();
});

const cp = createCipheriv("chacha20-poly1305", k32, iv12, { authTagLength: 16 });
cp.setAAD(Buffer.from("aad"));
const cpCt = Buffer.concat([cp.update("Hello ChaCha20-Poly1305!"), cp.final()]);
assert.strictEqual(cpCt.toString("hex"), "c19e646c4637e628d6c05792aa2d2333a61ccbd662449898");
assert.strictEqual(cp.getAuthTag().toString("hex"), "417c0b730757ea30dd6ede37704c3f28");
const cpDec = createDecipheriv("chacha20-poly1305", k32, iv12).setAAD(Buffer.from("aad")).setAuthTag(cp.getAuthTag());
assert.strictEqual(Buffer.concat([cpDec.update(cpCt), cpDec.final()]).toString("utf8"), "Hello ChaCha20-Poly1305!");

const ccm = createCipheriv("aes-128-ccm", k16, iv12, { authTagLength: 16 });
ccm.setAAD(Buffer.from("aad"), { plaintextLength: 10 });
const ccmCt = Buffer.concat([ccm.update("Hello CCM!"), ccm.final()]);
assert.strictEqual(ccmCt.toString("hex"), "437d9b00521e377126a3");
assert.strictEqual(ccm.getAuthTag().toString("hex"), "b69680f4dd8887c4a83b402d7030187c");
const ccmDec = createDecipheriv("aes-128-ccm", k16, iv12).setAAD(Buffer.from("aad")).setAuthTag(ccm.getAuthTag());
assert.strictEqual(Buffer.concat([ccmDec.update(ccmCt), ccmDec.final()]).toString("utf8"), "Hello CCM!");

const ocb = createCipheriv("aes-128-ocb", k16, iv12, { authTagLength: 16 });
ocb.setAAD(Buffer.from("aad"));
const ocbCt = Buffer.concat([ocb.update("Hello OCB!"), ocb.final()]);
assert.strictEqual(ocbCt.toString("hex"), "5818f0b4fa02198355e4");
assert.strictEqual(ocb.getAuthTag().toString("hex"), "6c895505e4c0b955cf3c55b56516f7e5");
const ocbDec = createDecipheriv("aes-128-ocb", k16, iv12).setAAD(Buffer.from("aad")).setAuthTag(ocb.getAuthTag());
assert.strictEqual(Buffer.concat([ocbDec.update(ocbCt), ocbDec.final()]).toString("utf8"), "Hello OCB!");

// Random + UUID + timingSafeEqual
assert.strictEqual(randomBytes(32).length, 32);
const u1 = randomUUID();
const u2 = randomUUID();
assert.notStrictEqual(u1, u2);
assert.match(u1, /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
const ri = randomInt(10, 20);
assert.ok(ri >= 10 && ri < 20);
assert.strictEqual(timingSafeEqual(Buffer.from("abcd"), Buffer.from("abcd")), true);
assert.strictEqual(timingSafeEqual(Buffer.from("abcd"), Buffer.from("abce")), false);

// Async KDFs on Tokio blocking pool
async function testAsyncKdfs(): Promise<void> {
  const dk1 = await pbkdf2("password", "salt", 100, 32, "sha256");
  assert.strictEqual(dk1.toString("hex"), "07e6997180cf7f12904f04100d405d34888fdf62af6d506a0ecc23b196fe99d8");
  const dk2 = await hkdf("sha256", "ikm", "salt", "info", 32);
  assert.strictEqual(dk2.toString("hex"), "fe8f9615d2374c0d17f77d1aeaf408c2e75fe0466073d0def23c733e2f862dfd");
  const dk3 = await scrypt("password", "salt", 32, { N: 1024, r: 8, p: 1 });
  assert.strictEqual(dk3.toString("hex"), "16dbc8906763c7f048977a68f9d305f7710e068ca2cd95dab372125bb3f19608");
}
testAsyncKdfs();
"#,
    );
}

#[test]
fn crypto_asymmetric_rsa_ec_ed25519_x25519_ecdh() {
    run_both_modes(
        r#"
import crypto, {
  constants,
  generateKeyPairSync,
  generateKeyPair,
  generateKeySync,
  createPublicKey,
  createPrivateKey,
  createSign,
  createVerify,
  sign,
  verify,
  publicEncrypt,
  privateDecrypt,
  diffieHellman,
  createECDH,
} from "node:crypto";
import { Buffer } from "node:buffer";
import assert from "node:assert/strict";

// 1. Symmetric KeyObject
const aesKey = generateKeySync("aes", { length: 256 });
assert.strictEqual(aesKey.type, "secret");
assert.strictEqual(aesKey.symmetricKeySize, 32);
assert.strictEqual(aesKey.exportDer().length, 32);

// 2. Ed25519 KeyObject + PEM + one-shot sign/verify
const ed = generateKeyPairSync("ed25519");
assert.strictEqual(ed.publicKey.type, "public");
assert.strictEqual(ed.publicKey.asymmetricKeyType, "ed25519");
assert.strictEqual(ed.privateKey.type, "private");
assert.strictEqual(ed.privateKey.asymmetricKeyType, "ed25519");
const edPubPem: string = ed.publicKey.exportPem("spki");
const edPrivPem: string = ed.privateKey.exportPem("pkcs8");
assert.ok(edPubPem.startsWith("-----BEGIN PUBLIC KEY-----"));
assert.ok(edPrivPem.startsWith("-----BEGIN PRIVATE KEY-----"));
const derivedPub = createPublicKey(ed.privateKey);
assert.strictEqual(derivedPub.exportPem("spki"), edPubPem);
const edSig = sign(null, Buffer.from("ed25519 message"), ed.privateKey);
assert.strictEqual(edSig.length, 64);
assert.strictEqual(verify(null, Buffer.from("ed25519 message"), ed.publicKey, edSig), true);
assert.strictEqual(verify(null, Buffer.from("tampered"), ed.publicKey, edSig), false);

// 3. ECDSA P-256, P-384, P-521, secp256k1 (both DER and IEEE-P1363)
const curves = ["prime256v1", "secp384r1", "secp521r1", "secp256k1"];
for (let i = 0; i < curves.length; i++) {
  const kp = generateKeyPairSync("ec", {
    namedCurve: curves[i],
    publicKeyEncoding: { type: "spki", format: "pem" },
    privateKeyEncoding: { type: "pkcs8", format: "pem" },
  });
  const s = createSign("sha256").update("ecdsa payload").sign(kp.privateKey);
  assert.strictEqual(createVerify("sha256").update("ecdsa payload").verify(kp.publicKey, s), true);
  assert.strictEqual(createVerify("sha256").update("wrong").verify(kp.publicKey, s), false);

  const p1363 = sign("sha256", "ieee payload", { key: kp.privateKey, dsaEncoding: "ieee-p1363" });
  assert.strictEqual(verify("sha256", "ieee payload", { key: kp.publicKey, dsaEncoding: "ieee-p1363" }, p1363), true);
}

// 4. X25519 Diffie-Hellman
const xA = generateKeyPairSync("x25519");
const xB = generateKeyPairSync("x25519");
const secretA = diffieHellman({ privateKey: xA.privateKey, publicKey: xB.publicKey });
const secretB = diffieHellman({ privateKey: xB.privateKey, publicKey: xA.publicKey });
assert.strictEqual(secretA.length, 32);
assert.strictEqual(secretA.toString("hex"), secretB.toString("hex"));

// 5. ECDH (prime256v1 & secp256k1, compressed & uncompressed)
const alice = createECDH("prime256v1");
const bob = createECDH("prime256v1");
const aPub = alice.generateKeys();
const bPubComp = bob.generateKeys("hex", "compressed");
assert.strictEqual(alice.computeSecret(bPubComp, "hex", "hex"), bob.computeSecret(aPub, undefined, "hex"));
const alice2 = createECDH("prime256v1");
alice2.setPrivateKey(alice.getPrivateKey());
assert.strictEqual(alice2.getPublicKey("hex"), alice.getPublicKey("hex"));

// 6. RSA: PKCS#1 v1.5 sign/verify, RSA-PSS sign/verify, OAEP & PKCS#1 encrypt/decrypt
const rsa = generateKeyPairSync("rsa", { modulusLength: 1024 });
assert.strictEqual(rsa.privateKey.asymmetricKeyType, "rsa");
assert.strictEqual(rsa.privateKey.asymmetricKeyDetails!.modulusLength, 1024);

const rsaSig = createSign("sha256").update("rsa msg").sign(rsa.privateKey);
assert.strictEqual(createVerify("sha256").update("rsa msg").verify(rsa.publicKey, rsaSig), true);
assert.strictEqual(createVerify("sha256").update("rsa bad").verify(rsa.publicKey, rsaSig), false);

const pssSig = sign("sha256", "rsa-pss msg", {
  key: rsa.privateKey,
  padding: constants.RSA_PKCS1_PSS_PADDING,
  saltLength: constants.RSA_PSS_SALTLEN_DIGEST,
});
assert.strictEqual(
  verify("sha256", "rsa-pss msg", {
    key: rsa.publicKey,
    padding: constants.RSA_PKCS1_PSS_PADDING,
    saltLength: constants.RSA_PSS_SALTLEN_DIGEST,
  }, pssSig),
  true
);

const oaepCt = publicEncrypt(
  { key: rsa.publicKey, oaepHash: "sha256", oaepLabel: Buffer.from("lbl") },
  Buffer.from("secret rsa-oaep")
);
const oaepPt = privateDecrypt(
  { key: rsa.privateKey, oaepHash: "sha256", oaepLabel: Buffer.from("lbl") },
  oaepCt
);
assert.strictEqual(oaepPt.toString("utf8"), "secret rsa-oaep");

const pkcs1Ct = publicEncrypt(
  { key: rsa.publicKey, padding: constants.RSA_PKCS1_PADDING },
  Buffer.from("secret pkcs1")
);
const pkcs1Pt = privateDecrypt(
  { key: rsa.privateKey, padding: constants.RSA_PKCS1_PADDING },
  pkcs1Ct
);
assert.strictEqual(pkcs1Pt.toString("utf8"), "secret pkcs1");

// DER roundtrip via createPrivateKey
const privDer = rsa.privateKey.exportDer("pkcs8");
const reloaded = createPrivateKey({ key: privDer, format: "der" });
assert.strictEqual(reloaded.asymmetricKeyType, "rsa");

// 7. Async generateKeyPair on Tokio blocking pool
async function testAsyncKeygen(): Promise<void> {
  const asyncKp = await generateKeyPair("ed25519");
  const sig = sign(null, "async ed25519", asyncKp.privateKey);
  assert.strictEqual(verify(null, "async ed25519", asyncKp.publicKey, sig), true);
}
testAsyncKeygen();
"#,
    );
}

#[test]
fn crypto_cross_interop_with_nodejs() {
    use std::process::Command;

    // Generate keys, signatures, and ciphertexts in Node.js (if installed) and
    // verify bidirectional interoperability with ts-lite.
    let node_script = r#"
const c = require('node:crypto');
const ed = c.generateKeyPairSync('ed25519', {
  publicKeyEncoding: { type: 'spki', format: 'pem' },
  privateKeyEncoding: { type: 'pkcs8', format: 'pem' },
});
const ec = c.generateKeyPairSync('ec', {
  namedCurve: 'secp521r1',
  publicKeyEncoding: { type: 'spki', format: 'pem' },
  privateKeyEncoding: { type: 'pkcs8', format: 'pem' },
});
const rsa = c.generateKeyPairSync('rsa', {
  modulusLength: 1024,
  publicKeyEncoding: { type: 'spki', format: 'pem' },
  privateKeyEncoding: { type: 'pkcs8', format: 'pem' },
});
const x = c.generateKeyPairSync('x25519', {
  publicKeyEncoding: { type: 'spki', format: 'pem' },
  privateKeyEncoding: { type: 'pkcs8', format: 'pem' },
});
const payload = {
  edPub: ed.publicKey,
  edPriv: ed.privateKey,
  edSig: c.sign(null, Buffer.from('from-node'), ed.privateKey).toString('hex'),
  ecPub: ec.publicKey,
  ecPriv: ec.privateKey,
  ecSig: c.sign('sha256', Buffer.from('from-node-p521'), ec.privateKey).toString('hex'),
  rsaPub: rsa.publicKey,
  rsaPriv: rsa.privateKey,
  rsaSig: c.sign('sha256', Buffer.from('from-node-rsa'), rsa.privateKey).toString('hex'),
  rsaOaep: c.publicEncrypt({ key: rsa.publicKey, oaepHash: 'sha256' }, Buffer.from('node-secret')).toString('hex'),
  xPub: x.publicKey,
  xPriv: x.privateKey,
};
process.stdout.write(JSON.stringify(payload));
"#;
    let Ok(out) = Command::new("node").arg("-e").arg(node_script).output() else {
        return; // node not installed in environment
    };
    assert!(
        out.status.success(),
        "node failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json = String::from_utf8(out.stdout).unwrap();

    // Verify Node.js artifacts in ts-lite AND produce ts-lite artifacts to
    // verify in Node.js!
    let mut vm = Vm::new();
    vm.register_extension(tsl_std_crypto::entry).unwrap();
    let src = format!(
        r#"
import {{ sign, verify, privateDecrypt, publicEncrypt, diffieHellman, generateKeyPairPemSync }} from "node:crypto";
import {{ Buffer }} from "node:buffer";
import assert from "node:assert/strict";

interface NodeInteropPayload {{
  edPub: string;
  edPriv: string;
  edSig: string;
  ecPub: string;
  ecPriv: string;
  ecSig: string;
  rsaPub: string;
  rsaPriv: string;
  rsaSig: string;
  rsaOaep: string;
  xPub: string;
  xPriv: string;
}}

const d: NodeInteropPayload = JSON.parse({json_lit});

// Verify Node.js signatures & decrypt Node.js RSA-OAEP in ts-lite
assert.strictEqual(verify(null, "from-node", d.edPub, Buffer.from(d.edSig, "hex")), true);
assert.strictEqual(verify("sha256", "from-node-p521", d.ecPub, Buffer.from(d.ecSig, "hex")), true);
assert.strictEqual(verify("sha256", "from-node-rsa", d.rsaPub, Buffer.from(d.rsaSig, "hex")), true);
const pt = privateDecrypt({{ key: d.rsaPriv, oaepHash: "sha256" }}, Buffer.from(d.rsaOaep, "hex"));
assert.strictEqual(pt.toString("utf8"), "node-secret");

// Produce ts-lite signatures, RSA-OAEP ciphertext, and X25519 shared secret for Node.js to verify
const xLocal = generateKeyPairPemSync("x25519");
const shared = diffieHellman({{ privateKey: xLocal.privateKey, publicKey: d.xPub }});

export function exportForNode(): string {{
  return JSON.stringify({{
    edSig: sign(null, "from-tsl", d.edPriv).toString("hex"),
    ecSig: sign("sha256", "from-tsl-p521", d.ecPriv).toString("hex"),
    rsaSig: sign("sha256", "from-tsl-rsa", d.rsaPriv).toString("hex"),
    rsaOaep: publicEncrypt({{ key: d.rsaPub, oaepHash: "sha256" }}, "tsl-secret").toString("hex"),
    xLocalPub: xLocal.publicKey,
    xShared: shared.toString("hex"),
  }});
}}
"#,
        json_lit = serde_json_literal(&json),
    );
    vm.load("interop.ts", &src).unwrap();
    let export_fn = vm.get_func::<(), String>("exportForNode").unwrap();
    let tsl_out = export_fn.call(&mut vm, ()).unwrap();

    // Now ask real Node.js to verify all ts-lite outputs!
    let verify_script = r#"
const c = require('node:crypto');
const assert = require('node:assert/strict');
const nodeData = JSON.parse(process.argv[1]);
const tslData = JSON.parse(process.argv[2]);
assert.strictEqual(c.verify(null, Buffer.from('from-tsl'), nodeData.edPub, Buffer.from(tslData.edSig, 'hex')), true);
assert.strictEqual(c.verify('sha256', Buffer.from('from-tsl-p521'), nodeData.ecPub, Buffer.from(tslData.ecSig, 'hex')), true);
assert.strictEqual(c.verify('sha256', Buffer.from('from-tsl-rsa'), nodeData.rsaPub, Buffer.from(tslData.rsaSig, 'hex')), true);
const pt = c.privateDecrypt({ key: nodeData.rsaPriv, oaepHash: 'sha256' }, Buffer.from(tslData.rsaOaep, 'hex'));
assert.strictEqual(pt.toString('utf8'), 'tsl-secret');
const shared = c.diffieHellman({
  privateKey: c.createPrivateKey(nodeData.xPriv),
  publicKey: c.createPublicKey(tslData.xLocalPub),
});
assert.strictEqual(shared.toString('hex'), tslData.xShared);
"#;
    let verify_out = Command::new("node")
        .arg("-e")
        .arg(verify_script)
        .arg(&json)
        .arg(&tsl_out)
        .output()
        .unwrap();
    assert!(
        verify_out.status.success(),
        "Node.js cross-verification failed: {}",
        String::from_utf8_lossy(&verify_out.stderr)
    );
}

fn serde_json_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}
