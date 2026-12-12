//! Node.js-compatible `node:zlib` module for `ts-lite`, backed by `flate2`,
//! `brotli`, and `crc32fast`.

use std::io::{Read, Write};

use flate2::{
    read::{DeflateDecoder, GzDecoder, ZlibDecoder},
    write::{DeflateEncoder, GzEncoder, ZlibEncoder},
    Compression,
};
use ts_lite::{ts_module, HostError, HostModule, Result, Vm};
use tsl_std_core::spawn_blocking;

pub const ZLIB_TS: &str = include_str!("../ts/zlib.ts");

/// Registers `node:zlib` (and bare alias `zlib`) on `vm`. Safe to call
/// multiple times.
pub fn register(vm: &mut Vm) -> Result<()> {
    tsl_std_core::register(vm)?;
    tsl_std_stream::register(vm)?;
    if !vm.has_module("host:tsl_std_zlib") {
        vm.register_module(host_module())?;
    }
    if !vm.has_ts_module("node:zlib") {
        vm.register_ts_module("node:zlib", ZLIB_TS)?;
    }
    Ok(())
}

pub fn host_module() -> HostModule {
    host_zlib::module()
}

fn make_level(level: i32) -> Compression {
    if level < 0 {
        Compression::default()
    } else {
        Compression::new((level as u32).min(9))
    }
}

fn do_gzip(data: &[u8], level: i32) -> std::result::Result<Vec<u8>, HostError> {
    let mut enc = GzEncoder::new(Vec::new(), make_level(level));
    enc.write_all(data)
        .map_err(|e| HostError::msg(format!("gzip failed: {e}")))?;
    enc.finish()
        .map_err(|e| HostError::msg(format!("gzip finish failed: {e}")))
}

fn do_gunzip(data: &[u8]) -> std::result::Result<Vec<u8>, HostError> {
    let mut dec = GzDecoder::new(data);
    let mut out = Vec::new();
    dec.read_to_end(&mut out)
        .map_err(|e| HostError::msg(format!("gunzip failed: {e}")))?;
    Ok(out)
}

fn do_deflate(data: &[u8], level: i32) -> std::result::Result<Vec<u8>, HostError> {
    let mut enc = ZlibEncoder::new(Vec::new(), make_level(level));
    enc.write_all(data)
        .map_err(|e| HostError::msg(format!("deflate failed: {e}")))?;
    enc.finish()
        .map_err(|e| HostError::msg(format!("deflate finish failed: {e}")))
}

fn do_inflate(data: &[u8]) -> std::result::Result<Vec<u8>, HostError> {
    let mut dec = ZlibDecoder::new(data);
    let mut out = Vec::new();
    dec.read_to_end(&mut out)
        .map_err(|e| HostError::msg(format!("inflate failed: {e}")))?;
    Ok(out)
}

fn do_deflate_raw(data: &[u8], level: i32) -> std::result::Result<Vec<u8>, HostError> {
    let mut enc = DeflateEncoder::new(Vec::new(), make_level(level));
    enc.write_all(data)
        .map_err(|e| HostError::msg(format!("deflateRaw failed: {e}")))?;
    enc.finish()
        .map_err(|e| HostError::msg(format!("deflateRaw finish failed: {e}")))
}

fn do_inflate_raw(data: &[u8]) -> std::result::Result<Vec<u8>, HostError> {
    let mut dec = DeflateDecoder::new(data);
    let mut out = Vec::new();
    dec.read_to_end(&mut out)
        .map_err(|e| HostError::msg(format!("inflateRaw failed: {e}")))?;
    Ok(out)
}

fn do_unzip(data: &[u8]) -> std::result::Result<Vec<u8>, HostError> {
    if data.len() >= 2 && data[0] == 0x1F && data[1] == 0x8B {
        do_gunzip(data)
    } else {
        do_inflate(data)
    }
}

fn do_brotli_compress(
    data: &[u8],
    quality: i32,
    lgwin: i32,
) -> std::result::Result<Vec<u8>, HostError> {
    let q = if quality < 0 {
        11u32
    } else {
        (quality as u32).min(11)
    };
    let w = if lgwin < 10 {
        22u32
    } else {
        (lgwin as u32).min(24)
    };
    let mut out = Vec::new();
    {
        let mut enc = brotli::CompressorWriter::new(&mut out, 4096, q, w);
        enc.write_all(data)
            .map_err(|e| HostError::msg(format!("brotliCompress failed: {e}")))?;
        enc.flush()
            .map_err(|e| HostError::msg(format!("brotliCompress flush failed: {e}")))?;
    }
    Ok(out)
}

