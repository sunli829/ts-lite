//! MIR to Cranelift IR.
//!
//! Reference variables (strings, arrays, objects, unions) live in Cranelift
//! variables like all others. Those that are live across some call during
//! which the collector may run (by the MIR's liveness) also have a place in
//! the frame's root slot, written on every assignment; each such call gets
//! a stack map listing the places of the references live across it, and
//! the collector finds them by walking the native frames. The collector
//! does not move objects, so the copies in machine registers stay valid
//! and nothing is reloaded after a call.

use tsl_diagnostics::map::{HashMap, HashSet};

use cranelift_codegen::ir::{
    self,
    condcodes::{FloatCC, IntCC},
    types, AbiParam, BlockArg, InstBuilder, MemFlagsData, Signature, StackSlotData, StackSlotKind,
    Value,
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::JITModule;
use cranelift_module::{FuncId, Module};
use tsl_mir::{
    self as mir, BinOp, CmpOp, Const, ConvOp, ElemKind, Inst, MTy, PrimKind, Terminator, TypeTest,
    UnOp,
};
use tsl_runtime::{
    native::{ctx_offset, pending, type_test as tt, Helper},
    string, NULL, UNDEFINED,
};

use crate::{clif_ty, sig_code, Callable, Helpers};

const NO_ARGS: &[BlockArg] = &[];

/// Byte offset of `aux` (the length of strings and arrays) in an object.
const AUX: i32 = 4;
/// Byte offset of the first byte of a string, of an array's buffer
/// pointer, of the elements in a buffer, and of the value in a box.
const BODY: i32 = 8;
/// Byte offset of an array's capacity (`u32`).
const ARRAY_CAP: i32 = 16;

fn mem() -> MemFlagsData {
    MemFlagsData::trusted()
}

/// GC type ids: `n` of them, `first` after what the context holds at offset
/// `base` (after 0 for `None`).
struct TypeIds {
    base: Option<i32>,
    first: u32,
    n: u32,
}

/// Of loads from memory that never changes, at addresses valid anywhere in
/// a function.
fn fixed() -> MemFlagsData {
    MemFlagsData::trusted()
        .with_readonly(true)
        .with_can_move(true)
}

/// The representation of an object's field of type `t`.
fn field_elem(t: MTy) -> ElemKind {
    match t {
        MTy::Bool => ElemKind::Bool,
        MTy::I32 => ElemKind::I32,
        MTy::I64 => ElemKind::I64,
        MTy::F32 => ElemKind::F32,
        MTy::F64 => ElemKind::F64,
        MTy::Str | MTy::Ref => ElemKind::NullableRef,
    }
}

/// `place + by`, without an addition of nothing.
fn place_at(c: &mut Ctx<'_, '_>, place: Value, by: u32) -> Value {
    match by {
        0 => place,
        _ => c.b.ins().iadd_imm_s(place, by as i64),
    }
}

/// Converts a raw 64-bit value to a typed value.
fn from_raw(b: &mut FunctionBuilder<'_>, t: MTy, raw: Value) -> Value {
    match t {
        MTy::I64 | MTy::Str | MTy::Ref => raw,
        MTy::I32 => b.ins().ireduce(types::I32, raw),
        MTy::Bool => b.ins().ireduce(types::I8, raw),
        MTy::F64 => b.ins().bitcast(types::F64, MemFlagsData::new(), raw),
        MTy::F32 => {
            let bits = b.ins().ireduce(types::I32, raw);
            b.ins().bitcast(types::F32, MemFlagsData::new(), bits)
        }
    }
}

/// Converts a typed value to its raw 64-bit form (as the interpreter
/// stores it: integers zero-extended, floats as bits).
fn to_raw(b: &mut FunctionBuilder<'_>, t: MTy, v: Value) -> Value {
    match t {
        MTy::I64 | MTy::Str | MTy::Ref => v,
        MTy::I32 | MTy::Bool => b.ins().uextend(types::I64, v),
        MTy::F64 => b.ins().bitcast(types::I64, MemFlagsData::new(), v),
        MTy::F32 => {
            let bits = b.ins().bitcast(types::I32, MemFlagsData::new(), v);
            b.ins().uextend(types::I64, bits)
        }
    }
}

fn zero(b: &mut FunctionBuilder<'_>, t: types::Type) -> Value {
    match t {
        types::F64 => b.ins().f64const(0.0),
        types::F32 => b.ins().f32const(0.0),
        t => b.ins().iconst(t, 0),
    }
}

struct Ctx<'a, 'b> {
    b: FunctionBuilder<'b>,
    m: &'a mut JITModule,
    h: &'a Helpers,
    ids: &'a Callable<'a>,
    f: &'a mir::Function,
    vars: Vec<Variable>,
    blocks: Vec<ir::Block>,
    /// Where errors go from the current block: the block that returns
    /// after an error was recorded (`bail`), or the landing
    /// block of its exception handler.
    err: ir::Block,
    /// Landing blocks per (handler block, variable receiving the error).
    landings: HashMap<(u32, u32), ir::Block>,
    ctx: Value,
    /// The frame's root slot and each reference variable's offset in it
    /// (none for leaf functions).
    roots: Option<(ir::StackSlot, Vec<Option<u32>>)>,
    /// The variables live across the instruction being translated.
    live_across: Option<tsl_mir::live::VarSet>,
    /// Per-block known constants (cleared at every block boundary).
    known_const: HashMap<mir::Var, Const>,
    /// Variables holding a freshly allocated `NewObject` with no intervening
    /// safepoint in the current block (guaranteed non-black; write barriers
    /// on stores into them can be skipped).
    fresh_objs: HashSet<mir::Var>,
    /// Index of the MIR block currently being translated.
    cur_block: usize,
    /// Packed `SourceLoc` bits for the MIR instruction/terminator being
    /// translated.
    cur_loc: u32,
    /// Loop-invariant array buffer pointers hoisted into preheader variables:
    /// `(block_index, array_var) -> Cranelift Variable holding `arr.buffer``.
    hoisted_buf: HashMap<(usize, mir::Var), Variable>,
    /// The `boolean` variables that are always 0 or 1 ([`mir::plain_bools`]).
    plain: Vec<bool>,
}

impl Ctx<'_, '_> {
    /// The truth of boolean `v`: its low bit (`undefined` / `null` in a
    /// boolean slot are 2 / 4), or the value itself when it is 0 or 1.
    fn truth(&mut self, v: mir::Var) -> Value {
        let x = self.get(v);
        if self.plain[v.0 as usize] {
            x
        } else {
            self.b.ins().band_imm_u(x, 1)
        }
    }

    /// `a === b` on `number`s: `undefined` equals `undefined` and `null`
    /// equals `null` (unordered operands, the uncommon case, are compared
    /// by their bits).
    fn f64_equal(&mut self, a: Value, b: Value) -> Value {
        let eq = self.b.ins().fcmp(FloatCC::Equal, a, b);
        let uno = self.b.ins().fcmp(FloatCC::Unordered, a, b);
        let slow = self.b.create_block();
        let join = self.b.create_block();
        self.b.append_block_param(join, types::I8);
        self.b
            .ins()
            .brif(uno, slow, NO_ARGS, join, &[BlockArg::Value(eq)]);
        self.b.set_cold_block(slow);
        self.b.switch_to_block(slow);
        let x = self.b.ins().bitcast(types::I64, MemFlagsData::new(), a);
        let y = self.b.ins().bitcast(types::I64, MemFlagsData::new(), b);
        let same = self.b.ins().icmp(IntCC::Equal, x, y);
        let off = self
            .b
            .ins()
            .iadd_imm_s(x, -(tsl_runtime::UNDEFINED_F64 as i64));
        let missing = self.b.ins().icmp_imm_u(IntCC::UnsignedLessThan, off, 2);
        let r = self.b.ins().band(same, missing);
        self.b.ins().jump(join, &[BlockArg::Value(r)]);
        self.b.switch_to_block(join);
        self.b.block_params(join)[0]
    }

    /// Whether raw primitive `raw` of kind `k` is `undefined` and whether
    /// it is `null` in the primitive's representation (`None` for the
    /// integer kinds, which cannot be).
    fn prim_missing(&mut self, k: PrimKind, raw: Value) -> Option<(Value, Value)> {
        let u = tsl_runtime::missing_value(k.tag(), false)?;
        let n = tsl_runtime::missing_value(k.tag(), true)?;
        let is_u = self.b.ins().icmp_imm_s(IntCC::Equal, raw, u as i64);
        let is_n = self.b.ins().icmp_imm_s(IntCC::Equal, raw, n as i64);
        Some((is_u, is_n))
    }

    fn ty(&self, v: mir::Var) -> MTy {
        self.f.vars[v.0 as usize]
    }

    fn get(&mut self, v: mir::Var) -> Value {
        self.b.use_var(self.vars[v.0 as usize])
    }

    fn set(&mut self, v: mir::Var, x: Value) {
        self.b.def_var(self.vars[v.0 as usize], x);
        if let Some((slot, offsets)) = &self.roots {
            if let Some(off) = offsets[v.0 as usize] {
                let slot = *slot;
                self.b.ins().stack_store(types::I64, x, slot, off as i32);
            }
        }
    }

    /// The raw form of a variable's value.
    fn get_raw(&mut self, v: mir::Var) -> Value {
        let t = self.ty(v);
        let x = self.get(v);
        to_raw(&mut self.b, t, x)
    }

    /// Assigns a raw value to a variable of any type.
    fn set_raw(&mut self, v: mir::Var, raw: Value) {
        let t = self.ty(v);
        let x = from_raw(&mut self.b, t, raw);
        self.set(v, x);
    }

    fn i32c(&mut self, x: i64) -> Value {
        self.b.ins().iconst(types::I32, x)
    }

    fn is_nullish_const(&self, v: mir::Var) -> bool {
        matches!(
            self.known_const.get(&v),
            Some(Const::Null | Const::Undefined)
        )
    }

    /// Allocates a closure object inline from its size-class allocation run,
    /// falling back to [`Helper::NewClosure`] when the run is exhausted.
    fn new_closure(&mut self, func: mir::FuncId, captures: &[mir::Var]) -> Value {
        let ctx = self.ctx;
        let size = 8 + 8 * captures.len();
        let Some(class) = (self.h.inline_alloc)
            .then(|| tsl_gc::class_of(size))
            .flatten()
        else {
            let addr = self.raw_array(captures);
            let k = self.i32c(func.0 as i64);
            let n = self.i32c(captures.len() as i64);
            return self.rt1(Helper::NewClosure, &[ctx, k, addr, n]);
        };
        let scan = self.h.closure_scan[func.0 as usize];
        let slot_size = tsl_gc::CLASS_SIZES[class] as i64;
        let off = (tsl_gc::run_index(class, scan) * size_of::<tsl_gc::Run>()) as i32;
        let runs = self
            .b
            .ins()
            .load(types::I64, mem(), ctx, ctx_offset::ALLOC_RUNS);
        let next = self.b.ins().load(types::I64, mem(), runs, off);
        let end = self.b.ins().load(types::I64, mem(), runs, off + 8);
        let bumped = self.b.ins().iadd_imm_s(next, slot_size);
        let fits = self
            .b
            .ins()
            .icmp(IntCC::UnsignedLessThanOrEqual, bumped, end);
        let fast = self.b.create_block();
        let slow = self.b.create_block();
        let join = self.b.create_block();
        self.b.append_block_param(join, types::I64);
        self.b.ins().brif(fits, fast, NO_ARGS, slow, NO_ARGS);

        self.b.switch_to_block(fast);
        self.b.ins().store(mem(), bumped, runs, off);
        let ct_ptr = self
            .b
            .ins()
            .load(types::I64, mem(), ctx, ctx_offset::CLOSURE_TYPES);
        let ty = self
            .b
            .ins()
            .load(types::I32, mem(), ct_ptr, (func.0 * 4) as i32);
        let fid = self.i32c(func.0 as i64);
        self.b.ins().store(mem(), ty, next, 0);
        self.b.ins().store(mem(), fid, next, AUX);
        for (k, v) in captures.iter().enumerate() {
            let raw = self.get_raw(*v);
            self.b.ins().store(mem(), raw, next, (8 + 8 * k) as i32);
        }
        self.b.ins().jump(join, &[BlockArg::Value(next)]);

        self.b.set_cold_block(slow);
        self.b.switch_to_block(slow);
        let addr = self.raw_array(captures);
        let k = self.i32c(func.0 as i64);
        let n = self.i32c(captures.len() as i64);
        let o = self.rt1(Helper::NewClosure, &[ctx, k, addr, n]);
        self.b.ins().jump(join, &[BlockArg::Value(o)]);

        self.b.switch_to_block(join);
        self.b.block_params(join)[0]
    }

    /// Allocates a 16-byte closure box inline from the class-0 allocation run,
    /// falling back to [`Helper::BoxNew`] when the run is exhausted.
    fn box_new(&mut self, is_ref: bool) -> Value {
        let r = self.i32c(is_ref as i64);
        // `leaf_box_ty` is `PRIM_BOX - 2`, `ref_box_ty` is `PRIM_BOX - 1`.
        let tid_off = if is_ref { -1 } else { -2 };
        self.bump16(is_ref, tid_off, None, Helper::BoxNew, &[r])
    }

    /// Boxes a primitive value inline from the 16-byte noscan allocation run,
    /// falling back to [`Helper::BoxPrim`] when the run is exhausted.
    fn box_prim(&mut self, kind: PrimKind, raw: Value) -> Value {
        let k_idx = kind.tag() as i64;
        let k = self.i32c(k_idx);
        self.bump16(false, k_idx, Some(raw), Helper::BoxPrim, &[k, raw])
    }

    /// A 16-byte object of type id `PRIM_BOX + tid_off` whose second word is
    /// `payload` (or 0), bumped from the class-0 allocation run (`scan` for
    /// the traced one); when the run is used up (or inline allocation is
    /// off), `slow(ctx, slow_args...)` allocates it.
    fn bump16(
        &mut self,
        scan: bool,
        tid_off: i64,
        payload: Option<Value>,
        slow_helper: Helper,
        slow_args: &[Value],
    ) -> Value {
        let ctx = self.ctx;
        let mut args = vec![ctx];
        args.extend_from_slice(slow_args);
        if !self.h.inline_alloc {
            return self.rt1(slow_helper, &args);
        }
        let off = (tsl_gc::run_index(0, scan) * size_of::<tsl_gc::Run>()) as i32;
        let runs = self
            .b
            .ins()
            .load(types::I64, mem(), ctx, ctx_offset::ALLOC_RUNS);
        let next = self.b.ins().load(types::I64, mem(), runs, off);
        let end = self.b.ins().load(types::I64, mem(), runs, off + 8);
        let bumped = self.b.ins().iadd_imm_s(next, 16);
        let fits = self
            .b
            .ins()
            .icmp(IntCC::UnsignedLessThanOrEqual, bumped, end);
        let fast = self.b.create_block();
        let slow = self.b.create_block();
        let join = self.b.create_block();
        self.b.append_block_param(join, types::I64);
        self.b.ins().brif(fits, fast, NO_ARGS, slow, NO_ARGS);

        self.b.switch_to_block(fast);
        self.b.ins().store(mem(), bumped, runs, off);
        let base = self
            .b
            .ins()
            .load(types::I32, mem(), ctx, ctx_offset::PRIM_BOX);
        let tid = self.b.ins().iadd_imm_s(base, tid_off);
        let tid = self.b.ins().uextend(types::I64, tid);
        let payload = payload.unwrap_or_else(|| self.b.ins().iconst(types::I64, 0));
        self.b.ins().store(mem(), tid, next, 0);
        self.b.ins().store(mem(), payload, next, 8);
        self.b.ins().jump(join, &[BlockArg::Value(next)]);

        self.b.set_cold_block(slow);
        self.b.switch_to_block(slow);
        let o = self.rt1(slow_helper, &args);
        self.b.ins().jump(join, &[BlockArg::Value(o)]);

        self.b.switch_to_block(join);
        self.b.block_params(join)[0]
    }

    /// A new zeroed object of class `class`: bumps the allocation run of
    /// its size class, or calls the runtime when the run is used up (which
    /// also collects when needed). Words whose bit is set in `skip_zero`
    /// (`bit k` = 8-byte word at offset `8 + 8 * k`) are guaranteed to be
    /// completely overwritten before any read or safepoint.
    fn new_object(&mut self, class: u32, skip_zero: u32) -> Value {
        let ctx = self.ctx;
        let (size, scan) = self.h.classes[class as usize];
        let size_class = tsl_gc::class_of(size as usize);
        let Some(sc) = size_class.filter(|_| self.h.inline_alloc && size <= 256) else {
            let k = self.i32c(class as i64);
            return self.rt1(Helper::NewObject, &[ctx, k]);
        };
        let slot = tsl_gc::CLASS_SIZES[sc] as i64;
        let off = (tsl_gc::run_index(sc, scan) * size_of::<tsl_gc::Run>()) as i32;
        let runs = self
            .b
            .ins()
            .load(types::I64, mem(), ctx, ctx_offset::ALLOC_RUNS);
        let next = self.b.ins().load(types::I64, mem(), runs, off);
        let end = self.b.ins().load(types::I64, mem(), runs, off + 8);
        let bumped = self.b.ins().iadd_imm_s(next, slot);
        let fits = self
            .b
            .ins()
            .icmp(IntCC::UnsignedLessThanOrEqual, bumped, end);
        let fast = self.b.create_block();
        let slow = self.b.create_block();
        let join = self.b.create_block();
        self.b.append_block_param(join, types::I64);
        self.b.ins().brif(fits, fast, NO_ARGS, slow, NO_ARGS);

        self.b.switch_to_block(fast);
        self.b.ins().store(mem(), bumped, runs, off);
        let first = self
            .b
            .ins()
            .load(types::I32, mem(), ctx, ctx_offset::FIRST_CLASS);
        let tid = self.b.ins().iadd_imm_s(first, class as i64);
        let tid = self.b.ins().uextend(types::I64, tid);
        // Header: type id, then `aux` = 0; then the fields' initial values
        // (skipping words immediately overwritten by constructor field
        // stores).
        self.b.ins().store(mem(), tid, next, 0);
        let mut zero = None;
        for (k, at) in (8..size.div_ceil(8) * 8).step_by(8).enumerate() {
            if k < 32 && (skip_zero & (1u32 << k)) != 0 {
                continue;
            }
            let init = self.h.class_init[class as usize]
                .iter()
                .find(|(o, _)| *o == at)
                .map(|&(_, w)| w);
            let v = match init {
                Some(w) => self.b.ins().iconst(types::I64, w as i64),
                None => *zero.get_or_insert_with(|| self.b.ins().iconst(types::I64, 0)),
            };
            self.b.ins().store(mem(), v, next, at as i32);
        }
        self.b.ins().jump(join, &[BlockArg::Value(next)]);

        self.b.set_cold_block(slow);
        self.b.switch_to_block(slow);
        let k = self.i32c(class as i64);
        let o = self.rt1(Helper::NewObject, &[ctx, k]);
        self.b.ins().jump(join, &[BlockArg::Value(o)]);

        self.b.switch_to_block(join);
        self.b.block_params(join)[0]
    }

    /// The buffer object and address of the value slot of a dynamic object `o`
    /// whose shape is the one cached at inline cache `ic`; branches to `slow`
    /// otherwise (`null`, other objects, other shapes).
    fn dyn_slot_addr(&mut self, o: Value, ic: u32, slow: ir::Block) -> (Value, Value) {
        let ctx = self.ctx;
        let obj = self.b.create_block();
        let dynamic = self.b.create_block();
        let hit = self.b.create_block();
        let present = self.is_object(o);
        self.b.ins().brif(present, obj, NO_ARGS, slow, NO_ARGS);

        self.b.switch_to_block(obj);
        let tid = self.b.ins().load(types::I32, mem(), o, 0);
        let dyn_ty = self
            .b
            .ins()
            .load(types::I32, mem(), ctx, ctx_offset::DYN_TY);
        let is_dyn = self.b.ins().icmp(IntCC::Equal, tid, dyn_ty);
        self.b.ins().brif(is_dyn, dynamic, NO_ARGS, slow, NO_ARGS);

        self.b.switch_to_block(dynamic);
        let ics = self.b.ins().load(types::I64, mem(), ctx, ctx_offset::ICS);
        let off = (ic * 8) as i32;
        let key = self.b.ins().load(types::I32, mem(), ics, off);
        let slot = self.b.ins().load(types::I32, mem(), ics, off + 4);
        let shape = self.b.ins().load(types::I32, mem(), o, AUX);
        let shape_key = self.b.ins().bor_imm_u(shape, 1i64 << 31);
        let same = self.b.ins().icmp(IntCC::Equal, shape_key, key);
        let slots = self.b.ins().load(types::I64, mem(), o, 8);
        let len = self.b.ins().load(types::I32, mem(), slots, AUX);
        let inside = self.b.ins().icmp(IntCC::UnsignedLessThan, slot, len);
        let ok = self.b.ins().band(same, inside);
        self.b.ins().brif(ok, hit, NO_ARGS, slow, NO_ARGS);

        self.b.switch_to_block(hit);
        let buf = self.b.ins().load(types::I64, mem(), slots, 8);
        let wide = self.b.ins().uextend(types::I64, slot);
        let byte = self.b.ins().ishl_imm_u(wide, 3);
        let at = self.b.ins().iadd(buf, byte);
        (buf, self.b.ins().iadd_imm_s(at, 8))
    }

    /// The type ids of the values passing `test`, when they are few: ranges
    /// from a base (a constant, or loaded from the context at an offset).
    fn tid_test(&self, test: TypeTest) -> Option<Vec<TypeIds>> {
        use tsl_runtime::string::{STR_ONE_TY, STR_SLICE_TY, STR_TWO_TY};
        let ids = |base, first, n| TypeIds { base, first, n };
        let prims = Some(ctx_offset::PRIM_BOX);
        Some(match test {
            TypeTest::Prim(k) => vec![ids(prims, k.tag() as u32, 1)],
            // (Booleans come after the numbers.)
            TypeTest::Number => vec![ids(prims, 0, PrimKind::Bool.tag() as u32)],
            TypeTest::Str => vec![
                ids(None, STR_TWO_TY, STR_SLICE_TY - STR_TWO_TY + 1),
                ids(None, STR_ONE_TY, 1),
            ],
            TypeTest::Class(k) => {
                let mut out: Vec<TypeIds> = Vec::new();
                for &class in self.h.instances.get(k as usize)? {
                    match out.last_mut() {
                        Some(r) if r.first + r.n == class => r.n += 1,
                        _ => out.push(ids(Some(ctx_offset::FIRST_CLASS), class, 1)),
                    }
                }
                (out.len() <= 3).then_some(out)?
            }
            _ => return None,
        })
    }

    /// Whether reference `v` is an object of one of the types `ids`.
    fn has_type(&mut self, v: Value, ids: &[TypeIds]) -> Value {
        let no = self.b.ins().iconst(types::I8, 0);
        if ids.is_empty() {
            return no;
        }
        let ctx = self.ctx;
        let object = self.b.create_block();
        let join = self.b.create_block();
        self.b.append_block_param(join, types::I8);
        let present = self.is_object(v);
        self.b
            .ins()
            .brif(present, object, NO_ARGS, join, &[BlockArg::Value(no)]);
        self.b.switch_to_block(object);
        let tid = self.b.ins().load(types::I32, mem(), v, 0);
        let mut any = None;
        for r in ids {
            let i = match r.base {
                Some(at) => {
                    let base = self.b.ins().load(types::I32, fixed(), ctx, at);
                    self.b.ins().isub(tid, base)
                }
                None => tid,
            };
            let i = self.b.ins().iadd_imm_s(i, -(r.first as i64));
            let is = self
                .b
                .ins()
                .icmp_imm_u(IntCC::UnsignedLessThan, i, r.n as i64);
            any = Some(match any {
                Some(x) => self.b.ins().bor(x, is),
                None => is,
            });
        }
        let r = any.expect("a range");
        self.b.ins().jump(join, &[BlockArg::Value(r)]);
        self.b.switch_to_block(join);
        self.b.block_params(join)[0]
    }

    /// The class index of object `obj` (clamped to 0) and whether it is a
    /// class instance.
    fn class_of(&mut self, obj: Value) -> (Value, Value) {
        let ctx = self.ctx;
        let tid = self.b.ins().load(types::I32, mem(), obj, 0);
        let first = self
            .b
            .ins()
            .load(types::I32, fixed(), ctx, ctx_offset::FIRST_CLASS);
        let class = self.b.ins().isub(tid, first);
        let ok = self
            .b
            .ins()
            .icmp_imm_u(IntCC::UnsignedLessThan, class, self.h.n_classes as i64);
        let zero = self.i32c(0);
        let class = self.b.ins().select(ok, class, zero);
        (class, ok)
    }

    /// `table[i]` from the `u32` table at context offset `off` when `ok`,
    /// otherwise `u32::MAX`. `i` must be in bounds either way (it is
    /// computed from a clamped class index).
    fn table_func(&mut self, off: i32, i: Value, ok: Value) -> Value {
        let func = self.table_entry(off, i);
        let none = self.i32c(-1);
        self.b.ins().select(ok, func, none)
    }

    /// Entry `i` of the `u32` table at `VmCtx` offset `off`. (The tables
    /// never change, and `i` is in bounds whatever the object: such a load
    /// may move and merge with others.)
    fn table_entry(&mut self, off: i32, i: Value) -> Value {
        let table = self.b.ins().load(types::I64, fixed(), self.ctx, off);
        let wide = self.b.ins().uextend(types::I64, i);
        let byte = self.b.ins().ishl_imm_u(wide, 2);
        let addr = self.b.ins().iadd(table, byte);
        self.b.ins().load(types::I32, fixed(), addr, 0)
    }

    /// Where the entries of the itable of `obj` (a live object) for
    /// interface `iface` are in the table [`ctx_offset::ITABLES`], and
    /// whether it has one (see `VmCtx::itables`).
    fn itable(&mut self, obj: Value, iface: u32) -> (Value, Value) {
        let (class, ok) = self.class_of(obj);
        let row = self.table_entry(ctx_offset::ITABLES, class);
        let slot = self.b.ins().iadd_imm_s(row, 2 * iface as i64);
        let owner = self.table_entry(ctx_offset::ITABLES, slot);
        let own = self.b.ins().icmp(IntCC::Equal, owner, class);
        let slot = self.b.ins().iadd_imm_s(slot, 1);
        let place = self.table_entry(ctx_offset::ITABLES, slot);
        (place, self.b.ins().band(ok, own))
    }

    /// The address of field `member` of interface `iface` in `obj`, in the
    /// current block; goes to `slow` when the object has no such field, or
    /// one of another representation than `t`'s.
    fn iface_field(
        &mut self,
        obj: Value,
        (iface, member): (u32, u32),
        t: MTy,
        slow: ir::Block,
    ) -> Value {
        let elem = field_elem(t);
        let (place, ok) = self.itable(obj, iface);
        let i = place_at(self, place, self.h.iface_methods[iface as usize] + member);
        let code = self.table_entry(ctx_offset::ITABLES, i);
        // (The offset, when the kind is the expected one.)
        let kind = tsl_runtime::native::field_kind(elem.size(), elem.is_ref());
        let off = self.b.ins().bxor_imm_u(code, (kind as i64) << 16);
        let same = self
            .b
            .ins()
            .icmp_imm_u(IntCC::UnsignedLessThan, off, 1 << 16);
        let ok = self.b.ins().band(ok, same);
        let hit = self.b.create_block();
        self.b.ins().brif(ok, hit, NO_ARGS, slow, NO_ARGS);
        self.b.set_cold_block(slow);
        self.b.switch_to_block(hit);
        let wide = self.b.ins().uextend(types::I64, off);
        self.b.ins().iadd(obj, wide)
    }

    /// Calls function `func` (`u32::MAX`: unknown unless `known_valid`) through
    /// its entry point when it is compiled; otherwise calls helper `h`, which
    /// compiles it lazily or interprets it, and reports errors.
    fn call_dispatch(
        &mut self,
        func: Value,
        h: Helper,
        leading: &[Value],
        args: &[mir::Var],
        dst: Option<mir::Var>,
        known_valid: bool,
    ) {
        let ctx = self.ctx;
        let fast = self.b.create_block();
        let slow = self.b.create_block();
        let join = self.b.create_block();
        self.b.append_block_param(fast, types::I64);
        if !known_valid {
            let check = self.b.create_block();
            let unknown = self.b.ins().icmp_imm_s(IntCC::Equal, func, -1);
            self.b.ins().brif(unknown, slow, NO_ARGS, check, NO_ARGS);
            self.b.switch_to_block(check);
        }
        let wide = self.b.ins().uextend(types::I64, func);
        // The callee's own calling convention when the signatures agree
        // (the signature code is 0 while the callee is not compiled).
        let params: Vec<types::Type> = args.iter().map(|a| clif_ty(self.ty(*a))).collect();
        let ret = dst.map(|d| clif_ty(self.ty(d)));
        let code = sig_code(&params, ret);
        if code != 0 {
            let direct = self.b.create_block();
            let entry_path = self.b.create_block();
            let table = self
                .b
                .ins()
                .load(types::I64, mem(), ctx, ctx_offset::DIRECT);
            let off = self.b.ins().ishl_imm_u(wide, 4);
            let rec = self.b.ins().iadd(table, off);
            let callee = self.b.ins().load(types::I32, mem(), rec, 8);
            let matches = self.b.ins().icmp_imm_u(IntCC::Equal, callee, code as i64);
            self.b
                .ins()
                .brif(matches, direct, NO_ARGS, entry_path, NO_ARGS);

            self.b.switch_to_block(direct);
            let code_ptr = self.b.ins().load(types::I64, mem(), rec, 0);
            let mut sig =
                Signature::new(crate::internal_call_conv(self.m.isa().default_call_conv()));
            sig.params.push(AbiParam::new(types::I64));
            for p in &params {
                sig.params.push(AbiParam::new(*p));
            }
            if let Some(r) = ret {
                sig.returns.push(AbiParam::new(r));
            }
            let sig = self.b.import_signature(sig);
            let mut vals = vec![ctx];
            for a in args {
                vals.push(self.get(*a));
            }
            let spilled = self.spill_roots();
            let call = self.b.ins().call_indirect(sig, code_ptr, &vals);
            self.stack_map(call, &spilled);
            let r = self.b.inst_results(call).first().copied();
            if let (Some(d), Some(r)) = (dst, r) {
                self.set(d, r);
            }
            self.b.ins().jump(join, NO_ARGS);

            self.b.set_cold_block(entry_path);
            self.b.switch_to_block(entry_path);
        }
        let entries = self
            .b
            .ins()
            .load(types::I64, mem(), ctx, ctx_offset::ENTRIES);
        let byte = self.b.ins().ishl_imm_u(wide, 3);
        let at = self.b.ins().iadd(entries, byte);
        let entry = self.b.ins().load(types::I64, mem(), at, 0);
        let missing = self.b.ins().icmp_imm_s(IntCC::Equal, entry, 0);
        self.b
            .ins()
            .brif(missing, slow, NO_ARGS, fast, &[BlockArg::Value(entry)]);

        self.b.set_cold_block(fast);
        self.b.switch_to_block(fast);
        let entry = self.b.block_params(fast)[0];
        let addr = self.raw_array(args);
        let mut sig = Signature::new(self.m.isa().default_call_conv());
        sig.params.push(AbiParam::new(types::I64));
        sig.params.push(AbiParam::new(types::I64));
        sig.returns.push(AbiParam::new(types::I64));
        let sig = self.b.import_signature(sig);
        let spilled = self.spill_roots();
        let call = self.b.ins().call_indirect(sig, entry, &[ctx, addr]);
        self.stack_map(call, &spilled);
        let r = self.b.inst_results(call)[0];
        if let Some(d) = dst {
            self.set_raw(d, r);
        }
        self.b.ins().jump(join, NO_ARGS);

        self.b.set_cold_block(slow);
        self.b.switch_to_block(slow);
        let addr = self.raw_array(args);
        let n = self.i32c(args.len() as i64);
        let mut vals = vec![ctx];
        vals.extend_from_slice(leading);
        vals.push(addr);
        vals.push(n);
        let r = self.rt1(h, &vals);
        if let Some(d) = dst {
            self.set_raw(d, r);
        }
        self.b.ins().jump(join, NO_ARGS);

        self.b.switch_to_block(join);
        self.check_pending();
    }

    /// Records a pending error and continues at the error target.
    fn fail(&mut self, code: u32) {
        let c = self.i32c(code as i64);
        self.b.ins().store(mem(), c, self.ctx, ctx_offset::PENDING);
        let loc = self.i32c(self.cur_loc as i64);
        self.b.ins().jump(self.err, &[ir::BlockArg::Value(loc)]);
    }

    /// Branches to a fresh block that records `code` when `cond` is set;
    /// continues in another fresh block otherwise.
    fn fail_if(&mut self, cond: Value, code: u32) {
        let err = self.b.create_block();
        let ok = self.b.create_block();
        self.b.ins().brif(cond, err, NO_ARGS, ok, NO_ARGS);
        self.b.set_cold_block(err);
        self.b.switch_to_block(err);
        self.fail(code);
        self.b.switch_to_block(ok);
    }

    /// When `cond` is set, calls helper `h` (which records an error) and
    /// continues at the error target.
    fn fail_call(&mut self, cond: Value, h: Helper, args: &[Value]) {
        let err = self.b.create_block();
        let ok = self.b.create_block();
        self.b.ins().brif(cond, err, NO_ARGS, ok, NO_ARGS);
        self.b.set_cold_block(err);
        self.b.switch_to_block(err);
        self.rt(h, args);
        let loc = self.i32c(self.cur_loc as i64);
        self.b.ins().jump(self.err, &[ir::BlockArg::Value(loc)]);
        self.b.switch_to_block(ok);
    }

    /// Uses one unit of fuel (when limits are enabled); when the slice runs
    /// out, the runtime checks interrupts and limits.
    fn tick(&mut self) {
        if !self.h.limits {
            return;
        }
        let ctx = self.ctx;
        let fuel = self.b.ins().load(types::I64, mem(), ctx, ctx_offset::FUEL);
        let left = self.b.ins().iadd_imm_s(fuel, -1);
        self.b.ins().store(mem(), left, ctx, ctx_offset::FUEL);
        let empty = self.b.ins().icmp_imm_s(IntCC::SignedLessThan, left, 0);
        let slow = self.b.create_block();
        let done = self.b.create_block();
        self.b.ins().brif(empty, slow, NO_ARGS, done, NO_ARGS);
        self.b.set_cold_block(slow);
        self.b.switch_to_block(slow);
        self.rt(Helper::Tick, &[ctx]);
        self.check_pending();
        self.b.ins().jump(done, NO_ARGS);
        self.b.switch_to_block(done);
    }

    /// Continues at the error target if a callee recorded an error.
    fn check_pending(&mut self) {
        let p = self
            .b
            .ins()
            .load(types::I32, mem(), self.ctx, ctx_offset::PENDING);
        let ok = self.b.create_block();
        let err_edge = self.b.create_block();
        self.b.set_cold_block(err_edge);
        self.b.ins().brif(p, err_edge, NO_ARGS, ok, NO_ARGS);
        self.b.switch_to_block(err_edge);
        let loc = self.i32c(self.cur_loc as i64);
        self.b.ins().jump(self.err, &[ir::BlockArg::Value(loc)]);
        self.b.switch_to_block(ok);
    }

    fn call_helper(&mut self, id: FuncId, args: &[Value]) -> Value {
        let fref = self.m.declare_func_in_func(id, self.b.func);
        let call = self.b.ins().call(fref, args);
        self.b.inst_results(call)[0]
    }

    /// Write barrier for storing reference `v` into heap object `container`:
    /// 1. Marks `container`'s page dirty in its `ArenaHeader` (remembered set
    ///    for generational sticky-mark minor GC; branchless, 5 instructions).
    /// 2. Shades `v` while an incremental major marking cycle is active.
    fn barrier(&mut self, container: Value, v: Value) {
        let mask = self
            .b
            .ins()
            .iconst(types::I64, !(tsl_gc::ARENA_SIZE as i64 - 1));
        let arena = self.b.ins().band(container, mask);
        let off = self.b.ins().isub(container, arena);
        let page = self.b.ins().ushr_imm_u(off, 13); // PAGE_SIZE == 8192
        let dirty_addr = self.b.ins().iadd(arena, page);
        let one = self.b.ins().iconst(types::I8, 1);
        self.b
            .ins()
            .store(mem(), one, dirty_addr, tsl_gc::ARENA_DIRTY_OFFSET as i32);

        let marking = self
            .b
            .ins()
            .load(types::I32, mem(), self.ctx, ctx_offset::GC_MARKING);
        let slow = self.b.create_block();
        let join = self.b.create_block();
        self.b.ins().brif(marking, slow, NO_ARGS, join, NO_ARGS);
        self.b.set_cold_block(slow);
        self.b.switch_to_block(slow);
        let ctx = self.ctx;
        self.rt(Helper::Shade, &[ctx, v]);
        self.b.ins().jump(join, NO_ARGS);
        self.b.switch_to_block(join);
    }

    fn rt(&mut self, h: Helper, args: &[Value]) -> Option<Value> {
        let fref = self
            .m
            .declare_func_in_func(self.h.rt[h as usize], self.b.func);
        let gc = helper_may_collect(h).then(|| self.spill_roots());
        let call = self.b.ins().call(fref, args);
        if let Some(spilled) = gc {
            self.stack_map(call, &spilled);
        }
        self.b.inst_results(call).first().copied()
    }

    /// Before a call during which the collector may run: the places of the
    /// references live across it (kept up to date by [`Ctx::set`]).
    fn spill_roots(&mut self) -> Vec<u32> {
        let (Some((_, offsets)), Some(live)) = (&self.roots, &self.live_across) else {
            return Vec::new();
        };
        live.iter().filter_map(|v| offsets[v.0 as usize]).collect()
    }

    /// Records the stack map of `call`: the places listed by
    /// [`Ctx::spill_roots`].
    fn stack_map(&mut self, call: ir::Inst, spilled: &[u32]) {
        let Some((slot, _)) = self.roots else { return };
        for &offset in spilled {
            self.b.func.dfg.append_user_stack_map_entry(
                call,
                ir::UserStackMapEntry {
                    ty: types::I64,
                    slot,
                    offset,
                },
            );
        }
    }

    fn rt1(&mut self, h: Helper, args: &[Value]) -> Value {
        self.rt(h, args).expect("helper result")
    }

    /// A helper's `I32` result as a boolean.
    fn nonzero(&mut self, x: Value) -> Value {
        self.b.ins().icmp_imm_s(IntCC::NotEqual, x, 0)
    }

    /// Whether reference `v` is `null` or `undefined`.
    fn is_nullish(&mut self, v: Value) -> Value {
        self.b
            .ins()
            .icmp_imm_u(IntCC::UnsignedLessThanOrEqual, v, NULL as i64)
    }

    /// Whether reference `v` is an object (not `null` or `undefined`).
    fn is_object(&mut self, v: Value) -> Value {
        self.b
            .ins()
            .icmp_imm_u(IntCC::UnsignedGreaterThan, v, NULL as i64)
    }

    /// Stores raw values in a new stack array and returns its address.
    fn raw_array(&mut self, vars: &[mir::Var]) -> Value {
        let size = (vars.len().max(1) * 8) as u32;
        let slot = self.b.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            size,
            3,
        ));
        for (i, v) in vars.iter().enumerate() {
            let raw = self.get_raw(*v);
            self.b
                .ins()
                .stack_store(types::I64, raw, slot, (i * 8) as i32);
        }
        self.b.ins().stack_addr(types::I64, slot, 0)
    }

    fn load_elem(&mut self, elem: ElemKind, addr: Value, off: i32) -> Value {
        match elem {
            ElemKind::U8 => self.b.ins().uload8(types::I32, mem(), addr, off),
            ElemKind::Bool => self.b.ins().load(types::I8, mem(), addr, off),
            ElemKind::I32 => self.b.ins().load(types::I32, mem(), addr, off),
            ElemKind::F32 => self.b.ins().load(types::F32, mem(), addr, off),
            ElemKind::F64 => self.b.ins().load(types::F64, mem(), addr, off),
            ElemKind::I64 => self.b.ins().load(types::I64, mem(), addr, off),
            ElemKind::Ref | ElemKind::NullableRef => {
                self.b.ins().load(types::I64, mem(), addr, off)
            }
        }
    }

    fn store_elem(&mut self, elem: ElemKind, v: Value, addr: Value, off: i32) {
        match elem {
            ElemKind::U8 => {
                self.b.ins().istore8(mem(), v, addr, off);
            }
            _ => {
                self.b.ins().store(mem(), v, addr, off);
            }
        }
    }

    /// Buffer object and address of element `index` (an `I32` known to be in
    /// bounds), minus the buffer header, reusing a loop-hoisted buffer pointer
    /// when available.
    fn elem_addr_for(
        &mut self,
        arr_var: mir::Var,
        arr: Value,
        index: Value,
        elem: ElemKind,
    ) -> (Value, Value) {
        let buf = if let Some(&v) = self.hoisted_buf.get(&(self.cur_block, arr_var)) {
            self.b.use_var(v)
        } else {
            self.b.ins().load(types::I64, mem(), arr, BODY)
        };
        let wide = self.b.ins().uextend(types::I64, index);
        let off = match elem.size() {
            1 => wide,
            s => self.b.ins().imul_imm_u(wide, s as i64),
        };
        (buf, self.b.ins().iadd(buf, off))
    }

    /// Buffer object and address of element `index` (an `I32` known to be in
    /// bounds), minus the buffer header.
    fn elem_addr(&mut self, arr: Value, index: Value, elem: ElemKind) -> (Value, Value) {
        let buf = self.b.ins().load(types::I64, mem(), arr, BODY);
        let wide = self.b.ins().uextend(types::I64, index);
        let off = match elem.size() {
            1 => wide,
            s => self.b.ins().imul_imm_u(wide, s as i64),
        };
        (buf, self.b.ins().iadd(buf, off))
    }

    /// `a === b` on strings (an `I8`): decided inline when they are the
    /// same object, differ in length, or are both one-byte strings of one
    /// unit (which are always the shared ones); otherwise by the runtime.
    fn str_equal(&mut self, a: Value, b: Value) -> Value {
        let join = self.b.create_block();
        self.b.append_block_param(join, types::I8);
        let yes = self.b.ins().iconst(types::I8, 1);
        let no = self.b.ins().iconst(types::I8, 0);
        let lengths = self.b.create_block();
        let units = self.b.create_block();
        let slow = self.b.create_block();

        let same = self.b.ins().icmp(IntCC::Equal, a, b);
        self.b
            .ins()
            .brif(same, join, &[BlockArg::Value(yes)], lengths, NO_ARGS);

        // (`null` or `undefined` equals only itself.)
        self.b.switch_to_block(lengths);
        let lo = self.b.ins().umin(a, b);
        let nullish = self.is_nullish(lo);
        let lengths = self.b.create_block();
        self.b
            .ins()
            .brif(nullish, join, &[BlockArg::Value(no)], lengths, NO_ARGS);
        self.b.switch_to_block(lengths);
        let la = self.b.ins().load(types::I32, mem(), a, AUX);
        let lb = self.b.ins().load(types::I32, mem(), b, AUX);
        let differ = self.b.ins().icmp(IntCC::NotEqual, la, lb);
        self.b
            .ins()
            .brif(differ, join, &[BlockArg::Value(no)], units, NO_ARGS);

        self.b.switch_to_block(units);
        let ta = self.b.ins().load(types::I32, mem(), a, 0);
        let tb = self.b.ins().load(types::I32, mem(), b, 0);
        let one_unit = self.b.ins().icmp_imm_s(IntCC::Equal, la, 1);
        let one_byte = string::STR_ONE_TY as i64;
        let a_one = self.b.ins().icmp_imm_s(IntCC::Equal, ta, one_byte);
        let b_one = self.b.ins().icmp_imm_s(IntCC::Equal, tb, one_byte);
        let both = self.b.ins().band(a_one, b_one);
        let shared = self.b.ins().band(one_unit, both);
        self.b
            .ins()
            .brif(shared, join, &[BlockArg::Value(no)], slow, NO_ARGS);

        self.b.set_cold_block(slow);
        self.b.switch_to_block(slow);
        let ord = self.rt1(Helper::StrCmp, &[a, b]);
        let eq = self.b.ins().icmp_imm_s(IntCC::Equal, ord, 0);
        self.b.ins().jump(join, &[BlockArg::Value(eq)]);

        self.b.switch_to_block(join);
        self.b.block_params(join)[0]
    }

    /// `x` (an `F64`) as an `I32` and whether it is exactly that integer
    /// (`None`: always, `x` was converted from that `I32`).
    fn exact_i32(&mut self, x: Value) -> (Value, Option<Value>) {
        if let ir::ValueDef::Result(inst, 0) = self.b.func.dfg.value_def(x) {
            if let ir::InstructionData::Unary {
                opcode: ir::Opcode::FcvtFromSint,
                arg,
            } = self.b.func.dfg.insts[inst]
            {
                if self.b.func.dfg.value_type(arg) == types::I32 {
                    return (arg, None);
                }
            }
        }
        let i = self.b.ins().fcvt_to_sint_sat(types::I32, x);
        let back = self.b.ins().fcvt_from_sint(types::F64, i);
        let exact = self.b.ins().fcmp(FloatCC::Equal, back, x);
        (i, Some(exact))
    }

    /// A string index as an `I32` and as an `F64` (for the runtime). An
    /// `F64` index that is not an `I32` integer becomes -1 (out of
    /// bounds), leaving the error to the runtime.
    fn int_index(&mut self, x: Value, is_f64: bool) -> (Value, Value) {
        if !is_f64 {
            let xf = self.b.ins().fcvt_from_sint(types::F64, x);
            return (x, xf);
        }
        let i = self.b.ins().fcvt_to_sint_sat(types::I32, x);
        let back = self.b.ins().fcvt_from_sint(types::F64, i);
        let exact = self.b.ins().fcmp(FloatCC::Equal, back, x);
        let invalid = self.i32c(-1);
        (self.b.ins().select(exact, i, invalid), x)
    }

    /// The unit at `index` (an `I32`) of a one-byte sequential string, as
    /// an `I32`; branches to `slow` unless `s` is one and `index` is in
    /// bounds.
    fn one_byte_unit(&mut self, s: Value, index: Value, slow: ir::Block) -> Value {
        let tid = self.b.ins().load(types::I32, mem(), s, 0);
        let one = self
            .b
            .ins()
            .icmp_imm_s(IntCC::Equal, tid, string::STR_ONE_TY as i64);
        let oob = self.out_of_bounds(s, index);
        let ok = self.b.ins().band_not(one, oob);
        let fast = self.b.create_block();
        self.b.ins().brif(ok, fast, NO_ARGS, slow, NO_ARGS);
        self.b.switch_to_block(fast);
        let wide = self.b.ins().uextend(types::I64, index);
        let at = self.b.ins().iadd(s, wide);
        self.b.ins().uload8(types::I32, mem(), at, BODY)
    }

    /// Whether `index` (an `I32`) is outside `0..length` of a string or
    /// array.
    /// A `Bytes*` intrinsic inline: a bounds check (the runtime reports a
    /// range outside the array), then an unaligned load or store of the
    /// value, byte-swapped when big endian.
    fn bytes_op(
        &mut self,
        ctx: Value,
        op: mir::Intrinsic,
        args: &[mir::Var],
        dst: Option<mir::Var>,
    ) {
        use mir::Intrinsic as I;
        let n = tsl_runtime::bytes::width(op);
        let a = self.get(args[0]);
        let off = self.get(args[1]);
        let len = self.b.ins().load(types::I32, mem(), a, AUX);
        let off64 = self.b.ins().uextend(types::I64, off);
        let end = self.b.ins().iadd_imm_u(off64, n as i64);
        let len64 = self.b.ins().uextend(types::I64, len);
        let oob = self.b.ins().icmp(IntCC::UnsignedGreaterThan, end, len64);
        let wide = self.b.ins().sextend(types::I64, off);
        self.fail_call(oob, Helper::ArrayIndexFail, &[ctx, a, wide]);
        let buf = self.b.ins().load(types::I64, mem(), a, BODY);
        let addr = self.b.ins().iadd(buf, off64);
        let fl = MemFlagsData::new().with_notrap();
        let int_ty = match n {
            1 => types::I8,
            2 => types::I16,
            4 => types::I32,
            _ => types::I64,
        };
        let is_get = matches!(
            op,
            I::BytesGetI8
                | I::BytesGetU8
                | I::BytesGetI16
                | I::BytesGetU16
                | I::BytesGetI32
                | I::BytesGetU32
                | I::BytesGetF32
                | I::BytesGetF64
                | I::BytesGetI64
        );
        let le_var = if is_get { args[2] } else { args[3] };
        let le = self.get(le_var);
        if is_get {
            let raw = self.b.ins().load(int_ty, fl, addr, BODY);
            let x = if n == 1 {
                raw
            } else {
                let swapped = self.b.ins().bswap(raw);
                self.b.ins().select(le, raw, swapped)
            };
            let v = match op {
                I::BytesGetI8 | I::BytesGetI16 => self.b.ins().sextend(types::I32, x),
                I::BytesGetU8 | I::BytesGetU16 => self.b.ins().uextend(types::I32, x),
                I::BytesGetI32 | I::BytesGetI64 => x,
                I::BytesGetU32 => self.b.ins().fcvt_from_uint(types::F64, x),
                I::BytesGetF32 => {
                    let f = self.b.ins().bitcast(types::F32, MemFlagsData::new(), x);
                    self.b.ins().fpromote(types::F64, f)
                }
                _ => self.b.ins().bitcast(types::F64, MemFlagsData::new(), x),
            };
            if let Some(d) = dst {
                self.set(d, v);
            }
        } else {
            let v = self.get(args[2]);
            let x = match op {
                I::BytesSet8 | I::BytesSet16 => self.b.ins().ireduce(int_ty, v),
                I::BytesSetF32 => {
                    let f = self.b.ins().fdemote(types::F32, v);
                    self.b.ins().bitcast(types::I32, MemFlagsData::new(), f)
                }
                I::BytesSetF64 => self.b.ins().bitcast(types::I64, MemFlagsData::new(), v),
                _ => v,
            };
            let x = if n == 1 {
                x
            } else {
                let swapped = self.b.ins().bswap(x);
                self.b.ins().select(le, x, swapped)
            };
            self.b.ins().store(fl, x, addr, BODY);
        }
    }

    fn out_of_bounds(&mut self, obj: Value, index: Value) -> Value {
        let len = self.b.ins().load(types::I32, mem(), obj, AUX);
        self.b
            .ins()
            .icmp(IntCC::UnsignedGreaterThanOrEqual, index, len)
    }
}

