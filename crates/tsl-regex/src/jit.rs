//! Native Cranelift JIT compiler for ASCII-fast-path regular expressions.
//!
//! Only compiled when the `jit` Cargo feature is enabled and the target OS
//! allows dynamic code generation (excluded on iOS). Any pattern that uses
//! general backtracking, lookarounds, backreferences, or non-disjoint
//! alternations cleanly returns `None` and executes on the pure-Rust VM.

use std::{
    collections::HashSet,
    sync::{Arc, OnceLock},
};

use cranelift_codegen::{
    ir::{condcodes::IntCC, types, AbiParam, Block, InstBuilder, MemFlagsData, Signature, Value},
    isa::{TargetFrontendConfig, TargetIsa},
    settings::{self, Configurable},
    Context,
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{default_libcall_names, Linkage, Module};

use crate::{
    ast::{Anchor, AsciiSet},
    compiler::{Op, Program},
    MAX_FAST_SLOTS,
};

/// Signature of a JIT-compiled ASCII matcher:
/// `(ptr, len, start, sticky, slots) -> 1 if matched else 0`.
pub(crate) type JitMatchFn = unsafe extern "C" fn(*const u8, usize, usize, u32, *mut usize) -> u32;

/// Owns a finalized JIT-compiled native matcher function.
pub(crate) struct JitCode {
    func: JitMatchFn,
    module: Option<JITModule>,
}

// SAFETY: `module` is finalized before constructing `JitCode` and is never
// mutated afterward; `func` points into immutable RX code memory freed only
// in `Drop` under exclusive `&mut self` access.
unsafe impl Send for JitCode {}
unsafe impl Sync for JitCode {}

impl Drop for JitCode {
    fn drop(&mut self) {
        if let Some(module) = self.module.take() {
            // SAFETY: `self.func` is no longer callable once `self` is dropped.
            unsafe { module.free_memory() };
        }
    }
}

impl JitCode {
    #[inline(always)]
    pub(crate) fn find_into(
        &self,
        text: &[u8],
        start: usize,
        sticky: bool,
        slots: &mut [usize],
    ) -> bool {
        // SAFETY: `slots` has at least `prog.num_slots` entries (verified by
        // caller) and `text` is a valid readable slice of `text.len()` bytes.
        unsafe {
            (self.func)(
                text.as_ptr(),
                text.len(),
                start,
                u32::from(sticky),
                slots.as_mut_ptr(),
            ) != 0
        }
    }

    /// Attempts to JIT-compile `prog` for pure-ASCII input. Returns `None` if
    /// the pattern needs general backtracking or the host lacks JIT support.
    pub(crate) fn compile(prog: &Program) -> Option<Self> {
        let plan = analyze_jit_eligibility(prog)?;

        let isa = cached_isa()?;
        let call_conv = isa.default_call_conv();
        let frontend_config = isa.frontend_config();
        let ptr_ty = isa.pointer_type();
        let builder = JITBuilder::with_isa(Arc::clone(isa), default_libcall_names());
        let mut module = JITModule::new(builder);

        let mut sig = Signature::new(call_conv);
        sig.params.push(AbiParam::new(ptr_ty)); // ptr
        sig.params.push(AbiParam::new(ptr_ty)); // len
        sig.params.push(AbiParam::new(ptr_ty)); // start
        sig.params.push(AbiParam::new(types::I32)); // sticky
        sig.params.push(AbiParam::new(ptr_ty)); // slots
        sig.returns.push(AbiParam::new(types::I32));

        let func_id = module
            .declare_function("re_match", Linkage::Export, &sig)
            .ok()?;

        let mut ctx = Context::new();
        ctx.func.signature = sig;
        let mut fctx = FunctionBuilderContext::new();
        emit_function(prog, &plan, ptr_ty, frontend_config, &mut ctx, &mut fctx);

        module.define_function(func_id, &mut ctx).ok()?;
        module.clear_context(&mut ctx);
        module.finalize_definitions().ok()?;
        let code_ptr = module.get_finalized_function(func_id);
        // SAFETY: `code_ptr` was compiled with the exact `JitMatchFn`
        // signature.
        let func: JitMatchFn = unsafe { std::mem::transmute(code_ptr) };

        Some(Self {
            func,
            module: Some(module),
        })
    }
}

struct JitPlan {
    /// For each `Op::Split` at `pc`, the `first_a` ASCII set used to dispatch
    /// deterministically to branch `a` vs branch `b`.
    split_first_a: Vec<Option<AsciiSet>>,
    /// Slots that might not be written on every matching path (must be
    /// initialized to `usize::MAX` before each attempt).
    optional_slots: Vec<u32>,
}

/// Verifies that `prog` can be compiled to zero-backtrack native code on
/// pure-ASCII inputs, returning the deterministic dispatch plan.
fn analyze_jit_eligibility(prog: &Program) -> Option<JitPlan> {
    if prog.num_slots as usize > MAX_FAST_SLOTS {
        return None;
    }
    if prog.num_loops > 0 || prog.num_counters > 0 {
        return None;
    }
    let ops = &prog.main.ops;
    if ops.is_empty() || ops.len() > 256 {
        return None;
    }

    let mut split_first_a = vec![None; ops.len()];
    let mut has_split = false;

    for (pc, &op) in ops.iter().enumerate() {
        match op {
            Op::Bytes { .. }
            | Op::Char(_)
            | Op::Class(_)
            | Op::FixedClass { .. }
            | Op::Anchor(_)
            | Op::Save(_)
            | Op::Match => {}
            Op::RepeatClass {
                possessive: true, ..
            } => {}
            Op::Jump(target) => {
                // Only allow forward jumps (DAG control flow).
                if (target as usize) <= pc || (target as usize) >= ops.len() {
                    return None;
                }
            }
            Op::Split(a, b) => {
                has_split = true;
                if (a as usize) <= pc
                    || (b as usize) <= pc
                    || (a as usize) >= ops.len()
                    || (b as usize) >= ops.len()
                {
                    return None;
                }
                let fa = strict_first_ascii(a as usize, prog, 0)?;
                let fb = strict_first_ascii(b as usize, prog, 0)?;
                if !fa.is_disjoint(fb) {
                    return None;
                }
                split_first_a[pc] = Some(fa);
            }
            // Non-possessive repeats, backrefs, lookarounds, counters, loop
            // guards -> VM.
            _ => return None,
        }
    }

    // Determine which slots might be skipped along some matching path.
    let optional_slots = if !has_split {
        Vec::new()
    } else {
        // Compute slots written along every path from pc=0 to Match by tracking
        // the intersection of written sets at join points.
        let n = ops.len();
        let all_mask: u64 = if prog.num_slots >= 64 {
            u64::MAX
        } else {
            (1u64 << prog.num_slots) - 1
        };
        let mut must_written: Vec<Option<u64>> = vec![None; n];
        must_written[0] = Some(0);
        let mut match_written: Option<u64> = None;

        for pc in 0..n {
            let Some(mut mask) = must_written[pc] else {
                continue;
            };
            match ops[pc] {
                Op::Save(s) => {
                    mask |= 1u64 << s;
                    propagate(&mut must_written, pc + 1, mask);
                }
                Op::Jump(t) => propagate(&mut must_written, t as usize, mask),
                Op::Split(a, b) => {
                    propagate(&mut must_written, a as usize, mask);
                    propagate(&mut must_written, b as usize, mask);
                }
                Op::Match => {
                    match_written = Some(match match_written {
                        None => mask,
                        Some(prev) => prev & mask,
                    });
                }
                _ => {
                    if pc + 1 < n {
                        propagate(&mut must_written, pc + 1, mask);
                    }
                }
            }
        }
        let guaranteed = match_written.unwrap_or(0);
        let missing = all_mask & !guaranteed;
        let mut opt = Vec::new();
        for s in 0..prog.num_slots {
            if (missing & (1u64 << s)) != 0 {
                opt.push(s);
            }
        }
        opt
    };

    Some(JitPlan {
        split_first_a,
        optional_slots,
    })
}

fn propagate(table: &mut [Option<u64>], target: usize, mask: u64) {
    table[target] = Some(match table[target] {
        None => mask,
        Some(prev) => prev & mask,
    });
}

/// Returns `Some(set)` only if every execution path starting at `pc` MUST
/// consume at least one byte from `set` before reaching `Op::Match`.
fn strict_first_ascii(mut pc: usize, prog: &Program, depth: u32) -> Option<AsciiSet> {
    if depth > 16 {
        return None;
    }
    let ops = &prog.main.ops;
    let mut visited = HashSet::new();
    while pc < ops.len() {
        if !visited.insert(pc) {
            return None;
        }
        match ops[pc] {
            Op::Save(_) | Op::Anchor(_) => pc += 1,
            Op::Jump(t) => pc = t as usize,
            Op::Bytes { off, len } if len > 0 => {
                let mut s = AsciiSet::EMPTY;
                s.insert(prog.bytes[off as usize]);
                return Some(s);
            }
            Op::Char(cp) => {
                let mut s = AsciiSet::EMPTY;
                if cp < 128 {
                    s.insert(cp as u8);
                }
                return Some(s);
            }
            Op::Class(cid) => return Some(prog.classes[cid as usize].ascii),
            Op::FixedClass { class, count } if count > 0 => {
                return Some(prog.classes[class as usize].ascii);
            }
            Op::RepeatClass { class, min, .. } if min > 0 => {
                return Some(prog.classes[class as usize].ascii);
            }
            Op::Split(a, b) => {
                let mut sa = strict_first_ascii(a as usize, prog, depth + 1)?;
                let sb = strict_first_ascii(b as usize, prog, depth + 1)?;
                sa.union(sb);
                return Some(sa);
            }
            _ => return None,
        }
    }
    None
}

fn emit_function(
    prog: &Program,
    plan: &JitPlan,
    ptr_ty: types::Type,
    frontend_config: TargetFrontendConfig,
    ctx: &mut Context,
    fctx: &mut FunctionBuilderContext,
) {
    let mut fb = FunctionBuilder::new(&mut ctx.func, fctx);
    let entry_bb = fb.create_block();
    fb.append_block_params_for_function_params(entry_bb);
    fb.switch_to_block(entry_bb);

    let ptr = fb.block_params(entry_bb)[0];
    let len = fb.block_params(entry_bb)[1];
    let start = fb.block_params(entry_bb)[2];
    let sticky = fb.block_params(entry_bb)[3];
    let slots = fb.block_params(entry_bb)[4];

    let zero = fb.ins().iconst(ptr_ty, 0);
    let one = fb.ins().iconst(ptr_ty, 1);
    let ret_zero_bb = fb.create_block();
    let ret_one_bb = fb.create_block();

    // Bounds check: `start > len` -> return 0.
    let start_oob = fb.ins().icmp(IntCC::UnsignedGreaterThan, start, len);

    let ops = &prog.main.ops;
    let op_bbs: Vec<Block> = (0..ops.len())
        .map(|_| {
            let b = fb.create_block();
            fb.append_block_param(b, ptr_ty); // current `pos`
            b
        })
        .collect();

    // `fail_bb` receives no params; we thread `cand` via a Cranelift Variable
    // when searching unanchored so fail_bb can advance `cand += 1`.
    let fail_bb = fb.create_block();

    let attempt_bb = fb.create_block();
    fb.append_block_param(attempt_bb, ptr_ty); // candidate start pos

    // Track whether we are in an unanchored search loop.
    let cand_var = fb.declare_var(ptr_ty);
    fb.def_var(cand_var, start);

    if prog.anchored_start {
        // Anchored at 0: only position 0 can match.
        let check_zero_bb = fb.create_block();
        fb.ins()
            .brif(start_oob, ret_zero_bb, &[], check_zero_bb, &[]);
        fb.switch_to_block(check_zero_bb);
        let is_zero = fb.ins().icmp_imm_s(IntCC::Equal, start, 0);
        fb.ins()
            .brif(is_zero, attempt_bb, &[zero.into()], ret_zero_bb, &[]);

        // On fail: immediately return 0.
        fb.switch_to_block(fail_bb);
        fb.ins().jump(ret_zero_bb, &[]);
    } else {
        // Non-anchored: handle `sticky != 0` (single attempt) vs unanchored
        // scan loop.
        let dispatch_bb = fb.create_block();
        let search_bb = fb.create_block();
        let sticky_try_bb = fb.create_block();

        fb.ins().brif(start_oob, ret_zero_bb, &[], dispatch_bb, &[]);

        fb.switch_to_block(dispatch_bb);
        let is_sticky = fb.ins().icmp_imm_s(IntCC::NotEqual, sticky, 0);
        fb.ins().brif(is_sticky, sticky_try_bb, &[], search_bb, &[]);

        fb.switch_to_block(sticky_try_bb);
        fb.ins().jump(attempt_bb, &[start.into()]);

        // Unanchored scan loop (uses `first_byte` or `first_ascii` when
        // available).
        fb.switch_to_block(search_bb);
        let cur_cand = fb.use_var(cand_var);
        if let Some(first_b) = prog.first_byte {
            let scan_hdr = fb.create_block();
            let scan_body = fb.create_block();
            let scan_next = fb.create_block();
            fb.ins().jump(scan_hdr, &[]);

            fb.switch_to_block(scan_hdr);
            let c = fb.use_var(cand_var);
            let at_end = fb.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, c, len);
            fb.ins().brif(at_end, ret_zero_bb, &[], scan_body, &[]);

            fb.switch_to_block(scan_body);
            let addr = fb.ins().iadd(ptr, c);
            let byte = fb.ins().load(types::I8, MemFlagsData::trusted(), addr, 0);
            let eq = fb.ins().icmp_imm_s(IntCC::Equal, byte, first_b as i64);
            fb.ins().brif(eq, attempt_bb, &[c.into()], scan_next, &[]);

            fb.switch_to_block(scan_next);
            let c1 = fb.ins().iadd(c, one);
            fb.def_var(cand_var, c1);
            fb.ins().jump(scan_hdr, &[]);
        } else if let Some(first_set) = prog.first_ascii {
            let scan_hdr = fb.create_block();
            let scan_body = fb.create_block();
            let scan_next = fb.create_block();
            fb.ins().jump(scan_hdr, &[]);

            fb.switch_to_block(scan_hdr);
            let c = fb.use_var(cand_var);
            let at_end = fb.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, c, len);
            fb.ins().brif(at_end, ret_zero_bb, &[], scan_body, &[]);

            fb.switch_to_block(scan_body);
            let addr = fb.ins().iadd(ptr, c);
            let byte = fb.ins().load(types::I8, MemFlagsData::trusted(), addr, 0);
            let ok = emit_ascii_set_test(&mut fb, byte, first_set);
            fb.ins().brif(ok, attempt_bb, &[c.into()], scan_next, &[]);

            fb.switch_to_block(scan_next);
            let c1 = fb.ins().iadd(c, one);
            fb.def_var(cand_var, c1);
            fb.ins().jump(scan_hdr, &[]);
        } else {
            fb.ins().jump(attempt_bb, &[cur_cand.into()]);
        }

        // On fail: if sticky or cand >= len, return 0; else cand += 1 and loop.
        fb.switch_to_block(fail_bb);
        let fail_check_end = fb.create_block();
        let fail_advance = fb.create_block();
        let is_sticky2 = fb.ins().icmp_imm_s(IntCC::NotEqual, sticky, 0);
        fb.ins()
            .brif(is_sticky2, ret_zero_bb, &[], fail_check_end, &[]);

        fb.switch_to_block(fail_check_end);
        let c_fail = fb.use_var(cand_var);
        let at_end = fb
            .ins()
            .icmp(IntCC::UnsignedGreaterThanOrEqual, c_fail, len);
        fb.ins().brif(at_end, ret_zero_bb, &[], fail_advance, &[]);

        fb.switch_to_block(fail_advance);
        let c_next = fb.ins().iadd(c_fail, one);
        fb.def_var(cand_var, c_next);
        fb.ins().jump(search_bb, &[]);
    }

    // Attempt prologue: clear optional slots (if any) and enter op 0.
    fb.switch_to_block(attempt_bb);
    let attempt_pos = fb.block_params(attempt_bb)[0];
    if !plan.optional_slots.is_empty() {
        let sentinel = fb.ins().iconst(ptr_ty, usize::MAX as i64);
        for &s in &plan.optional_slots {
            fb.ins()
                .store(MemFlagsData::trusted(), sentinel, slots, (s * 8) as i32);
        }
    }
    fb.ins().jump(op_bbs[0], &[attempt_pos.into()]);

    // Emit each bytecode op block.
    for (pc, &op) in ops.iter().enumerate() {
        fb.switch_to_block(op_bbs[pc]);
        let pos = fb.block_params(op_bbs[pc])[0];
        let next_bb = if pc + 1 < ops.len() {
            op_bbs[pc + 1]
        } else {
            ret_one_bb
        };

        match op {
            Op::Bytes { off, len: blen } => {
                let needle = &prog.bytes[off as usize..(off + blen) as usize];
                emit_bytes(&mut fb, ptr, len, pos, needle, ptr_ty, next_bb, fail_bb);
            }
            Op::Char(cp) => {
                if cp >= 128 {
                    fb.ins().jump(fail_bb, &[]);
                } else {
                    let has_byte = fb.ins().icmp(IntCC::UnsignedLessThan, pos, len);
                    let cmp_bb = fb.create_block();
                    fb.ins().brif(has_byte, cmp_bb, &[], fail_bb, &[]);
                    fb.switch_to_block(cmp_bb);
                    let addr = fb.ins().iadd(ptr, pos);
                    let byte = fb.ins().load(types::I8, MemFlagsData::trusted(), addr, 0);
                    let eq = fb.ins().icmp_imm_s(IntCC::Equal, byte, cp as i64);
                    let next_pos = fb.ins().iadd_imm_s(pos, 1);
                    fb.ins().brif(eq, next_bb, &[next_pos.into()], fail_bb, &[]);
                }
            }
            Op::Class(cid) => {
                let set = prog.classes[cid as usize].ascii;
                let has_byte = fb.ins().icmp(IntCC::UnsignedLessThan, pos, len);
                let cmp_bb = fb.create_block();
                fb.ins().brif(has_byte, cmp_bb, &[], fail_bb, &[]);
                fb.switch_to_block(cmp_bb);
                let addr = fb.ins().iadd(ptr, pos);
                let byte = fb.ins().load(types::I8, MemFlagsData::trusted(), addr, 0);
                let ok = emit_ascii_set_test(&mut fb, byte, set);
                let next_pos = fb.ins().iadd_imm_s(pos, 1);
                fb.ins().brif(ok, next_bb, &[next_pos.into()], fail_bb, &[]);
            }
            Op::FixedClass { class, count } => {
                let set = prog.classes[class as usize].ascii;
                emit_fixed_class(&mut fb, ptr, len, pos, set, count, ptr_ty, next_bb, fail_bb);
            }
            Op::RepeatClass {
                class,
                min,
                max,
                possessive: true,
                ..
            } => {
                let set = prog.classes[class as usize].ascii;
                emit_possessive_repeat(
                    &mut fb, ptr, len, pos, set, min, max, ptr_ty, next_bb, fail_bb,
                );
            }
            Op::Anchor(anchor) => {
                emit_anchor(&mut fb, ptr, len, pos, anchor, ptr_ty, next_bb, fail_bb);
            }
            Op::Save(slot) => {
                fb.ins()
                    .store(MemFlagsData::trusted(), pos, slots, (slot * 8) as i32);
                fb.ins().jump(next_bb, &[pos.into()]);
            }
            Op::Jump(target) => {
                fb.ins().jump(op_bbs[target as usize], &[pos.into()]);
            }
            Op::Split(a, b) => {
                let fa = plan.split_first_a[pc].expect("verified disjoint");
                let has_byte = fb.ins().icmp(IntCC::UnsignedLessThan, pos, len);
                let test_bb = fb.create_block();
                fb.ins().brif(has_byte, test_bb, &[], fail_bb, &[]);
                fb.switch_to_block(test_bb);
                let addr = fb.ins().iadd(ptr, pos);
                let byte = fb.ins().load(types::I8, MemFlagsData::trusted(), addr, 0);
                let go_a = emit_ascii_set_test(&mut fb, byte, fa);
                fb.ins().brif(
                    go_a,
                    op_bbs[a as usize],
                    &[pos.into()],
                    op_bbs[b as usize],
                    &[pos.into()],
                );
            }
            Op::Match => {
                fb.ins().jump(ret_one_bb, &[]);
            }
            _ => unreachable!("filtered out by analyze_jit_eligibility"),
        }
    }

    fb.switch_to_block(ret_zero_bb);
    let r0 = fb.ins().iconst(types::I32, 0);
    fb.ins().return_(&[r0]);

    fb.switch_to_block(ret_one_bb);
    let r1 = fb.ins().iconst(types::I32, 1);
    fb.ins().return_(&[r1]);

    fb.seal_all_blocks();
    fb.finalize(frontend_config);
}

