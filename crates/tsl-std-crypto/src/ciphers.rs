//! RustCrypto-backed symmetric ciphers covering Node.js v22
//! `crypto.getCiphers()`.

use aes::{Aes128, Aes192, Aes256};
use aes_gcm::{
    aead::{AeadInPlace, KeyInit as AeadKeyInit},
    AesGcm,
};
use aes_kw::{KekAes128, KekAes192, KekAes256};
use camellia::{Camellia128, Camellia192, Camellia256};
use ccm::Ccm;
use chacha20::{
    cipher::{KeyIvInit as StreamKeyIvInit, StreamCipher, StreamCipherSeek},
    ChaCha20,
};
use chacha20poly1305::ChaCha20Poly1305;
use cipher::{
    block_padding::{NoPadding, Pkcs7},
    consts::{U10, U11, U12, U13, U14, U15, U16, U4, U5, U6, U7, U8, U9},
    generic_array::GenericArray,
    AsyncStreamCipher, BlockCipher, BlockDecrypt, BlockDecryptMut, BlockEncrypt, BlockEncryptMut,
    BlockSizeUser, KeyInit,
};
use des::{TdesEde2, TdesEde3};
use ocb3::Ocb3;
use sm4::Sm4;
use tsl_native::HostError;
use xts_mode::Xts128;

use crate::aria::{Aria128, Aria192, Aria256};

/// Exact list of cipher names supported (aligned with Node.js v22
/// `crypto.getCiphers()`).
pub const NODE_CIPHER_NAMES: &[&str] = &[
    "aes-128-cbc",
    "aes-128-ccm",
    "aes-128-cfb",
    "aes-128-cfb1",
    "aes-128-cfb8",
    "aes-128-ctr",
    "aes-128-ecb",
    "aes-128-gcm",
    "aes-128-ocb",
    "aes-128-ofb",
    "aes-128-xts",
    "aes-192-cbc",
    "aes-192-ccm",
    "aes-192-cfb",
    "aes-192-cfb1",
    "aes-192-cfb8",
    "aes-192-ctr",
    "aes-192-ecb",
    "aes-192-gcm",
    "aes-192-ocb",
    "aes-192-ofb",
    "aes-256-cbc",
    "aes-256-ccm",
    "aes-256-cfb",
    "aes-256-cfb1",
    "aes-256-cfb8",
    "aes-256-ctr",
    "aes-256-ecb",
    "aes-256-gcm",
    "aes-256-ocb",
    "aes-256-ofb",
    "aes-256-xts",
    "aes128",
    "aes128-wrap",
    "aes128-wrap-pad",
    "aes192",
    "aes192-wrap",
    "aes192-wrap-pad",
    "aes256",
    "aes256-wrap",
    "aes256-wrap-pad",
    "aria-128-cbc",
    "aria-128-ccm",
    "aria-128-cfb",
    "aria-128-cfb1",
    "aria-128-cfb8",
    "aria-128-ctr",
    "aria-128-ecb",
    "aria-128-gcm",
    "aria-128-ofb",
    "aria-192-cbc",
    "aria-192-ccm",
    "aria-192-cfb",
    "aria-192-cfb1",
    "aria-192-cfb8",
    "aria-192-ctr",
    "aria-192-ecb",
    "aria-192-gcm",
    "aria-192-ofb",
    "aria-256-cbc",
    "aria-256-ccm",
    "aria-256-cfb",
    "aria-256-cfb1",
    "aria-256-cfb8",
    "aria-256-ctr",
    "aria-256-ecb",
    "aria-256-gcm",
    "aria-256-ofb",
    "aria128",
    "aria192",
    "aria256",
    "camellia-128-cbc",
    "camellia-128-cfb",
    "camellia-128-cfb1",
    "camellia-128-cfb8",
    "camellia-128-ctr",
    "camellia-128-ecb",
    "camellia-128-ofb",
    "camellia-192-cbc",
    "camellia-192-cfb",
    "camellia-192-cfb1",
    "camellia-192-cfb8",
    "camellia-192-ctr",
    "camellia-192-ecb",
    "camellia-192-ofb",
    "camellia-256-cbc",
    "camellia-256-cfb",
    "camellia-256-cfb1",
    "camellia-256-cfb8",
    "camellia-256-ctr",
    "camellia-256-ecb",
    "camellia-256-ofb",
    "camellia128",
    "camellia192",
    "camellia256",
    "chacha20",
    "chacha20-poly1305",
    "des-ede",
    "des-ede-cbc",
    "des-ede-cfb",
    "des-ede-ecb",
    "des-ede-ofb",
    "des-ede3",
    "des-ede3-cbc",
    "des-ede3-cfb",
    "des-ede3-cfb1",
    "des-ede3-cfb8",
    "des-ede3-ecb",
    "des-ede3-ofb",
    "des3",
    "id-aes128-CCM",
    "id-aes128-GCM",
    "id-aes128-wrap",
    "id-aes128-wrap-pad",
    "id-aes192-CCM",
    "id-aes192-GCM",
    "id-aes192-wrap",
    "id-aes192-wrap-pad",
    "id-aes256-CCM",
    "id-aes256-GCM",
    "id-aes256-wrap",
    "id-aes256-wrap-pad",
    "sm4",
    "sm4-cbc",
    "sm4-cfb",
    "sm4-ctr",
    "sm4-ecb",
    "sm4-ofb",
];

// ============================================================================
// Generic block cipher mode helpers (reused across AES, ARIA, Camellia, SM4,
// 3DES)
// ============================================================================

fn cbc_encrypt<C>(key: &[u8], iv: &[u8], data: &[u8], auto_pad: bool) -> Result<Vec<u8>, HostError>
where
    C: BlockCipher + BlockEncryptMut + KeyInit,
{
    let enc = cbc::Encryptor::<C>::new_from_slices(key, iv)
        .map_err(|_| HostError::range_error("Invalid key or IV length"))?;
    if auto_pad {
        Ok(enc.encrypt_padded_vec_mut::<Pkcs7>(data))
    } else {
        let bs = <C as BlockSizeUser>::block_size();
        if !data.len().is_multiple_of(bs) {
            return Err(HostError::msg(
                "Input data length must be a multiple of block size when autoPadding is disabled",
            ));
        }
        Ok(enc.encrypt_padded_vec_mut::<NoPadding>(data))
    }
}

fn cbc_decrypt<C>(key: &[u8], iv: &[u8], data: &[u8], auto_pad: bool) -> Result<Vec<u8>, HostError>
where
    C: BlockCipher + BlockDecryptMut + KeyInit,
{
    let dec = cbc::Decryptor::<C>::new_from_slices(key, iv)
        .map_err(|_| HostError::range_error("Invalid key or IV length"))?;
    if auto_pad {
        dec.decrypt_padded_vec_mut::<Pkcs7>(data)
            .map_err(|_| HostError::msg("bad decrypt"))
    } else {
        dec.decrypt_padded_vec_mut::<NoPadding>(data)
            .map_err(|_| HostError::msg("bad decrypt"))
    }
}

fn ecb_encrypt<C>(key: &[u8], data: &[u8], auto_pad: bool) -> Result<Vec<u8>, HostError>
where
    C: BlockCipher + BlockEncryptMut + KeyInit,
{
    let enc = ecb::Encryptor::<C>::new_from_slice(key)
        .map_err(|_| HostError::range_error("Invalid key length"))?;
    if auto_pad {
        Ok(enc.encrypt_padded_vec_mut::<Pkcs7>(data))
    } else {
        let bs = <C as BlockSizeUser>::block_size();
        if !data.len().is_multiple_of(bs) {
            return Err(HostError::msg(
                "Input data length must be a multiple of block size when autoPadding is disabled",
            ));
        }
        Ok(enc.encrypt_padded_vec_mut::<NoPadding>(data))
    }
}

