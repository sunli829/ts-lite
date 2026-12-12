//! Node.js-compatible `node:crypto` module for `ts-lite`, backed by RustCrypto.

mod aria;
mod asymmetric;
mod ciphers;
mod hashes;

use ts_lite::{ts_module, HostError, HostModule, Result, Vm};
use tsl_std_core::spawn_blocking;

use crate::hashes::HashAlg;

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
    host_crypto::module()
}

#[ts_module(name = "host:tsl_std_crypto")]
mod host_crypto {
    use subtle::ConstantTimeEq;

    use super::*;

    #[ts_fn]
    pub fn random_bytes(size: i32) -> std::result::Result<Vec<u8>, HostError> {
        let n = usize::try_from(size)
            .map_err(|_| HostError::range_error("size must be non-negative"))?;
        let mut buf = vec![0u8; n];
        hashes::fill_random(&mut buf)?;
        Ok(buf)
    }

    #[ts_fn]
    pub fn random_uuid() -> std::result::Result<String, HostError> {
        let mut b = [0u8; 16];
        hashes::fill_random(&mut b)?;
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
    }

    #[ts_fn]
    pub fn random_int(min: f64, max: f64) -> std::result::Result<f64, HostError> {
        let min_i = min as i64;
        let max_i = max as i64;
        if max_i <= min_i {
            return Err(HostError::range_error("max must be greater than min"));
        }
        let range = (max_i - min_i) as u64;
        let limit = u64::MAX - (u64::MAX % range);
        let mut bytes = [0u8; 8];
        loop {
            hashes::fill_random(&mut bytes)?;
            let v = u64::from_le_bytes(bytes);
            if v < limit {
                return Ok((min_i + (v % range) as i64) as f64);
            }
        }
    }

    #[ts_fn]
    pub fn hash(
        alg: &str,
        data: &[u8],
        output_length: i32,
    ) -> std::result::Result<Vec<u8>, HostError> {
        let out_len = if output_length < 0 {
            None
        } else {
            Some(output_length as usize)
        };
        HashAlg::parse(alg)?.hash(data, out_len)
    }

    #[ts_fn]
    pub fn hmac(alg: &str, key: &[u8], data: &[u8]) -> std::result::Result<Vec<u8>, HostError> {
        hashes::hmac(HashAlg::parse(alg)?, key, data)
    }

    #[ts_fn]
    pub fn pbkdf2_sync(
        password: &[u8],
        salt: &[u8],
        iterations: i32,
        keylen: i32,
        digest: &str,
    ) -> std::result::Result<Vec<u8>, HostError> {
        let alg = HashAlg::parse(digest)?;
        let iters = u32::try_from(iterations)
            .ok()
            .filter(|&n| n > 0)
            .ok_or_else(|| HostError::range_error("iterations must be > 0"))?;
        let len =
            usize::try_from(keylen).map_err(|_| HostError::range_error("keylen must be >= 0"))?;
        hashes::pbkdf2(alg, password, salt, iters, len)
    }

    #[ts_fn]
    pub async fn pbkdf2_async(
        password: Vec<u8>,
        salt: Vec<u8>,
        iterations: i32,
        keylen: i32,
        digest: String,
    ) -> std::result::Result<Vec<u8>, HostError> {
        spawn_blocking(move || {
            let alg = HashAlg::parse(&digest)?;
            let iters = u32::try_from(iterations)
                .ok()
                .filter(|&n| n > 0)
                .ok_or_else(|| HostError::range_error("iterations must be > 0"))?;
            let len = usize::try_from(keylen)
                .map_err(|_| HostError::range_error("keylen must be >= 0"))?;
            hashes::pbkdf2(alg, &password, &salt, iters, len)
        })
        .await
    }

    #[ts_fn]
    pub fn hkdf_sync(
        digest: &str,
        ikm: &[u8],
        salt: &[u8],
        info: &[u8],
        keylen: i32,
    ) -> std::result::Result<Vec<u8>, HostError> {
        let alg = HashAlg::parse(digest)?;
        let len =
            usize::try_from(keylen).map_err(|_| HostError::range_error("keylen must be >= 0"))?;
        hashes::hkdf(alg, ikm, salt, info, len)
    }

    #[ts_fn]
    pub async fn hkdf_async(
        digest: String,
        ikm: Vec<u8>,
        salt: Vec<u8>,
        info: Vec<u8>,
        keylen: i32,
    ) -> std::result::Result<Vec<u8>, HostError> {
        spawn_blocking(move || {
            let alg = HashAlg::parse(&digest)?;
            let len = usize::try_from(keylen)
                .map_err(|_| HostError::range_error("keylen must be >= 0"))?;
            hashes::hkdf(alg, &ikm, &salt, &info, len)
        })
        .await
    }