/// Emits an inline check whether ASCII byte `byte` (`I8`, guaranteed `< 128`)
/// belongs to `set`, returning an `I8` boolean (`0` or `1`).
fn emit_ascii_set_test(fb: &mut FunctionBuilder<'_>, byte: Value, set: AsciiSet) -> Value {
    let lo = set.0[0];
    let hi = set.0[1];
    if lo == 0 && hi == 0 {
        return fb.ins().iconst(types::I8, 0);
    }
    if lo == u64::MAX && hi == u64::MAX {
        return fb.ins().iconst(types::I8, 1);
    }
    if let Some(single) = set.single_byte() {
        return fb.ins().icmp_imm_s(IntCC::Equal, byte, single as i64);
    }
    // Single contiguous range `[r_lo, r_hi]` (e.g., `\d`, `[a-z]`, `[A-Z]`):
    // `(byte - r_lo) <= (r_hi - r_lo)` — 2 instructions!
    if let Some((r_lo, r_hi)) = single_contiguous_range(set) {
        let shifted = if r_lo == 0 {
            byte
        } else {
            fb.ins().iadd_imm_s(byte, -(r_lo as i64))
        };
        return fb.ins().icmp_imm_s(
            IntCC::UnsignedLessThanOrEqual,
            shifted,
            (r_hi - r_lo) as i64,
        );
    }

    let b64 = fb.ins().uextend(types::I64, byte);
    if hi == 0 {
        // All matching bytes are < 64.
        let in_lo = fb.ins().icmp_imm_s(IntCC::UnsignedLessThan, byte, 64);
        let mask = fb.ins().iconst(types::I64, lo as i64);
        let bit = fb.ins().ushr(mask, b64);
        let one_bit = fb.ins().band_imm_s(bit, 1);
        let bit_nz = fb.ins().icmp_imm_s(IntCC::NotEqual, one_bit, 0);
        return fb.ins().band(in_lo, bit_nz);
    }
    if lo == 0 {
        // All matching bytes are >= 64.
        let in_hi = fb
            .ins()
            .icmp_imm_s(IntCC::UnsignedGreaterThanOrEqual, byte, 64);
        let shift = fb.ins().iadd_imm_s(b64, -64);
        let mask = fb.ins().iconst(types::I64, hi as i64);
        let bit = fb.ins().ushr(mask, shift);
        let one_bit = fb.ins().band_imm_s(bit, 1);
        let bit_nz = fb.ins().icmp_imm_s(IntCC::NotEqual, one_bit, 0);
        return fb.ins().band(in_hi, bit_nz);
    }

    // General 128-bit branchless bitset test:
    // `word = select(byte < 64, lo, hi); ((word >> (byte & 63)) & 1) != 0`
    let in_lo = fb.ins().icmp_imm_s(IntCC::UnsignedLessThan, byte, 64);
    let lo_v = fb.ins().iconst(types::I64, lo as i64);
    let hi_v = fb.ins().iconst(types::I64, hi as i64);
    let word = fb.ins().select(in_lo, lo_v, hi_v);
    let shift = fb.ins().band_imm_s(b64, 63);
    let bit = fb.ins().ushr(word, shift);
    let one_bit = fb.ins().band_imm_s(bit, 1);
    fb.ins().icmp_imm_s(IntCC::NotEqual, one_bit, 0)
}

