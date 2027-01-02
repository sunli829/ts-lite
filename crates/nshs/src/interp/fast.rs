//! The common instructions of the interpreter, each a function of its own.
//!
//! In one large loop ([`super::run`]) the registers of the machine do not
//! suffice for what all instructions together need: where the bytecode is and
//! where its registers are is read from the stack again for every instruction.
//! And there is one jump to the code of the next, which the processor cannot
//! foresee before a program has run for a while. Most of a program runs when it
//! starts, and few times.
//!
//! So the common instructions are functions with the state in their parameters,
//! which stay in the machine's registers, and each ends with a call of the
//! next one's: a tail call, which optimized builds compile to a jump
//! (`build.rs` sets `tail_calls` for these; else a loop calls them). What they
//! do not do is left to the loop of [`super::run`]: other instructions, and
//! these when they fail, compile code or collect garbage. They have done
//! nothing then.

use crate::{
    bytecode::{class_target, ConvOp, ExtOp, Function, MathOp, Op, PrimKind, Program, Reg, NO_REG},
    interp::{
        arrays::array_store_check,
        dynamic::{array_length, checked_cast, dyn_get_field},
        enter::{Loaded, MAX_CALL_DEPTH},
        fields::{field, iface_read, iface_write, set_field},
        machine::alloc_new,
        run::{clear_ptr_regs, init_from_image, Frame},
        value::{class_number, convert, instance_of, prim_type_test, type_test, value_eq},
    },
    runtime::{
        array_get, array_get_u32_unchecked, array_get_u64_unchecked, array_get_u8_unchecked,
        array_get_unchecked, array_len, array_set, array_set_u32_unchecked,
        array_set_u64_unchecked, array_set_u8_unchecked, aux_of, bytes, is_nullish,
        native::NativeCode, num, read_ref_field, same_str, str_len, type_id_of, write_ref_field,
        ElemLayout, GcTypeId, Heap, Intrinsic, Raw,
    },
};

/// What the instructions work with besides the parameters of [`Handler`].
pub(crate) struct Fast<'a> {
    pub prog: &'a Program,
    pub native: Option<&'a NativeCode>,
    pub strings: *const Raw,
    pub first_class: u32,
    pub closure_types: *const u32,
    pub closure_range: (u32, u32),
    /// What is left of the slice of fuel, which jumps back and calls use
    /// (null: they are not limited).
    pub fuel: *mut i64,
    /// Each allocation collects garbage.
    pub gc_stress: bool,
    pub heap: *mut Heap,
    pub globals: *mut Raw,
    pub regs: *mut Vec<Raw>,
    pub frames: *mut Vec<Frame>,
    /// The current function: its number, itself, and where its registers are.
    pub cur: u32,
    pub func: &'a Function,
    pub base: usize,
    /// The jumps back until the loop is to look whether to go on in native
    /// code.
    pub rounds: u32,
    /// Whether the last instruction was left to the loop.
    #[cfg(not(tail_calls))]
    left: bool,
}

/// Does the instruction at `pc` and, by tail calls, those after it. Returns
/// where the one is that is left to the loop.
type Handler = unsafe fn(*const Op, *mut Raw, *mut Fast<'_>, &'static Table) -> *const Op;

/// The handlers by the number of the instructions' kind.
struct Table([Handler; 256]);

impl<'a> Fast<'a> {
    pub fn new(vm: &'a Loaded, cur: u32) -> Self {
        let prog: &Program = &vm.prog;
        Self {
            prog,
            native: vm.native.as_ref(),
            strings: vm.strings.as_ptr(),
            first_class: vm.first_class,
            closure_types: vm.closure_types.as_ptr(),
            closure_range: vm.closure_range,
            fuel: std::ptr::null_mut(),
            gc_stress: vm.gc_stress,
            heap: std::ptr::null_mut(),
            globals: std::ptr::null_mut(),
            regs: std::ptr::null_mut(),
            frames: std::ptr::null_mut(),
            cur,
            func: &prog.funcs[cur as usize],
            base: 0,
            rounds: 0,
            #[cfg(not(tail_calls))]
            left: false,
        }
    }

