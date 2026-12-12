//! RustCrypto-backed asymmetric cryptography:
//! - RSA (key generation, PKCS#1 v1.5 & PSS sign/verify, OAEP & PKCS#1 v1.5
//!   encrypt/decrypt)
//! - ECDSA & ECDH (P-256 / prime256v1, P-384 / secp384r1, P-521 / secp521r1,
//!   secp256k1)
//! - Ed25519 (RFC 8032 sign/verify + PKCS#8/SPKI PEM/DER)
//! - X25519 (RFC 7748 Diffie-Hellman + RFC 8410 PKCS#8/SPKI PEM/DER)
//! - KeyObject inspection, export, and public key derivation.

use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicI32, Ordering},
        Mutex, OnceLock,
    },
};

use der::pem::LineEnding;
use ed25519_dalek::{
    Signer as _, SigningKey as EdSigningKey, Verifier as _, VerifyingKey as EdVerifyingKey,
};
use md5::Md5;
use pkcs8::{DecodePrivateKey, DecodePublicKey, EncodePrivateKey, EncodePublicKey};
use rand_core::OsRng;
use rsa::{
    pkcs1::{DecodeRsaPrivateKey, DecodeRsaPublicKey, EncodeRsaPrivateKey, EncodeRsaPublicKey},
    pkcs1v15::Pkcs1v15Sign,
    pss::Pss,
    traits::PublicKeyParts,
    Oaep, Pkcs1v15Encrypt, RsaPrivateKey, RsaPublicKey,
};
use sha1::Sha1;
use sha2::{Sha224, Sha256, Sha384, Sha512};
use signature::hazmat::{PrehashSigner, PrehashVerifier};
use tsl_native::HostError;
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret as X25519Secret};

use crate::hashes::HashAlg;

// Node.js crypto.constants RSA padding values
pub const RSA_PKCS1_PADDING: i32 = 1;
pub const RSA_PKCS1_PSS_PADDING: i32 = 6;
pub const RSA_PSS_SALTLEN_DIGEST: i32 = -1;