/// Translates a function body.
pub(crate) fn function(
    module: &mut JITModule,
    func: &mut ir::Function,
    fctx: &mut FunctionBuilderContext,
    // The function's index (recorded in stack traces).
    index: u32,
    f: &mir::Function,
    ids: &Callable,
    helpers: &Helpers,
) {
    let mut b = FunctionBuilder::new(func, fctx);
    let entry = b.create_block();
    b.append_block_params_for_function_params(entry);
    b.switch_to_block(entry);
    let params: Vec<Value> = b.block_params(entry).to_vec();
    let ctx = params[0];
    let vars: Vec<Variable> = f.vars.iter().map(|t| b.declare_var(clif_ty(*t))).collect();
    for (i, v) in vars.iter().enumerate() {
        let x = if i < f.params.len() {
            params[i + 1]
        } else {
            zero(&mut b, clif_ty(f.vars[i]))
        };
        b.def_var(*v, x);
    }
    let leaf = !helpers.limits && is_leaf(f);
    // References live across a call during which the collector may run get
    // a place in the root slot (leaf/no-GC functions have no such calls).
    let live = (!leaf && f.vars.iter().any(|t| t.is_ref())).then(|| tsl_mir::live::liveness(f));
    let rooted = live
        .as_ref()
        .map(|l| rooted_vars(f, l, ids, &helpers.no_gc));
    let mut n_refs = 0u32;
    let offsets: Vec<Option<u32>> = f
        .vars
        .iter()
        .enumerate()
        .map(|(i, t)| {
            (t.is_ref() && rooted.as_ref().is_some_and(|r| r[i])).then(|| {
                n_refs += 1;
                (n_refs - 1) * 8
            })
        })
        .collect();
    let roots = (n_refs > 0).then(|| {
        let slot = b.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            n_refs * 8,
            3,
        ));
        // Initial values: the parameters, 0 for the other variables.
        for (i, off) in offsets.iter().enumerate() {
            if let Some(off) = off {
                let x = if i < f.params.len() {
                    params[i + 1]
                } else {
                    b.ins().iconst(types::I64, 0)
                };
                b.ins().stack_store(types::I64, x, slot, *off as i32);
            }
        }
        (slot, offsets)
    });
    let live = live.filter(|_| roots.is_some());
    let (hoist_at_pre, hoisted_buf) = plan_loop_buf_hoisting(f, &mut b);
    let blocks: Vec<ir::Block> = f.blocks.iter().map(|_| b.create_block()).collect();
    let bail = b.create_block();
    b.append_block_param(bail, types::I32);
    b.set_cold_block(bail);
    let func_loc = f.source.pack();
    if func_loc != 0 {
        b.set_srcloc(ir::SourceLoc::new(func_loc));
    }
    let mut c = Ctx {
        b,
        m: module,
        h: helpers,
        ids,
        f,
        vars,
        blocks,
        err: bail,
        landings: HashMap::default(),
        ctx,
        roots,
        live_across: None,
        known_const: HashMap::default(),
        fresh_objs: HashSet::default(),
        cur_block: 0,
        cur_loc: func_loc,
        hoisted_buf,
        plain: mir::plain_bools(f),
    };

    // Stack overflow checks (a leaf's frame and the helpers it may call to
    // report errors fit in the red zone below the limit).
    if !leaf {
        let sp = c.b.ins().get_stack_pointer(types::I64);
        let limit =
            c.b.ins()
                .load(types::I64, mem(), ctx, ctx_offset::STACK_LIMIT);
        let low = c.b.ins().icmp(IntCC::UnsignedLessThan, sp, limit);
        c.fail_if(low, pending::STACK_OVERFLOW);
    }
    c.tick();
    c.b.ins().jump(c.blocks[0], NO_ARGS);

    for (bi, block) in f.blocks.iter().enumerate() {
        c.b.switch_to_block(c.blocks[bi]);
        c.cur_block = bi;
        c.known_const.clear();
        c.fresh_objs.clear();
        c.err = match block.handler {
            Some((h, v)) => *c.landings.entry((h.0, v.0)).or_insert_with(|| {
                let lb = c.b.create_block();
                c.b.append_block_param(lb, types::I32);
                lb
            }),
            None => bail,
        };
        let after = live.as_ref().map(|l| {
            tsl_mir::live::live_after(block, &l.live_out[bi], l.handler_live[bi].as_ref())
        });
        for (i, inst) in block.insts.iter().enumerate() {
            let loc = block.loc_at(i).pack();
            c.cur_loc = if loc != 0 { loc } else { func_loc };
            if c.cur_loc != 0 {
                c.b.set_srcloc(ir::SourceLoc::new(c.cur_loc));
            }
            c.live_across = after.as_ref().map(|after| {
                let mut s = after[i].clone();
                if let Some(d) = inst.def() {
                    s.remove(d);
                }
                s
            });
            translate_inst(&mut c, block, i, inst);
        }
        let term_loc = block.term_loc.pack();
        c.cur_loc = if term_loc != 0 { term_loc } else { func_loc };
        if c.cur_loc != 0 {
            c.b.set_srcloc(ir::SourceLoc::new(c.cur_loc));
        }
        c.live_across = live.as_ref().map(|l| l.live_out[bi].clone());
        if let Some(entries) = hoist_at_pre.get(&bi) {
            for &(arr_var, buf_var) in entries {
                let a = c.get(arr_var);
                let buf = c.b.ins().load(types::I64, mem(), a, BODY);
                c.b.def_var(buf_var, buf);
            }
        }
        match &block.term {
            Terminator::Jump(t) => {
                if (t.0 as usize) <= bi {
                    c.tick();
                }
                c.b.ins().jump(c.blocks[t.0 as usize], NO_ARGS);
            }
            Terminator::Branch { cond, then, else_ } => {
                if (then.0 as usize) <= bi || (else_.0 as usize) <= bi {
                    c.tick();
                }
                let v = c.truth(*cond);
                c.b.ins().brif(
                    v,
                    c.blocks[then.0 as usize],
                    NO_ARGS,
                    c.blocks[else_.0 as usize],
                    NO_ARGS,
                );
            }
            Terminator::Return(Some(v)) => {
                let x = c.get(*v);
                c.b.ins().return_(&[x]);
            }
            Terminator::Return(None) => {
                c.b.ins().return_(&[]);
            }
            Terminator::Unreachable => c.fail(pending::UNREACHABLE),
            Terminator::Throw(v) => {
                let x = c.get(*v);
                c.rt(Helper::Throw, &[ctx, x]);
                let loc = c.i32c(c.cur_loc as i64);
                c.b.ins().jump(c.err, &[ir::BlockArg::Value(loc)]);
            }
        }
    }

    // Exception handlers receive the error object.
    let mut landings: Vec<_> = c.landings.iter().map(|(k, b)| (*k, *b)).collect();
    landings.sort();
    c.err = bail;
    for ((handler, var), block) in landings {
        c.b.switch_to_block(block);
        let loc = c.b.block_params(block)[0];
        // Interrupts are not caught.
        let p = c.b.ins().load(types::I32, mem(), ctx, ctx_offset::PENDING);
        let stop =
            c.b.ins()
                .icmp_imm_s(IntCC::Equal, p, pending::INTERRUPTED as i64);
        let catch = c.b.create_block();
        c.b.ins()
            .brif(stop, bail, &[ir::BlockArg::Value(loc)], catch, NO_ARGS);
        c.b.switch_to_block(catch);
        c.live_across = live.as_ref().map(|l| {
            let mut s = l.live_in[handler as usize].clone();
            s.remove(mir::Var(var));
            s
        });
        let obj = c.rt1(Helper::Catch, &[ctx, loc]);
        c.set(mir::Var(var), obj);
        c.b.ins().jump(c.blocks[handler as usize], NO_ARGS);
    }

    // Leaving because of an error: record this frame `(func, loc)` for the
    // stack trace.
    c.b.switch_to_block(bail);
    let bail_loc = c.b.block_params(bail)[0];
    let len =
        c.b.ins()
            .load(types::I32, mem(), ctx, ctx_offset::TRACE_LEN);
    let cap =
        c.b.ins()
            .load(types::I32, mem(), ctx, ctx_offset::TRACE_CAP);
    let room = c.b.ins().icmp(IntCC::UnsignedLessThan, len, cap);
    let push = c.b.create_block();
    let done = c.b.create_block();
    c.b.ins().brif(room, push, NO_ARGS, done, NO_ARGS);
    c.b.switch_to_block(push);
    let buf = c.b.ins().load(types::I64, mem(), ctx, ctx_offset::TRACE);
    let wide = c.b.ins().uextend(types::I64, len);
    let off = c.b.ins().imul_imm_u(wide, 8);
    let addr = c.b.ins().iadd(buf, off);
    let loc64 = c.b.ins().uextend(types::I64, bail_loc);
    let shifted = c.b.ins().ishl_imm_u(loc64, 32);
    let entry = c.b.ins().bor_imm_u(shifted, index as i64);
    c.b.ins().store(mem(), entry, addr, 0);
    let next = c.b.ins().iadd_imm_u(len, 1);
    c.b.ins().store(mem(), next, ctx, ctx_offset::TRACE_LEN);
    c.b.ins().jump(done, NO_ARGS);
    c.b.switch_to_block(done);
    match f.ret {
        Some(t) => {
            let z = zero(&mut c.b, clif_ty(t));
            c.b.ins().return_(&[z]);
        }
        None => {
            c.b.ins().return_(&[]);
        }
    }
    c.b.seal_all_blocks();
    let config = c.m.target_config();
    c.b.finalize(config);
}