fn single_contiguous_range(set: AsciiSet) -> Option<(u8, u8)> {
    let mut lo: Option<u8> = None;
    let mut hi: u8 = 0;
    let mut ended = false;
    for b in 0..128u8 {
        if set.contains(b) {
            if ended {
                return None;
            }
            if lo.is_none() {
                lo = Some(b);
            }
            hi = b;
        } else if lo.is_some() {
            ended = true;
        }
    }
    lo.map(|l| (l, hi))
}

/// Emits unaligned multi-byte literal comparison (u64/u32/u16/u8 chunks).
#[allow(clippy::too_many_arguments)]
fn emit_bytes(
    fb: &mut FunctionBuilder<'_>,
    ptr: Value,
    len: Value,
    pos: Value,
    needle: &[u8],
    ptr_ty: types::Type,
    next_bb: Block,
    fail_bb: Block,
) {
    let n = needle.len();
    if n == 0 {
        fb.ins().jump(next_bb, &[pos.into()]);
        return;
    }
    let end_pos = fb.ins().iadd_imm_s(pos, n as i64);
    let in_bounds = fb.ins().icmp(IntCC::UnsignedLessThanOrEqual, end_pos, len);
    let cur_bb = fb.create_block();
    fb.ins().brif(in_bounds, cur_bb, &[], fail_bb, &[]);

    let mut off = 0usize;
    fb.switch_to_block(cur_bb);
    let base = fb.ins().iadd(ptr, pos);
    let flags = MemFlagsData::new();
    let _ = ptr_ty;

    // All bytes in `base..base+n` are guaranteed in-bounds; combine chunk
    // equality checks into a single branch to minimize CFG blocks and branch
    // mispredictions.
    let mut all_ok: Option<Value> = None;
    while off < n {
        let rem = n - off;
        let (cmp, step) = if rem >= 8 {
            let expected = u64::from_ne_bytes(needle[off..off + 8].try_into().expect("8"));
            let loaded = fb.ins().load(types::I64, flags, base, off as i32);
            (
                fb.ins().icmp_imm_s(IntCC::Equal, loaded, expected as i64),
                8,
            )
        } else if rem >= 4 {
            let expected = u32::from_ne_bytes(needle[off..off + 4].try_into().expect("4"));
            let loaded = fb.ins().load(types::I32, flags, base, off as i32);
            (
                fb.ins().icmp_imm_s(IntCC::Equal, loaded, expected as i64),
                4,
            )
        } else if rem >= 2 {
            let expected = u16::from_ne_bytes(needle[off..off + 2].try_into().expect("2"));
            let loaded = fb.ins().load(types::I16, flags, base, off as i32);
            (
                fb.ins().icmp_imm_s(IntCC::Equal, loaded, expected as i64),
                2,
            )
        } else {
            let loaded = fb.ins().load(types::I8, flags, base, off as i32);
            (
                fb.ins()
                    .icmp_imm_s(IntCC::Equal, loaded, needle[off] as i64),
                1,
            )
        };
        off += step;
        all_ok = Some(match all_ok {
            None => cmp,
            Some(prev) => fb.ins().band(prev, cmp),
        });
    }
    let ok = all_ok.expect("n > 0");
    fb.ins().brif(ok, next_bb, &[end_pos.into()], fail_bb, &[]);
}