    /// Runs the current function from `pc` on, and what it calls, up to an
    /// instruction to be left to the loop. Returns where that is, in what is
    /// the current function then.
    ///
    /// # Safety
    ///
    /// What the pointers point to is as in [`super::run`], and nothing else
    /// uses it meanwhile; `regs` has the registers of the current function.
    #[inline(always)]
    pub unsafe fn go(&mut self, pc: usize) -> usize {
        // SAFETY: guaranteed by the caller.
        unsafe {
            let fp = (*self.regs).as_mut_ptr().add(self.base);
            let mut s = At {
                pc: self.func.code.as_ptr().add(pc),
                fp,
                cx: (self as *mut Self).cast(),
                table: &TABLE,
            };
            #[cfg(tail_calls)]
            {
                s.pc = s.dispatch();
            }
            #[cfg(not(tail_calls))]
            {
                self.left = false;
                while !self.left {
                    s.fp = (*self.regs).as_mut_ptr().add(self.base);
                    s.pc = (TABLE.0[tag(&*s.pc) as usize])(s.pc, s.fp, s.cx, s.table);
                }
            }
            s.pc.offset_from(self.func.code.as_ptr()) as usize
        }
    }
}

/// The number of the kind of `op`.
const fn tag(op: &Op) -> u8 {
    // SAFETY: `Op` is `repr(u8)`.
    unsafe { *(op as *const Op as *const u8) }
}

/// The parameters of a [`Handler`].
///
/// The methods are as safe as the bytecode is right: registers are below the
/// function's `n_regs`, and hold what the instruction expects.
#[derive(Clone, Copy)]
struct At {
    pc: *const Op,
    fp: *mut Raw,
    cx: *mut Fast<'static>,
    table: &'static Table,
}

impl At {
    #[inline(always)]
    unsafe fn cx<'x>(self) -> &'x mut Fast<'static> {
        unsafe { &mut *self.cx }
    }

    #[inline(always)]
    unsafe fn heap<'x>(self) -> &'x mut Heap {
        unsafe { &mut *(*self.cx).heap }
    }

    #[inline(always)]
    unsafe fn get(self, r: Reg) -> Raw {
        unsafe { *self.fp.add(r as usize) }
    }

    #[inline(always)]
    unsafe fn i32(self, r: Reg) -> i32 {
        unsafe { self.get(r) as u32 as i32 }
    }

    #[inline(always)]
    unsafe fn f64(self, r: Reg) -> f64 {
        unsafe { f64::from_bits(self.get(r)) }
    }

    #[inline(always)]
    unsafe fn set(self, r: Reg, v: Raw) {
        unsafe { *self.fp.add(r as usize) = v }
    }

    #[inline(always)]
    unsafe fn set_i32(self, r: Reg, v: i32) {
        unsafe { self.set(r, v as u32 as Raw) }
    }

    #[inline(always)]
    unsafe fn set_f64(self, r: Reg, v: f64) {
        unsafe { self.set(r, v.to_bits()) }
    }

    /// Goes on with the instruction at `pc`.
    #[inline(always)]
    unsafe fn dispatch(self) -> *const Op {
        #[cfg(tail_calls)]
        unsafe {
            let next = *self.table.0.get_unchecked(tag(&*self.pc) as usize);
            next(self.pc, self.fp, self.cx, self.table)
        }
        #[cfg(not(tail_calls))]
        self.pc
    }

    /// Goes on with the next instruction.
    #[inline(always)]
    unsafe fn next(mut self) -> *const Op {
        unsafe {
            self.pc = self.pc.add(1);
            self.dispatch()
        }
    }

    /// Leaves this instruction to the loop.
    #[inline(always)]
    unsafe fn leave(self) -> *const Op {
        #[cfg(not(tail_calls))]
        unsafe {
            (*self.cx).left = true;
        }
        self.pc
    }

    /// Uses a unit of fuel, if limited. When the slice is used up, the loop is
    /// to do it.
    #[inline(always)]
    unsafe fn burns(self) -> bool {
        unsafe {
            let fuel = (*self.cx).fuel;
            if !fuel.is_null() {
                if *fuel <= 0 {
                    return false;
                }
                *fuel -= 1;
            }
            true
        }
    }

    /// Goes on at `to`.
    #[inline(always)]
    unsafe fn jump(mut self, to: *const Op) -> *const Op {
        unsafe {
            if to <= self.pc {
                let cx = self.cx();
                if cx.rounds <= 1 || !self.burns() {
                    return self.leave();
                }
                cx.rounds -= 1;
            }
            self.pc = to;
            self.dispatch()
        }
    }

    #[inline(always)]
    unsafe fn jump_to(self, t: u32) -> *const Op {
        unsafe { self.jump((*self.cx).func.code.as_ptr().add(t as usize)) }
    }

    #[inline(always)]
    unsafe fn jump_by(self, rel: i16) -> *const Op {
        unsafe { self.jump(self.pc.offset(1 + rel as isize)) }
    }

    /// Whether what allocates must be left to the loop: it is time to collect.
    #[inline(always)]
    unsafe fn collects(self) -> bool {
        unsafe { (*self.cx).gc_stress || self.heap().should_collect() }
    }

    /// Calls function `id` with the registers at `args`.
    #[inline(always)]
    unsafe fn call(mut self, d: Reg, id: u32, args: usize) -> *const Op {
        unsafe {
            let cx = self.cx();
            if cx.native.is_some_and(|n| !n.interprets(id)) {
                return self.leave();
            }
            let callee = cx.prog.funcs.get_unchecked(id as usize);
            let (regs, frames) = (&mut *cx.regs, &mut *cx.frames);
            let base = cx.base + cx.func.n_regs as usize;
            if regs.len() < base + callee.n_regs as usize
                || frames.len() == frames.capacity()
                || frames.len() >= MAX_CALL_DEPTH
                || !self.burns()
            {
                return self.leave();
            }
            if let Some(native) = cx.native {
                native.count_call(id);
            }
            let to = self.fp.add(cx.func.n_regs as usize);
            let pool = cx.func.arg_pool.as_ptr().add(args);
            for i in 0..callee.n_params as usize {
                *to.add(i) = self.get(*pool.add(i));
            }
            frames.push(Frame {
                func: cx.cur,
                pc: self.pc.offset_from(cx.func.code.as_ptr()) as usize + 1,
                base: cx.base,
                ret_dst: d,
            });
            (cx.cur, cx.func, cx.base) = (id, callee, base);
            if !callee.ptr_regs.is_empty() {
                clear_ptr_regs(callee, regs, base);
            }
            self.pc = callee.code.as_ptr();
            self.fp = to;
            self.dispatch()
        }
    }

    /// Returns `v` to the calling function, if that is of this run.
    #[inline(always)]
    unsafe fn ret(mut self, v: Option<Raw>) -> *const Op {
        unsafe {
            let cx = self.cx();
            let Some(f) = (*cx.frames).pop() else {
                return self.leave();
            };
            let func = cx.prog.funcs.get_unchecked(f.func as usize);
            self.fp = self.fp.sub(cx.base - f.base);
            (cx.cur, cx.func, cx.base) = (f.func, func, f.base);
            if let Some(v) = v.filter(|_| f.ret_dst != NO_REG) {
                self.set(f.ret_dst, v);
            }
            self.pc = func.code.as_ptr().add(f.pc);
            self.dispatch()
        }
    }
}