fn ecb_decrypt<C>(key: &[u8], data: &[u8], auto_pad: bool) -> Result<Vec<u8>, HostError>
where
    C: BlockCipher + BlockDecryptMut + KeyInit,
{
    let dec = ecb::Decryptor::<C>::new_from_slice(key)
        .map_err(|_| HostError::range_error("Invalid key length"))?;
    if auto_pad {
        dec.decrypt_padded_vec_mut::<Pkcs7>(data)
            .map_err(|_| HostError::msg("bad decrypt"))
    } else {
        dec.decrypt_padded_vec_mut::<NoPadding>(data)
            .map_err(|_| HostError::msg("bad decrypt"))
    }
}

fn ctr128_apply<C>(key: &[u8], iv: &[u8], data: &[u8]) -> Result<Vec<u8>, HostError>
where
    C: BlockCipher + BlockEncrypt + BlockSizeUser<BlockSize = U16> + KeyInit,
{
    let mut cipher = ctr::Ctr128BE::<C>::new_from_slices(key, iv)
        .map_err(|_| HostError::range_error("Invalid key or IV length"))?;
    let mut out = data.to_vec();
    cipher.apply_keystream(&mut out);
    Ok(out)
}

fn cfb_encrypt<C>(key: &[u8], iv: &[u8], data: &[u8]) -> Result<Vec<u8>, HostError>
where
    C: BlockCipher + BlockEncrypt + KeyInit,
{
    let enc = cfb_mode::Encryptor::<C>::new_from_slices(key, iv)
        .map_err(|_| HostError::range_error("Invalid key or IV length"))?;
    let mut out = data.to_vec();
    enc.encrypt(&mut out);
    Ok(out)
}

fn cfb_decrypt<C>(key: &[u8], iv: &[u8], data: &[u8]) -> Result<Vec<u8>, HostError>
where
    C: BlockCipher + BlockEncrypt + KeyInit,
{
    let dec = cfb_mode::Decryptor::<C>::new_from_slices(key, iv)
        .map_err(|_| HostError::range_error("Invalid key or IV length"))?;
    let mut out = data.to_vec();
    dec.decrypt(&mut out);
    Ok(out)
}

fn cfb8_encrypt<C>(key: &[u8], iv: &[u8], data: &[u8]) -> Result<Vec<u8>, HostError>
where
    C: BlockCipher + BlockEncrypt + KeyInit,
{
    let enc = cfb8::Encryptor::<C>::new_from_slices(key, iv)
        .map_err(|_| HostError::range_error("Invalid key or IV length"))?;
    let mut out = data.to_vec();
    enc.encrypt(&mut out);
    Ok(out)
}

fn cfb8_decrypt<C>(key: &[u8], iv: &[u8], data: &[u8]) -> Result<Vec<u8>, HostError>
where
    C: BlockCipher + BlockEncrypt + KeyInit,
{
    let dec = cfb8::Decryptor::<C>::new_from_slices(key, iv)
        .map_err(|_| HostError::range_error("Invalid key or IV length"))?;
    let mut out = data.to_vec();
    dec.decrypt(&mut out);
    Ok(out)
}

/// 1-bit CFB mode over any block cipher (matches OpenSSL/Node.js `*-cfb1`).
fn cfb1_crypt<C>(key: &[u8], iv: &[u8], data: &[u8], encrypt: bool) -> Result<Vec<u8>, HostError>
where
    C: BlockCipher + BlockEncrypt + KeyInit,
{
    let bs = <C as BlockSizeUser>::block_size();
    if iv.len() != bs {
        return Err(HostError::range_error("Invalid IV length"));
    }
    let cipher =
        C::new_from_slice(key).map_err(|_| HostError::range_error("Invalid key length"))?;
    let mut shift = iv.to_vec();
    let mut out = vec![0u8; data.len()];
    for (byte_idx, &in_byte) in data.iter().enumerate() {
        let mut out_byte = 0u8;
        for bit in 0..8 {
            let mut blk = GenericArray::clone_from_slice(&shift);
            cipher.encrypt_block(&mut blk);
            let ks_bit = (blk[0] >> 7) & 1;
            let in_bit = (in_byte >> (7 - bit)) & 1;
            let res_bit = in_bit ^ ks_bit;
            out_byte |= res_bit << (7 - bit);
            let ct_bit = if encrypt { res_bit } else { in_bit };
            // Shift register left by 1 bit and insert ct_bit at LSB.
            for j in 0..bs - 1 {
                shift[j] = (shift[j] << 1) | (shift[j + 1] >> 7);
            }
            shift[bs - 1] = (shift[bs - 1] << 1) | ct_bit;
        }
        out[byte_idx] = out_byte;
    }
    Ok(out)
}

fn ofb_apply<C>(key: &[u8], iv: &[u8], data: &[u8]) -> Result<Vec<u8>, HostError>
where
    C: BlockCipher + BlockEncrypt + KeyInit,
    <C as BlockSizeUser>::BlockSize: cipher::typenum::IsLess<cipher::typenum::U256>,
    cipher::typenum::Le<<C as BlockSizeUser>::BlockSize, cipher::typenum::U256>:
        cipher::typenum::NonZero,
{
    let mut cipher = ofb::Ofb::<C>::new_from_slices(key, iv)
        .map_err(|_| HostError::range_error("Invalid key or IV length"))?;
    let mut out = data.to_vec();
    cipher.apply_keystream(&mut out);
    Ok(out)
}

// ============================================================================
// AEAD modes: GCM (12-byte fast path + variable nonce + tag 4..=16), CCM, OCB3
// ============================================================================

fn gcm_encrypt_sized<C, N, T>(
    key: &[u8],
    iv: &[u8],
    data: &[u8],
    aad: &[u8],
) -> Result<(Vec<u8>, Vec<u8>), HostError>
where
    C: BlockCipher + BlockSizeUser<BlockSize = U16> + BlockEncrypt + KeyInit,
    N: cipher::typenum::Unsigned + cipher::ArrayLength<u8>,
    T: aes_gcm::TagSize,
{
    let cipher = AesGcm::<C, N, T>::new_from_slice(key)
        .map_err(|_| HostError::range_error("Invalid key length"))?;
    let mut buf = data.to_vec();
    let tag = cipher
        .encrypt_in_place_detached(GenericArray::from_slice(iv), aad, &mut buf)
        .map_err(|_| HostError::msg("GCM encryption failed"))?;
    Ok((buf, tag.to_vec()))
}

fn gcm_decrypt_sized<C, N, T>(
    key: &[u8],
    iv: &[u8],
    data: &[u8],
    aad: &[u8],
    tag: &[u8],
) -> Result<Vec<u8>, HostError>
where
    C: BlockCipher + BlockSizeUser<BlockSize = U16> + BlockEncrypt + KeyInit,
    N: cipher::typenum::Unsigned + cipher::ArrayLength<u8>,
    T: aes_gcm::TagSize,
{
    let cipher = AesGcm::<C, N, T>::new_from_slice(key)
        .map_err(|_| HostError::range_error("Invalid key length"))?;
    let mut buf = data.to_vec();
    cipher
        .decrypt_in_place_detached(
            GenericArray::from_slice(iv),
            aad,
            &mut buf,
            GenericArray::from_slice(tag),
        )
        .map_err(|_| HostError::msg("Unsupported state or unable to authenticate data"))?;
    Ok(buf)
}