// RFC 8410 X25519 ASN.1 DER prefixes
const X25519_SPKI_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x6e, 0x03, 0x21, 0x00,
];
const X25519_PKCS8_PREFIX: [u8; 16] = [
    0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x6e, 0x04, 0x22, 0x04, 0x20,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EcCurve {
    P256,
    P384,
    P521,
    Secp256k1,
}

impl EcCurve {
    pub fn parse(name: &str) -> Result<Self, HostError> {
        match name.to_ascii_lowercase().as_str() {
            "p-256" | "p256" | "prime256v1" | "secp256r1" => Ok(Self::P256),
            "p-384" | "p384" | "secp384r1" => Ok(Self::P384),
            "p-521" | "p521" | "secp521r1" => Ok(Self::P521),
            "secp256k1" => Ok(Self::Secp256k1),
            _ => Err(HostError::type_error(format!(
                "Unsupported elliptic curve: {name}"
            ))),
        }
    }
}

pub const SUPPORTED_CURVES: &[&str] = &["prime256v1", "secp256k1", "secp384r1", "secp521r1"];

pub enum ParsedPrivateKey {
    Rsa(RsaPrivateKey),
    P256(p256::SecretKey),
    P384(p384::SecretKey),
    P521(p521::SecretKey),
    Secp256k1(k256::SecretKey),
    Ed25519(EdSigningKey),
    X25519(X25519Secret),
}

pub enum ParsedPublicKey {
    Rsa(RsaPublicKey),
    P256(p256::PublicKey),
    P384(p384::PublicKey),
    P521(p521::PublicKey),
    Secp256k1(k256::PublicKey),
    Ed25519(EdVerifyingKey),
    X25519(X25519PublicKey),
}

fn encode_x25519_pkcs8_der(secret: &X25519Secret) -> Vec<u8> {
    let mut out = Vec::with_capacity(48);
    out.extend_from_slice(&X25519_PKCS8_PREFIX);
    out.extend_from_slice(secret.as_bytes());
    out
}

fn encode_x25519_spki_der(public: &X25519PublicKey) -> Vec<u8> {
    let mut out = Vec::with_capacity(44);
    out.extend_from_slice(&X25519_SPKI_PREFIX);
    out.extend_from_slice(public.as_bytes());
    out
}

fn parse_x25519_pkcs8_der(der: &[u8]) -> Option<X25519Secret> {
    if der.len() == 48 && der.starts_with(&X25519_PKCS8_PREFIX) {
        let mut raw = [0u8; 32];
        raw.copy_from_slice(&der[16..48]);
        return Some(X25519Secret::from(raw));
    }
    // Also handle PKCS#8 with optional public key field (version=1)
    if let Ok(info) = pkcs8::PrivateKeyInfo::try_from(der) {
        if info.algorithm.oid.to_string() == "1.3.101.110"
            && info.private_key.len() == 34
            && info.private_key[0] == 0x04
            && info.private_key[1] == 0x20
        {
            let mut raw = [0u8; 32];
            raw.copy_from_slice(&info.private_key[2..34]);
            return Some(X25519Secret::from(raw));
        }
    }
    None
}

fn parse_x25519_spki_der(der: &[u8]) -> Option<X25519PublicKey> {
    if der.len() == 44 && der.starts_with(&X25519_SPKI_PREFIX) {
        let mut raw = [0u8; 32];
        raw.copy_from_slice(&der[12..44]);
        return Some(X25519PublicKey::from(raw));
    }
    None
}

fn pem_to_der_any(input: &[u8]) -> Option<(String, Vec<u8>)> {
    let s = std::str::from_utf8(input).ok()?;
    let trimmed = s.trim();
    if !trimmed.starts_with("-----BEGIN ") {
        return None;
    }
    let (label, der) = pem_rfc7468_decode(trimmed)?;
    Some((label, der))
}

fn pem_rfc7468_decode(s: &str) -> Option<(String, Vec<u8>)> {
    let doc = der::pem::decode_vec(s.as_bytes()).ok()?;
    Some((doc.0.to_string(), doc.1))
}

fn der_to_pem(label: &str, der: &[u8]) -> Result<String, HostError> {
    der::pem::encode_string(label, LineEnding::LF, der)
        .map_err(|e| HostError::msg(format!("PEM encode failed: {e}")))
}

pub fn parse_private_key(input: &[u8], key_format: &str) -> Result<ParsedPrivateKey, HostError> {
    // Handle PEM (either explicit or auto-detected)
    if key_format != "der" {
        if let Some((label, der)) = pem_to_der_any(input) {
            return parse_private_key_der(&der, Some(&label));
        }
    }
    parse_private_key_der(input, None)
}

fn parse_private_key_der(
    der: &[u8],
    pem_label: Option<&str>,
) -> Result<ParsedPrivateKey, HostError> {
    if let Some("RSA PRIVATE KEY") = pem_label {
        if let Ok(k) = RsaPrivateKey::from_pkcs1_der(der) {
            return Ok(ParsedPrivateKey::Rsa(k));
        }
    }
    if let Some("EC PRIVATE KEY") = pem_label {
        if let Ok(k) = p256::SecretKey::from_sec1_der(der) {
            return Ok(ParsedPrivateKey::P256(k));
        }
        if let Ok(k) = p384::SecretKey::from_sec1_der(der) {
            return Ok(ParsedPrivateKey::P384(k));
        }
        if let Ok(k) = p521::SecretKey::from_sec1_der(der) {
            return Ok(ParsedPrivateKey::P521(k));
        }
        if let Ok(k) = k256::SecretKey::from_sec1_der(der) {
            return Ok(ParsedPrivateKey::Secp256k1(k));
        }
    }
    if let Some(k) = parse_x25519_pkcs8_der(der) {
        return Ok(ParsedPrivateKey::X25519(k));
    }
    if let Ok(k) = EdSigningKey::from_pkcs8_der(der) {
        return Ok(ParsedPrivateKey::Ed25519(k));
    }
    if let Ok(k) = RsaPrivateKey::from_pkcs8_der(der) {
        return Ok(ParsedPrivateKey::Rsa(k));
    }
    if let Ok(k) = p256::SecretKey::from_pkcs8_der(der) {
        return Ok(ParsedPrivateKey::P256(k));
    }
    if let Ok(k) = p384::SecretKey::from_pkcs8_der(der) {
        return Ok(ParsedPrivateKey::P384(k));
    }
    if let Ok(k) = p521::SecretKey::from_pkcs8_der(der) {
        return Ok(ParsedPrivateKey::P521(k));
    }
    if let Ok(k) = k256::SecretKey::from_pkcs8_der(der) {
        return Ok(ParsedPrivateKey::Secp256k1(k));
    }
    // Fallback: PKCS#1 or SEC1 DER without PEM label
    if let Ok(k) = RsaPrivateKey::from_pkcs1_der(der) {
        return Ok(ParsedPrivateKey::Rsa(k));
    }
    if let Ok(k) = p256::SecretKey::from_sec1_der(der) {
        return Ok(ParsedPrivateKey::P256(k));
    }
    if let Ok(k) = p384::SecretKey::from_sec1_der(der) {
        return Ok(ParsedPrivateKey::P384(k));
    }
    if let Ok(k) = p521::SecretKey::from_sec1_der(der) {
        return Ok(ParsedPrivateKey::P521(k));
    }
    if let Ok(k) = k256::SecretKey::from_sec1_der(der) {
        return Ok(ParsedPrivateKey::Secp256k1(k));
    }
    Err(HostError::type_error("Unsupported or invalid private key"))
}

pub fn parse_public_key(input: &[u8], key_format: &str) -> Result<ParsedPublicKey, HostError> {
    if key_format != "der" {
        if let Some((label, der)) = pem_to_der_any(input) {
            // If a private key was passed to createPublicKey / verify, derive
            // public key!
            if label.contains("PRIVATE KEY") {
                return Ok(private_to_public(&parse_private_key_der(
                    &der,
                    Some(&label),
                )?));
            }
            return parse_public_key_der(&der, Some(&label));
        }
    }
    if let Ok(pubk) = parse_public_key_der(input, None) {
        return Ok(pubk);
    }
    if let Ok(privk) = parse_private_key_der(input, None) {
        return Ok(private_to_public(&privk));
    }
    Err(HostError::type_error("Unsupported or invalid public key"))
}

fn parse_public_key_der(der: &[u8], pem_label: Option<&str>) -> Result<ParsedPublicKey, HostError> {
    if let Some("RSA PUBLIC KEY") = pem_label {
        if let Ok(k) = RsaPublicKey::from_pkcs1_der(der) {
            return Ok(ParsedPublicKey::Rsa(k));
        }
    }
    if let Some(k) = parse_x25519_spki_der(der) {
        return Ok(ParsedPublicKey::X25519(k));
    }
    if let Ok(k) = EdVerifyingKey::from_public_key_der(der) {
        return Ok(ParsedPublicKey::Ed25519(k));
    }
    if let Ok(k) = RsaPublicKey::from_public_key_der(der) {
        return Ok(ParsedPublicKey::Rsa(k));
    }
    if let Ok(k) = p256::PublicKey::from_public_key_der(der) {
        return Ok(ParsedPublicKey::P256(k));
    }
    if let Ok(k) = p384::PublicKey::from_public_key_der(der) {
        return Ok(ParsedPublicKey::P384(k));
    }
    if let Ok(k) = p521::PublicKey::from_public_key_der(der) {
        return Ok(ParsedPublicKey::P521(k));
    }
    if let Ok(k) = k256::PublicKey::from_public_key_der(der) {
        return Ok(ParsedPublicKey::Secp256k1(k));
    }
    if let Ok(k) = RsaPublicKey::from_pkcs1_der(der) {
        return Ok(ParsedPublicKey::Rsa(k));
    }
    Err(HostError::type_error("Unsupported or invalid public key"))
}

pub fn private_to_public(k: &ParsedPrivateKey) -> ParsedPublicKey {
    match k {
        ParsedPrivateKey::Rsa(r) => ParsedPublicKey::Rsa(r.to_public_key()),
        ParsedPrivateKey::P256(s) => ParsedPublicKey::P256(s.public_key()),
        ParsedPrivateKey::P384(s) => ParsedPublicKey::P384(s.public_key()),
        ParsedPrivateKey::P521(s) => ParsedPublicKey::P521(s.public_key()),
        ParsedPrivateKey::Secp256k1(s) => ParsedPublicKey::Secp256k1(s.public_key()),
        ParsedPrivateKey::Ed25519(s) => ParsedPublicKey::Ed25519(s.verifying_key()),
        ParsedPrivateKey::X25519(s) => ParsedPublicKey::X25519(X25519PublicKey::from(s)),
    }
}

pub fn export_private_key(
    k: &ParsedPrivateKey,
    key_type: &str,
    format: &str,
) -> Result<Vec<u8>, HostError> {
    let want_der = format.eq_ignore_ascii_case("der");
    let use_pkcs1 = key_type.eq_ignore_ascii_case("pkcs1");
    let use_sec1 = key_type.eq_ignore_ascii_case("sec1");

    if use_pkcs1 {
        let ParsedPrivateKey::Rsa(rsa) = k else {
            return Err(HostError::type_error(
                "PKCS#1 export is only valid for RSA keys",
            ));
        };
        return if want_der {
            Ok(rsa
                .to_pkcs1_der()
                .map_err(|e| HostError::msg(format!("PKCS#1 encode failed: {e}")))?
                .as_bytes()
                .to_vec())
        } else {
            Ok(rsa
                .to_pkcs1_pem(LineEnding::LF)
                .map_err(|e| HostError::msg(format!("PKCS#1 PEM failed: {e}")))?
                .as_bytes()
                .to_vec())
        };
    }

    if use_sec1 {
        let der_bytes = match k {
            ParsedPrivateKey::P256(s) => s
                .to_sec1_der()
                .map_err(|e| HostError::msg(format!("SEC1 encode failed: {e}")))?
                .to_vec(),
            ParsedPrivateKey::P384(s) => s
                .to_sec1_der()
                .map_err(|e| HostError::msg(format!("SEC1 encode failed: {e}")))?
                .to_vec(),
            ParsedPrivateKey::P521(s) => s
                .to_sec1_der()
                .map_err(|e| HostError::msg(format!("SEC1 encode failed: {e}")))?
                .to_vec(),
            ParsedPrivateKey::Secp256k1(s) => s
                .to_sec1_der()
                .map_err(|e| HostError::msg(format!("SEC1 encode failed: {e}")))?
                .to_vec(),
            _ => {
                return Err(HostError::type_error(
                    "SEC1 export is only valid for EC keys",
                ))
            }
        };
        return if want_der {
            Ok(der_bytes)
        } else {
            Ok(der_to_pem("EC PRIVATE KEY", &der_bytes)?.into_bytes())
        };
    }

    // Default: PKCS#8
    let der_bytes: Vec<u8> = match k {
        ParsedPrivateKey::Rsa(r) => r
            .to_pkcs8_der()
            .map_err(|e| HostError::msg(format!("PKCS#8 encode failed: {e}")))?
            .as_bytes()
            .to_vec(),
        ParsedPrivateKey::P256(s) => s
            .to_pkcs8_der()
            .map_err(|e| HostError::msg(format!("PKCS#8 encode failed: {e}")))?
            .as_bytes()
            .to_vec(),
        ParsedPrivateKey::P384(s) => s
            .to_pkcs8_der()
            .map_err(|e| HostError::msg(format!("PKCS#8 encode failed: {e}")))?
            .as_bytes()
            .to_vec(),
        ParsedPrivateKey::P521(s) => s
            .to_pkcs8_der()
            .map_err(|e| HostError::msg(format!("PKCS#8 encode failed: {e}")))?
            .as_bytes()
            .to_vec(),
        ParsedPrivateKey::Secp256k1(s) => s
            .to_pkcs8_der()
            .map_err(|e| HostError::msg(format!("PKCS#8 encode failed: {e}")))?
            .as_bytes()
            .to_vec(),
        ParsedPrivateKey::Ed25519(s) => s
            .to_pkcs8_der()
            .map_err(|e| HostError::msg(format!("PKCS#8 encode failed: {e}")))?
            .as_bytes()
            .to_vec(),
        ParsedPrivateKey::X25519(s) => encode_x25519_pkcs8_der(s),
    };
    if want_der {
        Ok(der_bytes)
    } else {
        Ok(der_to_pem("PRIVATE KEY", &der_bytes)?.into_bytes())
    }
}

pub fn export_public_key(
    k: &ParsedPublicKey,
    key_type: &str,
    format: &str,
) -> Result<Vec<u8>, HostError> {
    let want_der = format.eq_ignore_ascii_case("der");
    let use_pkcs1 = key_type.eq_ignore_ascii_case("pkcs1");

    if use_pkcs1 {
        let ParsedPublicKey::Rsa(rsa) = k else {
            return Err(HostError::type_error(
                "PKCS#1 export is only valid for RSA keys",
            ));
        };
        return if want_der {
            Ok(rsa
                .to_pkcs1_der()
                .map_err(|e| HostError::msg(format!("PKCS#1 encode failed: {e}")))?
                .as_bytes()
                .to_vec())
        } else {
            Ok(rsa
                .to_pkcs1_pem(LineEnding::LF)
                .map_err(|e| HostError::msg(format!("PKCS#1 PEM failed: {e}")))?
                .as_bytes()
                .to_vec())
        };
    }

    // Default: SPKI
    let der_bytes: Vec<u8> = match k {
        ParsedPublicKey::Rsa(r) => r
            .to_public_key_der()
            .map_err(|e| HostError::msg(format!("SPKI encode failed: {e}")))?
            .as_bytes()
            .to_vec(),
        ParsedPublicKey::P256(p) => p
            .to_public_key_der()
            .map_err(|e| HostError::msg(format!("SPKI encode failed: {e}")))?
            .as_bytes()
            .to_vec(),
        ParsedPublicKey::P384(p) => p
            .to_public_key_der()
            .map_err(|e| HostError::msg(format!("SPKI encode failed: {e}")))?
            .as_bytes()
            .to_vec(),
        ParsedPublicKey::P521(p) => p
            .to_public_key_der()
            .map_err(|e| HostError::msg(format!("SPKI encode failed: {e}")))?
            .as_bytes()
            .to_vec(),
        ParsedPublicKey::Secp256k1(p) => p
            .to_public_key_der()
            .map_err(|e| HostError::msg(format!("SPKI encode failed: {e}")))?
            .as_bytes()
            .to_vec(),
        ParsedPublicKey::Ed25519(p) => p
            .to_public_key_der()
            .map_err(|e| HostError::msg(format!("SPKI encode failed: {e}")))?
            .as_bytes()
            .to_vec(),
        ParsedPublicKey::X25519(p) => encode_x25519_spki_der(p),
    };
    if want_der {
        Ok(der_bytes)
    } else {
        Ok(der_to_pem("PUBLIC KEY", &der_bytes)?.into_bytes())
    }
}

/// Generates a key pair and returns `[publicKeyBytes, privateKeyBytes]`.
pub fn generate_key_pair(
    kind: &str,
    modulus_length: usize,
    named_curve: &str,
    pub_type: &str,
    pub_format: &str,
    priv_type: &str,
    priv_format: &str,
) -> Result<(Vec<u8>, Vec<u8>), HostError> {
    let priv_key = match kind.to_ascii_lowercase().as_str() {
        "rsa" | "rsa-pss" => {
            let bits = if modulus_length == 0 {
                2048
            } else {
                modulus_length
            };
            if bits < 512 {
                return Err(HostError::range_error("RSA modulusLength must be >= 512"));
            }
            ParsedPrivateKey::Rsa(
                RsaPrivateKey::new(&mut OsRng, bits)
                    .map_err(|e| HostError::msg(format!("RSA keygen failed: {e}")))?,
            )
        }
        "ec" => match EcCurve::parse(if named_curve.is_empty() {
            "prime256v1"
        } else {
            named_curve
        })? {
            EcCurve::P256 => ParsedPrivateKey::P256(p256::SecretKey::random(&mut OsRng)),
            EcCurve::P384 => ParsedPrivateKey::P384(p384::SecretKey::random(&mut OsRng)),
            EcCurve::P521 => ParsedPrivateKey::P521(p521::SecretKey::random(&mut OsRng)),
            EcCurve::Secp256k1 => ParsedPrivateKey::Secp256k1(k256::SecretKey::random(&mut OsRng)),
        },
        "ed25519" => ParsedPrivateKey::Ed25519(EdSigningKey::generate(&mut OsRng)),
        "x25519" => ParsedPrivateKey::X25519(X25519Secret::random_from_rng(OsRng)),
        _ => {
            return Err(HostError::type_error(format!(
                "Unsupported key pair type: {kind}"
            )))
        }
    };
    let pub_key = private_to_public(&priv_key);
    let pub_out = export_public_key(
        &pub_key,
        if pub_type.is_empty() {
            "spki"
        } else {
            pub_type
        },
        if pub_format.is_empty() {
            "pem"
        } else {
            pub_format
        },
    )?;
    let priv_out = export_private_key(
        &priv_key,
        if priv_type.is_empty() {
            "pkcs8"
        } else {
            priv_type
        },
        if priv_format.is_empty() {
            "pem"
        } else {
            priv_format
        },
    )?;
    Ok((pub_out, priv_out))
}

/// Inspects a key and returns a `|`-delimited metadata string:
/// `keyType|asymmetricKeyType|modulusLength|namedCurve`
pub fn inspect_key(input: &[u8], is_private: bool, format: &str) -> Result<String, HostError> {
    if is_private {
        let k = parse_private_key(input, format)?;
        Ok(match k {
            ParsedPrivateKey::Rsa(r) => format!("private|rsa|{}|", r.size() * 8),
            ParsedPrivateKey::P256(_) => "private|ec|0|prime256v1".to_string(),
            ParsedPrivateKey::P384(_) => "private|ec|0|secp384r1".to_string(),
            ParsedPrivateKey::P521(_) => "private|ec|0|secp521r1".to_string(),
            ParsedPrivateKey::Secp256k1(_) => "private|ec|0|secp256k1".to_string(),
            ParsedPrivateKey::Ed25519(_) => "private|ed25519|0|".to_string(),
            ParsedPrivateKey::X25519(_) => "private|x25519|0|".to_string(),
        })
    } else {
        let k = parse_public_key(input, format)?;
        Ok(match k {
            ParsedPublicKey::Rsa(r) => format!("public|rsa|{}|", r.size() * 8),
            ParsedPublicKey::P256(_) => "public|ec|0|prime256v1".to_string(),
            ParsedPublicKey::P384(_) => "public|ec|0|secp384r1".to_string(),
            ParsedPublicKey::P521(_) => "public|ec|0|secp521r1".to_string(),
            ParsedPublicKey::Secp256k1(_) => "public|ec|0|secp256k1".to_string(),
            ParsedPublicKey::Ed25519(_) => "public|ed25519|0|".to_string(),
            ParsedPublicKey::X25519(_) => "public|x25519|0|".to_string(),
        })
    }
}

// ============================================================================
// Sign & Verify (RSA PKCS#1 v1.5, RSA-PSS, ECDSA DER/IEEE-P1363, Ed25519)
// ============================================================================

fn rsa_pss_salt_len(salt_length: i32, key_bytes: usize, digest_len: usize) -> usize {
    if salt_length >= 0 {
        salt_length as usize
    } else if salt_length == RSA_PSS_SALTLEN_DIGEST {
        digest_len
    } else {
        // RSA_PSS_SALTLEN_MAX_SIGN / AUTO: emLen - hLen - 2
        key_bytes.saturating_sub(digest_len + 2)
    }
}

/// Left-pads a digest shorter than `min_len` with leading zeros so `bits2field`
/// (which enforces a minimum length of `field_size / 2`) accepts any hash
/// digest (e.g., SHA-256 on P-521 or SHA-1 on P-384) identically to OpenSSL /
/// FIPS 186-4.
fn pad_ecdsa_prehash(digest: &[u8], field_bytes: usize) -> Vec<u8> {
    if digest.len() < field_bytes {
        let mut padded = vec![0u8; field_bytes];
        padded[field_bytes - digest.len()..].copy_from_slice(digest);
        padded
    } else {
        digest.to_vec()
    }
}

pub fn sign_data(
    algorithm: &str,
    data: &[u8],
    key_bytes: &[u8],
    key_format: &str,
    padding: i32,
    salt_length: i32,
    dsa_encoding: &str,
) -> Result<Vec<u8>, HostError> {
    let priv_key = parse_private_key(key_bytes, key_format)?;
    match priv_key {
        ParsedPrivateKey::Ed25519(sk) => Ok(sk.sign(data).to_bytes().to_vec()),
        ParsedPrivateKey::Rsa(rsa) => {
            let alg = HashAlg::parse(algorithm)?;
            let digest = alg.hash(data, None)?;
            if padding == RSA_PKCS1_PSS_PADDING {
                let slen = rsa_pss_salt_len(salt_length, rsa.size(), digest.len());
                macro_rules! sign_pss {
                    ($D:ty) => {
                        rsa.sign_with_rng(&mut OsRng, Pss::new_with_salt::<$D>(slen), &digest)
                            .map_err(|e| HostError::msg(format!("RSA-PSS sign failed: {e}")))
                    };
                }
                match alg {
                    HashAlg::Sha256 => sign_pss!(Sha256),
                    HashAlg::Sha384 => sign_pss!(Sha384),
                    HashAlg::Sha512 => sign_pss!(Sha512),
                    HashAlg::Sha224 => sign_pss!(Sha224),
                    HashAlg::Sha1 => sign_pss!(Sha1),
                    HashAlg::Md5 => sign_pss!(Md5),
                    _ => Err(HostError::type_error(
                        "Unsupported digest for RSA-PSS signing",
                    )),
                }
            } else {
                // Default: RSA PKCS#1 v1.5
                let scheme = match alg {
                    HashAlg::Sha256 => Pkcs1v15Sign::new::<Sha256>(),
                    HashAlg::Sha384 => Pkcs1v15Sign::new::<Sha384>(),
                    HashAlg::Sha512 => Pkcs1v15Sign::new::<Sha512>(),
                    HashAlg::Sha224 => Pkcs1v15Sign::new::<Sha224>(),
                    HashAlg::Sha1 => Pkcs1v15Sign::new::<Sha1>(),
                    HashAlg::Md5 => Pkcs1v15Sign::new::<Md5>(),
                    _ => {
                        return Err(HostError::type_error(
                            "Unsupported digest for RSA PKCS#1 signing",
                        ))
                    }
                };
                rsa.sign(scheme, &digest)
                    .map_err(|e| HostError::msg(format!("RSA sign failed: {e}")))
            }
        }
        ParsedPrivateKey::P256(sk) => {
            let digest = pad_ecdsa_prehash(&HashAlg::parse(algorithm)?.hash(data, None)?, 32);
            let signer = p256::ecdsa::SigningKey::from(sk);
            let sig: p256::ecdsa::Signature = signer
                .sign_prehash(&digest)
                .map_err(|e| HostError::msg(format!("ECDSA P-256 sign failed: {e}")))?;
            if dsa_encoding.eq_ignore_ascii_case("ieee-p1363") {
                Ok(sig.to_bytes().to_vec())
            } else {
                Ok(sig.to_der().as_bytes().to_vec())
            }
        }
        ParsedPrivateKey::P384(sk) => {
            let digest = pad_ecdsa_prehash(&HashAlg::parse(algorithm)?.hash(data, None)?, 48);
            let signer = p384::ecdsa::SigningKey::from(sk);
            let sig: p384::ecdsa::Signature = signer
                .sign_prehash(&digest)
                .map_err(|e| HostError::msg(format!("ECDSA P-384 sign failed: {e}")))?;
            if dsa_encoding.eq_ignore_ascii_case("ieee-p1363") {
                Ok(sig.to_bytes().to_vec())
            } else {
                Ok(sig.to_der().as_bytes().to_vec())
            }
        }
        ParsedPrivateKey::P521(sk) => {
            let digest = pad_ecdsa_prehash(&HashAlg::parse(algorithm)?.hash(data, None)?, 66);
            let signer = p521::ecdsa::SigningKey::from_bytes(&sk.to_bytes())
                .map_err(|e| HostError::msg(format!("ECDSA P-521 key error: {e}")))?;
            let sig: p521::ecdsa::Signature = signer
                .sign_prehash(&digest)
                .map_err(|e| HostError::msg(format!("ECDSA P-521 sign failed: {e}")))?;
            if dsa_encoding.eq_ignore_ascii_case("ieee-p1363") {
                Ok(sig.to_bytes().to_vec())
            } else {
                Ok(sig.to_der().as_bytes().to_vec())
            }
        }
        ParsedPrivateKey::Secp256k1(sk) => {
            let digest = pad_ecdsa_prehash(&HashAlg::parse(algorithm)?.hash(data, None)?, 32);
            let signer = k256::ecdsa::SigningKey::from(sk);
            let sig: k256::ecdsa::Signature = signer
                .sign_prehash(&digest)
                .map_err(|e| HostError::msg(format!("ECDSA secp256k1 sign failed: {e}")))?;
            if dsa_encoding.eq_ignore_ascii_case("ieee-p1363") {
                Ok(sig.to_bytes().to_vec())
            } else {
                Ok(sig.to_der().as_bytes().to_vec())
            }
        }
        ParsedPrivateKey::X25519(_) => Err(HostError::type_error(
            "X25519 keys cannot be used for signing",
        )),
    }
}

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
) -> Result<bool, HostError> {
    let pub_key = parse_public_key(key_bytes, key_format)?;
    match pub_key {
        ParsedPublicKey::Ed25519(vk) => {
            let Ok(sig) = ed25519_dalek::Signature::from_slice(sig_bytes) else {
                return Ok(false);
            };
            Ok(vk.verify(data, &sig).is_ok())
        }
        ParsedPublicKey::Rsa(rsa) => {
            let alg = HashAlg::parse(algorithm)?;
            let digest = alg.hash(data, None)?;
            if padding == RSA_PKCS1_PSS_PADDING {
                // Node.js RSA_PSS_SALTLEN_AUTO (-2) accepts any valid salt
                // length, while rsa::Pss::new::<D>() verifies with digest salt
                // or auto.
                macro_rules! verify_pss {
                    ($D:ty) => {{
                        let pss = if salt_length >= 0 {
                            Pss::new_with_salt::<$D>(salt_length as usize)
                        } else if salt_length == RSA_PSS_SALTLEN_DIGEST {
                            Pss::new_with_salt::<$D>(digest.len())
                        } else {
                            Pss::new::<$D>()
                        };
                        Ok(rsa.verify(pss, &digest, sig_bytes).is_ok())
                    }};
                }
                match alg {
                    HashAlg::Sha256 => verify_pss!(Sha256),
                    HashAlg::Sha384 => verify_pss!(Sha384),
                    HashAlg::Sha512 => verify_pss!(Sha512),
                    HashAlg::Sha224 => verify_pss!(Sha224),
                    HashAlg::Sha1 => verify_pss!(Sha1),
                    HashAlg::Md5 => verify_pss!(Md5),
                    _ => Err(HostError::type_error(
                        "Unsupported digest for RSA-PSS verification",
                    )),
                }
            } else {
                let scheme = match alg {
                    HashAlg::Sha256 => Pkcs1v15Sign::new::<Sha256>(),
                    HashAlg::Sha384 => Pkcs1v15Sign::new::<Sha384>(),
                    HashAlg::Sha512 => Pkcs1v15Sign::new::<Sha512>(),
                    HashAlg::Sha224 => Pkcs1v15Sign::new::<Sha224>(),
                    HashAlg::Sha1 => Pkcs1v15Sign::new::<Sha1>(),
                    HashAlg::Md5 => Pkcs1v15Sign::new::<Md5>(),
                    _ => {
                        return Err(HostError::type_error(
                            "Unsupported digest for RSA PKCS#1 verification",
                        ))
                    }
                };
                Ok(rsa.verify(scheme, &digest, sig_bytes).is_ok())
            }
        }
        ParsedPublicKey::P256(pk) => {
            let digest = pad_ecdsa_prehash(&HashAlg::parse(algorithm)?.hash(data, None)?, 32);
            let vk = p256::ecdsa::VerifyingKey::from(pk);
            let sig = if dsa_encoding.eq_ignore_ascii_case("ieee-p1363") {
                p256::ecdsa::Signature::from_slice(sig_bytes).ok()
            } else {
                p256::ecdsa::Signature::from_der(sig_bytes).ok()
            };
            Ok(sig.is_some_and(|s| vk.verify_prehash(&digest, &s).is_ok()))
        }
        ParsedPublicKey::P384(pk) => {
            let digest = pad_ecdsa_prehash(&HashAlg::parse(algorithm)?.hash(data, None)?, 48);
            let vk = p384::ecdsa::VerifyingKey::from(pk);
            let sig = if dsa_encoding.eq_ignore_ascii_case("ieee-p1363") {
                p384::ecdsa::Signature::from_slice(sig_bytes).ok()
            } else {
                p384::ecdsa::Signature::from_der(sig_bytes).ok()
            };
            Ok(sig.is_some_and(|s| vk.verify_prehash(&digest, &s).is_ok()))
        }
        ParsedPublicKey::P521(pk) => {
            use p521::elliptic_curve::sec1::ToEncodedPoint as _;
            let digest = pad_ecdsa_prehash(&HashAlg::parse(algorithm)?.hash(data, None)?, 66);
            let vk =
                p521::ecdsa::VerifyingKey::from_sec1_bytes(pk.to_encoded_point(false).as_bytes())
                    .map_err(|e| HostError::msg(format!("ECDSA P-521 key error: {e}")))?;
            let sig = if dsa_encoding.eq_ignore_ascii_case("ieee-p1363") {
                p521::ecdsa::Signature::from_slice(sig_bytes).ok()
            } else {
                p521::ecdsa::Signature::from_der(sig_bytes).ok()
            };
            Ok(sig.is_some_and(|s| vk.verify_prehash(&digest, &s).is_ok()))
        }
        ParsedPublicKey::Secp256k1(pk) => {
            let digest = pad_ecdsa_prehash(&HashAlg::parse(algorithm)?.hash(data, None)?, 32);
            let vk = k256::ecdsa::VerifyingKey::from(pk);
            let sig = if dsa_encoding.eq_ignore_ascii_case("ieee-p1363") {
                k256::ecdsa::Signature::from_slice(sig_bytes).ok()
            } else {
                k256::ecdsa::Signature::from_der(sig_bytes).ok()
            };
            Ok(sig.is_some_and(|s| vk.verify_prehash(&digest, &s).is_ok()))
        }
        ParsedPublicKey::X25519(_) => Err(HostError::type_error(
            "X25519 keys cannot be used for verification",
        )),
    }
}