fn translate_inst(c: &mut Ctx<'_, '_>, block: &mir::Block, inst_idx: usize, inst: &Inst) {
    let ctx = c.ctx;
    match inst {
        Inst::Const { dst, value } => {
            let x = match *value {
                Const::Bool(v) => c.b.ins().iconst(types::I8, v as i64),
                Const::I32(v) => c.i32c(v as i64),
                Const::I64(v) => c.b.ins().iconst(types::I64, v),
                Const::F32(v) => c.b.ins().f32const(v),
                Const::F64(v) => c.b.ins().f64const(v),
                Const::Null => c.b.ins().iconst(types::I64, NULL as i64),
                Const::Undefined => c.b.ins().iconst(types::I64, UNDEFINED as i64),
                Const::Str(s) => {
                    let table = c.b.ins().load(types::I64, mem(), ctx, ctx_offset::STRINGS);
                    c.b.ins().load(types::I64, mem(), table, (s.0 * 8) as i32)
                }
            };
            c.set(*dst, x);
            c.known_const.insert(*dst, *value);
        }
        Inst::Copy { dst, src } => {
            let x = c.get(*src);
            c.set(*dst, x);
            if let Some(&v) = c.known_const.get(src) {
                c.known_const.insert(*dst, v);
            } else {
                c.known_const.remove(dst);
            }
        }
        Inst::Intrinsic {
            dst: Some(d),
            op: mir::Intrinsic::ParseInt,
            args,
        } => {
            let s = c.get(args[0]);
            let r = c.get(args[1]);
            let v = c.rt1(Helper::ParseInt, &[s, r]);
            c.set(*d, v);
        }
        Inst::Intrinsic {
            dst: Some(d),
            op: mir::Intrinsic::RegexExecParts,
            args,
        } => {
            let handle = c.get(args[0]);
            let text = c.get(args[1]);
            let start = c.get(args[2]);
            let sticky = c.get(args[3]);
            let sticky = c.b.ins().uextend(types::I32, sticky);
            let out_span = c.get(args[4]);
            let r = c.rt1(
                Helper::RegexExecParts,
                &[ctx, handle, text, start, sticky, out_span],
            );
            c.check_pending();
            c.set(*d, r);
        }
        Inst::Intrinsic {
            dst: Some(d),
            op: mir::Intrinsic::HashStr,
            args,
        } => {
            let s = c.get(args[0]);
            let h = c.rt1(Helper::HashStr, &[s]);
            c.set(*d, h);
        }
        Inst::Intrinsic {
            dst: Some(d),
            op: mir::Intrinsic::HashRef,
            args,
        } => {
            let mut x = c.get_raw(args[0]);
            let s1 = c.b.ins().ushr_imm_u(x, 30);
            x = c.b.ins().bxor(x, s1);
            x = c.b.ins().imul_imm_u(x, 0xbf58_476d_1ce4_e5b9u64 as i64);
            let s2 = c.b.ins().ushr_imm_u(x, 27);
            x = c.b.ins().bxor(x, s2);
            x = c.b.ins().imul_imm_u(x, 0x94d0_49bb_1331_11ebu64 as i64);
            let s3 = c.b.ins().ushr_imm_u(x, 31);
            x = c.b.ins().bxor(x, s3);
            let h = c.b.ins().ireduce(types::I32, x);
            let h = c.b.ins().band_imm_u(h, 0x7fff_ffff);
            c.set(*d, h);
        }
        Inst::Intrinsic {
            dst: Some(d),
            op: mir::Intrinsic::ArrayExtra,
            args,
        } => {
            let a = c.get(args[0]);
            let v = c.b.ins().load(types::I64, mem(), a, 24);
            c.set(*d, v);
        }
        Inst::Intrinsic {
            dst,
            op: mir::Intrinsic::ArraySetExtra,
            args,
        } => {
            let a = c.get(args[0]);
            let v = c.get_raw(args[1]);
            if !c.is_nullish_const(args[1]) {
                c.barrier(a, v);
            }
            c.b.ins().store(mem(), v, a, 24);
            if let Some(d) = dst {
                c.set(*d, a);
            }
        }
        Inst::Intrinsic {
            dst,
            op: mir::Intrinsic::BytesElemIndex,
            args,
        } => {
            // An integer in `0..len`, or the runtime reports the error.
            let x = c.get(args[0]);
            let len = c.get(args[1]);
            let (i, exact) = c.exact_i32(x);
            let inside = c.b.ins().icmp(IntCC::UnsignedLessThan, i, len);
            let ok = match exact {
                Some(e) => c.b.ins().band(e, inside),
                None => inside,
            };
            let err = c.b.create_block();
            let next = c.b.create_block();
            c.b.ins().brif(ok, next, NO_ARGS, err, NO_ARGS);
            c.b.set_cold_block(err);
            c.b.switch_to_block(err);
            let addr = c.raw_array(args);
            let k = c.i32c(mir::Intrinsic::BytesElemIndex as i64);
            let n = c.i32c(args.len() as i64);
            c.rt1(Helper::Intrinsic, &[ctx, k, addr, n]);
            let loc = c.i32c(c.cur_loc as i64);
            c.b.ins().jump(c.err, &[ir::BlockArg::Value(loc)]);
            c.b.switch_to_block(next);
            if let Some(d) = dst {
                c.set(*d, i);
            }
        }
        Inst::Intrinsic {
            dst: Some(d),
            op: mir::Intrinsic::BytesElemSlot,
            args,
        } => {
            // An integer in `0..len`, or -1.
            let x = c.get(args[0]);
            let len = c.get(args[1]);
            let (i, exact) = c.exact_i32(x);
            let inside = c.b.ins().icmp(IntCC::UnsignedLessThan, i, len);
            let ok = match exact {
                Some(e) => c.b.ins().band(e, inside),
                None => inside,
            };
            let none = c.i32c(-1);
            let v = c.b.ins().select(ok, i, none);
            c.set(*d, v);
        }
        Inst::Intrinsic { dst, op, args } if is_bytes_op(*op) => {
            c.bytes_op(ctx, *op, args, *dst);
        }
        Inst::Intrinsic { dst, op, args } => {
            let addr = c.raw_array(args);
            let k = c.i32c(*op as i64);
            let n = c.i32c(args.len() as i64);
            let r = c.rt1(Helper::Intrinsic, &[ctx, k, addr, n]);
            c.check_pending();
            if let Some(d) = dst {
                c.set_raw(*d, r);
            }
        }
        Inst::Math { dst, op, a, b } => {
            let x = c.get(*a);
            let y = c.get(*b);
            let r = math(c, *op, x, y);
            c.set(*dst, r);
        }
        Inst::Unary { dst, op, ty, src } => {
            let r = match (op, ty) {
                (UnOp::Not, _) => {
                    let x = c.truth(*src);
                    c.b.ins().bxor_imm_u(x, 1)
                }
                (UnOp::Neg, MTy::F64 | MTy::F32) => {
                    let x = c.get(*src);
                    c.b.ins().fneg(x)
                }
                (UnOp::Neg, _) => {
                    let x = c.get(*src);
                    c.b.ins().ineg(x)
                }
                (UnOp::BitNot, _) => {
                    let x = c.get(*src);
                    c.b.ins().bnot(x)
                }
            };
            c.set(*dst, r);
        }
        Inst::Binary {
            dst,
            op,
            ty,
            lhs,
            rhs,
        } => {
            let a = c.get(*lhs);
            let b = c.get(*rhs);
            let r = binary(c, *op, *ty, *lhs, *rhs, a, b);
            c.set(*dst, r);
        }
        Inst::Compare {
            dst,
            op,
            ty,
            lhs,
            rhs,
        } => {
            let a = c.get(*lhs);
            let b = c.get(*rhs);
            let r = compare(c, *op, *ty, a, b);
            c.set(*dst, r);
        }
        Inst::Convert { dst, op, src } => {
            let t = c.ty(*src);
            let x = c.get(*src);
            let r = convert(c, *op, t, x);
            c.set(*dst, r);
        }
        Inst::Concat { dst, parts } => {
            let addr = c.raw_array(parts);
            let n = c.i32c(parts.len() as i64);
            let kinds = mir::concat_kinds(parts.iter().map(|p| c.ty(*p)));
            let kinds = c.b.ins().iconst(types::I64, kinds as i64);
            let s = c.rt1(Helper::Concat, &[ctx, addr, n, kinds]);
            c.check_pending();
            c.set(*dst, s);
        }
        Inst::GlobalGet { dst, global } => {
            let base = c.b.ins().load(types::I64, mem(), ctx, ctx_offset::GLOBALS);
            let raw =
                c.b.ins()
                    .load(types::I64, mem(), base, (*global * 8) as i32);
            c.set_raw(*dst, raw);
        }
        Inst::GlobalSet { global, src } => {
            let raw = c.get_raw(*src);
            let base = c.b.ins().load(types::I64, mem(), ctx, ctx_offset::GLOBALS);
            c.b.ins().store(mem(), raw, base, (*global * 8) as i32);
        }
        // A function not compiled yet: through the entry table once it is
        // (directly in its own calling convention), the runtime until then.
        Inst::Call { dst, func, args } if !c.ids.contains(func.0) => {
            let k = c.i32c(func.0 as i64);
            c.call_dispatch(k, Helper::Call, &[k], args, *dst, true);
        }
        Inst::Call { dst, func, args } => {
            let id = c.ids.get(func.0).expect("callable");
            let fref = c.m.declare_func_in_func(id, c.b.func);
            let mut vals = vec![ctx];
            for a in args {
                vals.push(c.get(*a));
            }
            let call = c.b.ins().call(fref, &vals);
            if !c.h.no_gc[func.0 as usize] {
                let spilled = c.spill_roots();
                c.stack_map(call, &spilled);
            }
            let result = c.b.inst_results(call).first().copied();
            if !c.h.no_fail[func.0 as usize] {
                c.check_pending();
            }
            if let (Some(d), Some(r)) = (dst, result) {
                c.set(*d, r);
            }
        }
        Inst::CallHost { dst, host, args } => {
            let addr = c.raw_array(args);
            let h = c.i32c(*host as i64);
            let n = c.i32c(args.len() as i64);
            let r = c.rt1(Helper::CallHost, &[ctx, h, addr, n]);
            c.check_pending();
            if let Some(d) = dst {
                c.set_raw(*d, r);
            }
        }
        Inst::StrLen { dst, string } => {
            let s = c.get(*string);
            let len = c.b.ins().load(types::I32, mem(), s, AUX);
            c.set(*dst, len);
        }
        Inst::StrIndex { dst, string, index } => {
            // Inline for a one-byte string: the shared string of the unit.
            let s = c.get(*string);
            let x = c.get(*index);
            let slow = c.b.create_block();
            let join = c.b.create_block();
            c.b.append_block_param(join, types::I64);
            let (i, xf) = c.int_index(x, c.ty(*index) == MTy::F64);
            let unit = c.one_byte_unit(s, i, slow);
            let table =
                c.b.ins()
                    .load(types::I64, mem(), ctx, ctx_offset::UNIT_STRINGS);
            let wide = c.b.ins().uextend(types::I64, unit);
            let off = c.b.ins().ishl_imm_u(wide, 3);
            let at = c.b.ins().iadd(table, off);
            let r = c.b.ins().load(types::I64, mem(), at, 0);
            c.b.ins().jump(join, &[BlockArg::Value(r)]);

            c.b.set_cold_block(slow);
            c.b.switch_to_block(slow);
            let r = c.rt1(Helper::StrIndex, &[ctx, s, xf]);
            c.check_pending();
            c.b.ins().jump(join, &[BlockArg::Value(r)]);
            c.b.switch_to_block(join);
            let r = c.b.block_params(join)[0];
            c.set(*dst, r);
        }
        Inst::StrCodeUnit { dst, string, index } => {
            // Inline for a one-byte string and an integer index in bounds.
            let s = c.get(*string);
            let x = c.get(*index);
            let slow = c.b.create_block();
            let join = c.b.create_block();
            c.b.append_block_param(join, types::F64);
            let (i, _) = c.int_index(x, true);
            let unit = c.one_byte_unit(s, i, slow);
            let r = c.b.ins().fcvt_from_uint(types::F64, unit);
            c.b.ins().jump(join, &[BlockArg::Value(r)]);

            c.b.set_cold_block(slow);
            c.b.switch_to_block(slow);
            let r = c.rt1(Helper::StrCodeUnit, &[ctx, s, x]);
            c.b.ins().jump(join, &[BlockArg::Value(r)]);
            c.b.switch_to_block(join);
            let r = c.b.block_params(join)[0];
            c.set(*dst, r);
        }
        Inst::StrCodePointStr { dst, string, index } => {
            let s = c.get(*string);
            let i = c.get(*index);
            let r = c.rt1(Helper::StrCodePointStr, &[ctx, s, i]);
            c.check_pending();
            c.set(*dst, r);
        }
        Inst::StrCharLen { dst, string, index } => {
            let s = c.get(*string);
            let i = c.get(*index);
            let r = c.rt1(Helper::StrCharLen, &[ctx, s, i]);
            c.check_pending();
            c.set(*dst, r);
        }
        Inst::ToIndex { dst, src } => {
            // An `i32` integer converts there and back unchanged (NaN and
            // values out of range do not).
            let x = c.get(*src);
            // (Not an `i32` integer: -1, out of bounds.)
            let (r, exact) = c.exact_i32(x);
            let r = match exact {
                Some(e) => {
                    let none = c.i32c(-1);
                    c.b.ins().select(e, r, none)
                }
                None => r,
            };
            c.set(*dst, r);
        }
        Inst::ArrayNew {
            dst,
            elem,
            items,
            ty,
        } => {
            let addr = c.raw_array(items);
            let size = c.i32c(elem.size() as i64);
            let is_ref = c.i32c(elem.is_ref() as i64);
            let prim = c.i32c(elem.prim_tag() as i64);
            let n = c.i32c(items.len() as i64);
            let ty = c.i32c(*ty as i64);
            let a = c.rt1(Helper::ArrayNew, &[ctx, size, is_ref, prim, addr, n, ty]);
            c.set(*dst, a);
        }
        Inst::ArrayTag { array, ty } => {
            let a = c.get(*array);
            let ty = c.i32c(*ty as i64);
            c.rt(Helper::ArrayTag, &[ctx, a, ty]);
        }
        Inst::ArrayStoreCheck {
            array,
            index,
            value,
            ty,
        } => {
            let a = c.get(*array);
            let i = c.get(*index);
            let v = c.get(*value);
            // Fast path: a plain array or one of exactly this element type
            // accepts any value of it; otherwise the helper checks the value.
            let tid = c.b.ins().load(types::I32, mem(), a, 0);
            let base =
                c.b.ins()
                    .load(types::I32, mem(), ctx, ctx_offset::ARRAY_TYPES);
            let own = c.b.ins().iadd_imm_u(base, *ty as i64);
            let is_own = c.b.ins().icmp(IntCC::Equal, tid, own);
            let is_plain =
                c.b.ins()
                    .icmp_imm_u(IntCC::Equal, tid, tsl_runtime::ARRAY_TY as i64);
            let fast = c.b.ins().bor(is_own, is_plain);
            let slow = c.b.create_block();
            let done = c.b.create_block();
            c.b.set_cold_block(slow);
            c.b.ins().brif(fast, done, NO_ARGS, slow, NO_ARGS);
            c.b.switch_to_block(slow);
            let ty = c.i32c(*ty as i64);
            c.rt(Helper::ArrayStoreCheck, &[ctx, a, i, v, ty]);
            c.check_pending();
            c.b.ins().jump(done, NO_ARGS);
            c.b.switch_to_block(done);
        }
        Inst::ArrayLen { dst, array } => {
            let a = c.get(*array);
            let len = c.b.ins().load(types::I32, mem(), a, AUX);
            c.set(*dst, len);
        }
        Inst::ArrayGet {
            dst,
            array,
            index,
            elem,
            checked,
        } => {
            let a = c.get(*array);
            let i = c.get(*index);
            let missing = match elem {
                ElemKind::Ref | ElemKind::NullableRef => Some(tsl_runtime::UNDEFINED),
                ElemKind::F64 => Some(tsl_runtime::UNDEFINED_F64),
                ElemKind::Bool => Some(tsl_runtime::UNDEFINED_BOOL),
                _ => None,
            };
            match (*checked, missing) {
                (false, _) => {
                    let (_, addr) = c.elem_addr_for(*array, a, i, *elem);
                    let v = c.load_elem(*elem, addr, BODY);
                    c.set(*dst, v);
                }
                (true, None) => {
                    let oob = c.out_of_bounds(a, i);
                    let wide = c.b.ins().sextend(types::I64, i);
                    c.fail_call(oob, Helper::ArrayIndexFail, &[ctx, a, wide]);
                    let (_, addr) = c.elem_addr_for(*array, a, i, *elem);
                    let v = c.load_elem(*elem, addr, BODY);
                    c.set(*dst, v);
                }
                // Out of bounds: `undefined` in the element's representation.
                (true, Some(bits)) => {
                    let oob = c.out_of_bounds(a, i);
                    let load = c.b.create_block();
                    let absent = c.b.create_block();
                    let join = c.b.create_block();
                    c.b.ins().brif(oob, absent, NO_ARGS, load, NO_ARGS);
                    c.b.switch_to_block(load);
                    let (_, addr) = c.elem_addr_for(*array, a, i, *elem);
                    let v = c.load_elem(*elem, addr, BODY);
                    let ty = c.b.func.dfg.value_type(v);
                    c.b.append_block_param(join, ty);
                    c.b.ins().jump(join, &[ir::BlockArg::Value(v)]);
                    c.b.set_cold_block(absent);
                    c.b.switch_to_block(absent);
                    let m = if ty == types::F64 {
                        c.b.ins().f64const(f64::from_bits(bits))
                    } else {
                        c.b.ins().iconst(ty, bits as i64)
                    };
                    c.b.ins().jump(join, &[ir::BlockArg::Value(m)]);
                    c.b.switch_to_block(join);
                    let v = c.b.block_params(join)[0];
                    c.set(*dst, v);
                }
            }
        }
        Inst::ArraySet {
            array,
            index,
            value,
            elem,
            checked,
            ..
        } => {
            let a = c.get(*array);
            let i = c.get(*index);
            let v = c.get(*value);
            let need_barrier = elem.is_ref() && !c.is_nullish_const(*value);
            if !*checked {
                let (buf, addr) = c.elem_addr_for(*array, a, i, *elem);
                if need_barrier {
                    c.barrier(buf, v);
                }
                c.store_elem(*elem, v, addr, BODY);
            } else {
                let oob = c.out_of_bounds(a, i);
                let fast = c.b.create_block();
                let slow = c.b.create_block();
                let join = c.b.create_block();
                c.b.ins().brif(oob, slow, NO_ARGS, fast, NO_ARGS);
                c.b.switch_to_block(fast);
                let (buf, addr) = c.elem_addr(a, i, *elem);
                if need_barrier {
                    c.barrier(buf, v);
                }
                c.store_elem(*elem, v, addr, BODY);
                c.b.ins().jump(join, NO_ARGS);
                c.b.set_cold_block(slow);
                c.b.switch_to_block(slow);
                let raw = c.get_raw(*value);
                let wide = c.b.ins().sextend(types::I64, i);
                c.rt(Helper::ArraySetSlow, &[ctx, a, wide, raw]);
                c.check_pending();
                c.b.ins().jump(join, NO_ARGS);
                c.b.switch_to_block(join);
            }
        }
        Inst::ArrayPush {
            dst,
            array,
            value,
            elem,
            ..
        } => {
            // With spare capacity, store the element and bump the length;
            // otherwise the runtime grows the buffer.
            let a = c.get(*array);
            let v = c.get(*value);
            let need_barrier = elem.is_ref() && !c.is_nullish_const(*value);
            let len = c.b.ins().load(types::I32, mem(), a, AUX);
            let cap = c.b.ins().load(types::I32, mem(), a, ARRAY_CAP);
            let room = c.b.ins().icmp(IntCC::UnsignedLessThan, len, cap);
            let fast = c.b.create_block();
            let slow = c.b.create_block();
            let join = c.b.create_block();
            let new_len = c.b.append_block_param(join, types::I32);
            c.b.ins().brif(room, fast, NO_ARGS, slow, NO_ARGS);
            c.b.switch_to_block(fast);
            let (buf, addr) = c.elem_addr(a, len, *elem);
            if need_barrier {
                c.barrier(buf, v);
            }
            c.store_elem(*elem, v, addr, BODY);
            let next = c.b.ins().iadd_imm_u(len, 1);
            c.b.ins().store(mem(), next, a, AUX);
            c.b.ins().jump(join, &[BlockArg::Value(next)]);
            c.b.set_cold_block(slow);
            c.b.switch_to_block(slow);
            let raw = c.get_raw(*value);
            let r = c.rt1(Helper::ArrayPush, &[ctx, a, raw]);
            c.b.ins().jump(join, &[BlockArg::Value(r)]);
            c.b.switch_to_block(join);
            if let Some(d) = dst {
                c.set(*d, new_len);
            }
        }
        Inst::ArrayPop { dst, array, elem } => {
            let a = c.get(*array);
            let t = c.ty(*dst);
            let len = c.b.ins().load(types::I32, mem(), a, AUX);
            let fast = c.b.create_block();
            let slow = c.b.create_block();
            let join = c.b.create_block();
            let result = c.b.append_block_param(join, clif_ty(t));
            c.b.ins().brif(len, fast, NO_ARGS, slow, NO_ARGS);
            c.b.switch_to_block(fast);
            let last = c.b.ins().iadd_imm_s(len, -1);
            let (_, addr) = c.elem_addr(a, last, *elem);
            let v = c.load_elem(*elem, addr, BODY);
            // (Unused slots stay zero: the collector never sees stale
            // references.)
            let size = types::Type::int(elem.size() as u16 * 8).expect("an integer type");
            let zero = c.b.ins().iconst(size, 0);
            c.b.ins().store(mem(), zero, addr, BODY);
            c.b.ins().store(mem(), last, a, AUX);
            c.b.ins().jump(join, &[BlockArg::Value(v)]);
            // (An empty array: `undefined`.)
            c.b.set_cold_block(slow);
            c.b.switch_to_block(slow);
            let raw = c.rt1(Helper::ArrayPop, &[ctx, a]);
            c.check_pending();
            let v = from_raw(&mut c.b, t, raw);
            c.b.ins().jump(join, &[BlockArg::Value(v)]);
            c.b.switch_to_block(join);
            c.set(*dst, result);
        }
        Inst::NewObject { dst, class } => {
            let skip_zero = new_object_skip_zero(c, block, inst_idx, *dst, *class);
            let o = c.new_object(*class, skip_zero);
            c.set(*dst, o);
        }
        Inst::FieldGet {
            dst,
            object,
            offset,
            elem,
            ..
        } => {
            let o = c.get(*object);
            let v = c.load_elem(*elem, o, *offset as i32);
            c.set(*dst, v);
        }
        Inst::FieldSet {
            object,
            offset,
            value,
            elem,
            ..
        } => {
            let o = c.get(*object);
            let v = c.get(*value);
            if elem.is_ref() && !c.is_nullish_const(*value) && !c.fresh_objs.contains(object) {
                c.barrier(o, v);
            }
            c.store_elem(*elem, v, o, *offset as i32);
        }
        Inst::InstanceOf { dst, object, class }
            if c.tid_test(TypeTest::Class(*class)).is_some() =>
        {
            let o = c.get(*object);
            let ids = c
                .tid_test(TypeTest::Class(*class))
                .expect("a test of the type id");
            let r = c.has_type(o, &ids);
            c.set(*dst, r);
        }
        Inst::InstanceOf { dst, object, class } => {
            let o = c.get(*object);
            let k = c.i32c(*class as i64);
            let r = c.rt1(Helper::InstanceOf, &[ctx, o, k]);
            let r = c.nonzero(r);
            c.set(*dst, r);
        }
        Inst::IfaceGet {
            dst,
            object,
            iface,
            member,
            ..
        } => {
            let o = c.get(*object);
            let t = c.ty(*dst);
            let slow = c.b.create_block();
            let join = c.b.create_block();
            c.b.append_block_param(join, clif_ty(t));
            let at = c.iface_field(o, (*iface, *member), t, slow);
            let v = c.load_elem(field_elem(t), at, 0);
            c.b.ins().jump(join, &[BlockArg::Value(v)]);
            c.b.switch_to_block(slow);
            let i = c.i32c(*iface as i64);
            let mbr = c.i32c(*member as i64);
            let raw = c.rt1(Helper::IfaceGet, &[ctx, o, i, mbr]);
            c.check_pending();
            let v = from_raw(&mut c.b, t, raw);
            c.b.ins().jump(join, &[BlockArg::Value(v)]);
            c.b.switch_to_block(join);
            let v = c.b.block_params(join)[0];
            c.set(*dst, v);
        }
        Inst::IfaceSet {
            object,
            iface,
            member,
            value,
            ..
        } => {
            let o = c.get(*object);
            let t = c.ty(*value);
            let slow = c.b.create_block();
            let join = c.b.create_block();
            let at = c.iface_field(o, (*iface, *member), t, slow);
            let v = c.get(*value);
            let elem = field_elem(t);
            if elem.is_ref() && !c.is_nullish_const(*value) {
                c.barrier(o, v);
            }
            c.store_elem(elem, v, at, 0);
            c.b.ins().jump(join, NO_ARGS);
            c.b.switch_to_block(slow);
            let i = c.i32c(*iface as i64);
            let mbr = c.i32c(*member as i64);
            let raw = c.get_raw(*value);
            c.rt(Helper::IfaceSet, &[ctx, o, i, mbr, raw]);
            c.check_pending();
            c.b.ins().jump(join, NO_ARGS);
            c.b.switch_to_block(join);
        }
        Inst::BoxNew { dst, is_ref } => {
            let b = c.box_new(*is_ref);
            c.set(*dst, b);
        }
        Inst::BoxGet { dst, boxed } => {
            let b = c.get(*boxed);
            let raw = c.b.ins().load(types::I64, mem(), b, BODY);
            c.set_raw(*dst, raw);
        }
        Inst::UnboxPrim { dst, src } => {
            // `undefined` / `null` become those values in the primitive's
            // representation (0 for the integer kinds).
            let k = c.ty(*dst).prim().expect("a primitive");
            let u = tsl_runtime::missing_value(k.tag(), false).unwrap_or(0);
            let n = tsl_runtime::missing_value(k.tag(), true).unwrap_or(0);
            let b = c.get(*src);
            let nullish = c.is_nullish(b);
            let present = c.b.create_block();
            let missing = c.b.create_block();
            let join = c.b.create_block();
            c.b.append_block_param(join, types::I64);
            c.b.ins().brif(nullish, missing, NO_ARGS, present, NO_ARGS);
            c.b.set_cold_block(missing);
            c.b.switch_to_block(missing);
            let is_null = c.b.ins().icmp_imm_s(IntCC::Equal, b, NULL as i64);
            let uv = c.b.ins().iconst(types::I64, u as i64);
            let nv = c.b.ins().iconst(types::I64, n as i64);
            let m = c.b.ins().select(is_null, nv, uv);
            c.b.ins().jump(join, &[BlockArg::Value(m)]);
            c.b.switch_to_block(present);
            let raw = c.b.ins().load(types::I64, mem(), b, BODY);
            c.b.ins().jump(join, &[BlockArg::Value(raw)]);
            c.b.switch_to_block(join);
            let raw = c.b.block_params(join)[0];
            c.set_raw(*dst, raw);
        }
        Inst::BoxSet { boxed, value } => {
            let b = c.get(*boxed);
            let raw = c.get_raw(*value);
            if matches!(c.ty(*value), mir::MTy::Ref | mir::MTy::Str) && !c.is_nullish_const(*value)
            {
                c.barrier(b, raw);
            }
            c.b.ins().store(mem(), raw, b, BODY);
        }
        Inst::BoxPrim { dst, kind, src } => {
            let raw = c.get_raw(*src);
            let b = match c.prim_missing(*kind, raw) {
                // `undefined` / `null` box to themselves.
                Some((is_u, is_n)) => {
                    let miss = c.b.ins().bor(is_u, is_n);
                    let missing = c.b.create_block();
                    let present = c.b.create_block();
                    let join = c.b.create_block();
                    c.b.append_block_param(join, types::I64);
                    c.b.ins().brif(miss, missing, NO_ARGS, present, NO_ARGS);
                    c.b.set_cold_block(missing);
                    c.b.switch_to_block(missing);
                    let uv = c.b.ins().iconst(types::I64, UNDEFINED as i64);
                    let nv = c.b.ins().iconst(types::I64, NULL as i64);
                    let m = c.b.ins().select(is_n, nv, uv);
                    c.b.ins().jump(join, &[BlockArg::Value(m)]);
                    c.b.switch_to_block(present);
                    let b = c.box_prim(*kind, raw);
                    c.b.ins().jump(join, &[BlockArg::Value(b)]);
                    c.b.switch_to_block(join);
                    c.b.block_params(join)[0]
                }
                None => c.box_prim(*kind, raw),
            };
            c.set(*dst, b);
        }
        Inst::TypeTest { dst, src, test } if c.ty(*src).prim().is_some() => {
            let k = c.ty(*src).prim().expect("a primitive");
            let raw = c.get_raw(*src);
            let r = match (c.prim_missing(k, raw), *test) {
                (Some((is_u, _)), TypeTest::Undefined) => is_u,
                (Some((_, is_n)), TypeTest::Null) => is_n,
                (Some((is_u, is_n)), TypeTest::Nullish) => c.b.ins().bor(is_u, is_n),
                (Some((is_u, is_n)), t) if t.on_prim(k) => {
                    let miss = c.b.ins().bor(is_u, is_n);
                    c.b.ins().bxor_imm_u(miss, 1)
                }
                (_, test) => c.b.ins().iconst(types::I8, test.on_prim(k) as i64),
            };
            c.set(*dst, r);
        }
        Inst::TypeOf { dst, src } if c.ty(*src).prim().is_some() => {
            let k = c.ty(*src).prim().expect("a primitive");
            let raw = c.get_raw(*src);
            let kc = c.i32c(k.tag() as i64);
            let s = c.rt1(Helper::TypeOfPrim, &[ctx, kc, raw]);
            c.set(*dst, s);
        }
        Inst::TypeTest {
            dst,
            src,
            test: test @ (TypeTest::Null | TypeTest::Undefined | TypeTest::Nullish),
        } => {
            let v = c.get(*src);
            let r = match test {
                TypeTest::Null => c.b.ins().icmp_imm_s(IntCC::Equal, v, NULL as i64),
                TypeTest::Undefined => c.b.ins().icmp_imm_s(IntCC::Equal, v, UNDEFINED as i64),
                _ => c.is_nullish(v),
            };
            c.set(*dst, r);
        }
        Inst::TypeTest { dst, src, test } if c.tid_test(*test).is_some() => {
            let v = c.get(*src);
            let ids = c.tid_test(*test).expect("a test of the type id");
            let r = c.has_type(v, &ids);
            c.set(*dst, r);
        }
        Inst::TypeTest { dst, src, test } => {
            let v = c.get(*src);
            let (code, arg) = match *test {
                TypeTest::Null | TypeTest::Undefined | TypeTest::Nullish => {
                    unreachable!("tested inline")
                }
                TypeTest::Prim(k) => (tt::PRIM, k.tag() as i64),
                TypeTest::Number => (tt::NUMBER, 0),
                TypeTest::Str => (tt::STR, 0),
                TypeTest::Array => (tt::ARRAY, 0),
                TypeTest::RefArray => (tt::REF_ARRAY, 0),
                TypeTest::Function => (tt::FUNCTION, 0),
                TypeTest::TypeOf(t) => (tt::TYPE_OF, t as i64),
                TypeTest::FnType(t) => (tt::FN_TYPE, t as i64),
                TypeTest::Class(k) => (tt::CLASS, k as i64),
                TypeTest::Object => (tt::OBJECT, 0),
                TypeTest::Iface(i) => (tt::IFACE, i as i64),
            };
            let code = c.i32c(code as i64);
            let arg = c.i32c(arg);
            let r = c.rt1(Helper::TypeTest, &[ctx, v, code, arg]);
            let r = c.nonzero(r);
            c.set(*dst, r);
        }
        Inst::TypeOf { dst, src } => {
            let v = c.get(*src);
            let s = c.rt1(Helper::TypeOf, &[ctx, v]);
            c.set(*dst, s);
        }
        Inst::ValueEq {
            dst,
            lhs,
            rhs,
            equal,
        } => {
            let a = c.get(*lhs);
            let b = c.get(*rhs);
            let r = c.rt1(Helper::ValueEq, &[ctx, a, b]);
            let cc = if *equal {
                IntCC::NotEqual
            } else {
                IntCC::Equal
            };
            let r = c.b.ins().icmp_imm_s(cc, r, 0);
            c.set(*dst, r);
        }
        Inst::CheckedCast { dst, src, target } => {
            let v = c.get(*src);
            let join = c.b.create_block();
            c.b.append_block_param(join, types::I64);
            let slow = c.b.create_block();
            if let Some(kind) = c.h.casts[*target as usize] {
                // A box of exactly this primitive: take its value.
                let fast = c.b.create_block();
                let boxed = c.b.create_block();
                let present = c.is_object(v);
                c.b.ins().brif(present, boxed, NO_ARGS, slow, NO_ARGS);
                c.b.switch_to_block(boxed);
                let tid = c.b.ins().load(types::I32, mem(), v, 0);
                let base = c.b.ins().load(types::I32, mem(), ctx, ctx_offset::PRIM_BOX);
                let want = c.b.ins().iadd_imm_s(base, kind.tag() as i64);
                let same = c.b.ins().icmp(IntCC::Equal, tid, want);
                c.b.ins().brif(same, fast, NO_ARGS, slow, NO_ARGS);
                c.b.switch_to_block(fast);
                let raw = c.b.ins().load(types::I64, mem(), v, 8);
                c.b.ins().jump(join, &[BlockArg::Value(raw)]);
            } else {
                c.b.ins().jump(slow, NO_ARGS);
            }
            c.b.switch_to_block(slow);
            let k = c.i32c(*target as i64);
            let r = c.rt1(Helper::CheckedCast, &[ctx, v, k]);
            c.b.ins().jump(join, &[BlockArg::Value(r)]);
            c.b.switch_to_block(join);
            let r = c.b.block_params(join)[0];
            c.check_pending();
            c.set_raw(*dst, r);
        }
        Inst::DynGet {
            dst,
            object,
            name,
            ic,
        } => {
            let o = c.get(*object);
            let join = c.b.create_block();
            c.b.append_block_param(join, types::I64);
            let slow = c.b.create_block();
            // A dynamic object of the shape cached at this site.
            let (_, at) = c.dyn_slot_addr(o, *ic, slow);
            let v = c.load_elem(ElemKind::NullableRef, at, 0);
            c.b.ins().jump(join, &[BlockArg::Value(v)]);
            c.b.switch_to_block(slow);
            let n = c.i32c(name.0 as i64);
            let k = c.i32c(*ic as i64);
            let r = c.rt1(Helper::DynGet, &[ctx, o, n, k]);
            c.b.ins().jump(join, &[BlockArg::Value(r)]);
            c.b.switch_to_block(join);
            let r = c.b.block_params(join)[0];
            c.check_pending();
            c.set(*dst, r);
        }
        Inst::DynCall {
            dst,
            callee,
            name,
            args,
        } => {
            let mut all = vec![*callee];
            all.extend_from_slice(args);
            let addr = c.raw_array(&all);
            let k = c.i32c(name.map(|n| n.0 as i64).unwrap_or(u32::MAX as i64));
            let n = c.i32c(all.len() as i64);
            let r = c.rt1(Helper::DynCall, &[ctx, k, addr, n]);
            c.check_pending();
            c.set(*dst, r);
        }
        Inst::DictNew {
            dst,
            elem,
            keys,
            values,
        } => {
            let addr = c.raw_array(values);
            let size = c.i32c(elem.size() as i64);
            let is_ref = c.i32c(elem.is_ref() as i64);
            let prim = c.i32c(elem.prim_tag() as i64);
            let k = c.i32c(*keys as i64);
            let n = c.i32c(values.len() as i64);
            let r = c.rt1(Helper::DictNew, &[ctx, size, is_ref, prim, k, addr, n]);
            c.set(*dst, r);
        }
        Inst::DictGet { dst, dict, key } => {
            let d = c.get(*dict);
            let k = c.get(*key);
            let r = c.rt1(Helper::DictGet, &[ctx, d, k]);
            c.set(*dst, r);
        }
        Inst::DictSet { dict, key, value } => {
            let d = c.get(*dict);
            let k = c.get(*key);
            let v = c.get_raw(*value);
            c.rt(Helper::DictSet, &[ctx, d, k, v]);
        }
        Inst::DictDelete { dst, dict, key } | Inst::DictHas { dst, dict, key } => {
            let h = if matches!(inst, Inst::DictDelete { .. }) {
                Helper::DictDelete
            } else {
                Helper::DictHas
            };
            let d = c.get(*dict);
            let k = c.get(*key);
            let r = c.rt1(h, &[ctx, d, k]);
            let b = c.nonzero(r);
            c.set(*dst, b);
        }
        Inst::DictKeys { dst, dict } => {
            let d = c.get(*dict);
            let r = c.rt1(Helper::DictKeys, &[ctx, d]);
            c.set(*dst, r);
        }
        Inst::DynIndex { dst, object, index } => {
            let o = c.get(*object);
            let i = c.get(*index);
            let r = c.rt1(Helper::DynIndex, &[ctx, o, i]);
            c.check_pending();
            c.set(*dst, r);
        }
        Inst::CheckNonNull { src, op, key } => {
            use tsl_runtime::null_use as null_key;
            let v = c.get(*src);
            let is_null = c.is_nullish(v);
            let op = match op {
                mir::NullOp::Use => tsl_runtime::null_use::USE,
                mir::NullOp::Read => tsl_runtime::null_use::READ,
                mir::NullOp::Write => tsl_runtime::null_use::WRITE,
                mir::NullOp::Call => tsl_runtime::null_use::CALL,
            };
            let err = c.b.create_block();
            let ok = c.b.create_block();
            c.b.ins().brif(is_null, err, NO_ARGS, ok, NO_ARGS);
            c.b.set_cold_block(err);
            c.b.switch_to_block(err);
            let (k, name, index) = match *key {
                mir::NullKey::None => (null_key::KEY_NONE, 0, None),
                mir::NullKey::Name(s) => (null_key::KEY_NAME, s.0, None),
                mir::NullKey::Index(i) => (null_key::KEY_INDEX_F64, 0, Some(i)),
            };
            let index = match index {
                Some(i) if c.f.vars[i.0 as usize] == MTy::F64 => c.get(i),
                Some(i) => {
                    let x = c.get(i);
                    c.b.ins().fcvt_from_sint(types::F64, x)
                }
                None => c.b.ins().f64const(0.0),
            };
            let what = c.i32c((op | (k << 2)) as i64);
            let name = c.i32c(name as i64);
            c.rt(Helper::NullFail, &[ctx, v, what, name, index]);
            let loc = c.i32c(c.cur_loc as i64);
            c.b.ins().jump(c.err, &[ir::BlockArg::Value(loc)]);
            c.b.switch_to_block(ok);
        }
        Inst::CallVirtual { dst, slot, args } => {
            // vtables[class * vt_stride + slot]
            let obj = c.get_raw(args[0]);
            let (class, ok) = c.class_of(obj);
            let row = if c.h.vt_stride == 1 {
                class
            } else {
                c.b.ins().imul_imm_u(class, c.h.vt_stride as i64)
            };
            let i = c.b.ins().iadd_imm_s(row, *slot as i64);
            let func = c.table_func(ctx_offset::VTABLES, i, ok);
            let k = c.i32c(*slot as i64);
            c.call_dispatch(func, Helper::CallVirtual, &[k], args, *dst, false);
        }
        Inst::CallIface {
            dst,
            iface,
            method,
            args,
        } => {
            let params: Vec<types::Type> = args.iter().map(|a| clif_ty(c.ty(*a))).collect();
            let ret = dst.map(|d| clif_ty(c.ty(d)));
            let code = sig_code(&params, ret);
            let guarded = (code != 0)
                .then(|| c.h.iface_targets.get(&(*iface, *method)))
                .flatten()
                .filter(|targets| {
                    targets
                        .iter()
                        .all(|&(_, fid)| c.ids.contains(fid) && c.h.func_sigs[fid as usize] == code)
                });
            if let Some(targets) = guarded {
                // Polymorphic guarded direct dispatch (1..=4 implementing
                // classes): compare class id and invoke directly without
                // itable lookup or indirect call.
                let obj = c.get_raw(args[0]);
                let tid = c.b.ins().load(types::I32, mem(), obj, 0);
                let first =
                    c.b.ins()
                        .load(types::I32, mem(), ctx, ctx_offset::FIRST_CLASS);
                let class = c.b.ins().isub(tid, first);
                let join = c.b.create_block();
                if let Some(r) = ret {
                    c.b.append_block_param(join, r);
                }
                let mut vals = vec![ctx];
                for a in args {
                    vals.push(c.get(*a));
                }
                for &(cls, fid) in targets {
                    let hit = c.b.create_block();
                    let next = c.b.create_block();
                    let matches = c.b.ins().icmp_imm_u(IntCC::Equal, class, cls as i64);
                    c.b.ins().brif(matches, hit, NO_ARGS, next, NO_ARGS);

                    c.b.switch_to_block(hit);
                    let id = c.ids.get(fid).expect("callable");
                    let fref = c.m.declare_func_in_func(id, c.b.func);
                    let spilled = c.spill_roots();
                    let call = c.b.ins().call(fref, &vals);
                    c.stack_map(call, &spilled);
                    let result = c.b.inst_results(call).first().copied();
                    if !c.h.no_fail[fid as usize] {
                        c.check_pending();
                    }
                    if let Some(r) = result {
                        c.b.ins().jump(join, &[BlockArg::Value(r)]);
                    } else {
                        c.b.ins().jump(join, NO_ARGS);
                    }

                    c.b.switch_to_block(next);
                }
                // Cold fallback: dynamic or unexpected receiver goes through
                // the runtime helper.
                c.b.set_cold_block(c.b.current_block().expect("fallback block"));
                let iv = c.i32c(*iface as i64);
                let m = c.i32c(*method as i64);
                let addr = c.raw_array(args);
                let n = c.i32c(args.len() as i64);
                let r = c.rt1(Helper::CallIface, &[ctx, iv, m, addr, n]);
                c.check_pending();
                if let Some(d) = dst {
                    let t = c.ty(*d);
                    let typed = from_raw(&mut c.b, t, r);
                    c.b.ins().jump(join, &[BlockArg::Value(typed)]);
                } else {
                    c.b.ins().jump(join, NO_ARGS);
                }

                c.b.switch_to_block(join);
                if let Some(d) = dst {
                    let v = c.b.block_params(join)[0];
                    c.set(*d, v);
                }
            } else {
                // (See `VmCtx::itables`.)
                let obj = c.get_raw(args[0]);
                let (place, ok) = c.itable(obj, *iface);
                let i = place_at(c, place, *method);
                let func = c.table_func(ctx_offset::ITABLES, i, ok);
                let iv = c.i32c(*iface as i64);
                let m = c.i32c(*method as i64);
                c.call_dispatch(func, Helper::CallIface, &[iv, m], args, *dst, false);
            }
        }
        Inst::CallClosure { dst, args } => {
            let closure = c.get_raw(args[0]);
            let func = c.b.ins().load(types::I32, mem(), closure, AUX);
            c.call_dispatch(func, Helper::CallClosure, &[], args, *dst, true);
        }
        Inst::NewClosure {
            dst,
            func,
            captures,
        } => {
            let o = c.new_closure(*func, captures);
            c.set(*dst, o);
        }
        Inst::CaptureGet { dst, env, index } => {
            let e = c.get(*env);
            let raw = c.b.ins().load(types::I64, mem(), e, (8 + 8 * index) as i32);
            c.set_raw(*dst, raw);
        }
        Inst::CaptureSet { env, index, value } => {
            let e = c.get(*env);
            let raw = c.get_raw(*value);
            if matches!(c.ty(*value), mir::MTy::Ref | mir::MTy::Str) && !c.is_nullish_const(*value)
            {
                c.barrier(e, raw);
            }
            c.b.ins().store(mem(), raw, e, (8 + 8 * index) as i32);
        }
    }
    if !matches!(inst, Inst::Const { .. } | Inst::Copy { .. }) {
        if let Some(d) = inst.def() {
            c.known_const.remove(&d);
        }
    }
    match inst {
        Inst::NewObject { dst, .. } => {
            // `NewObject` may run a safepoint on its slow path (invalidating
            // previously fresh objects), after which `*dst` itself is fresh
            // (white or grey, never black).
            c.fresh_objs.clear();
            c.fresh_objs.insert(*dst);
        }
        Inst::Copy { dst, src } => {
            if c.fresh_objs.contains(src) {
                c.fresh_objs.insert(*dst);
            } else {
                c.fresh_objs.remove(dst);
            }
        }
        other => {
            if may_collect_inst(c.f, other, c.ids, &c.h.no_gc) {
                c.fresh_objs.clear();
            } else if let Some(d) = other.def() {
                c.fresh_objs.remove(&d);
            }
        }
    }
}

