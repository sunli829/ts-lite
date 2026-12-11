//! Node.js-compatible `node:zlib` module for `ts-lite`.

mod deflate;

use ts_lite::{HostModule, Result, Vm};
use tsl_std_core::spawn_blocking;

pub const ZLIB_TS: &str = include_str!("../ts/zlib.ts");

/// Registers `node:zlib` (and bare alias `zlib`) on `vm`. Safe to call
/// multiple times.
pub fn register(vm: &mut Vm) -> Result<()> {
    tsl_std_core::register(vm)?;
    if !vm.has_module("host:tsl_std_zlib") {
        vm.register_module(host_module())?;
    }
    if !vm.has_ts_module("node:zlib") {
        vm.register_ts_module("node:zlib", ZLIB_TS)?;
    }
    Ok(())
}

pub fn host_module() -> HostModule {
    HostModule::new("host:tsl_std_zlib")
        .func("gzipSync", |data: Vec<u8>| deflate::gzip(&data))
        .func("gunzipSync", |data: Vec<u8>| deflate::gunzip(&data))
        .func("deflateSync", |data: Vec<u8>| deflate::deflate(&data))
        .func("inflateSync", |data: Vec<u8>| deflate::inflate(&data))
        .func("deflateRawSync", |data: Vec<u8>| {
            deflate::deflate_raw(&data)
        })
        .func("inflateRawSync", |data: Vec<u8>| {
            deflate::inflate_raw(&data)
        })
        .func("unzipSync", |data: Vec<u8>| deflate::unzip(&data))
        .func("crc32", |data: Vec<u8>, init: f64| {
            deflate::crc32(&data, init as u32) as f64
        })
        .async_func("gzipAsync", |data: Vec<u8>| {
            spawn_blocking(move || deflate::gzip(&data))
        })
        .async_func("gunzipAsync", |data: Vec<u8>| {
            spawn_blocking(move || deflate::gunzip(&data))
        })
        .async_func("deflateAsync", |data: Vec<u8>| {
            spawn_blocking(move || deflate::deflate(&data))
        })
        .async_func("inflateAsync", |data: Vec<u8>| {
            spawn_blocking(move || deflate::inflate(&data))
        })
        .async_func("deflateRawAsync", |data: Vec<u8>| {
            spawn_blocking(move || deflate::deflate_raw(&data))
        })
        .async_func("inflateRawAsync", |data: Vec<u8>| {
            spawn_blocking(move || deflate::inflate_raw(&data))
        })
        .async_func("unzipAsync", |data: Vec<u8>| {
            spawn_blocking(move || deflate::unzip(&data))
        })
}
