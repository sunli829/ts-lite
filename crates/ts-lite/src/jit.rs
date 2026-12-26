//! Native code: whether the platform allows it, and making it.

use tsl_runtime::native::NativeCode;

use crate::{CompiledModule, Error, ExecMode, Result, Vm, VmConfig};

/// Returns whether native JIT compilation is compiled in and permitted by the
/// host operating system at runtime (W^X executable page probe, design doc
/// 5.4).
pub fn jit_available() -> bool {
    #[cfg(not(feature = "jit"))]
    {
        false
    }
    #[cfg(feature = "jit")]
    {
        static PROBE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *PROBE.get_or_init(probe_executable_memory)
    }
}

#[cfg(feature = "jit")]
fn probe_executable_memory() -> bool {
    #[cfg(any(target_os = "ios", target_arch = "wasm32"))]
    {
        false
    }
    #[cfg(all(windows, not(any(target_os = "ios", target_arch = "wasm32"))))]
    {
        const MEM_COMMIT: u32 = 0x1000;
        const MEM_RESERVE: u32 = 0x2000;
        const MEM_RELEASE: u32 = 0x8000;
        const PAGE_READWRITE: u32 = 0x04;
        const PAGE_EXECUTE_READ: u32 = 0x20;
        extern "system" {
            fn VirtualAlloc(addr: *mut u8, size: usize, alloc_type: u32, protect: u32) -> *mut u8;
            fn VirtualProtect(addr: *mut u8, size: usize, new_protect: u32, old: *mut u32) -> i32;
            fn VirtualFree(addr: *mut u8, size: usize, free_type: u32) -> i32;
        }
        // SAFETY: allocates a private page, toggles RW -> RX (W^X), and
        // immediately frees it.
        unsafe {
            let p = VirtualAlloc(
                std::ptr::null_mut(),
                4096,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_READWRITE,
            );
            if p.is_null() {
                return false;
            }
            let mut old = 0u32;
            let ok = VirtualProtect(p, 4096, PAGE_EXECUTE_READ, &mut old) != 0;
            let _ = VirtualFree(p, 0, MEM_RELEASE);
            ok
        }
    }
    #[cfg(all(unix, not(any(target_os = "ios", target_arch = "wasm32"))))]
    {
        const PROT_READ: i32 = 1;
        const PROT_WRITE: i32 = 2;
        const PROT_EXEC: i32 = 4;
        const MAP_PRIVATE: i32 = 2;
        #[cfg(any(
            target_vendor = "apple",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "dragonfly"
        ))]
        const MAP_ANON: i32 = 0x1000;
        #[cfg(not(any(
            target_vendor = "apple",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "dragonfly"
        )))]
        const MAP_ANON: i32 = 0x20;
        extern "C" {
            fn getpagesize() -> i32;
            fn mmap(
                addr: *mut u8,
                len: usize,
                prot: i32,
                flags: i32,
                fd: i32,
                offset: isize,
            ) -> *mut u8;
            fn mprotect(addr: *mut u8, len: usize, prot: i32) -> i32;
            fn munmap(addr: *mut u8, len: usize) -> i32;
        }
        // SAFETY: allocates one OS page of private anonymous memory, toggles
        // RW -> RX (matching Cranelift's JIT allocation), and unmaps it.
        unsafe {
            let ps = getpagesize();
            let page_size = if ps > 0 && (ps as usize).is_power_of_two() {
                ps as usize
            } else {
                4096
            };
            let p = mmap(
                std::ptr::null_mut(),
                page_size,
                PROT_READ | PROT_WRITE,
                MAP_PRIVATE | MAP_ANON,
                -1,
                0,
            );
            if p == usize::MAX as *mut u8 {
                return false;
            }
            let ok = mprotect(p, page_size, PROT_READ | PROT_EXEC) == 0;
            let _ = munmap(p, page_size);
            ok
        }
    }
}

/// Compiles native code; falls back to interpreting everything when the
/// JIT is unavailable on this platform or fails.
#[cfg(feature = "jit")]
fn compile_native(mir: &tsl_mir::Packed, config: &VmConfig) -> Option<NativeCode> {
    let select = config.jit_select.as_ref().map(|f| f as tsl_jit::Select<'_>);
    tsl_jit::compile(
        mir,
        &tsl_interp::helper_table(),
        &tsl_jit::Config {
            select,
            lazy: config.jit_lazy,
            limits: config.limits(),
            inline_alloc: !config.gc_stress,
            tier_calls: config.jit_tier_calls,
            loop_rounds: config.jit_loop_rounds,
        },
    )
    .ok()
}

#[cfg(not(feature = "jit"))]
fn compile_native(_: &tsl_mir::Packed, _: &VmConfig) -> Option<NativeCode> {
    None
}

impl Vm {
    /// The native code of `module`, when this VM is to run it.
    pub(crate) fn native_code(&self, module: &CompiledModule) -> Result<Option<NativeCode>> {
        let required = self.config.exec_mode == ExecMode::Jit;
        if required && !jit_available() {
            return Err(Error::State(
                "ExecMode::Jit requested, but JIT compilation is unavailable on this platform or build"
                    .into(),
            ));
        }
        let wanted = match self.config.exec_mode {
            ExecMode::Interpreter => false,
            ExecMode::Auto => self.config.jit && jit_available(),
            ExecMode::Jit => true,
        };
        let code = (module.mir.as_ref())
            .filter(|_| wanted)
            .and_then(|mir| compile_native(mir, &self.config));
        if required && code.is_none() {
            return Err(Error::State(
                "ExecMode::Jit requested, but module has no MIR or native compilation failed"
                    .into(),
            ));
        }
        Ok(code)
    }
}