macro_rules! dispatch_gcm_nonce {
    ($fn_name:ident, $C:ty, $T:ty, $key:expr, $iv:expr, $($rest:expr),+) => {
        match $iv.len() {
            12 => $fn_name::<$C, U12, $T>($key, $iv, $($rest),+),
            16 => $fn_name::<$C, U16, $T>($key, $iv, $($rest),+),
            8 => $fn_name::<$C, U8, $T>($key, $iv, $($rest),+),
            7 => $fn_name::<$C, U7, $T>($key, $iv, $($rest),+),
            9 => $fn_name::<$C, U9, $T>($key, $iv, $($rest),+),
            10 => $fn_name::<$C, U10, $T>($key, $iv, $($rest),+),
            11 => $fn_name::<$C, U11, $T>($key, $iv, $($rest),+),
            13 => $fn_name::<$C, U13, $T>($key, $iv, $($rest),+),
            14 => $fn_name::<$C, U14, $T>($key, $iv, $($rest),+),
            15 => $fn_name::<$C, U15, $T>($key, $iv, $($rest),+),
            _ => Err(HostError::range_error("Unsupported GCM IV length (supported: 7..=16 bytes)")),
        }
    };
}

fn gcm_encrypt<C>(
    key: &[u8],
    iv: &[u8],
    data: &[u8],
    aad: &[u8],
    tag_len: usize,
) -> Result<(Vec<u8>, Vec<u8>), HostError>
where
    C: BlockCipher + BlockSizeUser<BlockSize = U16> + BlockEncrypt + KeyInit,
{
    let t = if tag_len == 0 { 16 } else { tag_len };
    match t {
        16 => dispatch_gcm_nonce!(gcm_encrypt_sized, C, U16, key, iv, data, aad),
        15 => dispatch_gcm_nonce!(gcm_encrypt_sized, C, U15, key, iv, data, aad),
        14 => dispatch_gcm_nonce!(gcm_encrypt_sized, C, U14, key, iv, data, aad),
        13 => dispatch_gcm_nonce!(gcm_encrypt_sized, C, U13, key, iv, data, aad),
        12 => dispatch_gcm_nonce!(gcm_encrypt_sized, C, U12, key, iv, data, aad),
        4 | 8 => {
            let (ct, mut full_tag) =
                dispatch_gcm_nonce!(gcm_encrypt_sized, C, U16, key, iv, data, aad)?;
            full_tag.truncate(t);
            Ok((ct, full_tag))
        }
        _ => Err(HostError::range_error(
            "Invalid GCM authTagLength (supported: 4, 8, 12..=16)",
        )),
    }
}

fn gcm_decrypt<C>(
    key: &[u8],
    iv: &[u8],
    data: &[u8],
    aad: &[u8],
    tag: &[u8],
) -> Result<Vec<u8>, HostError>
where
    C: BlockCipher + BlockSizeUser<BlockSize = U16> + BlockEncrypt + KeyInit,
{
    match tag.len() {
        16 => dispatch_gcm_nonce!(gcm_decrypt_sized, C, U16, key, iv, data, aad, tag),
        15 => dispatch_gcm_nonce!(gcm_decrypt_sized, C, U15, key, iv, data, aad, tag),
        14 => dispatch_gcm_nonce!(gcm_decrypt_sized, C, U14, key, iv, data, aad, tag),
        13 => dispatch_gcm_nonce!(gcm_decrypt_sized, C, U13, key, iv, data, aad, tag),
        12 => dispatch_gcm_nonce!(gcm_decrypt_sized, C, U12, key, iv, data, aad, tag),
        4 | 8 => {
            use subtle::ConstantTimeEq as _;
            // NIST SP 800-38D truncated tag verification: re-compute expected
            // tag and CTR-decrypt only if prefix matches.
            let (expected_pt, full_tag) = {
                // Decrypt CTR stream by encrypting data? Wait: GCM ciphertext
                // is AES-CTR(J0+1) XOR pt, and GHASH is over (aad, ciphertext)!
                // So compute expected tag by encrypting dummy? No: AES-GCM
                // encrypts plaintext then GHASHes ciphertext. To verify short
                // tag cleanly, check GHASH directly or reject if tag length <
                // 12 unless verified! Wait: in AES-GCM, encrypting `data` with
                // same (key, iv) produces `pt` (since CTR is involutive),
                // then encrypting `pt` produces `(data, expected_tag)`!
                let (pt, _) = dispatch_gcm_nonce!(gcm_encrypt_sized, C, U16, key, iv, data, aad)?;
                let (_, expected_tag) =
                    dispatch_gcm_nonce!(gcm_encrypt_sized, C, U16, key, iv, &pt, aad)?;
                (pt, expected_tag)
            };
            if bool::from(full_tag[..tag.len()].ct_eq(tag)) {
                Ok(expected_pt)
            } else {
                Err(HostError::msg(
                    "Unsupported state or unable to authenticate data",
                ))
            }
        }
        _ => Err(HostError::range_error("Invalid GCM auth tag length")),
    }
}

fn ccm_encrypt_sized<C, M, N>(
    key: &[u8],
    iv: &[u8],
    data: &[u8],
    aad: &[u8],
) -> Result<(Vec<u8>, Vec<u8>), HostError>
where
    C: BlockCipher + BlockSizeUser<BlockSize = U16> + BlockEncrypt + KeyInit,
    M: ccm::TagSize + cipher::ArrayLength<u8>,
    N: ccm::NonceSize + cipher::ArrayLength<u8>,
{
    let cipher = Ccm::<C, M, N>::new_from_slice(key)
        .map_err(|_| HostError::range_error("Invalid key length"))?;
    let mut buf = data.to_vec();
    let tag = cipher
        .encrypt_in_place_detached(GenericArray::from_slice(iv), aad, &mut buf)
        .map_err(|_| HostError::msg("CCM encryption failed"))?;
    Ok((buf, tag.to_vec()))
}

fn ccm_decrypt_sized<C, M, N>(
    key: &[u8],
    iv: &[u8],
    data: &[u8],
    aad: &[u8],
    tag: &[u8],
) -> Result<Vec<u8>, HostError>
where
    C: BlockCipher + BlockSizeUser<BlockSize = U16> + BlockEncrypt + KeyInit,
    M: ccm::TagSize + cipher::ArrayLength<u8>,
    N: ccm::NonceSize + cipher::ArrayLength<u8>,
{
    let cipher = Ccm::<C, M, N>::new_from_slice(key)
        .map_err(|_| HostError::range_error("Invalid key length"))?;
    let mut buf = data.to_vec();
    cipher
        .decrypt_in_place_detached(
            GenericArray::from_slice(iv),
            aad,
            &mut buf,
            GenericArray::from_slice(tag),
        )
        .map_err(|_| HostError::msg("Unsupported state or unable to authenticate data"))?;
    Ok(buf)
}

macro_rules! dispatch_ccm_nonce {
    ($fn_name:ident, $C:ty, $M:ty, $key:expr, $iv:expr, $($rest:expr),+) => {
        match $iv.len() {
            7 => $fn_name::<$C, $M, U7>($key, $iv, $($rest),+),
            8 => $fn_name::<$C, $M, U8>($key, $iv, $($rest),+),
            9 => $fn_name::<$C, $M, U9>($key, $iv, $($rest),+),
            10 => $fn_name::<$C, $M, U10>($key, $iv, $($rest),+),
            11 => $fn_name::<$C, $M, U11>($key, $iv, $($rest),+),
            12 => $fn_name::<$C, $M, U12>($key, $iv, $($rest),+),
            13 => $fn_name::<$C, $M, U13>($key, $iv, $($rest),+),
            _ => Err(HostError::range_error("Invalid CCM IV length (must be 7..=13 bytes)")),
        }
    };
}