/// Emits `FixedClass { class, count }` with single upfront bounds check and
/// branchless inline unrolling for `count <= 8`.
#[allow(clippy::too_many_arguments)]
fn emit_fixed_class(
    fb: &mut FunctionBuilder<'_>,
    ptr: Value,
    len: Value,
    pos: Value,
    set: AsciiSet,
    count: u32,
    ptr_ty: types::Type,
    next_bb: Block,
    fail_bb: Block,
) {
    if count == 0 {
        fb.ins().jump(next_bb, &[pos.into()]);
        return;
    }
    let end_pos = fb.ins().iadd_imm_s(pos, count as i64);
    let in_bounds = fb.ins().icmp(IntCC::UnsignedLessThanOrEqual, end_pos, len);
    let body_bb = fb.create_block();
    fb.ins().brif(in_bounds, body_bb, &[], fail_bb, &[]);
    fb.switch_to_block(body_bb);

    if count <= 8 {
        let base = fb.ins().iadd(ptr, pos);
        let mut all_ok: Option<Value> = None;
        for i in 0..count {
            let byte = fb
                .ins()
                .load(types::I8, MemFlagsData::trusted(), base, i as i32);
            let ok = emit_ascii_set_test(fb, byte, set);
            all_ok = Some(match all_ok {
                None => ok,
                Some(prev) => fb.ins().band(prev, ok),
            });
        }
        let ok = all_ok.expect("count > 0");
        fb.ins().brif(ok, next_bb, &[end_pos.into()], fail_bb, &[]);
    } else {
        let loop_bb = fb.create_block();
        fb.append_block_param(loop_bb, ptr_ty);
        let check_bb = fb.create_block();
        fb.ins().jump(loop_bb, &[pos.into()]);

        fb.switch_to_block(loop_bb);
        let cur = fb.block_params(loop_bb)[0];
        let done = fb
            .ins()
            .icmp(IntCC::UnsignedGreaterThanOrEqual, cur, end_pos);
        fb.ins()
            .brif(done, next_bb, &[end_pos.into()], check_bb, &[]);

        fb.switch_to_block(check_bb);
        let addr = fb.ins().iadd(ptr, cur);
        let byte = fb.ins().load(types::I8, MemFlagsData::trusted(), addr, 0);
        let ok = emit_ascii_set_test(fb, byte, set);
        let next_cur = fb.ins().iadd_imm_s(cur, 1);
        fb.ins().brif(ok, loop_bb, &[next_cur.into()], fail_bb, &[]);
    }
}