fn compare(c: &mut Ctx<'_, '_>, op: CmpOp, ty: MTy, a: Value, b: Value) -> Value {
    let int_cc = match op {
        CmpOp::Eq => IntCC::Equal,
        CmpOp::Ne => IntCC::NotEqual,
        CmpOp::Lt => IntCC::SignedLessThan,
        CmpOp::Le => IntCC::SignedLessThanOrEqual,
        CmpOp::Gt => IntCC::SignedGreaterThan,
        CmpOp::Ge => IntCC::SignedGreaterThanOrEqual,
    };
    match ty {
        MTy::F64 if matches!(op, CmpOp::Eq | CmpOp::Ne) => {
            let eq = c.f64_equal(a, b);
            if op == CmpOp::Eq {
                eq
            } else {
                c.b.ins().bxor_imm_u(eq, 1)
            }
        }
        MTy::F64 | MTy::F32 => {
            let cc = match op {
                CmpOp::Eq => FloatCC::Equal,
                CmpOp::Ne => FloatCC::NotEqual,
                CmpOp::Lt => FloatCC::LessThan,
                CmpOp::Le => FloatCC::LessThanOrEqual,
                CmpOp::Gt => FloatCC::GreaterThan,
                CmpOp::Ge => FloatCC::GreaterThanOrEqual,
            };
            c.b.ins().fcmp(cc, a, b)
        }
        MTy::Str if matches!(op, CmpOp::Eq | CmpOp::Ne) => {
            let eq = c.str_equal(a, b);
            if op == CmpOp::Eq {
                eq
            } else {
                c.b.ins().bxor_imm_u(eq, 1)
            }
        }
        MTy::Str => {
            let ord = c.rt1(Helper::StrCmp, &[a, b]);
            c.b.ins().icmp_imm_s(int_cc, ord, 0)
        }
        // References compare by identity.
        _ => c.b.ins().icmp(int_cc, a, b),
    }
}