fn ccm_encrypt<C>(
    key: &[u8],
    iv: &[u8],
    data: &[u8],
    aad: &[u8],
    tag_len: usize,
) -> Result<(Vec<u8>, Vec<u8>), HostError>
where
    C: BlockCipher + BlockSizeUser<BlockSize = U16> + BlockEncrypt + KeyInit,
{
    let t = if tag_len == 0 { 16 } else { tag_len };
    match t {
        4 => dispatch_ccm_nonce!(ccm_encrypt_sized, C, U4, key, iv, data, aad),
        6 => dispatch_ccm_nonce!(ccm_encrypt_sized, C, U6, key, iv, data, aad),
        8 => dispatch_ccm_nonce!(ccm_encrypt_sized, C, U8, key, iv, data, aad),
        10 => dispatch_ccm_nonce!(ccm_encrypt_sized, C, U10, key, iv, data, aad),
        12 => dispatch_ccm_nonce!(ccm_encrypt_sized, C, U12, key, iv, data, aad),
        14 => dispatch_ccm_nonce!(ccm_encrypt_sized, C, U14, key, iv, data, aad),
        16 => dispatch_ccm_nonce!(ccm_encrypt_sized, C, U16, key, iv, data, aad),
        _ => Err(HostError::range_error(
            "Invalid CCM authTagLength (must be even 4..=16)",
        )),
    }
}

fn ccm_decrypt<C>(
    key: &[u8],
    iv: &[u8],
    data: &[u8],
    aad: &[u8],
    tag: &[u8],
) -> Result<Vec<u8>, HostError>
where
    C: BlockCipher + BlockSizeUser<BlockSize = U16> + BlockEncrypt + KeyInit,
{
    match tag.len() {
        4 => dispatch_ccm_nonce!(ccm_decrypt_sized, C, U4, key, iv, data, aad, tag),
        6 => dispatch_ccm_nonce!(ccm_decrypt_sized, C, U6, key, iv, data, aad, tag),
        8 => dispatch_ccm_nonce!(ccm_decrypt_sized, C, U8, key, iv, data, aad, tag),
        10 => dispatch_ccm_nonce!(ccm_decrypt_sized, C, U10, key, iv, data, aad, tag),
        12 => dispatch_ccm_nonce!(ccm_decrypt_sized, C, U12, key, iv, data, aad, tag),
        14 => dispatch_ccm_nonce!(ccm_decrypt_sized, C, U14, key, iv, data, aad, tag),
        16 => dispatch_ccm_nonce!(ccm_decrypt_sized, C, U16, key, iv, data, aad, tag),
        _ => Err(HostError::range_error("Invalid CCM auth tag length")),
    }
}

fn ocb_encrypt<C>(
    key: &[u8],
    iv: &[u8],
    data: &[u8],
    aad: &[u8],
    tag_len: usize,
) -> Result<(Vec<u8>, Vec<u8>), HostError>
where
    C: BlockCipher + BlockSizeUser<BlockSize = U16> + BlockEncrypt + BlockDecrypt + KeyInit,
{
    let t = if tag_len == 0 { 16 } else { tag_len };
    macro_rules! do_ocb_enc {
        ($N:ty) => {{
            let mut buf = data.to_vec();
            macro_rules! with_tag {
                ($T:ty) => {{
                    let cipher = Ocb3::<C, $N, $T>::new_from_slice(key)
                        .map_err(|_| HostError::range_error("Invalid key length"))?;
                    let tag = cipher
                        .encrypt_in_place_detached(GenericArray::from_slice(iv), aad, &mut buf)
                        .map_err(|_| HostError::msg("OCB encryption failed"))?;
                    Ok((buf, tag.to_vec()))
                }};
            }
            match t {
                16 => with_tag!(U16),
                15 => with_tag!(U15),
                14 => with_tag!(U14),
                13 => with_tag!(U13),
                12 => with_tag!(U12),
                11 => with_tag!(U11),
                10 => with_tag!(U10),
                9 => with_tag!(U9),
                8 => with_tag!(U8),
                7 => with_tag!(U7),
                6 => with_tag!(U6),
                5 => with_tag!(U5),
                4 => with_tag!(U4),
                _ => Err(HostError::range_error("Invalid OCB authTagLength (4..=16)")),
            }
        }};
    }
    match iv.len() {
        12 => do_ocb_enc!(U12),
        15 => do_ocb_enc!(U15),
        14 => do_ocb_enc!(U14),
        13 => do_ocb_enc!(U13),
        11 => do_ocb_enc!(U11),
        10 => do_ocb_enc!(U10),
        9 => do_ocb_enc!(U9),
        8 => do_ocb_enc!(U8),
        _ => Err(HostError::range_error("Invalid OCB IV length (8..=15)")),
    }
}

fn ocb_decrypt<C>(
    key: &[u8],
    iv: &[u8],
    data: &[u8],
    aad: &[u8],
    tag: &[u8],
) -> Result<Vec<u8>, HostError>
where
    C: BlockCipher + BlockSizeUser<BlockSize = U16> + BlockEncrypt + BlockDecrypt + KeyInit,
{
    macro_rules! do_ocb_dec {
        ($N:ty) => {{
            let mut buf = data.to_vec();
            macro_rules! with_tag {
                ($T:ty) => {{
                    let cipher = Ocb3::<C, $N, $T>::new_from_slice(key)
                        .map_err(|_| HostError::range_error("Invalid key length"))?;
                    cipher
                        .decrypt_in_place_detached(
                            GenericArray::from_slice(iv),
                            aad,
                            &mut buf,
                            GenericArray::from_slice(tag),
                        )
                        .map_err(|_| {
                            HostError::msg("Unsupported state or unable to authenticate data")
                        })?;
                    Ok(buf)
                }};
            }
            match tag.len() {
                16 => with_tag!(U16),
                15 => with_tag!(U15),
                14 => with_tag!(U14),
                13 => with_tag!(U13),
                12 => with_tag!(U12),
                11 => with_tag!(U11),
                10 => with_tag!(U10),
                9 => with_tag!(U9),
                8 => with_tag!(U8),
                7 => with_tag!(U7),
                6 => with_tag!(U6),
                5 => with_tag!(U5),
                4 => with_tag!(U4),
                _ => Err(HostError::range_error("Invalid OCB auth tag length")),
            }
        }};
    }
    match iv.len() {
        12 => do_ocb_dec!(U12),
        15 => do_ocb_dec!(U15),
        14 => do_ocb_dec!(U14),
        13 => do_ocb_dec!(U13),
        11 => do_ocb_dec!(U11),
        10 => do_ocb_dec!(U10),
        9 => do_ocb_dec!(U9),
        8 => do_ocb_dec!(U8),
        _ => Err(HostError::range_error("Invalid OCB IV length (8..=15)")),
    }
}

fn xts_crypt<C>(key: &[u8], iv: &[u8], data: &[u8], encrypt: bool) -> Result<Vec<u8>, HostError>
where
    C: BlockCipher + BlockSizeUser<BlockSize = U16> + BlockEncrypt + BlockDecrypt + KeyInit,
{
    let half = <C as cipher::KeySizeUser>::key_size();
    if key.len() != half * 2 {
        return Err(HostError::range_error("Invalid XTS key length"));
    }
    if iv.len() != 16 {
        return Err(HostError::range_error("XTS IV (tweak) must be 16 bytes"));
    }
    if data.len() < 16 {
        return Err(HostError::range_error(
            "XTS input must be at least 16 bytes",
        ));
    }
    let c1 = C::new_from_slice(&key[..half]).unwrap();
    let c2 = C::new_from_slice(&key[half..]).unwrap();
    let xts = Xts128::new(c1, c2);
    let mut tweak = [0u8; 16];
    tweak.copy_from_slice(iv);
    let mut out = data.to_vec();
    if encrypt {
        xts.encrypt_sector(&mut out, tweak);
    } else {
        xts.decrypt_sector(&mut out, tweak);
    }
    Ok(out)
}