// ============================================================================
// Asymmetric Encryption (RSA-OAEP & RSA PKCS#1 v1.5)
// ============================================================================

pub fn public_encrypt(
    key_bytes: &[u8],
    key_format: &str,
    data: &[u8],
    padding: i32,
    oaep_hash: &str,
    oaep_label: &[u8],
) -> Result<Vec<u8>, HostError> {
    let ParsedPublicKey::Rsa(rsa) = parse_public_key(key_bytes, key_format)? else {
        return Err(HostError::type_error("publicEncrypt requires an RSA key"));
    };
    if padding == RSA_PKCS1_PADDING {
        return rsa
            .encrypt(&mut OsRng, Pkcs1v15Encrypt, data)
            .map_err(|e| HostError::msg(format!("RSA PKCS#1 encrypt failed: {e}")));
    }
    let hash_name = if oaep_hash.is_empty() {
        "sha1"
    } else {
        oaep_hash
    };
    let alg = HashAlg::parse(hash_name)?;
    let label_opt = if oaep_label.is_empty() {
        None
    } else {
        Some(String::from_utf8_lossy(oaep_label).into_owned())
    };
    macro_rules! enc_oaep {
        ($D:ty) => {{
            let scheme = match label_opt {
                Some(l) => Oaep::new_with_label::<$D, _>(l),
                None => Oaep::new::<$D>(),
            };
            rsa.encrypt(&mut OsRng, scheme, data)
                .map_err(|e| HostError::msg(format!("RSA-OAEP encrypt failed: {e}")))
        }};
    }
    match alg {
        HashAlg::Sha1 => enc_oaep!(Sha1),
        HashAlg::Sha224 => enc_oaep!(Sha224),
        HashAlg::Sha256 => enc_oaep!(Sha256),
        HashAlg::Sha384 => enc_oaep!(Sha384),
        HashAlg::Sha512 => enc_oaep!(Sha512),
        _ => Err(HostError::type_error("Unsupported oaepHash")),
    }
}