/// Some value of the types of what instructions have, to ask for the
/// number of their kind.
trait Any {
    const ANY: Self;
}

macro_rules! any {
    ($($t:ty: $v:expr),*) => {
        $(impl Any for $t {
            const ANY: Self = $v;
        })*
    };
}

any!(u8: 0, u16: 0, u32: 0, i16: 0, i32: 0, bool: false,
    ConvOp: ConvOp::I32ToF64, MathOp: MathOp::Floor, PrimKind: PrimKind::F64);

/// The handler of instructions not listed below.
unsafe fn other(
    pc: *const Op,
    fp: *mut Raw,
    cx: *mut Fast<'_>,
    table: &'static Table,
) -> *const Op {
    let s = At {
        pc,
        fp,
        cx: cx.cast(),
        table,
    };
    // SAFETY: nothing is done.
    unsafe { s.leave() }
}

/// The handlers: of each instruction, what it does before going on with the
/// next (`$s`: the parameters).
macro_rules! handlers {
    ($s:ident; $($op:ident { $($field:ident),* } => $body:expr;)*) => {
        $(
            // SAFETY: as for `At`.
            #[allow(non_snake_case)]
            unsafe fn $op(
                pc: *const Op,
                fp: *mut Raw,
                cx: *mut Fast<'_>,
                table: &'static Table,
            ) -> *const Op {
                let $s = At { pc, fp, cx: cx.cast(), table };
                unsafe {
                    let Op::$op { $($field),* } = *pc else {
                        std::hint::unreachable_unchecked()
                    };
                    $body;
                    #[allow(unreachable_code)]
                    $s.next()
                }
            }
        )*

        static TABLE: Table = {
            let mut table: [Handler; 256] = [other; 256];
            $(table[tag(&Op::$op { $($field: Any::ANY),* }) as usize] = $op;)*
            Table(table)
        };
    };
}