/// `Math.*` on `x` (and `y`).
fn math(c: &mut Ctx<'_, '_>, op: mir::MathOp, x: Value, y: Value) -> Value {
    use mir::MathOp as M;
    match op {
        M::Sqrt => c.b.ins().sqrt(x),
        M::Floor => c.b.ins().floor(x),
        M::Ceil => c.b.ins().ceil(x),
        M::Trunc => c.b.ins().trunc(x),
        // (`+ 0` makes a NaN quiet, so that the payload of `undefined` in a
        // `number` slot does not pass through.)
        M::Abs => {
            let a = c.b.ins().fabs(x);
            let zero = c.b.ins().f64const(0.0);
            c.b.ins().fadd(a, zero)
        }
        // NaN-propagating, -0 below +0: as in JavaScript.
        M::Min => c.b.ins().fmin(x, y),
        M::Max => c.b.ins().fmax(x, y),
        _ => {
            let k = c.i32c(op as i64);
            c.rt1(Helper::Math, &[k, x, y])
        }
    }
}

/// `a op b` on `f64`s.
fn f64_arith(c: &mut Ctx<'_, '_>, op: BinOp, a: Value, b: Value) -> Value {
    let h = c.h;
    match op {
        BinOp::Add => c.b.ins().fadd(a, b),
        BinOp::Sub => c.b.ins().fsub(a, b),
        BinOp::Mul => c.b.ins().fmul(a, b),
        BinOp::Div => c.b.ins().fdiv(a, b),
        BinOp::Rem => c.call_helper(h.fmod, &[a, b]),
        BinOp::Pow => c.call_helper(h.pow, &[a, b]),
        _ => unreachable!("not an f64 operation"),
    }
}