pub fn private_decrypt(
    key_bytes: &[u8],
    key_format: &str,
    data: &[u8],
    padding: i32,
    oaep_hash: &str,
    oaep_label: &[u8],
) -> Result<Vec<u8>, HostError> {
    let ParsedPrivateKey::Rsa(rsa) = parse_private_key(key_bytes, key_format)? else {
        return Err(HostError::type_error("privateDecrypt requires an RSA key"));
    };
    if padding == RSA_PKCS1_PADDING {
        return rsa
            .decrypt(Pkcs1v15Encrypt, data)
            .map_err(|e| HostError::msg(format!("RSA PKCS#1 decrypt failed: {e}")));
    }
    let hash_name = if oaep_hash.is_empty() {
        "sha1"
    } else {
        oaep_hash
    };
    let alg = HashAlg::parse(hash_name)?;
    let label_opt = if oaep_label.is_empty() {
        None
    } else {
        Some(String::from_utf8_lossy(oaep_label).into_owned())
    };
    macro_rules! dec_oaep {
        ($D:ty) => {{
            let scheme = match label_opt {
                Some(l) => Oaep::new_with_label::<$D, _>(l),
                None => Oaep::new::<$D>(),
            };
            rsa.decrypt(scheme, data)
                .map_err(|e| HostError::msg(format!("RSA-OAEP decrypt failed: {e}")))
        }};
    }
    match alg {
        HashAlg::Sha1 => dec_oaep!(Sha1),
        HashAlg::Sha224 => dec_oaep!(Sha224),
        HashAlg::Sha256 => dec_oaep!(Sha256),
        HashAlg::Sha384 => dec_oaep!(Sha384),
        HashAlg::Sha512 => dec_oaep!(Sha512),
        _ => Err(HostError::type_error("Unsupported oaepHash")),
    }
}