/// The object in a register, not `undefined` or `null`: that fails in the loop.
macro_rules! object {
    ($s:ident, $r:expr) => {{
        let v = $s.get($r);
        if is_nullish(v) {
            return $s.leave();
        }
        v
    }};
}

macro_rules! branch {
    ($s:ident, $rel:expr, $cond:expr) => {
        if $cond {
            return $s.jump_by($rel);
        }
    };
}

handlers! { at;
    ConstI32 { d, v } => at.set_i32(d, v);
    ConstK { d, k } => at.set(d, *at.cx().prog.consts.get_unchecked(k as usize));
    ConstStr { d, s } => at.set(d, *at.cx().strings.add(s as usize));
    Mov { d, s } => at.set(d, at.get(s));

    AddI32 { d, a, b } => at.set_i32(d, at.i32(a).wrapping_add(at.i32(b)));
    AddI32Imm { d, a, imm } => at.set_i32(d, at.i32(a).wrapping_add(imm as i32));
    SubI32 { d, a, b } => at.set_i32(d, at.i32(a).wrapping_sub(at.i32(b)));
    MulI32 { d, a, b } => at.set_i32(d, at.i32(a).wrapping_mul(at.i32(b)));
    ShlI32 { d, a, b } => at.set_i32(d, at.i32(a).wrapping_shl(at.i32(b) as u32));
    ShrI32 { d, a, b } => at.set_i32(d, at.i32(a).wrapping_shr(at.i32(b) as u32));
    UShrI32 { d, a, b } => {
        at.set_i32(d, (at.i32(a) as u32).wrapping_shr(at.i32(b) as u32) as i32)
    };
    AndI32 { d, a, b } => at.set_i32(d, at.i32(a) & at.i32(b));
    OrI32 { d, a, b } => at.set_i32(d, at.i32(a) | at.i32(b));
    XorI32 { d, a, b } => at.set_i32(d, at.i32(a) ^ at.i32(b));

    AddF64 { d, a, b } => at.set_f64(d, at.f64(a) + at.f64(b));
    SubF64 { d, a, b } => at.set_f64(d, at.f64(a) - at.f64(b));
    MulF64 { d, a, b } => at.set_f64(d, at.f64(a) * at.f64(b));
    DivF64 { d, a, b } => at.set_f64(d, at.f64(a) / at.f64(b));
    RemF64 { d, a, b } => at.set_f64(d, num::rem(at.f64(a), at.f64(b)));
    PowF64 { d, a, b } => at.set_f64(d, num::js_pow(at.f64(a), at.f64(b)));
    NegF64 { d, s } => at.set_f64(d, -at.f64(s));
    Math { d, op, a, b } => at.set_f64(d, crate::mir::eval_math(op, at.f64(a), at.f64(b)));

    NotBool { d, s } => at.set(d, (at.get(s) & 1 == 0) as Raw);
    EqI32 { d, a, b } => at.set(d, (at.i32(a) == at.i32(b)) as Raw);
    NeI32 { d, a, b } => at.set(d, (at.i32(a) != at.i32(b)) as Raw);
    LtI32 { d, a, b } => at.set(d, (at.i32(a) < at.i32(b)) as Raw);
    LeI32 { d, a, b } => at.set(d, (at.i32(a) <= at.i32(b)) as Raw);
    EqI64 { d, a, b } => at.set(d, (at.get(a) == at.get(b)) as Raw);
    NeI64 { d, a, b } => at.set(d, (at.get(a) != at.get(b)) as Raw);
    EqF64 { d, a, b } => at.set(d, num::f64_eq(at.f64(a), at.f64(b)) as Raw);
    NeF64 { d, a, b } => at.set(d, !num::f64_eq(at.f64(a), at.f64(b)) as Raw);
    LtF64 { d, a, b } => at.set(d, (at.f64(a) < at.f64(b)) as Raw);
    LeF64 { d, a, b } => at.set(d, (at.f64(a) <= at.f64(b)) as Raw);
    EqStr { d, a, b } => {
        let (a, b) = (at.get(a), at.get(b));
        at.set(d, same_str(a, b) as Raw)
    };
    NeStr { d, a, b } => at.set(d, !same_str(at.get(a), at.get(b)) as Raw);
    ValueEq { d, a, b, equal } => {
        at.set(d, (value_eq(at.heap(), at.get(a), at.get(b)) == equal) as Raw)
    };
    NullTest { d, s, test } => {
        let v = at.get(s);
        at.set(d, is_missing(v, test) as Raw)
    };
    CheckNonNull { s, what, aux } => {
        let _ = (what, aux);
        object!(at, s)
    };

    Conv { op, d, s } => {
        if matches!(
            op,
            ConvOp::BoolToStr
                | ConvOp::I32ToStr
                | ConvOp::I64ToStr
                | ConvOp::F32ToStr
                | ConvOp::F64ToStr
                | ConvOp::UnionToStr
        ) {
            return at.leave();
        }
        at.set(d, convert(op, at.get(s), at.heap()))
    };
    ToIndex { d, s } => at.set_i32(d, num::f64_to_index(at.f64(s)));
    StrLen { d, s } => at.set_i32(d, str_len(at.get(s)) as i32);

    ArrLen { d, a } => at.set_i32(d, array_len(object!(at, a)) as i32);
    ArrGet { d, a, i } => match array_get(object!(at, a), at.i32(i) as i64) {
        Some(v) => at.set(d, v),
        None => return at.leave(),
    };
    ArrGetU8Fast { d, a, i } => {
        at.set(d, array_get_u8_unchecked(object!(at, a), at.i32(i) as u32))
    };
    ArrGetI32Fast { d, a, i } => {
        at.set(d, array_get_u32_unchecked(object!(at, a), at.i32(i) as u32))
    };
    ArrGetF64Fast { d, a, i } => {
        at.set(d, array_get_u64_unchecked(object!(at, a), at.i32(i) as u32))
    };
    ArrGetRefFast { d, a, i } => {
        at.set(d, array_get_unchecked(object!(at, a), at.i32(i) as u32))
    };
    ArrSet { a, i, v } => {
        let array = object!(at, a);
        if !at.heap().array_set_shaded(array, at.i32(i) as i64, at.get(v)) {
            return at.leave();
        }
    };
    ArrSetU8Fast { a, i, v } => {
        array_set_u8_unchecked(object!(at, a), at.i32(i) as u32, at.get(v))
    };
    ArrSetI32Fast { a, i, v } => {
        array_set_u32_unchecked(object!(at, a), at.i32(i) as u32, at.get(v))
    };
    ArrSetF64Fast { a, i, v } => {
        array_set_u64_unchecked(object!(at, a), at.i32(i) as u32, at.get(v))
    };
    ArrSetRefFast { a, i, v } => {
        let array = object!(at, a);
        at.heap().array_set_unchecked_shaded(array, at.i32(i) as u32, at.get(v))
    };

    ArrPush { d, a, v } => {
        if at.collects() {
            return at.leave();
        }
        let len = push(at.heap(), at.get(a), at.get(v));
        if len < 0 {
            return at.leave();
        }
        if d != NO_REG {
            at.set(d, len as Raw);
        }
    };

    GlobalGet { d, g } => at.set(d, *at.cx().globals.add(g as usize));
    GlobalSet { g, s } => *at.cx().globals.add(g as usize) = at.get(s);

    FGet8 { d, o, off } => at.set(d, field::<u8>(object!(at, o), off) as Raw);
    FGet32 { d, o, off } => at.set(d, field::<u32>(object!(at, o), off) as Raw);
    FGet64 { d, o, off } => at.set(d, field::<u64>(object!(at, o), off));
    FGetRef { d, o, off } => at.set(d, read_ref_field(object!(at, o), off));
    FSet8 { o, off, v } => set_field::<u8>(object!(at, o), off, at.get(v) as u8);
    FSet32 { o, off, v } => set_field::<u32>(object!(at, o), off, at.get(v) as u32);
    FSet64 { o, off, v } => set_field::<u64>(object!(at, o), off, at.get(v));
    FSetRef { o, off, v } => {
        let (object, v) = (object!(at, o), at.get(v));
        at.heap().write_barrier(object, v);
        write_ref_field(object, off, v)
    };
    BoxGet { d, b } => at.set(d, field::<u64>(at.get(b), 8));
    BoxSet { b, v } => set_field::<u64>(at.get(b), 8, at.get(v));
    BoxSetRef { b, v } => {
        let (object, v) = (at.get(b), at.get(v));
        at.heap().write_barrier(object, v);
        set_field::<u64>(object, 8, v)
    };
    CapGet { d, env, idx } => at.set(d, field::<u64>(at.get(env), 8 + 8 * idx));
    CapSet { env, idx, v } => set_field::<u64>(at.get(env), 8 + 8 * idx, at.get(v));
    CapSetRef { env, idx, v } => {
        let (object, v) = (at.get(env), at.get(v));
        at.heap().write_barrier(object, v);
        set_field::<u64>(object, 8 + 8 * idx, v)
    };
    UnboxPrim { d, s, kind } => {
        at.set(d, crate::runtime::unbox_prim(kind.tag(), at.get(s)))
    };

    New { d, class } => {
        if at.collects() {
            return at.leave();
        }
        let cx = at.cx();
        at.set(d, alloc_new(at.heap(), cx.prog, cx.first_class, class))
    };
    SetOwn { o, own } => at.heap().set_own_list_number(at.get(o), own);
    Init { o, k } => {
        let image = at.cx().prog.consts.as_ptr().add(k as usize);
        init_from_image(at.get(o) as *mut u8, image)
    };
    BoxNew { d, is_ref } => {
        if at.collects() {
            return at.leave();
        }
        at.set(d, at.heap().alloc_box(is_ref))
    };
    BoxPrim { d, s, kind } => {
        if at.collects() {
            return at.leave();
        }
        at.set(d, at.heap().alloc_prim(kind.tag(), at.get(s)))
    };

    Ext { idx } => {
        if !extended(at.pc, at.fp, at.cx, idx) {
            return at.leave();
        }
    };

    Call { d, func, args } => return at.call(d, func as u32, args as usize);
    CallClo { d, args } => {
        let closure = at.get(*at.cx().func.arg_pool.get_unchecked(args as usize));
        return at.call(d, aux_of(closure), args as usize);
    };
    CallVirt { d, slot, args } => {
        let cx = at.cx();
        let receiver = at.get(*cx.func.arg_pool.get_unchecked(args as usize));
        let class = type_id_of(receiver) - cx.first_class;
        let callee = cx.prog.dispatch.vtable_unchecked(class, slot.into());
        return at.call(d, callee, args as usize);
    };
    Ret { s } => return at.ret(Some(at.get(s)));
    RetVoid {} => return at.ret(None);

    Jmp { t } => return at.jump_to(t);
    JmpIf { c, t } => {
        if at.get(c) & 1 != 0 {
            return at.jump_to(t);
        }
    };
    JmpIfNot { c, t } => {
        if at.get(c) & 1 == 0 {
            return at.jump_to(t);
        }
    };
    JmpNull { test, s, t } => {
        let v = at.get(s);
        let jumps = if test < 3 { is_missing(v, test) } else { !is_missing(v, test - 3) };
        if jumps {
            return at.jump_to(t);
        }
    };
    JmpClass { s, args } => {
        let cx = at.cx();
        let table = &cx.func.arg_pool[args as usize..];
        let class = class_number(at.get(s), cx.first_class);
        return at.jump_to(class_target(table, class));
    };
    JmpLtI32 { a, b, rel } => branch!(at, rel, at.i32(a) < at.i32(b));
    JmpLeI32 { a, b, rel } => branch!(at, rel, at.i32(a) <= at.i32(b));
    JmpGeI32 { a, b, rel } => branch!(at, rel, at.i32(a) >= at.i32(b));
    JmpGtI32 { a, b, rel } => branch!(at, rel, at.i32(a) > at.i32(b));
    JmpEqI32 { a, b, rel } => branch!(at, rel, at.i32(a) == at.i32(b));
    JmpNeI32 { a, b, rel } => branch!(at, rel, at.i32(a) != at.i32(b));
    JmpEqStr { a, b, rel } => branch!(at, rel, same_str(at.get(a), at.get(b)));
    JmpNeStr { a, b, rel } => branch!(at, rel, !same_str(at.get(a), at.get(b)));
    JmpLtF64 { a, b, rel } => branch!(at, rel, at.f64(a) < at.f64(b));
    JmpNotLtF64 { a, b, rel } => {
        let less = at.f64(a) < at.f64(b);
        branch!(at, rel, !less)
    };
    JmpLeF64 { a, b, rel } => branch!(at, rel, at.f64(a) <= at.f64(b));
    JmpNotLeF64 { a, b, rel } => {
        let less = at.f64(a) <= at.f64(b);
        branch!(at, rel, !less)
    };
    JmpLtI32Imm { a, imm, rel } => branch!(at, rel, at.i32(a) < imm as i32);
    JmpLeI32Imm { a, imm, rel } => branch!(at, rel, at.i32(a) <= imm as i32);
    JmpGeI32Imm { a, imm, rel } => branch!(at, rel, at.i32(a) >= imm as i32);
    JmpGtI32Imm { a, imm, rel } => branch!(at, rel, at.i32(a) > imm as i32);
    IncLtJmpI32 { i, lim, rel } => return at.count(i, |n| n < at.i32(lim), rel);
    IncLeJmpI32 { i, lim, rel } => return at.count(i, |n| n <= at.i32(lim), rel);
    IncLtJmpI32Imm { i, imm, rel } => return at.count(i, |n| n < imm as i32, rel);
    IncLeJmpI32Imm { i, imm, rel } => return at.count(i, |n| n <= imm as i32, rel);
}

