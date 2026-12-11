//! Node.js-compatible `node:crypto` module for `ts-lite`.

mod primitives;

use ts_lite::{HostError, HostModule, Result, Vm};
use tsl_std_core::spawn_blocking;

use crate::primitives::HashAlg;

pub const CRYPTO_TS: &str = include_str!("../ts/crypto.ts");

/// Registers `node:crypto` (and bare alias `crypto`) on `vm`. Safe to call
/// multiple times.
pub fn register(vm: &mut Vm) -> Result<()> {
    tsl_std_core::register(vm)?;
    if !vm.has_module("host:tsl_std_crypto") {
        vm.register_module(host_module())?;
    }
    if !vm.has_ts_module("node:crypto") {
        vm.register_ts_module("node:crypto", CRYPTO_TS)?;
    }
    Ok(())
}

pub fn host_module() -> HostModule {
    HostModule::new("host:tsl_std_crypto")
        .func("randomBytes", |size: i32| -> std::result::Result<Vec<u8>, HostError> {
            let n = usize::try_from(size)
                .map_err(|_| HostError::range_error("size must be non-negative"))?;
            let mut buf = vec![0u8; n];
            primitives::fill_random(&mut buf)?;
            Ok(buf)
        })
        .func("randomUuid", || -> std::result::Result<String, HostError> {
            let mut b = [0u8; 16];
            primitives::fill_random(&mut b)?;
            b[6] = (b[6] & 0x0f) | 0x40; // version 4
            b[8] = (b[8] & 0x3f) | 0x80; // variant 10
            Ok(format!(
                "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
                b[0], b[1], b[2], b[3],
                b[4], b[5],
                b[6], b[7],
                b[8], b[9],
                b[10], b[11], b[12], b[13], b[14], b[15]
            ))
        })
        .func("randomInt", |min: f64, max: f64| -> std::result::Result<f64, HostError> {
            let min_i = min as i64;
            let max_i = max as i64;
            if max_i <= min_i {
                return Err(HostError::range_error("max must be greater than min"));
            }
            let range = (max_i - min_i) as u64;
            let limit = u64::MAX - (u64::MAX % range);
            let mut bytes = [0u8; 8];
            loop {
                primitives::fill_random(&mut bytes)?;
                let v = u64::from_le_bytes(bytes);
                if v < limit {
                    return Ok((min_i + (v % range) as i64) as f64);
                }
            }
        })
        .func("hash", |alg: String, data: Vec<u8>| -> std::result::Result<Vec<u8>, HostError> {
            Ok(HashAlg::parse(&alg)?.hash(&data))
        })
        .func(
            "hmac",
            |alg: String, key: Vec<u8>, data: Vec<u8>| -> std::result::Result<Vec<u8>, HostError> {
                Ok(primitives::hmac(HashAlg::parse(&alg)?, &key, &data))
            },
        )
        .func(
            "pbkdf2Sync",
            |password: Vec<u8>,
             salt: Vec<u8>,
             iterations: i32,
             keylen: i32,
             digest: String|
             -> std::result::Result<Vec<u8>, HostError> {
                let alg = HashAlg::parse(&digest)?;
                let iters = u32::try_from(iterations)
                    .ok()
                    .filter(|&n| n > 0)
                    .ok_or_else(|| HostError::range_error("iterations must be > 0"))?;
                let len = usize::try_from(keylen)
                    .map_err(|_| HostError::range_error("keylen must be >= 0"))?;
                Ok(primitives::pbkdf2(alg, &password, &salt, iters, len))
            },
        )
        .async_func(
            "pbkdf2Async",
            |password: Vec<u8>, salt: Vec<u8>, iterations: i32, keylen: i32, digest: String| {
                spawn_blocking(move || -> std::result::Result<Vec<u8>, HostError> {
                    let alg = HashAlg::parse(&digest)?;
                    let iters = u32::try_from(iterations)
                        .ok()
                        .filter(|&n| n > 0)
                        .ok_or_else(|| HostError::range_error("iterations must be > 0"))?;
                    let len = usize::try_from(keylen)
                        .map_err(|_| HostError::range_error("keylen must be >= 0"))?;
                    Ok(primitives::pbkdf2(alg, &password, &salt, iters, len))
                })
            },
        )
        .func(
            "hkdfSync",
            |digest: String,
             ikm: Vec<u8>,
             salt: Vec<u8>,
             info: Vec<u8>,
             keylen: i32|
             -> std::result::Result<Vec<u8>, HostError> {
                let alg = HashAlg::parse(&digest)?;
                let len = usize::try_from(keylen)
                    .map_err(|_| HostError::range_error("keylen must be >= 0"))?;
                primitives::hkdf(alg, &ikm, &salt, &info, len)
            },
        )
        .func(
            "timingSafeEqual",
            |a: Vec<u8>, b: Vec<u8>| -> std::result::Result<bool, HostError> {
                if a.len() != b.len() {
                    return Err(HostError::range_error("Input buffers must have the same byte length"));
                }
                let mut diff = 0u8;
                for (x, y) in a.iter().zip(b.iter()) {
                    diff |= x ^ y;
                }
                Ok(diff == 0)
            },
        )
        .func(
            "cipherEncrypt",
            |alg: String,
             key: Vec<u8>,
             iv: Vec<u8>,
             data: Vec<u8>,
             aad: Vec<u8>|
             -> std::result::Result<Vec<u8>, HostError> {
                let (ct, tag) = primitives::cipher_encrypt(&alg, &key, &iv, &data, &aad)?;
                // Pack: 1-byte tag_len + tag + ciphertext
                let mut out = Vec::with_capacity(1 + tag.len() + ct.len());
                out.push(tag.len() as u8);
                out.extend_from_slice(&tag);
                out.extend_from_slice(&ct);
                Ok(out)
            },
        )
        .func(
            "cipherDecrypt",
            |alg: String,
             key: Vec<u8>,
             iv: Vec<u8>,
             data: Vec<u8>,
             aad: Vec<u8>,
             tag: Vec<u8>|
             -> std::result::Result<Vec<u8>, HostError> {
                primitives::cipher_decrypt(&alg, &key, &iv, &data, &aad, &tag)
            },
        )
}