// ============================================================================
// Diffie-Hellman (X25519 + EC) & stateful ECDH handles (`crypto.createECDH`)
// ============================================================================

pub fn diffie_hellman(
    priv_bytes: &[u8],
    priv_format: &str,
    pub_bytes: &[u8],
    pub_format: &str,
) -> Result<Vec<u8>, HostError> {
    let priv_k = parse_private_key(priv_bytes, priv_format)?;
    let pub_k = parse_public_key(pub_bytes, pub_format)?;
    match (priv_k, pub_k) {
        (ParsedPrivateKey::X25519(sk), ParsedPublicKey::X25519(pk)) => {
            Ok(sk.diffie_hellman(&pk).as_bytes().to_vec())
        }
        (ParsedPrivateKey::P256(sk), ParsedPublicKey::P256(pk)) => Ok(p256::ecdh::diffie_hellman(
            sk.to_nonzero_scalar(),
            pk.as_affine(),
        )
        .raw_secret_bytes()
        .to_vec()),
        (ParsedPrivateKey::P384(sk), ParsedPublicKey::P384(pk)) => Ok(p384::ecdh::diffie_hellman(
            sk.to_nonzero_scalar(),
            pk.as_affine(),
        )
        .raw_secret_bytes()
        .to_vec()),
        (ParsedPrivateKey::P521(sk), ParsedPublicKey::P521(pk)) => Ok(p521::ecdh::diffie_hellman(
            sk.to_nonzero_scalar(),
            pk.as_affine(),
        )
        .raw_secret_bytes()
        .to_vec()),
        (ParsedPrivateKey::Secp256k1(sk), ParsedPublicKey::Secp256k1(pk)) => Ok(
            k256::ecdh::diffie_hellman(sk.to_nonzero_scalar(), pk.as_affine())
                .raw_secret_bytes()
                .to_vec(),
        ),
        _ => Err(HostError::type_error(
            "Incompatible key types for diffieHellman",
        )),
    }
}