fn binary(
    c: &mut Ctx<'_, '_>,
    op: BinOp,
    ty: MTy,
    lhs: mir::Var,
    rhs: mir::Var,
    a: Value,
    b: Value,
) -> Value {
    let float = matches!(ty, MTy::F64 | MTy::F32);
    let h = c.h;
    if ty == MTy::F64 {
        // `2.0 * x` and `x * 2.0` are bit-identical to `x + x` in IEEE-754
        // binary64 and avoid materializing `2.0` inside tight loops.
        let two = |v: mir::Var| matches!(c.known_const.get(&v), Some(Const::F64(v)) if *v == 2.0);
        return match op {
            BinOp::Mul if two(lhs) => c.b.ins().fadd(b, b),
            BinOp::Mul if two(rhs) => c.b.ins().fadd(a, a),
            _ => f64_arith(c, op, a, b),
        };
    }
    match op {
        BinOp::Add if float => c.b.ins().fadd(a, b),
        BinOp::Sub if float => c.b.ins().fsub(a, b),
        BinOp::Mul if float => c.b.ins().fmul(a, b),
        BinOp::Div if float => c.b.ins().fdiv(a, b),
        BinOp::Rem if ty == MTy::F32 => c.call_helper(h.fmodf, &[a, b]),
        BinOp::Pow if ty == MTy::F32 => {
            let a64 = c.b.ins().fpromote(types::F64, a);
            let b64 = c.b.ins().fpromote(types::F64, b);
            let r = c.call_helper(h.pow, &[a64, b64]);
            c.b.ins().fdemote(types::F32, r)
        }
        BinOp::Add => c.b.ins().iadd(a, b),
        BinOp::Sub => c.b.ins().isub(a, b),
        BinOp::Mul => c.b.ins().imul(a, b),
        BinOp::Div | BinOp::Rem => {
            let safe_const = matches!(
                c.known_const.get(&rhs),
                Some(Const::I32(k)) if *k != 0 && *k != -1
            ) || matches!(
                c.known_const.get(&rhs),
                Some(Const::I64(k)) if *k != 0 && *k != -1
            );
            if safe_const {
                return if op == BinOp::Div {
                    c.b.ins().sdiv(a, b)
                } else {
                    c.b.ins().srem(a, b)
                };
            }
            // Division by zero is an error; MIN / -1 wraps (as in the
            // interpreter) instead of trapping.
            let is_zero = c.b.ins().icmp_imm_s(IntCC::Equal, b, 0);
            let code = if op == BinOp::Div {
                pending::DIV_ZERO
            } else {
                pending::REM_ZERO
            };
            c.fail_if(is_zero, code);
            let int_ty = clif_ty(ty);
            let is_m1 = c.b.ins().icmp_imm_s(IntCC::Equal, b, -1);
            let one = c.b.ins().iconst(int_ty, 1);
            let safe = c.b.ins().select(is_m1, one, b);
            if op == BinOp::Div {
                let q = c.b.ins().sdiv(a, safe);
                let neg = c.b.ins().ineg(a);
                c.b.ins().select(is_m1, neg, q)
            } else {
                let r = c.b.ins().srem(a, safe);
                let z = c.b.ins().iconst(int_ty, 0);
                c.b.ins().select(is_m1, z, r)
            }
        }
        BinOp::Shl => c.b.ins().ishl(a, b),
        BinOp::Shr => c.b.ins().sshr(a, b),
        BinOp::UShr => c.b.ins().ushr(a, b),
        BinOp::And => c.b.ins().band(a, b),
        BinOp::Or => c.b.ins().bor(a, b),
        BinOp::Xor => c.b.ins().bxor(a, b),
        BinOp::Pow => unreachable!("`**` on integers"),
    }
}