fn do_brotli_decompress(data: &[u8]) -> std::result::Result<Vec<u8>, HostError> {
    let mut dec = brotli::Decompressor::new(data, 4096);
    let mut out = Vec::new();
    dec.read_to_end(&mut out)
        .map_err(|e| HostError::msg(format!("brotliDecompress failed: {e}")))?;
    Ok(out)
}

fn do_crc32(data: &[u8], init: u32) -> u32 {
    let mut h = crc32fast::Hasher::new_with_initial(init);
    h.update(data);
    h.finalize()
}

#[ts_module(name = "host:tsl_std_zlib")]
mod host_zlib {
    use super::*;

    #[ts_fn]
    pub fn gzip_sync(data: &[u8], level: i32) -> std::result::Result<Vec<u8>, HostError> {
        do_gzip(data, level)
    }

    #[ts_fn]
    pub fn gunzip_sync(data: &[u8]) -> std::result::Result<Vec<u8>, HostError> {
        do_gunzip(data)
    }

    #[ts_fn]
    pub fn deflate_sync(data: &[u8], level: i32) -> std::result::Result<Vec<u8>, HostError> {
        do_deflate(data, level)
    }

    #[ts_fn]
    pub fn inflate_sync(data: &[u8]) -> std::result::Result<Vec<u8>, HostError> {
        do_inflate(data)
    }

    #[ts_fn]
    pub fn deflate_raw_sync(data: &[u8], level: i32) -> std::result::Result<Vec<u8>, HostError> {
        do_deflate_raw(data, level)
    }

    #[ts_fn]
    pub fn inflate_raw_sync(data: &[u8]) -> std::result::Result<Vec<u8>, HostError> {
        do_inflate_raw(data)
    }

    #[ts_fn]
    pub fn unzip_sync(data: &[u8]) -> std::result::Result<Vec<u8>, HostError> {
        do_unzip(data)
    }

    #[ts_fn]
    pub fn brotli_compress_sync(
        data: &[u8],
        quality: i32,
        lgwin: i32,
    ) -> std::result::Result<Vec<u8>, HostError> {
        do_brotli_compress(data, quality, lgwin)
    }

    #[ts_fn]
    pub fn brotli_decompress_sync(data: &[u8]) -> std::result::Result<Vec<u8>, HostError> {
        do_brotli_decompress(data)
    }

    #[ts_fn]
    pub fn crc32(data: &[u8], init: f64) -> f64 {
        do_crc32(data, init as u32) as f64
    }

    #[ts_fn]
    pub async fn gzip_async(data: Vec<u8>, level: i32) -> std::result::Result<Vec<u8>, HostError> {
        spawn_blocking(move || do_gzip(&data, level)).await
    }

    #[ts_fn]
    pub async fn gunzip_async(data: Vec<u8>) -> std::result::Result<Vec<u8>, HostError> {
        spawn_blocking(move || do_gunzip(&data)).await
    }

    #[ts_fn]
    pub async fn deflate_async(
        data: Vec<u8>,
        level: i32,
    ) -> std::result::Result<Vec<u8>, HostError> {
        spawn_blocking(move || do_deflate(&data, level)).await
    }

    #[ts_fn]
    pub async fn inflate_async(data: Vec<u8>) -> std::result::Result<Vec<u8>, HostError> {
        spawn_blocking(move || do_inflate(&data)).await
    }

    #[ts_fn]
    pub async fn deflate_raw_async(
        data: Vec<u8>,
        level: i32,
    ) -> std::result::Result<Vec<u8>, HostError> {
        spawn_blocking(move || do_deflate_raw(&data, level)).await
    }

    #[ts_fn]
    pub async fn inflate_raw_async(data: Vec<u8>) -> std::result::Result<Vec<u8>, HostError> {
        spawn_blocking(move || do_inflate_raw(&data)).await
    }

    #[ts_fn]
    pub async fn unzip_async(data: Vec<u8>) -> std::result::Result<Vec<u8>, HostError> {
        spawn_blocking(move || do_unzip(&data)).await
    }

    #[ts_fn]
    pub async fn brotli_compress_async(
        data: Vec<u8>,
        quality: i32,
        lgwin: i32,
    ) -> std::result::Result<Vec<u8>, HostError> {
        spawn_blocking(move || do_brotli_compress(&data, quality, lgwin)).await
    }

    #[ts_fn]
    pub async fn brotli_decompress_async(data: Vec<u8>) -> std::result::Result<Vec<u8>, HostError> {
        spawn_blocking(move || do_brotli_decompress(&data)).await
    }
}