enum EcdhKey {
    P256(p256::SecretKey),
    P384(p384::SecretKey),
    P521(p521::SecretKey),
    Secp256k1(k256::SecretKey),
}

struct EcdhState {
    curve: EcCurve,
    key: Option<EcdhKey>,
}

fn ecdh_store() -> &'static Mutex<HashMap<i32, EcdhState>> {
    static STORE: OnceLock<Mutex<HashMap<i32, EcdhState>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

static NEXT_ECDH_ID: AtomicI32 = AtomicI32::new(1);

pub fn ecdh_create(curve_name: &str) -> Result<i32, HostError> {
    let curve = EcCurve::parse(curve_name)?;
    let id = NEXT_ECDH_ID.fetch_add(1, Ordering::Relaxed);
    ecdh_store()
        .lock()
        .unwrap()
        .insert(id, EcdhState { curve, key: None });
    Ok(id)
}

pub fn ecdh_generate_keys(id: i32, compressed: bool) -> Result<Vec<u8>, HostError> {
    let mut store = ecdh_store().lock().unwrap();
    let state = store
        .get_mut(&id)
        .ok_or_else(|| HostError::msg("Invalid ECDH handle"))?;
    state.key = Some(match state.curve {
        EcCurve::P256 => EcdhKey::P256(p256::SecretKey::random(&mut OsRng)),
        EcCurve::P384 => EcdhKey::P384(p384::SecretKey::random(&mut OsRng)),
        EcCurve::P521 => EcdhKey::P521(p521::SecretKey::random(&mut OsRng)),
        EcCurve::Secp256k1 => EcdhKey::Secp256k1(k256::SecretKey::random(&mut OsRng)),
    });
    ecdh_public_bytes(state.key.as_ref().unwrap(), compressed)
}