/// Appends to an array, which has the length returned then (-1: it fails).
#[inline(never)]
unsafe fn push(heap: &mut Heap, array: Raw, v: Raw) -> i64 {
    unsafe { heap.array_push(array, v) }.map_or(-1, |len| len as i64)
}

/// Does extended instruction `idx`, unless it is to be left to the loop. (A
/// function of its own that is not given [`At`]: tail calls are not compiled
/// to jumps where something points to the caller's stack.)
#[inline(never)]
unsafe fn extended(pc: *const Op, fp: *mut Raw, cx: *mut Fast<'static>, idx: u32) -> bool {
    let table = &TABLE;
    let at = At { pc, fp, cx, table };
    // SAFETY: as for `At`.
    unsafe {
        // (What only some need is read there: many are left to the loop.)
        let cx = at.cx();
        let args = |args: u32, n: u16| {
            let pool = cx.func.arg_pool.as_ptr().add(args as usize);
            (0..n as usize).map(move |i| at.get(*pool.add(i)))
        };
        match *cx.func.ext.get_unchecked(idx as usize) {
            ExtOp::NewClo {
                d,
                func,
                args: list,
                n,
            } => {
                if at.collects() {
                    return false;
                }
                let ty = GcTypeId(*cx.closure_types.add(func as usize));
                let closure = at.heap().alloc_object_aux(ty, 8 + 8 * n as u32, func);
                for (i, v) in args(list, n).enumerate() {
                    set_field::<u64>(closure, 8 + 8 * i as u16, v);
                }
                at.set(d, closure);
            }
            ExtOp::ArrNew {
                d,
                size,
                is_ref,
                prim,
                args: list,
                n,
                ty,
            } => {
                if at.collects() {
                    return false;
                }
                let array = at
                    .heap()
                    .alloc_array(ElemLayout { size, is_ref, prim }, n as u32);
                crate::runtime::set_array_type(array, at.heap().array_type_id(ty));
                for (i, v) in args(list, n).enumerate() {
                    // (The array is new to the collector.)
                    array_set(array, i as i64, v);
                }
                at.set(d, array);
            }
            ExtOp::ArrTag { a, ty } => {
                crate::runtime::set_array_type(at.get(a), at.heap().array_type_id(ty));
            }
            ExtOp::ArrStoreCheck { d, a, i, v, ty } => {
                let (array, i, v) = (at.get(a), at.i32(i) as i64, at.get(v));
                match array_store_check(at.heap(), cx.prog, cx.first_class, array, i, v, Some(ty)) {
                    Ok(v) => at.set(d, v),
                    Err(_) => return false,
                }
            }
            ExtOp::TypeTest { d, s, test, prim } => {
                let v = at.get(s);
                let is = match prim {
                    Some(kind) => prim_type_test(kind, v, test),
                    None => type_test(
                        cx.prog,
                        at.heap(),
                        cx.first_class,
                        cx.closure_range,
                        v,
                        test,
                    ),
                };
                at.set(d, is as Raw);
            }
            ExtOp::InstOf { d, o, class } => {
                let n = cx.prog.classes.len() as u32;
                let is = instance_of(cx.prog, at.get(o), cx.first_class, n, class);
                at.set(d, is as Raw);
            }
            ExtOp::CheckedCast { d, s, t } => {
                if at.collects() {
                    return false;
                }
                let to = &cx.prog.casts[t as usize];
                match checked_cast(at.heap(), cx.prog, cx.first_class, at.get(s), to) {
                    Ok(v) => at.set(d, v),
                    Err(_) => return false,
                }
            }
            // (What gives no value here runs code of the program or is an
            // error, mostly.)
            ExtOp::DynGet { d, o, name, ic } => {
                if at.collects() {
                    return false;
                }
                let (o, name) = (at.get(o), &cx.prog.strings[name as usize]);
                let value = dyn_get_field(at.heap(), cx.prog, cx.first_class, o, name, ic);
                match value.or_else(|| array_length(at.heap(), o, name)) {
                    Some(v) => at.set(d, v),
                    None => return false,
                }
            }
            ExtOp::IGet {
                d,
                o,
                iface,
                member,
            } => match iface_read(cx.prog, at.heap(), cx.first_class, at.get(o), iface, member) {
                Some(v) => at.set(d, v),
                None => return false,
            },
            ExtOp::ISet {
                o,
                iface,
                member,
                v,
            } => {
                let (o, v) = (at.get(o), at.get(v));
                return iface_write(cx.prog, at.heap(), cx.first_class, o, iface, member, v);
            }
            ExtOp::BytesRange { .. } => return byte_range(at.pc, at.fp, at.cx, idx),
            ExtOp::ArrayFind { .. } => return array_find(at.pc, at.fp, at.cx, idx),
            _ => return false,
        }
    }
    true
}