    #[ts_fn]
    pub fn scrypt_sync(
        password: &[u8],
        salt: &[u8],
        keylen: i32,
        n: f64,
        r: i32,
        p: i32,
        maxmem: f64,
    ) -> std::result::Result<Vec<u8>, HostError> {
        let len =
            usize::try_from(keylen).map_err(|_| HostError::range_error("keylen must be >= 0"))?;
        let r_u = u32::try_from(r).map_err(|_| HostError::range_error("r must be > 0"))?;
        let p_u = u32::try_from(p).map_err(|_| HostError::range_error("p must be > 0"))?;
        hashes::scrypt_derive(password, salt, len, n as u64, r_u, p_u, maxmem as u64)
    }

    #[ts_fn]
    pub async fn scrypt_async(
        password: Vec<u8>,
        salt: Vec<u8>,
        keylen: i32,
        n: f64,
        r: i32,
        p: i32,
        maxmem: f64,
    ) -> std::result::Result<Vec<u8>, HostError> {
        spawn_blocking(move || {
            let len = usize::try_from(keylen)
                .map_err(|_| HostError::range_error("keylen must be >= 0"))?;
            let r_u = u32::try_from(r).map_err(|_| HostError::range_error("r must be > 0"))?;
            let p_u = u32::try_from(p).map_err(|_| HostError::range_error("p must be > 0"))?;
            hashes::scrypt_derive(&password, &salt, len, n as u64, r_u, p_u, maxmem as u64)
        })
        .await
    }

    #[ts_fn]
    pub fn timing_safe_equal(a: &[u8], b: &[u8]) -> std::result::Result<bool, HostError> {
        if a.len() != b.len() {
            return Err(HostError::range_error(
                "Input buffers must have the same byte length",
            ));
        }
        Ok(bool::from(a.ct_eq(b)))
    }

    #[ts_fn]
    pub fn cipher_encrypt(
        alg: &str,
        key: &[u8],
        iv: &[u8],
        data: &[u8],
        aad: &[u8],
        auto_pad: bool,
        tag_len: i32,
    ) -> std::result::Result<Vec<u8>, HostError> {
        let tlen = usize::try_from(tag_len).unwrap_or(0);
        let (ct, tag) = ciphers::cipher_encrypt(alg, key, iv, data, aad, auto_pad, tlen)?;
        let mut out = Vec::with_capacity(1 + tag.len() + ct.len());
        out.push(tag.len() as u8);
        out.extend_from_slice(&tag);
        out.extend_from_slice(&ct);
        Ok(out)
    }

    #[ts_fn]
    pub fn cipher_decrypt(
        alg: &str,
        key: &[u8],
        iv: &[u8],
        data: &[u8],
        aad: &[u8],
        tag: &[u8],
        auto_pad: bool,
    ) -> std::result::Result<Vec<u8>, HostError> {
        ciphers::cipher_decrypt(alg, key, iv, data, aad, tag, auto_pad)
    }

    #[ts_fn]
    pub fn get_hashes() -> Vec<String> {
        hashes::NODE_HASH_NAMES
            .iter()
            .map(|s| (*s).to_string())
            .collect()
    }

    #[ts_fn]
    pub fn get_ciphers() -> Vec<String> {
        ciphers::NODE_CIPHER_NAMES
            .iter()
            .map(|s| (*s).to_string())
            .collect()
    }

    #[ts_fn]
    pub fn get_curves() -> Vec<String> {
        asymmetric::SUPPORTED_CURVES
            .iter()
            .map(|s| (*s).to_string())
            .collect()
    }

    /// Generates an asymmetric key pair. Packs result as:
    /// `[4-byte LE pubLen][pubBytes][privBytes]`.
    #[ts_fn]
    pub fn generate_key_pair_sync(
        kind: &str,
        modulus_length: i32,
        named_curve: &str,
        pub_type: &str,
        pub_format: &str,
        priv_type: &str,
        priv_format: &str,
    ) -> std::result::Result<Vec<u8>, HostError> {
        let (pub_b, priv_b) = asymmetric::generate_key_pair(
            kind,
            modulus_length.max(0) as usize,
            named_curve,
            pub_type,
            pub_format,
            priv_type,
            priv_format,
        )?;
        let mut out = Vec::with_capacity(4 + pub_b.len() + priv_b.len());
        out.extend_from_slice(&(pub_b.len() as u32).to_le_bytes());
        out.extend_from_slice(&pub_b);
        out.extend_from_slice(&priv_b);
        Ok(out)
    }

    #[ts_fn]
    pub async fn generate_key_pair_async(
        kind: String,
        modulus_length: i32,
        named_curve: String,
        pub_type: String,
        pub_format: String,
        priv_type: String,
        priv_format: String,
    ) -> std::result::Result<Vec<u8>, HostError> {
        spawn_blocking(move || {
            let (pub_b, priv_b) = asymmetric::generate_key_pair(
                &kind,
                modulus_length.max(0) as usize,
                &named_curve,
                &pub_type,
                &pub_format,
                &priv_type,
                &priv_format,
            )?;
            let mut out = Vec::with_capacity(4 + pub_b.len() + priv_b.len());
            out.extend_from_slice(&(pub_b.len() as u32).to_le_bytes());
            out.extend_from_slice(&pub_b);
            out.extend_from_slice(&priv_b);
            Ok(out)
        })
        .await
    }