fn ecdh_public_bytes(key: &EcdhKey, compressed: bool) -> Result<Vec<u8>, HostError> {
    use p256::elliptic_curve::sec1::ToEncodedPoint as _;
    Ok(match key {
        EcdhKey::P256(s) => s
            .public_key()
            .to_encoded_point(compressed)
            .as_bytes()
            .to_vec(),
        EcdhKey::P384(s) => s
            .public_key()
            .to_encoded_point(compressed)
            .as_bytes()
            .to_vec(),
        EcdhKey::P521(s) => s
            .public_key()
            .to_encoded_point(compressed)
            .as_bytes()
            .to_vec(),
        EcdhKey::Secp256k1(s) => s
            .public_key()
            .to_encoded_point(compressed)
            .as_bytes()
            .to_vec(),
    })
}

pub fn ecdh_get_public_key(id: i32, compressed: bool) -> Result<Vec<u8>, HostError> {
    let store = ecdh_store().lock().unwrap();
    let state = store
        .get(&id)
        .ok_or_else(|| HostError::msg("Invalid ECDH handle"))?;
    let key = state
        .key
        .as_ref()
        .ok_or_else(|| HostError::msg("Failed to get ECDH public key (call generateKeys first)"))?;
    ecdh_public_bytes(key, compressed)
}