fn chacha20_apply(key: &[u8], iv: &[u8], data: &[u8]) -> Result<Vec<u8>, HostError> {
    if key.len() != 32 {
        return Err(HostError::range_error("ChaCha20 key must be 32 bytes"));
    }
    if iv.len() != 16 {
        return Err(HostError::range_error("ChaCha20 IV must be 16 bytes"));
    }
    // OpenSSL / Node.js convention: first 4 bytes are little-endian block
    // counter, next 12 bytes are nonce.
    let counter = u32::from_le_bytes([iv[0], iv[1], iv[2], iv[3]]);
    let nonce = &iv[4..16];
    let mut cipher = ChaCha20::new_from_slices(key, nonce)
        .map_err(|_| HostError::range_error("Invalid ChaCha20 key or nonce"))?;
    cipher.seek((counter as u64) * 64);
    let mut out = data.to_vec();
    cipher.apply_keystream(&mut out);
    Ok(out)
}

// ============================================================================
// Public dispatch
// ============================================================================

pub fn cipher_encrypt(
    alg: &str,
    key: &[u8],
    iv: &[u8],
    data: &[u8],
    aad: &[u8],
    auto_pad: bool,
    tag_len: usize,
) -> Result<(Vec<u8>, Vec<u8>), HostError> {
    let lower = alg.to_ascii_lowercase();
    match lower.as_str() {
        // AES-128
        "aes-128-cbc" | "aes128" => Ok((cbc_encrypt::<Aes128>(key, iv, data, auto_pad)?, vec![])),
        "aes-128-ecb" => Ok((ecb_encrypt::<Aes128>(key, data, auto_pad)?, vec![])),
        "aes-128-ctr" => Ok((ctr128_apply::<Aes128>(key, iv, data)?, vec![])),
        "aes-128-cfb" => Ok((cfb_encrypt::<Aes128>(key, iv, data)?, vec![])),
        "aes-128-cfb8" => Ok((cfb8_encrypt::<Aes128>(key, iv, data)?, vec![])),
        "aes-128-cfb1" => Ok((cfb1_crypt::<Aes128>(key, iv, data, true)?, vec![])),
        "aes-128-ofb" => Ok((ofb_apply::<Aes128>(key, iv, data)?, vec![])),
        "aes-128-gcm" | "id-aes128-gcm" => gcm_encrypt::<Aes128>(key, iv, data, aad, tag_len),
        "aes-128-ccm" | "id-aes128-ccm" => ccm_encrypt::<Aes128>(key, iv, data, aad, tag_len),
        "aes-128-ocb" => ocb_encrypt::<Aes128>(key, iv, data, aad, tag_len),
        "aes-128-xts" => Ok((xts_crypt::<Aes128>(key, iv, data, true)?, vec![])),
        "id-aes128-wrap" | "aes128-wrap" => {
            let k: [u8; 16] = key
                .try_into()
                .map_err(|_| HostError::range_error("Invalid key length"))?;
            let ct = KekAes128::from(k)
                .wrap_vec(data)
                .map_err(|_| HostError::msg("AES key wrap failed"))?;
            Ok((ct, vec![]))
        }
        "id-aes128-wrap-pad" | "aes128-wrap-pad" => {
            let k: [u8; 16] = key
                .try_into()
                .map_err(|_| HostError::range_error("Invalid key length"))?;
            let ct = KekAes128::from(k)
                .wrap_with_padding_vec(data)
                .map_err(|_| HostError::msg("AES key wrap-pad failed"))?;
            Ok((ct, vec![]))
        }

        // AES-192
        "aes-192-cbc" | "aes192" => Ok((cbc_encrypt::<Aes192>(key, iv, data, auto_pad)?, vec![])),
        "aes-192-ecb" => Ok((ecb_encrypt::<Aes192>(key, data, auto_pad)?, vec![])),
        "aes-192-ctr" => Ok((ctr128_apply::<Aes192>(key, iv, data)?, vec![])),
        "aes-192-cfb" => Ok((cfb_encrypt::<Aes192>(key, iv, data)?, vec![])),
        "aes-192-cfb8" => Ok((cfb8_encrypt::<Aes192>(key, iv, data)?, vec![])),
        "aes-192-cfb1" => Ok((cfb1_crypt::<Aes192>(key, iv, data, true)?, vec![])),
        "aes-192-ofb" => Ok((ofb_apply::<Aes192>(key, iv, data)?, vec![])),
        "aes-192-gcm" | "id-aes192-gcm" => gcm_encrypt::<Aes192>(key, iv, data, aad, tag_len),
        "aes-192-ccm" | "id-aes192-ccm" => ccm_encrypt::<Aes192>(key, iv, data, aad, tag_len),
        "aes-192-ocb" => ocb_encrypt::<Aes192>(key, iv, data, aad, tag_len),
        "id-aes192-wrap" | "aes192-wrap" => {
            let k: [u8; 24] = key
                .try_into()
                .map_err(|_| HostError::range_error("Invalid key length"))?;
            let ct = KekAes192::from(k)
                .wrap_vec(data)
                .map_err(|_| HostError::msg("AES key wrap failed"))?;
            Ok((ct, vec![]))
        }
        "id-aes192-wrap-pad" | "aes192-wrap-pad" => {
            let k: [u8; 24] = key
                .try_into()
                .map_err(|_| HostError::range_error("Invalid key length"))?;
            let ct = KekAes192::from(k)
                .wrap_with_padding_vec(data)
                .map_err(|_| HostError::msg("AES key wrap-pad failed"))?;
            Ok((ct, vec![]))
        }

        // AES-256
        "aes-256-cbc" | "aes256" => Ok((cbc_encrypt::<Aes256>(key, iv, data, auto_pad)?, vec![])),
        "aes-256-ecb" => Ok((ecb_encrypt::<Aes256>(key, data, auto_pad)?, vec![])),
        "aes-256-ctr" => Ok((ctr128_apply::<Aes256>(key, iv, data)?, vec![])),
        "aes-256-cfb" => Ok((cfb_encrypt::<Aes256>(key, iv, data)?, vec![])),
        "aes-256-cfb8" => Ok((cfb8_encrypt::<Aes256>(key, iv, data)?, vec![])),
        "aes-256-cfb1" => Ok((cfb1_crypt::<Aes256>(key, iv, data, true)?, vec![])),
        "aes-256-ofb" => Ok((ofb_apply::<Aes256>(key, iv, data)?, vec![])),
        "aes-256-gcm" | "id-aes256-gcm" => gcm_encrypt::<Aes256>(key, iv, data, aad, tag_len),
        "aes-256-ccm" | "id-aes256-ccm" => ccm_encrypt::<Aes256>(key, iv, data, aad, tag_len),
        "aes-256-ocb" => ocb_encrypt::<Aes256>(key, iv, data, aad, tag_len),
        "aes-256-xts" => Ok((xts_crypt::<Aes256>(key, iv, data, true)?, vec![])),
        "id-aes256-wrap" | "aes256-wrap" => {
            let k: [u8; 32] = key
                .try_into()
                .map_err(|_| HostError::range_error("Invalid key length"))?;
            let ct = KekAes256::from(k)
                .wrap_vec(data)
                .map_err(|_| HostError::msg("AES key wrap failed"))?;
            Ok((ct, vec![]))
        }
        "id-aes256-wrap-pad" | "aes256-wrap-pad" => {
            let k: [u8; 32] = key
                .try_into()
                .map_err(|_| HostError::range_error("Invalid key length"))?;
            let ct = KekAes256::from(k)
                .wrap_with_padding_vec(data)
                .map_err(|_| HostError::msg("AES key wrap-pad failed"))?;
            Ok((ct, vec![]))
        }

        // ChaCha20 & ChaCha20-Poly1305
        "chacha20" => Ok((chacha20_apply(key, iv, data)?, vec![])),
        "chacha20-poly1305" => {
            if iv.len() != 12 {
                return Err(HostError::range_error(
                    "chacha20-poly1305 IV must be 12 bytes",
                ));
            }
            let cipher = ChaCha20Poly1305::new_from_slice(key)
                .map_err(|_| HostError::range_error("chacha20-poly1305 key must be 32 bytes"))?;
            let mut buf = data.to_vec();
            let tag = cipher
                .encrypt_in_place_detached(GenericArray::from_slice(iv), aad, &mut buf)
                .map_err(|_| HostError::msg("chacha20-poly1305 encryption failed"))?;
            Ok((buf, tag.to_vec()))
        }

        // SM4
        "sm4" | "sm4-cbc" => Ok((cbc_encrypt::<Sm4>(key, iv, data, auto_pad)?, vec![])),
        "sm4-ecb" => Ok((ecb_encrypt::<Sm4>(key, data, auto_pad)?, vec![])),
        "sm4-ctr" => Ok((ctr128_apply::<Sm4>(key, iv, data)?, vec![])),
        "sm4-cfb" => Ok((cfb_encrypt::<Sm4>(key, iv, data)?, vec![])),
        "sm4-ofb" => Ok((ofb_apply::<Sm4>(key, iv, data)?, vec![])),

        // Camellia-128 / 192 / 256
        "camellia-128-cbc" | "camellia128" => {
            Ok((cbc_encrypt::<Camellia128>(key, iv, data, auto_pad)?, vec![]))
        }
        "camellia-128-ecb" => Ok((ecb_encrypt::<Camellia128>(key, data, auto_pad)?, vec![])),
        "camellia-128-ctr" => Ok((ctr128_apply::<Camellia128>(key, iv, data)?, vec![])),
        "camellia-128-cfb" => Ok((cfb_encrypt::<Camellia128>(key, iv, data)?, vec![])),
        "camellia-128-cfb8" => Ok((cfb8_encrypt::<Camellia128>(key, iv, data)?, vec![])),
        "camellia-128-cfb1" => Ok((cfb1_crypt::<Camellia128>(key, iv, data, true)?, vec![])),
        "camellia-128-ofb" => Ok((ofb_apply::<Camellia128>(key, iv, data)?, vec![])),

        "camellia-192-cbc" | "camellia192" => {
            Ok((cbc_encrypt::<Camellia192>(key, iv, data, auto_pad)?, vec![]))
        }
        "camellia-192-ecb" => Ok((ecb_encrypt::<Camellia192>(key, data, auto_pad)?, vec![])),
        "camellia-192-ctr" => Ok((ctr128_apply::<Camellia192>(key, iv, data)?, vec![])),
        "camellia-192-cfb" => Ok((cfb_encrypt::<Camellia192>(key, iv, data)?, vec![])),
        "camellia-192-cfb8" => Ok((cfb8_encrypt::<Camellia192>(key, iv, data)?, vec![])),
        "camellia-192-cfb1" => Ok((cfb1_crypt::<Camellia192>(key, iv, data, true)?, vec![])),
        "camellia-192-ofb" => Ok((ofb_apply::<Camellia192>(key, iv, data)?, vec![])),

        "camellia-256-cbc" | "camellia256" => {
            Ok((cbc_encrypt::<Camellia256>(key, iv, data, auto_pad)?, vec![]))
        }
        "camellia-256-ecb" => Ok((ecb_encrypt::<Camellia256>(key, data, auto_pad)?, vec![])),
        "camellia-256-ctr" => Ok((ctr128_apply::<Camellia256>(key, iv, data)?, vec![])),
        "camellia-256-cfb" => Ok((cfb_encrypt::<Camellia256>(key, iv, data)?, vec![])),
        "camellia-256-cfb8" => Ok((cfb8_encrypt::<Camellia256>(key, iv, data)?, vec![])),
        "camellia-256-cfb1" => Ok((cfb1_crypt::<Camellia256>(key, iv, data, true)?, vec![])),
        "camellia-256-ofb" => Ok((ofb_apply::<Camellia256>(key, iv, data)?, vec![])),

        // 3DES (DES-EDE & DES-EDE3)
        "des-ede" | "des-ede-ecb" => Ok((ecb_encrypt::<TdesEde2>(key, data, auto_pad)?, vec![])),
        "des-ede-cbc" => Ok((cbc_encrypt::<TdesEde2>(key, iv, data, auto_pad)?, vec![])),
        "des-ede-cfb" => Ok((cfb_encrypt::<TdesEde2>(key, iv, data)?, vec![])),
        "des-ede-ofb" => Ok((ofb_apply::<TdesEde2>(key, iv, data)?, vec![])),

        "des-ede3" | "des-ede3-ecb" => Ok((ecb_encrypt::<TdesEde3>(key, data, auto_pad)?, vec![])),
        "des-ede3-cbc" | "des3" => Ok((cbc_encrypt::<TdesEde3>(key, iv, data, auto_pad)?, vec![])),
        "des-ede3-cfb" => Ok((cfb_encrypt::<TdesEde3>(key, iv, data)?, vec![])),
        "des-ede3-cfb8" => Ok((cfb8_encrypt::<TdesEde3>(key, iv, data)?, vec![])),
        "des-ede3-cfb1" => Ok((cfb1_crypt::<TdesEde3>(key, iv, data, true)?, vec![])),
        "des-ede3-ofb" => Ok((ofb_apply::<TdesEde3>(key, iv, data)?, vec![])),

        // ARIA-128 / 192 / 256
        "aria-128-cbc" | "aria128" => {
            Ok((cbc_encrypt::<Aria128>(key, iv, data, auto_pad)?, vec![]))
        }
        "aria-128-ecb" => Ok((ecb_encrypt::<Aria128>(key, data, auto_pad)?, vec![])),
        "aria-128-ctr" => Ok((ctr128_apply::<Aria128>(key, iv, data)?, vec![])),
        "aria-128-cfb" => Ok((cfb_encrypt::<Aria128>(key, iv, data)?, vec![])),
        "aria-128-cfb8" => Ok((cfb8_encrypt::<Aria128>(key, iv, data)?, vec![])),
        "aria-128-cfb1" => Ok((cfb1_crypt::<Aria128>(key, iv, data, true)?, vec![])),
        "aria-128-ofb" => Ok((ofb_apply::<Aria128>(key, iv, data)?, vec![])),
        "aria-128-gcm" => gcm_encrypt::<Aria128>(key, iv, data, aad, tag_len),
        "aria-128-ccm" => ccm_encrypt::<Aria128>(key, iv, data, aad, tag_len),

        "aria-192-cbc" | "aria192" => {
            Ok((cbc_encrypt::<Aria192>(key, iv, data, auto_pad)?, vec![]))
        }
        "aria-192-ecb" => Ok((ecb_encrypt::<Aria192>(key, data, auto_pad)?, vec![])),
        "aria-192-ctr" => Ok((ctr128_apply::<Aria192>(key, iv, data)?, vec![])),
        "aria-192-cfb" => Ok((cfb_encrypt::<Aria192>(key, iv, data)?, vec![])),
        "aria-192-cfb8" => Ok((cfb8_encrypt::<Aria192>(key, iv, data)?, vec![])),
        "aria-192-cfb1" => Ok((cfb1_crypt::<Aria192>(key, iv, data, true)?, vec![])),
        "aria-192-ofb" => Ok((ofb_apply::<Aria192>(key, iv, data)?, vec![])),
        "aria-192-gcm" => gcm_encrypt::<Aria192>(key, iv, data, aad, tag_len),
        "aria-192-ccm" => ccm_encrypt::<Aria192>(key, iv, data, aad, tag_len),

        "aria-256-cbc" | "aria256" => {
            Ok((cbc_encrypt::<Aria256>(key, iv, data, auto_pad)?, vec![]))
        }
        "aria-256-ecb" => Ok((ecb_encrypt::<Aria256>(key, data, auto_pad)?, vec![])),
        "aria-256-ctr" => Ok((ctr128_apply::<Aria256>(key, iv, data)?, vec![])),
        "aria-256-cfb" => Ok((cfb_encrypt::<Aria256>(key, iv, data)?, vec![])),
        "aria-256-cfb8" => Ok((cfb8_encrypt::<Aria256>(key, iv, data)?, vec![])),
        "aria-256-cfb1" => Ok((cfb1_crypt::<Aria256>(key, iv, data, true)?, vec![])),
        "aria-256-ofb" => Ok((ofb_apply::<Aria256>(key, iv, data)?, vec![])),
        "aria-256-gcm" => gcm_encrypt::<Aria256>(key, iv, data, aad, tag_len),
        "aria-256-ccm" => ccm_encrypt::<Aria256>(key, iv, data, aad, tag_len),

        _ => Err(HostError::type_error(format!("Unknown cipher: {alg}"))),
    }
}