/// Emits a tight possessive greedy `RepeatClass` loop.
#[allow(clippy::too_many_arguments)]
fn emit_possessive_repeat(
    fb: &mut FunctionBuilder<'_>,
    ptr: Value,
    len: Value,
    pos: Value,
    set: AsciiSet,
    min: u32,
    max: u32,
    ptr_ty: types::Type,
    next_bb: Block,
    fail_bb: Block,
) {
    let limit = if max == u32::MAX {
        len
    } else {
        let rem = fb.ins().isub(len, pos);
        let max_v = fb.ins().iconst(ptr_ty, max as i64);
        let lt = fb.ins().icmp(IntCC::UnsignedLessThan, max_v, rem);
        let take = fb.ins().select(lt, max_v, rem);
        fb.ins().iadd(pos, take)
    };

    let loop_bb = fb.create_block();
    fb.append_block_param(loop_bb, ptr_ty);
    let check_bb = fb.create_block();
    let done_bb = fb.create_block();
    fb.append_block_param(done_bb, ptr_ty);

    fb.ins().jump(loop_bb, &[pos.into()]);

    fb.switch_to_block(loop_bb);
    let cur = fb.block_params(loop_bb)[0];
    let at_lim = fb.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, cur, limit);
    fb.ins().brif(at_lim, done_bb, &[cur.into()], check_bb, &[]);

    fb.switch_to_block(check_bb);
    let addr = fb.ins().iadd(ptr, cur);
    let byte = fb.ins().load(types::I8, MemFlagsData::trusted(), addr, 0);
    let ok = emit_ascii_set_test(fb, byte, set);
    let next_cur = fb.ins().iadd_imm_s(cur, 1);
    fb.ins()
        .brif(ok, loop_bb, &[next_cur.into()], done_bb, &[cur.into()]);

    fb.switch_to_block(done_bb);
    let final_pos = fb.block_params(done_bb)[0];
    if min == 0 {
        fb.ins().jump(next_bb, &[final_pos.into()]);
    } else {
        let count = fb.ins().isub(final_pos, pos);
        let enough = fb
            .ins()
            .icmp_imm_s(IntCC::UnsignedGreaterThanOrEqual, count, min as i64);
        fb.ins()
            .brif(enough, next_bb, &[final_pos.into()], fail_bb, &[]);
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_anchor(
    fb: &mut FunctionBuilder<'_>,
    ptr: Value,
    len: Value,
    pos: Value,
    anchor: Anchor,
    ptr_ty: types::Type,
    next_bb: Block,
    fail_bb: Block,
) {
    let _ = ptr_ty;
    match anchor {
        Anchor::StartOfInput => {
            let ok = fb.ins().icmp_imm_s(IntCC::Equal, pos, 0);
            fb.ins().brif(ok, next_bb, &[pos.into()], fail_bb, &[]);
        }
        Anchor::EndOfInput => {
            let ok = fb.ins().icmp(IntCC::Equal, pos, len);
            fb.ins().brif(ok, next_bb, &[pos.into()], fail_bb, &[]);
        }
        Anchor::StartOfLine => {
            let at_start = fb.ins().icmp_imm_s(IntCC::Equal, pos, 0);
            let check_prev = fb.create_block();
            fb.ins()
                .brif(at_start, next_bb, &[pos.into()], check_prev, &[]);
            fb.switch_to_block(check_prev);
            let prev_addr = fb.ins().iadd(ptr, pos);
            let prev_b = fb
                .ins()
                .load(types::I8, MemFlagsData::trusted(), prev_addr, -1);
            let is_lf = fb.ins().icmp_imm_s(IntCC::Equal, prev_b, 0x0A);
            let is_cr = fb.ins().icmp_imm_s(IntCC::Equal, prev_b, 0x0D);
            let ok = fb.ins().bor(is_lf, is_cr);
            fb.ins().brif(ok, next_bb, &[pos.into()], fail_bb, &[]);
        }
        Anchor::EndOfLine => {
            let at_end = fb.ins().icmp(IntCC::Equal, pos, len);
            let check_cur = fb.create_block();
            fb.ins()
                .brif(at_end, next_bb, &[pos.into()], check_cur, &[]);
            fb.switch_to_block(check_cur);
            let cur_addr = fb.ins().iadd(ptr, pos);
            let cur_b = fb
                .ins()
                .load(types::I8, MemFlagsData::trusted(), cur_addr, 0);
            let is_lf = fb.ins().icmp_imm_s(IntCC::Equal, cur_b, 0x0A);
            let is_cr = fb.ins().icmp_imm_s(IntCC::Equal, cur_b, 0x0D);
            let ok = fb.ins().bor(is_lf, is_cr);
            fb.ins().brif(ok, next_bb, &[pos.into()], fail_bb, &[]);
        }
        Anchor::WordBoundary | Anchor::NonWordBoundary => {
            let word_set = crate::unicode::word_set(false).ascii_set();

            let has_prev = fb.ins().icmp_imm_s(IntCC::NotEqual, pos, 0);
            let prev_load_bb = fb.create_block();
            let prev_join_bb = fb.create_block();
            fb.append_block_param(prev_join_bb, types::I8);
            let zero8 = fb.ins().iconst(types::I8, 0);
            fb.ins()
                .brif(has_prev, prev_load_bb, &[], prev_join_bb, &[zero8.into()]);

            fb.switch_to_block(prev_load_bb);
            let prev_addr = fb.ins().iadd(ptr, pos);
            let prev_b = fb
                .ins()
                .load(types::I8, MemFlagsData::trusted(), prev_addr, -1);
            let prev_w = emit_ascii_set_test(fb, prev_b, word_set);
            fb.ins().jump(prev_join_bb, &[prev_w.into()]);

            fb.switch_to_block(prev_join_bb);
            let prev_is_w = fb.block_params(prev_join_bb)[0];

            let has_next = fb.ins().icmp(IntCC::UnsignedLessThan, pos, len);
            let next_load_bb = fb.create_block();
            let next_join_bb = fb.create_block();
            fb.append_block_param(next_join_bb, types::I8);
            fb.ins()
                .brif(has_next, next_load_bb, &[], next_join_bb, &[zero8.into()]);

            fb.switch_to_block(next_load_bb);
            let next_addr = fb.ins().iadd(ptr, pos);
            let next_b = fb
                .ins()
                .load(types::I8, MemFlagsData::trusted(), next_addr, 0);
            let next_w = emit_ascii_set_test(fb, next_b, word_set);
            fb.ins().jump(next_join_bb, &[next_w.into()]);

            fb.switch_to_block(next_join_bb);
            let next_is_w = fb.block_params(next_join_bb)[0];
            let cc = if matches!(anchor, Anchor::WordBoundary) {
                IntCC::NotEqual
            } else {
                IntCC::Equal
            };
            let ok = fb.ins().icmp(cc, prev_is_w, next_is_w);
            fb.ins().brif(ok, next_bb, &[pos.into()], fail_bb, &[]);
        }
    }
}

fn cached_isa() -> Option<&'static Arc<dyn TargetIsa>> {
    static ISA: OnceLock<Option<Arc<dyn TargetIsa>>> = OnceLock::new();
    ISA.get_or_init(|| {
        let mut flag_builder = settings::builder();
        flag_builder.set("opt_level", "none").ok()?;
        flag_builder.set("is_pic", "false").ok()?;
        flag_builder.set("use_colocated_libcalls", "false").ok()?;
        cranelift_native::builder()
            .ok()?
            .finish(settings::Flags::new(flag_builder))
            .ok()
    })
    .as_ref()
}