pub fn ecdh_get_private_key(id: i32) -> Result<Vec<u8>, HostError> {
    let store = ecdh_store().lock().unwrap();
    let state = store
        .get(&id)
        .ok_or_else(|| HostError::msg("Invalid ECDH handle"))?;
    let key = state
        .key
        .as_ref()
        .ok_or_else(|| HostError::msg("Failed to get ECDH private key"))?;
    Ok(match key {
        EcdhKey::P256(s) => s.to_bytes().to_vec(),
        EcdhKey::P384(s) => s.to_bytes().to_vec(),
        EcdhKey::P521(s) => s.to_bytes().to_vec(),
        EcdhKey::Secp256k1(s) => s.to_bytes().to_vec(),
    })
}

pub fn ecdh_set_private_key(id: i32, bytes: &[u8]) -> Result<(), HostError> {
    let mut store = ecdh_store().lock().unwrap();
    let state = store
        .get_mut(&id)
        .ok_or_else(|| HostError::msg("Invalid ECDH handle"))?;
    state.key = Some(match state.curve {
        EcCurve::P256 => EcdhKey::P256(
            p256::SecretKey::from_slice(bytes)
                .map_err(|e| HostError::msg(format!("Invalid P-256 private key: {e}")))?,
        ),
        EcCurve::P384 => EcdhKey::P384(
            p384::SecretKey::from_slice(bytes)
                .map_err(|e| HostError::msg(format!("Invalid P-384 private key: {e}")))?,
        ),
        EcCurve::P521 => EcdhKey::P521(
            p521::SecretKey::from_slice(bytes)
                .map_err(|e| HostError::msg(format!("Invalid P-521 private key: {e}")))?,
        ),
        EcCurve::Secp256k1 => EcdhKey::Secp256k1(
            k256::SecretKey::from_slice(bytes)
                .map_err(|e| HostError::msg(format!("Invalid secp256k1 private key: {e}")))?,
        ),
    });
    Ok(())
}

pub fn ecdh_compute_secret(id: i32, other_pub: &[u8]) -> Result<Vec<u8>, HostError> {
    let store = ecdh_store().lock().unwrap();
    let state = store
        .get(&id)
        .ok_or_else(|| HostError::msg("Invalid ECDH handle"))?;
    let key = state
        .key
        .as_ref()
        .ok_or_else(|| HostError::msg("ECDH key pair not generated"))?;
    match key {
        EcdhKey::P256(sk) => {
            let pk = p256::PublicKey::from_sec1_bytes(other_pub)
                .map_err(|e| HostError::msg(format!("Invalid P-256 public key: {e}")))?;
            Ok(
                p256::ecdh::diffie_hellman(sk.to_nonzero_scalar(), pk.as_affine())
                    .raw_secret_bytes()
                    .to_vec(),
            )
        }
        EcdhKey::P384(sk) => {
            let pk = p384::PublicKey::from_sec1_bytes(other_pub)
                .map_err(|e| HostError::msg(format!("Invalid P-384 public key: {e}")))?;
            Ok(
                p384::ecdh::diffie_hellman(sk.to_nonzero_scalar(), pk.as_affine())
                    .raw_secret_bytes()
                    .to_vec(),
            )
        }
        EcdhKey::P521(sk) => {
            let pk = p521::PublicKey::from_sec1_bytes(other_pub)
                .map_err(|e| HostError::msg(format!("Invalid P-521 public key: {e}")))?;
            Ok(
                p521::ecdh::diffie_hellman(sk.to_nonzero_scalar(), pk.as_affine())
                    .raw_secret_bytes()
                    .to_vec(),
            )
        }
        EcdhKey::Secp256k1(sk) => {
            let pk = k256::PublicKey::from_sec1_bytes(other_pub)
                .map_err(|e| HostError::msg(format!("Invalid secp256k1 public key: {e}")))?;
            Ok(
                k256::ecdh::diffie_hellman(sk.to_nonzero_scalar(), pk.as_affine())
                    .raw_secret_bytes()
                    .to_vec(),
            )
        }
    }
}