fn convert(c: &mut Ctx<'_, '_>, op: ConvOp, src_ty: MTy, x: Value) -> Value {
    let ctx = c.ctx;
    let prim_to_str = |c: &mut Ctx<'_, '_>, kind: i64| {
        let raw = to_raw(&mut c.b, src_ty, x);
        let k = c.i32c(kind);
        c.rt1(Helper::PrimToStr, &[ctx, k, raw])
    };
    match op {
        ConvOp::I32ToI64 => c.b.ins().sextend(types::I64, x),
        ConvOp::I32ToF32 => c.b.ins().fcvt_from_sint(types::F32, x),
        ConvOp::I32ToF64 => c.b.ins().fcvt_from_sint(types::F64, x),
        ConvOp::I64ToI32 => c.b.ins().ireduce(types::I32, x),
        ConvOp::I64ToF32 => c.b.ins().fcvt_from_sint(types::F32, x),
        ConvOp::I64ToF64 => c.b.ins().fcvt_from_sint(types::F64, x),
        ConvOp::F32ToF64 => c.b.ins().fpromote(types::F64, x),
        ConvOp::F64ToF32 => c.b.ins().fdemote(types::F32, x),
        ConvOp::F64ToI32 => float_to_int(c, x, types::I32),
        ConvOp::F64ToI64 => float_to_int(c, x, types::I64),
        ConvOp::F32ToI32 => {
            let d = c.b.ins().fpromote(types::F64, x);
            float_to_int(c, d, types::I32)
        }
        ConvOp::F32ToI64 => {
            let d = c.b.ins().fpromote(types::F64, x);
            float_to_int(c, d, types::I64)
        }
        ConvOp::U32ToF64 => c.b.ins().fcvt_from_uint(types::F64, x),
        ConvOp::WrapU8 => c.b.ins().band_imm_u(x, 0xff),
        ConvOp::BoolToI32 => c.b.ins().uextend(types::I32, x),
        ConvOp::I32ToBool | ConvOp::I64ToBool => c.b.ins().icmp_imm_s(IntCC::NotEqual, x, 0),
        ConvOp::RefToBool => c.is_object(x),
        ConvOp::NullSafeAddr => {
            let object = c.is_object(x);
            let stand_in =
                c.b.ins()
                    .iconst(types::I64, tsl_runtime::NULL_SAFE_OBJECT.as_ptr() as i64);
            c.b.ins().select(object, x, stand_in)
        }
        ConvOp::F64ToBool | ConvOp::F32ToBool => {
            let z = if op == ConvOp::F64ToBool {
                c.b.ins().f64const(0.0)
            } else {
                c.b.ins().f32const(0.0)
            };
            // Ordered "not equal": false for NaN.
            c.b.ins().fcmp(FloatCC::OrderedNotEqual, x, z)
        }
        // Not empty; `null` and `undefined` are falsy.
        ConvOp::StrToBool => {
            let present = c.b.create_block();
            let join = c.b.create_block();
            c.b.append_block_param(join, types::I8);
            let no = c.b.ins().iconst(types::I8, 0);
            let nullish = c.is_nullish(x);
            c.b.ins()
                .brif(nullish, join, &[BlockArg::Value(no)], present, NO_ARGS);
            c.b.switch_to_block(present);
            let len = c.b.ins().load(types::I32, mem(), x, AUX);
            let t = c.b.ins().icmp_imm_s(IntCC::NotEqual, len, 0);
            c.b.ins().jump(join, &[BlockArg::Value(t)]);
            c.b.switch_to_block(join);
            c.b.block_params(join)[0]
        }
        ConvOp::UnionToBool => {
            let r = c.rt1(Helper::UnionTruthy, &[ctx, x]);
            c.nonzero(r)
        }
        ConvOp::UnionToStr => c.rt1(Helper::UnionToStr, &[ctx, x]),
        ConvOp::StrToF64 => c.rt1(Helper::StrToF64, &[x]),
        ConvOp::F64ToStr => prim_to_str(c, PrimKind::F64.tag() as i64),
        ConvOp::F32ToStr => prim_to_str(c, PrimKind::F32.tag() as i64),
        ConvOp::I32ToStr => prim_to_str(c, PrimKind::I32.tag() as i64),
        ConvOp::I64ToStr => prim_to_str(c, PrimKind::I64.tag() as i64),
        ConvOp::BoolToStr => prim_to_str(c, PrimKind::Bool.tag() as i64),
    }
}