    #[ts_fn]
    pub fn inspect_key(
        input: &[u8],
        is_private: bool,
        format: &str,
    ) -> std::result::Result<String, HostError> {
        asymmetric::inspect_key(input, is_private, format)
    }

    #[ts_fn]
    pub fn export_key(
        input: &[u8],
        is_private: bool,
        in_format: &str,
        out_type: &str,
        out_format: &str,
    ) -> std::result::Result<Vec<u8>, HostError> {
        if is_private {
            let k = asymmetric::parse_private_key(input, in_format)?;
            asymmetric::export_private_key(&k, out_type, out_format)
        } else {
            let k = asymmetric::parse_public_key(input, in_format)?;
            asymmetric::export_public_key(&k, out_type, out_format)
        }
    }

    #[ts_fn]
    pub fn derive_public_key(
        input: &[u8],
        in_format: &str,
    ) -> std::result::Result<Vec<u8>, HostError> {
        let pk = asymmetric::parse_public_key(input, in_format)?;
        asymmetric::export_public_key(&pk, "spki", "pem")
    }

    #[ts_fn]
    pub fn sign_data(
        algorithm: &str,
        data: &[u8],
        key_bytes: &[u8],
        key_format: &str,
        padding: i32,
        salt_length: i32,
        dsa_encoding: &str,
    ) -> std::result::Result<Vec<u8>, HostError> {
        asymmetric::sign_data(
            algorithm,
            data,
            key_bytes,
            key_format,
            padding,
            salt_length,
            dsa_encoding,
        )
    }

    #[ts_fn]
    #[allow(clippy::too_many_arguments)]
    pub fn verify_data(
        algorithm: &str,
        data: &[u8],
        key_bytes: &[u8],
        key_format: &str,
        sig_bytes: &[u8],
        padding: i32,
        salt_length: i32,
        dsa_encoding: &str,
    ) -> std::result::Result<bool, HostError> {
        asymmetric::verify_data(
            algorithm,
            data,
            key_bytes,
            key_format,
            sig_bytes,
            padding,
            salt_length,
            dsa_encoding,
        )
    }

    #[ts_fn]
    pub fn public_encrypt(
        key_bytes: &[u8],
        key_format: &str,
        data: &[u8],
        padding: i32,
        oaep_hash: &str,
        oaep_label: &[u8],
    ) -> std::result::Result<Vec<u8>, HostError> {
        asymmetric::public_encrypt(key_bytes, key_format, data, padding, oaep_hash, oaep_label)
    }

    #[ts_fn]
    pub fn private_decrypt(
        key_bytes: &[u8],
        key_format: &str,
        data: &[u8],
        padding: i32,
        oaep_hash: &str,
        oaep_label: &[u8],
    ) -> std::result::Result<Vec<u8>, HostError> {
        asymmetric::private_decrypt(key_bytes, key_format, data, padding, oaep_hash, oaep_label)
    }

    #[ts_fn]
    pub fn diffie_hellman(
        priv_bytes: &[u8],
        priv_format: &str,
        pub_bytes: &[u8],
        pub_format: &str,
    ) -> std::result::Result<Vec<u8>, HostError> {
        asymmetric::diffie_hellman(priv_bytes, priv_format, pub_bytes, pub_format)
    }

    #[ts_fn]
    pub fn ecdh_create(curve_name: &str) -> std::result::Result<i32, HostError> {
        asymmetric::ecdh_create(curve_name)
    }

    #[ts_fn]
    pub fn ecdh_generate_keys(
        id: i32,
        compressed: bool,
    ) -> std::result::Result<Vec<u8>, HostError> {
        asymmetric::ecdh_generate_keys(id, compressed)
    }

    #[ts_fn]
    pub fn ecdh_get_public_key(
        id: i32,
        compressed: bool,
    ) -> std::result::Result<Vec<u8>, HostError> {
        asymmetric::ecdh_get_public_key(id, compressed)
    }

    #[ts_fn]
    pub fn ecdh_get_private_key(id: i32) -> std::result::Result<Vec<u8>, HostError> {
        asymmetric::ecdh_get_private_key(id)
    }

    #[ts_fn]
    pub fn ecdh_set_private_key(id: i32, bytes: &[u8]) -> std::result::Result<(), HostError> {
        asymmetric::ecdh_set_private_key(id, bytes)
    }

    #[ts_fn]
    pub fn ecdh_compute_secret(
        id: i32,
        other_pub: &[u8],
    ) -> std::result::Result<Vec<u8>, HostError> {
        asymmetric::ecdh_compute_secret(id, other_pub)
    }
}