/// [`extended`] for an intrinsic on a range of bytes. (Done there, it would
/// make the others take longer: they would save more registers.)
#[inline(never)]
unsafe fn byte_range(pc: *const Op, fp: *mut Raw, cx: *mut Fast<'static>, idx: u32) -> bool {
    let table = &TABLE;
    let at = At { pc, fp, cx, table };
    // SAFETY: as for `At`; the checker gives the operands their types.
    unsafe {
        let func = at.cx().func;
        let ExtOp::BytesRange { op, args, .. } = *func.ext.get_unchecked(idx as usize) else {
            return false;
        };
        let pool = func.arg_pool.as_ptr().add(args as usize);
        let (v, int) = (|i| at.get(*pool.add(i)), |i| at.i32(*pool.add(i)));
        let done = match op {
            Intrinsic::BytesCopy => bytes::copy(v(0), v(2), [int(1), int(3), int(4)]),
            Intrinsic::BytesRepeat => bytes::repeat(v(0), [int(1), int(2), int(3)]),
            Intrinsic::BytesGrow if !at.collects() => at.heap().bytes_grow(v(0), int(1)),
            _ => return false,
        };
        done.is_ok()
    }
}

/// [`extended`] for a search in an array (apart from it as `byte_range` is).
#[inline(never)]
unsafe fn array_find(pc: *const Op, fp: *mut Raw, cx: *mut Fast<'static>, idx: u32) -> bool {
    let table = &TABLE;
    let at = At { pc, fp, cx, table };
    // SAFETY: as for `At`; the checker gives the operands their types.
    unsafe {
        let func = at.cx().func;
        let ExtOp::ArrayFind { d, op, args, .. } = *func.ext.get_unchecked(idx as usize) else {
            return false;
        };
        let pool = func.arg_pool.as_ptr().add(args as usize);
        let v = |i| at.get(*pool.add(i));
        let (heap, array, from) = (at.heap(), v(0), f64::from_bits(v(2)));
        let found = match op {
            Intrinsic::ArrayFindNumber => {
                heap.array_find_number(array, f64::from_bits(v(1)), from, v(3) & 1 == 1)
            }
            Intrinsic::ArrayFind => heap.array_find(array, v(1), from),
            _ => heap.array_find_boolean(array, v(1) & 1 == 1, from),
        };
        if d != NO_REG {
            at.set(d, found as u32 as Raw);
        }
    }
    true
}

/// Whether `v` is `undefined` (`test` 0), `null` (1) or either.
#[inline(always)]
fn is_missing(v: Raw, test: u8) -> bool {
    match test {
        0 => v == crate::runtime::UNDEFINED,
        1 => v == crate::runtime::NULL,
        _ => is_nullish(v),
    }
}

impl At {
    /// Adds one to register `i` and jumps back if `more` holds of it.
    #[inline(always)]
    unsafe fn count(self, i: Reg, more: impl Fn(i32) -> bool, rel: i16) -> *const Op {
        unsafe {
            let cx = self.cx();
            let next = self.i32(i).wrapping_add(1);
            if !more(next) {
                self.set_i32(i, next);
                return self.next();
            }
            if cx.rounds <= 1 || !self.burns() {
                return self.leave();
            }
            cx.rounds -= 1;
            self.set_i32(i, next);
            At {
                pc: self.pc.offset(1 + rel as isize),
                ..self
            }
            .dispatch()
        }
    }
}