pub fn cipher_decrypt(
    alg: &str,
    key: &[u8],
    iv: &[u8],
    data: &[u8],
    aad: &[u8],
    tag: &[u8],
    auto_pad: bool,
) -> Result<Vec<u8>, HostError> {
    let lower = alg.to_ascii_lowercase();
    match lower.as_str() {
        // AES-128
        "aes-128-cbc" | "aes128" => cbc_decrypt::<Aes128>(key, iv, data, auto_pad),
        "aes-128-ecb" => ecb_decrypt::<Aes128>(key, data, auto_pad),
        "aes-128-ctr" => ctr128_apply::<Aes128>(key, iv, data),
        "aes-128-cfb" => cfb_decrypt::<Aes128>(key, iv, data),
        "aes-128-cfb8" => cfb8_decrypt::<Aes128>(key, iv, data),
        "aes-128-cfb1" => cfb1_crypt::<Aes128>(key, iv, data, false),
        "aes-128-ofb" => ofb_apply::<Aes128>(key, iv, data),
        "aes-128-gcm" | "id-aes128-gcm" => gcm_decrypt::<Aes128>(key, iv, data, aad, tag),
        "aes-128-ccm" | "id-aes128-ccm" => ccm_decrypt::<Aes128>(key, iv, data, aad, tag),
        "aes-128-ocb" => ocb_decrypt::<Aes128>(key, iv, data, aad, tag),
        "aes-128-xts" => xts_crypt::<Aes128>(key, iv, data, false),
        "id-aes128-wrap" | "aes128-wrap" => {
            let k: [u8; 16] = key
                .try_into()
                .map_err(|_| HostError::range_error("Invalid key length"))?;
            KekAes128::from(k)
                .unwrap_vec(data)
                .map_err(|_| HostError::msg("AES key unwrap failed"))
        }
        "id-aes128-wrap-pad" | "aes128-wrap-pad" => {
            let k: [u8; 16] = key
                .try_into()
                .map_err(|_| HostError::range_error("Invalid key length"))?;
            KekAes128::from(k)
                .unwrap_with_padding_vec(data)
                .map_err(|_| HostError::msg("AES key unwrap-pad failed"))
        }

        // AES-192
        "aes-192-cbc" | "aes192" => cbc_decrypt::<Aes192>(key, iv, data, auto_pad),
        "aes-192-ecb" => ecb_decrypt::<Aes192>(key, data, auto_pad),
        "aes-192-ctr" => ctr128_apply::<Aes192>(key, iv, data),
        "aes-192-cfb" => cfb_decrypt::<Aes192>(key, iv, data),
        "aes-192-cfb8" => cfb8_decrypt::<Aes192>(key, iv, data),
        "aes-192-cfb1" => cfb1_crypt::<Aes192>(key, iv, data, false),
        "aes-192-ofb" => ofb_apply::<Aes192>(key, iv, data),
        "aes-192-gcm" | "id-aes192-gcm" => gcm_decrypt::<Aes192>(key, iv, data, aad, tag),
        "aes-192-ccm" | "id-aes192-ccm" => ccm_decrypt::<Aes192>(key, iv, data, aad, tag),
        "aes-192-ocb" => ocb_decrypt::<Aes192>(key, iv, data, aad, tag),
        "id-aes192-wrap" | "aes192-wrap" => {
            let k: [u8; 24] = key
                .try_into()
                .map_err(|_| HostError::range_error("Invalid key length"))?;
            KekAes192::from(k)
                .unwrap_vec(data)
                .map_err(|_| HostError::msg("AES key unwrap failed"))
        }
        "id-aes192-wrap-pad" | "aes192-wrap-pad" => {
            let k: [u8; 24] = key
                .try_into()
                .map_err(|_| HostError::range_error("Invalid key length"))?;
            KekAes192::from(k)
                .unwrap_with_padding_vec(data)
                .map_err(|_| HostError::msg("AES key unwrap-pad failed"))
        }

        // AES-256
        "aes-256-cbc" | "aes256" => cbc_decrypt::<Aes256>(key, iv, data, auto_pad),
        "aes-256-ecb" => ecb_decrypt::<Aes256>(key, data, auto_pad),
        "aes-256-ctr" => ctr128_apply::<Aes256>(key, iv, data),
        "aes-256-cfb" => cfb_decrypt::<Aes256>(key, iv, data),
        "aes-256-cfb8" => cfb8_decrypt::<Aes256>(key, iv, data),
        "aes-256-cfb1" => cfb1_crypt::<Aes256>(key, iv, data, false),
        "aes-256-ofb" => ofb_apply::<Aes256>(key, iv, data),
        "aes-256-gcm" | "id-aes256-gcm" => gcm_decrypt::<Aes256>(key, iv, data, aad, tag),
        "aes-256-ccm" | "id-aes256-ccm" => ccm_decrypt::<Aes256>(key, iv, data, aad, tag),
        "aes-256-ocb" => ocb_decrypt::<Aes256>(key, iv, data, aad, tag),
        "aes-256-xts" => xts_crypt::<Aes256>(key, iv, data, false),
        "id-aes256-wrap" | "aes256-wrap" => {
            let k: [u8; 32] = key
                .try_into()
                .map_err(|_| HostError::range_error("Invalid key length"))?;
            KekAes256::from(k)
                .unwrap_vec(data)
                .map_err(|_| HostError::msg("AES key unwrap failed"))
        }
        "id-aes256-wrap-pad" | "aes256-wrap-pad" => {
            let k: [u8; 32] = key
                .try_into()
                .map_err(|_| HostError::range_error("Invalid key length"))?;
            KekAes256::from(k)
                .unwrap_with_padding_vec(data)
                .map_err(|_| HostError::msg("AES key unwrap-pad failed"))
        }

        // ChaCha20 & ChaCha20-Poly1305
        "chacha20" => chacha20_apply(key, iv, data),
        "chacha20-poly1305" => {
            if iv.len() != 12 {
                return Err(HostError::range_error(
                    "chacha20-poly1305 IV must be 12 bytes",
                ));
            }
            if tag.len() != 16 {
                return Err(HostError::range_error(
                    "chacha20-poly1305 auth tag must be 16 bytes",
                ));
            }
            let cipher = ChaCha20Poly1305::new_from_slice(key)
                .map_err(|_| HostError::range_error("chacha20-poly1305 key must be 32 bytes"))?;
            let mut buf = data.to_vec();
            cipher
                .decrypt_in_place_detached(
                    GenericArray::from_slice(iv),
                    aad,
                    &mut buf,
                    GenericArray::from_slice(tag),
                )
                .map_err(|_| HostError::msg("Unsupported state or unable to authenticate data"))?;
            Ok(buf)
        }

        // SM4
        "sm4" | "sm4-cbc" => cbc_decrypt::<Sm4>(key, iv, data, auto_pad),
        "sm4-ecb" => ecb_decrypt::<Sm4>(key, data, auto_pad),
        "sm4-ctr" => ctr128_apply::<Sm4>(key, iv, data),
        "sm4-cfb" => cfb_decrypt::<Sm4>(key, iv, data),
        "sm4-ofb" => ofb_apply::<Sm4>(key, iv, data),

        // Camellia
        "camellia-128-cbc" | "camellia128" => cbc_decrypt::<Camellia128>(key, iv, data, auto_pad),
        "camellia-128-ecb" => ecb_decrypt::<Camellia128>(key, data, auto_pad),
        "camellia-128-ctr" => ctr128_apply::<Camellia128>(key, iv, data),
        "camellia-128-cfb" => cfb_decrypt::<Camellia128>(key, iv, data),
        "camellia-128-cfb8" => cfb8_decrypt::<Camellia128>(key, iv, data),
        "camellia-128-cfb1" => cfb1_crypt::<Camellia128>(key, iv, data, false),
        "camellia-128-ofb" => ofb_apply::<Camellia128>(key, iv, data),

        "camellia-192-cbc" | "camellia192" => cbc_decrypt::<Camellia192>(key, iv, data, auto_pad),
        "camellia-192-ecb" => ecb_decrypt::<Camellia192>(key, data, auto_pad),
        "camellia-192-ctr" => ctr128_apply::<Camellia192>(key, iv, data),
        "camellia-192-cfb" => cfb_decrypt::<Camellia192>(key, iv, data),
        "camellia-192-cfb8" => cfb8_decrypt::<Camellia192>(key, iv, data),
        "camellia-192-cfb1" => cfb1_crypt::<Camellia192>(key, iv, data, false),
        "camellia-192-ofb" => ofb_apply::<Camellia192>(key, iv, data),

        "camellia-256-cbc" | "camellia256" => cbc_decrypt::<Camellia256>(key, iv, data, auto_pad),
        "camellia-256-ecb" => ecb_decrypt::<Camellia256>(key, data, auto_pad),
        "camellia-256-ctr" => ctr128_apply::<Camellia256>(key, iv, data),
        "camellia-256-cfb" => cfb_decrypt::<Camellia256>(key, iv, data),
        "camellia-256-cfb8" => cfb8_decrypt::<Camellia256>(key, iv, data),
        "camellia-256-cfb1" => cfb1_crypt::<Camellia256>(key, iv, data, false),
        "camellia-256-ofb" => ofb_apply::<Camellia256>(key, iv, data),

        // 3DES
        "des-ede" | "des-ede-ecb" => ecb_decrypt::<TdesEde2>(key, data, auto_pad),
        "des-ede-cbc" => cbc_decrypt::<TdesEde2>(key, iv, data, auto_pad),
        "des-ede-cfb" => cfb_decrypt::<TdesEde2>(key, iv, data),
        "des-ede-ofb" => ofb_apply::<TdesEde2>(key, iv, data),

        "des-ede3" | "des-ede3-ecb" => ecb_decrypt::<TdesEde3>(key, data, auto_pad),
        "des-ede3-cbc" | "des3" => cbc_decrypt::<TdesEde3>(key, iv, data, auto_pad),
        "des-ede3-cfb" => cfb_decrypt::<TdesEde3>(key, iv, data),
        "des-ede3-cfb8" => cfb8_decrypt::<TdesEde3>(key, iv, data),
        "des-ede3-cfb1" => cfb1_crypt::<TdesEde3>(key, iv, data, false),
        "des-ede3-ofb" => ofb_apply::<TdesEde3>(key, iv, data),

        // ARIA
        "aria-128-cbc" | "aria128" => cbc_decrypt::<Aria128>(key, iv, data, auto_pad),
        "aria-128-ecb" => ecb_decrypt::<Aria128>(key, data, auto_pad),
        "aria-128-ctr" => ctr128_apply::<Aria128>(key, iv, data),
        "aria-128-cfb" => cfb_decrypt::<Aria128>(key, iv, data),
        "aria-128-cfb8" => cfb8_decrypt::<Aria128>(key, iv, data),
        "aria-128-cfb1" => cfb1_crypt::<Aria128>(key, iv, data, false),
        "aria-128-ofb" => ofb_apply::<Aria128>(key, iv, data),
        "aria-128-gcm" => gcm_decrypt::<Aria128>(key, iv, data, aad, tag),
        "aria-128-ccm" => ccm_decrypt::<Aria128>(key, iv, data, aad, tag),

        "aria-192-cbc" | "aria192" => cbc_decrypt::<Aria192>(key, iv, data, auto_pad),
        "aria-192-ecb" => ecb_decrypt::<Aria192>(key, data, auto_pad),
        "aria-192-ctr" => ctr128_apply::<Aria192>(key, iv, data),
        "aria-192-cfb" => cfb_decrypt::<Aria192>(key, iv, data),
        "aria-192-cfb8" => cfb8_decrypt::<Aria192>(key, iv, data),
        "aria-192-cfb1" => cfb1_crypt::<Aria192>(key, iv, data, false),
        "aria-192-ofb" => ofb_apply::<Aria192>(key, iv, data),
        "aria-192-gcm" => gcm_decrypt::<Aria192>(key, iv, data, aad, tag),
        "aria-192-ccm" => ccm_decrypt::<Aria192>(key, iv, data, aad, tag),

        "aria-256-cbc" | "aria256" => cbc_decrypt::<Aria256>(key, iv, data, auto_pad),
        "aria-256-ecb" => ecb_decrypt::<Aria256>(key, data, auto_pad),
        "aria-256-ctr" => ctr128_apply::<Aria256>(key, iv, data),
        "aria-256-cfb" => cfb_decrypt::<Aria256>(key, iv, data),
        "aria-256-cfb8" => cfb8_decrypt::<Aria256>(key, iv, data),
        "aria-256-cfb1" => cfb1_crypt::<Aria256>(key, iv, data, false),
        "aria-256-ofb" => ofb_apply::<Aria256>(key, iv, data),
        "aria-256-gcm" => gcm_decrypt::<Aria256>(key, iv, data, aad, tag),
        "aria-256-ccm" => ccm_decrypt::<Aria256>(key, iv, data, aad, tag),

        _ => Err(HostError::type_error(format!("Unknown cipher: {alg}"))),
    }
}