/// JavaScript's `ToInt32` (or its 64-bit analogue) of an `f64`: truncation
/// toward zero, wrapping modulo 2^32 (2^64), 0 for NaN and infinities.
/// Values below 2^63 in magnitude are converted inline; others by a
/// helper.
fn float_to_int(c: &mut Ctx<'_, '_>, x: Value, ty: types::Type) -> Value {
    let h = c.h;
    if ty == types::I32 {
        // The saturating conversion is `ToInt32` unless it saturated
        // (`i32::MIN` or `i32::MAX`, where `r ^ (r >> 31)` is `i32::MAX`);
        // NaN becomes 0 either way.
        let r = c.b.ins().fcvt_to_sint_sat(types::I32, x);
        let sign = c.b.ins().sshr_imm_u(r, 31);
        let m = c.b.ins().bxor(r, sign);
        let sat = c.b.ins().icmp_imm_s(IntCC::Equal, m, i64::from(i32::MAX));
        let slow = c.b.create_block();
        let join = c.b.create_block();
        let out = c.b.append_block_param(join, ty);
        c.b.ins()
            .brif(sat, slow, NO_ARGS, join, &[BlockArg::Value(r)]);
        c.b.set_cold_block(slow);
        c.b.switch_to_block(slow);
        let v = c.call_helper(h.f64_to_i32, &[x]);
        c.b.ins().jump(join, &[BlockArg::Value(v)]);
        c.b.switch_to_block(join);
        return out;
    }
    let ax = c.b.ins().fabs(x);
    let limit = c.b.ins().f64const(9_223_372_036_854_775_808.0_f64);
    // False for NaN.
    let small = c.b.ins().fcmp(FloatCC::LessThan, ax, limit);
    let fast = c.b.create_block();
    let slow = c.b.create_block();
    let join = c.b.create_block();
    let r = c.b.append_block_param(join, ty);
    c.b.ins().brif(small, fast, NO_ARGS, slow, NO_ARGS);
    c.b.switch_to_block(fast);
    let t = c.b.ins().fcvt_to_sint_sat(types::I64, x);
    let t = if ty == types::I32 {
        c.b.ins().ireduce(types::I32, t)
    } else {
        t
    };
    c.b.ins().jump(join, &[BlockArg::Value(t)]);
    c.b.set_cold_block(slow);
    c.b.switch_to_block(slow);
    let id = if ty == types::I32 {
        h.f64_to_i32
    } else {
        h.f64_to_i64
    };
    let v = c.call_helper(id, &[x]);
    c.b.ins().jump(join, &[BlockArg::Value(v)]);
    c.b.switch_to_block(join);
    r
}

/// `trampoline(ctx, args) -> raw`: loads the raw arguments, calls the
/// function and returns its raw result.
pub(crate) fn trampoline(
    module: &mut JITModule,
    func: &mut ir::Function,
    fctx: &mut FunctionBuilderContext,
    f: &mir::Function,
    target: FuncId,
) {
    let mut b = FunctionBuilder::new(func, fctx);
    let entry = b.create_block();
    b.append_block_params_for_function_params(entry);
    b.switch_to_block(entry);
    let (ctx, args) = {
        let p = b.block_params(entry);
        (p[0], p[1])
    };
    let mut vals = vec![ctx];
    for (i, p) in f.params.iter().enumerate() {
        let raw = b.ins().load(types::I64, mem(), args, (i * 8) as i32);
        let t = f.vars[p.0 as usize];
        vals.push(from_raw(&mut b, t, raw));
    }
    let fref = module.declare_func_in_func(target, b.func);
    let call = b.ins().call(fref, &vals);
    let result = b.inst_results(call).first().copied();
    let raw = match (f.ret, result) {
        (Some(t), Some(r)) => to_raw(&mut b, t, r),
        _ => b.ins().iconst(types::I64, 0),
    };
    b.ins().return_(&[raw]);
    b.seal_all_blocks();
    b.finalize(module.target_config());
}

/// Identifies simple single-entry loops whose blocks never reallocate any array
/// buffer and plans preheader hoisting of `arr.buffer` into a Cranelift
/// `Variable`, avoiding repeated reloads across in-loop element stores.
#[allow(clippy::type_complexity)]
fn plan_loop_buf_hoisting(
    f: &mir::Function,
    b: &mut FunctionBuilder<'_>,
) -> (
    HashMap<usize, Vec<(mir::Var, Variable)>>,
    HashMap<(usize, mir::Var), Variable>,
) {
    let n = f.blocks.len();
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (bi, blk) in f.blocks.iter().enumerate() {
        match blk.term {
            Terminator::Jump(t) => preds[t.0 as usize].push(bi),
            Terminator::Branch { then, else_, .. } => {
                preds[then.0 as usize].push(bi);
                preds[else_.0 as usize].push(bi);
            }
            _ => {}
        }
    }

    let mut hoist_at_pre: HashMap<usize, Vec<(mir::Var, Variable)>> = HashMap::default();
    let mut hoisted_buf: HashMap<(usize, mir::Var), Variable> = HashMap::default();

    for head in 0..n {
        if preds[head].len() != 2 {
            continue;
        }
        let Terminator::Branch { then, else_, .. } = f.blocks[head].term else {
            continue;
        };
        let body = then.0 as usize;
        if body == head || body == else_.0 as usize || preds[body].as_slice() != [head] {
            continue;
        }
        let Terminator::Jump(cont_id) = f.blocks[body].term else {
            continue;
        };
        let cont = cont_id.0 as usize;
        if cont == head || cont == body || preds[cont].as_slice() != [body] {
            continue;
        }
        if f.blocks[cont].term != Terminator::Jump(mir::BlockId(head as u32)) {
            continue;
        }
        let pre = if preds[head][0] == cont {
            preds[head][1]
        } else if preds[head][1] == cont {
            preds[head][0]
        } else {
            continue;
        };
        if pre == head
            || pre == body
            || pre == cont
            || f.blocks[pre].term != Terminator::Jump(mir::BlockId(head as u32))
        {
            continue;
        }
        let loop_blocks = [head, body, cont];
        // Loop must not contain any instruction that can reallocate an array
        // buffer.
        let mut safe = true;
        let mut arrays = Vec::new();
        for &bi in &loop_blocks {
            for inst in &f.blocks[bi].insts {
                match *inst {
                    Inst::ArrayGet { array, .. }
                    | Inst::ArraySet {
                        array,
                        checked: false,
                        ..
                    } => {
                        if !arrays.contains(&array) {
                            arrays.push(array);
                        }
                    }
                    Inst::ArraySet { checked: true, .. }
                    | Inst::ArrayPush { .. }
                    | Inst::ArrayPop { .. }
                    | Inst::Call { .. }
                    | Inst::CallVirtual { .. }
                    | Inst::CallIface { .. }
                    | Inst::CallClosure { .. }
                    | Inst::CallHost { .. }
                    | Inst::DynCall { .. }
                    | Inst::IfaceGet { open: true, .. }
                    | Inst::IfaceSet { open: true, .. } => {
                        safe = false;
                        break;
                    }
                    Inst::Intrinsic { .. } if may_collect(f, inst) => {
                        safe = false;
                        break;
                    }
                    _ => {}
                }
            }
            if !safe {
                break;
            }
        }
        if !safe || arrays.is_empty() {
            continue;
        }
        // Only hoist arrays that are never reassigned within the loop.
        arrays.retain(|&arr| {
            !loop_blocks.iter().any(|&bi| {
                f.blocks[bi]
                    .insts
                    .iter()
                    .any(|inst| inst.def() == Some(arr))
            })
        });
        for arr in arrays {
            let var = b.declare_var(types::I64);
            hoist_at_pre.entry(pre).or_default().push((arr, var));
            for &bi in &loop_blocks {
                hoisted_buf.insert((bi, arr), var);
            }
        }
    }

    (hoist_at_pre, hoisted_buf)
}

/// Computes which 8-byte words (`bit k` = `[8 + 8*k .. 16 + 8*k)`) of a freshly
/// allocated object are completely overwritten by `FieldSet` instructions in
/// the same block before any read, safepoint, or potentially failing
/// instruction.
fn new_object_skip_zero(
    c: &Ctx<'_, '_>,
    block: &mir::Block,
    inst_idx: usize,
    dst: mir::Var,
    class: u32,
) -> u32 {
    if block.handler.is_some() {
        return 0;
    }
    let (size, _) = c.h.classes[class as usize];
    if size <= 8 || size > 256 {
        return 0;
    }
    let mut aliases = vec![dst];
    let mut written_bytes = [0u8; 32];
    for inst in &block.insts[inst_idx + 1..] {
        if may_collect_inst(c.f, inst, c.ids, &c.h.no_gc) {
            break;
        }
        match inst {
            Inst::Copy { dst: d, src } => {
                if aliases.contains(src) {
                    if !aliases.contains(d) {
                        aliases.push(*d);
                    }
                } else {
                    aliases.retain(|a| a != d);
                }
            }
            Inst::FieldSet {
                object,
                offset,
                value,
                elem,
                ..
            } if aliases.contains(object) && !aliases.contains(value) => {
                let start = *offset as usize;
                let end = start + elem.size() as usize;
                for b in start..end {
                    if b >= 8 {
                        let rel = b - 8;
                        let w = rel >> 3;
                        if w < 32 {
                            written_bytes[w] |= 1u8 << (rel & 7);
                        }
                    }
                }
            }
            other => {
                if !is_no_fail_inst(c.f, other) {
                    break;
                }
                let mut uses_alias = false;
                other.uses(|v| uses_alias |= aliases.contains(&v));
                if uses_alias {
                    break;
                }
                if let Some(d) = other.def() {
                    aliases.retain(|a| a != &d);
                }
            }
        }
    }
    let mut mask = 0u32;
    for (k, &bm) in written_bytes.iter().enumerate() {
        if bm == 0xFF {
            mask |= 1u32 << k;
        }
    }
    mask
}

/// The variables live across an instruction during which the collector
/// may run, or into an exception handler (whose error object is allocated).
fn rooted_vars(
    f: &mir::Function,
    live: &tsl_mir::live::Liveness,
    ids: &Callable,
    no_gc: &[bool],
) -> Vec<bool> {
    let mut rooted = vec![false; f.vars.len()];
    for (bi, block) in f.blocks.iter().enumerate() {
        let after =
            tsl_mir::live::live_after(block, &live.live_out[bi], live.handler_live[bi].as_ref());
        for (i, inst) in block.insts.iter().enumerate() {
            if may_collect_inst(f, inst, ids, no_gc) {
                let def = inst.def();
                for v in after[i].iter() {
                    if Some(v) != def {
                        rooted[v.0 as usize] = true;
                    }
                }
            }
        }
        if let Some(h) = &live.handler_live[bi] {
            for v in h.iter() {
                rooted[v.0 as usize] = true;
            }
        }
        if matches!(block.term, Terminator::Throw(_)) {
            for v in live.live_out[bi].iter() {
                rooted[v.0 as usize] = true;
            }
        }
    }
    rooted
}

/// Which functions of `batch` (and everything they directly call) can never
/// allocate or trigger garbage collection: sets them in `no_gc`, where
/// those compiled before are. (A call of a function that is not `callable`
/// goes through the runtime, which may.)
pub(crate) fn compute_no_gc(batch: &[(u32, mir::Function)], callable: &[bool], no_gc: &mut [bool]) {
    for (i, _) in batch {
        no_gc[*i as usize] = true;
    }
    loop {
        let mut changed = false;
        for (fi, f) in batch {
            let fi = *fi as usize;
            if !no_gc[fi] {
                continue;
            }
            let ok = f.blocks.iter().all(|b| {
                b.handler.is_none()
                    && !matches!(b.term, Terminator::Throw(_))
                    && b.insts.iter().all(|inst| match inst {
                        Inst::Call { func, .. } => {
                            callable[func.0 as usize] && no_gc[func.0 as usize]
                        }
                        _ => !may_collect(f, inst),
                    })
            });
            if !ok {
                no_gc[fi] = false;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
}

fn may_collect_inst(f: &mir::Function, inst: &Inst, ids: &Callable, no_gc: &[bool]) -> bool {
    match inst {
        Inst::Call { func, .. } if ids.contains(func.0) && no_gc[func.0 as usize] => false,
        _ => may_collect(f, inst),
    }
}

fn is_no_fail_inst(f: &mir::Function, inst: &Inst) -> bool {
    !inst.effects(f).may_fail
}

/// Whether the collector may run during a call of helper `h` (it may
/// allocate or call TypeScript code).
fn helper_may_collect(h: Helper) -> bool {
    h.takes_ctx()
        && !matches!(
            h,
            Helper::StrCodeUnit
                | Helper::NullFail
                | Helper::ArrayIndexFail
                | Helper::Tick
                | Helper::Shade
        )
}

/// Whether `f` is a leaf function that can never set `VmCtx::pending`.
pub(crate) fn is_no_fail(f: &mir::Function) -> bool {
    is_leaf(f)
        && f.blocks.iter().all(|b| {
            !matches!(b.term, Terminator::Throw(_) | Terminator::Unreachable)
                && b.insts.iter().all(|i| is_no_fail_inst(f, i))
        })
}

/// Whether `f` neither calls nor allocates, so the collector cannot run
/// while it is active: its references need no GC roots and it needs no
/// stack check. Errors it raises (bounds, `null`) may allocate, so it must
/// not catch them.
fn is_leaf(f: &mir::Function) -> bool {
    f.blocks.iter().all(|b| {
        b.handler.is_none()
            && !matches!(b.term, Terminator::Throw(_))
            && b.insts.iter().all(|i| !may_collect(f, i))
    })
}

/// Whether `op` is a byte memory read or write (translated inline).
fn is_bytes_op(op: mir::Intrinsic) -> bool {
    use mir::Intrinsic as I;
    matches!(
        op,
        I::BytesGetI8
            | I::BytesGetU8
            | I::BytesGetI16
            | I::BytesGetU16
            | I::BytesGetI32
            | I::BytesGetU32
            | I::BytesGetF32
            | I::BytesGetF64
            | I::BytesGetI64
            | I::BytesSet8
            | I::BytesSet16
            | I::BytesSet32
            | I::BytesSetF32
            | I::BytesSetF64
            | I::BytesSetI64
    )
}

/// Whether the collector may run during `inst` (it calls or allocates).
fn may_collect(f: &mir::Function, inst: &Inst) -> bool {
    let e = inst.effects(f);
    e.calls || e.allocates
}

/// The body of the stub through which generated code calls runtime helper
/// `helper`: records the stub's frame pointer in `VmCtx::exit_fp` (the
/// caller's frame pointer and return address follow from it), then calls
/// the helper with the same arguments.
pub(crate) fn exit_stub(
    module: &mut JITModule,
    func: &mut ir::Function,
    fctx: &mut FunctionBuilderContext,
    helper: FuncId,
) {
    let mut b = FunctionBuilder::new(func, fctx);
    let block = b.create_block();
    b.append_block_params_for_function_params(block);
    b.switch_to_block(block);
    let params = b.block_params(block).to_vec();
    let fp = b.ins().get_frame_pointer(types::I64);
    b.ins().store(mem(), fp, params[0], ctx_offset::EXIT_FP);
    let callee = module.declare_func_in_func(helper, b.func);
    let call = b.ins().call(callee, &params);
    let results = b.inst_results(call).to_vec();
    b.ins().return_(&results);
    b.seal_all_blocks();
    b.finalize(module.target_config());
}
