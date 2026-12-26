//! Frames of native code: their names, places and roots; catching and
//! throwing.

use tsl_bytecode::Program;
use tsl_runtime::native::{pending, NativeCode, VmCtx};

use super::{env, safepoint};
use crate::{
    enter::{outer_names, Unwind},
    errors::{fill_stack, has_stack, make_error},
};

/// Formatted frames (`func (file:line)`) from the innermost native frame on
/// the frame stack down to the bottom of the call stack. When `top_loc != 0`,
/// it overrides the source location of the innermost walked native frame (used
/// by `tsl_catch` landing pads).
///
/// # Safety
///
/// As for [`env`].
unsafe fn chain_names(ctx: *mut VmCtx, top_loc: u32, out: &mut Vec<String>) {
    unsafe {
        let fbase = push_native_frames_with_loc(ctx, top_loc);
        let e = env(ctx);
        let prog: &Program = &e.vm.prog;
        outer_names(prog, ctx, Some((*ctx).fstack_top), Some(&e.seg), out);
        (*ctx).fstack_top = fbase;
    }
}

/// Pushes the `(func, loc)` entries of the innermost native frames onto the
/// frame stack, outermost first: the frames of the native segment suspended in
/// the current helper call and of the native segments directly below it
/// (down to the interpreter or the host). Returns the old frame stack top,
/// to be restored afterwards.
///
/// # Safety
///
/// As for [`env`].
pub(crate) unsafe fn push_native_frames(ctx: *mut VmCtx) -> u32 {
    unsafe { push_native_frames_with_loc(ctx, 0) }
}

unsafe fn push_native_frames_with_loc(ctx: *mut VmCtx, top_loc: u32) -> u32 {
    unsafe {
        let c = &mut *ctx;
        let top = c.fstack_top;
        if let Some(native) = env(ctx).vm.native.as_ref() {
            let c = &*ctx;
            let mut frames = Vec::new();
            let mut exit = c.exit_fp;
            let mut k = c.segs_top as usize;
            let mut is_top = true;
            loop {
                native.walk_frames(exit, |frame| {
                    let loc = if is_top && top_loc != 0 {
                        top_loc
                    } else {
                        native.loc_at(&frame)
                    };
                    is_top = false;
                    frames.push(tsl_runtime::native::pack_frame(frame.func, loc));
                });
                if k == 0 {
                    break;
                }
                k -= 1;
                exit = *c.segs.add(k);
                if exit == 0 {
                    break;
                }
            }
            let c = &mut *ctx;
            for entry in frames.into_iter().rev() {
                if c.fstack_top < c.fstack_cap {
                    *c.fstack.add(c.fstack_top as usize) = entry;
                    c.fstack_top += 1;
                }
            }
        }
        top
    }
}

/// The references held by suspended native frames: those of the native
/// segment suspended in the current helper call and of every native
/// segment on the segment stack.
///
/// # Safety
///
/// `ctx` must be the machine's context, with the native frames suspended
/// in calls (the runtime is running).
pub(crate) unsafe fn native_roots(ctx: *const VmCtx, native: Option<&NativeCode>) -> Vec<u64> {
    let mut roots = Vec::new();
    let Some(native) = native else { return roots };
    // SAFETY: guaranteed by the caller.
    unsafe {
        let c = &*ctx;
        let segs = std::slice::from_raw_parts(c.segs, c.segs_top as usize);
        for &exit in std::iter::once(&c.exit_fp).chain(segs) {
            native.walk_frames(exit, |frame| {
                native.frame_roots(&frame, |r| roots.push(r));
            });
        }
    }
    roots
}

pub(super) unsafe extern "C" fn catch(ctx: *mut VmCtx, loc: u32) -> u64 {
    unsafe {
        let e = env(ctx);
        let err = match e.take_pending(&mut *ctx).expect("a pending error") {
            Unwind::Thrown(exc) => {
                (*ctx).trace_len = 0;
                return exc;
            }
            Unwind::Error(err) => err,
        };
        let prog = &e.vm.prog;
        let info = prog.errors.as_ref().expect("error classes");
        let obj = make_error(e.heap, prog, &e.vm.class_types, info, &err);
        // The frames that returned because of the error, then the rest of
        // the call stack.
        let trace = std::slice::from_raw_parts((*ctx).trace, (*ctx).trace_len as usize);
        let mut names: Vec<String> = trace
            .iter()
            .flat_map(|&entry| {
                let (f, packed_loc) = tsl_runtime::native::unpack_frame(entry);
                prog.frames(f, tsl_bytecode::SourceLoc::unpack(packed_loc))
            })
            .collect();
        chain_names(ctx, loc, &mut names);
        fill_stack(env(ctx).heap, info, obj, &names);
        (*ctx).trace_len = 0;
        safepoint(ctx, obj)
    }
}

pub(super) unsafe extern "C" fn throw(ctx: *mut VmCtx, obj: u64) {
    unsafe {
        let prog = &env(ctx).vm.prog;
        let info = prog.errors.as_ref().expect("error classes");
        if !has_stack(info, obj) {
            let mut names = Vec::new();
            chain_names(ctx, 0, &mut names);
            fill_stack(env(ctx).heap, info, obj, &names);
            safepoint(ctx, obj);
        }
        env(ctx).thrown = obj;
        let c = &mut *ctx;
        c.trace_len = 0;
        c.pending = pending::THROWN;
    }
}
