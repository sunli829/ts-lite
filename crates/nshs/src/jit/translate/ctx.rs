//! Emitting code: values, memory, calls and failures.

use cranelift_codegen::{
    ir,
    ir::{
        condcodes::{FloatCC, IntCC},
        types, AbiParam, BlockArg, InstBuilder, MemFlagsData, Signature, StackSlotData,
        StackSlotKind, Value,
    },
};
use cranelift_frontend::{FunctionBuilder, Switch, Variable};
use cranelift_jit::JITModule;
use cranelift_module::{FuncId, Module};

use super::{
    analysis::{fixed, helper_may_collect},
    TypeIds, NO_ARGS,
};
use crate::{
    diagnostics::map::{HashMap, HashSet},
    jit::{clif_ty, sig_code, Callable, Helpers},
    mir,
    mir::{class_tests::ClassTests, Const, ElemKind, Inst, MTy, PrimKind, TypeTest},
    runtime::{
        native::{ctx_offset, Helper},
        string, NULL,
    },
};

pub(super) struct Ctx<'a, 'b> {
    pub(super) b: FunctionBuilder<'b>,
    pub(super) m: &'a mut JITModule,
    pub(super) h: &'a Helpers,
    pub(super) ids: &'a Callable,
    pub(super) f: &'a mir::Function,
    pub(super) vars: Vec<Variable>,
    pub(super) blocks: Vec<ir::Block>,
    /// Where errors go from the current block: the block that returns
    /// after an error was recorded (`bail`), or the landing
    /// block of its exception handler.
    pub(super) err: ir::Block,
    /// Landing blocks per (handler block, variable receiving the error).
    pub(super) landings: HashMap<(u32, u32), ir::Block>,
    pub(super) ctx: Value,
    /// The frame's root slot and each reference variable's offset in it
    /// (none for leaf functions).
    pub(super) roots: Option<(ir::StackSlot, Vec<Option<u32>>)>,
    /// The variables live across the instruction being translated.
    pub(super) live_across: Option<crate::mir::live::VarSet>,
    /// Per-block known constants (cleared at every block boundary).
    pub(super) known_const: HashMap<mir::Var, Const>,
    /// The variables that are always one string literal, once asked for.
    pub(super) literals: Option<HashMap<mir::Var, mir::StrId>>,
    /// Variables holding a freshly allocated `NewObject` with no intervening
    /// safepoint in the current block (guaranteed non-black; write barriers
    /// on stores into them can be skipped).
    pub(super) fresh_objs: HashSet<mir::Var>,
    /// Packed `SourceLoc` bits for the MIR instruction/terminator being
    /// translated.
    pub(super) cur_loc: u32,
    /// The `boolean` variables that are always 0 or 1 ([`mir::plain_bools`]).
    pub(super) plain: Vec<bool>,
}

/// Byte offset of `aux` (the length of strings and arrays) in an object.
pub(super) const AUX: i32 = 4;

/// Byte offset of the first byte of a string, of an array's buffer
/// pointer, of the elements in a buffer, and of the value in a box.
pub(super) const BODY: i32 = 8;

/// Byte offset of an array's capacity (`u32`).
pub(super) const ARRAY_CAP: i32 = 16;

pub(super) fn mem() -> MemFlagsData {
    MemFlagsData::trusted()
}

/// The representation of an object's field of type `t`.
pub(super) fn field_elem(t: MTy) -> ElemKind {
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
pub(super) fn place_at(c: &mut Ctx<'_, '_>, place: Value, by: u32) -> Value {
    match by {
        0 => place,
        _ => c.b.ins().iadd_imm_s(place, by as i64),
    }
}

/// Converts a raw 64-bit value to a typed value.
pub(super) fn from_raw(b: &mut FunctionBuilder<'_>, t: MTy, raw: Value) -> Value {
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
pub(super) fn to_raw(b: &mut FunctionBuilder<'_>, t: MTy, v: Value) -> Value {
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

pub(super) fn zero(b: &mut FunctionBuilder<'_>, t: types::Type) -> Value {
    match t {
        types::F64 => b.ins().f64const(0.0),
        types::F32 => b.ins().f32const(0.0),
        t => b.ins().iconst(t, 0),
    }
}

impl Ctx<'_, '_> {
    /// The truth of boolean `v`: its low bit (`undefined` / `null` in a
    /// boolean slot are 2 / 4), or the value itself when it is 0 or 1.
    pub(crate) fn truth(&mut self, v: mir::Var) -> Value {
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
    pub(crate) fn f64_equal(&mut self, a: Value, b: Value) -> Value {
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
            .iadd_imm_s(x, -(crate::runtime::UNDEFINED_F64 as i64));
        let missing = self.b.ins().icmp_imm_u(IntCC::UnsignedLessThan, off, 2);
        let r = self.b.ins().band(same, missing);
        self.b.ins().jump(join, &[BlockArg::Value(r)]);
        self.b.switch_to_block(join);
        self.b.block_params(join)[0]
    }

    /// Whether raw primitive `raw` of kind `k` is `undefined` and whether
    /// it is `null` in the primitive's representation (`None` for the
    /// integer kinds, which cannot be).
    pub(crate) fn prim_missing(&mut self, k: PrimKind, raw: Value) -> Option<(Value, Value)> {
        let u = crate::runtime::missing_value(k.tag(), false)?;
        let n = crate::runtime::missing_value(k.tag(), true)?;
        let is_u = self.b.ins().icmp_imm_s(IntCC::Equal, raw, u as i64);
        let is_n = self.b.ins().icmp_imm_s(IntCC::Equal, raw, n as i64);
        Some((is_u, is_n))
    }

    pub(crate) fn ty(&self, v: mir::Var) -> MTy {
        self.f.vars[v.0 as usize]
    }

    pub(crate) fn get(&mut self, v: mir::Var) -> Value {
        self.b.use_var(self.vars[v.0 as usize])
    }

    pub(crate) fn set(&mut self, v: mir::Var, x: Value) {
        self.b.def_var(self.vars[v.0 as usize], x);
        if let Some((slot, offsets)) = &self.roots {
            if let Some(off) = offsets[v.0 as usize] {
                let slot = *slot;
                self.b.ins().stack_store(types::I64, x, slot, off as i32);
            }
        }
    }

    /// The raw form of a variable's value.
    pub(crate) fn get_raw(&mut self, v: mir::Var) -> Value {
        let t = self.ty(v);
        let x = self.get(v);
        to_raw(&mut self.b, t, x)
    }

    /// Assigns a raw value to a variable of any type.
    pub(crate) fn set_raw(&mut self, v: mir::Var, raw: Value) {
        let t = self.ty(v);
        let x = from_raw(&mut self.b, t, raw);
        self.set(v, x);
    }

    pub(crate) fn i32c(&mut self, x: i64) -> Value {
        self.b.ins().iconst(types::I32, x)
    }

    pub(crate) fn is_nullish_const(&self, v: mir::Var) -> bool {
        matches!(
            self.known_const.get(&v),
            Some(Const::Null | Const::Undefined)
        )
    }

    /// Allocates a closure object inline from its size-class allocation run,
    /// falling back to [`Helper::NewClosure`] when the run is exhausted.
    pub(crate) fn new_closure(&mut self, func: mir::FuncId, captures: &[mir::Var]) -> Value {
        let ctx = self.ctx;
        let size = 8 + 8 * captures.len();
        let Some(class) = (self.h.inline_alloc)
            .then(|| crate::gc::class_of(size))
            .flatten()
        else {
            let addr = self.raw_array(captures);
            let k = self.i32c(func.0 as i64);
            let n = self.i32c(captures.len() as i64);
            return self.rt1(Helper::NewClosure, &[ctx, k, addr, n]);
        };
        let scan = self.h.prog.captures_refs(func.0);
        let slot_size = crate::gc::CLASS_SIZES[class] as i64;
        let off = (crate::gc::run_index(class, scan) * size_of::<crate::gc::Run>()) as i32;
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
    pub(crate) fn box_new(&mut self, is_ref: bool) -> Value {
        let r = self.i32c(is_ref as i64);
        // `leaf_box_ty` is `PRIM_BOX - 2`, `ref_box_ty` is `PRIM_BOX - 1`.
        let tid_off = if is_ref { -1 } else { -2 };
        self.bump16(is_ref, tid_off, None, Helper::BoxNew, &[r])
    }

    /// Boxes a primitive value inline from the 16-byte noscan allocation run,
    /// falling back to [`Helper::BoxPrim`] when the run is exhausted.
    pub(crate) fn box_prim(&mut self, kind: PrimKind, raw: Value) -> Value {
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
        let off = (crate::gc::run_index(0, scan) * size_of::<crate::gc::Run>()) as i32;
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
    pub(crate) fn new_object(&mut self, class: u32, skip_zero: u32) -> Value {
        let ctx = self.ctx;
        let (size, scan) = self.h.prog.class(class);
        let size_class = crate::gc::class_of(size as usize);
        let Some(sc) = size_class.filter(|_| self.h.inline_alloc && size <= 256) else {
            let k = self.i32c(class as i64);
            return self.rt1(Helper::NewObject, &[ctx, k]);
        };
        let slot = crate::gc::CLASS_SIZES[sc] as i64;
        let off = (crate::gc::run_index(sc, scan) * size_of::<crate::gc::Run>()) as i32;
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
            let init = self.h.prog.class_init(class).find(|(o, _)| *o == at);
            let v = match init {
                Some((_, w)) => self.b.ins().iconst(types::I64, w as i64),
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
    pub(crate) fn dyn_slot_addr(&mut self, o: Value, ic: u32, slow: ir::Block) -> (Value, Value) {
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
    pub(crate) fn tid_test(&self, test: TypeTest) -> Option<Vec<TypeIds>> {
        use crate::runtime::string::{STR_ONE_TY, STR_SLICE_TY, STR_TWO_TY};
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
            TypeTest::Array => vec![
                ids(None, crate::runtime::ARRAY_TY, 1),
                ids(Some(ctx_offset::ARRAY_TYPES), 0, self.h.prog.n_array_types),
            ],
            TypeTest::Function => vec![ids(
                Some(ctx_offset::FIRST_CLASS),
                self.h.prog.n_classes(),
                self.h.prog.n_closures,
            )],
            TypeTest::Class(k) => {
                let mut out: Vec<TypeIds> = Vec::new();
                for &class in self.h.prog.instances.get(k as usize)? {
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

    /// Goes on by the class of the object a chain of class tests is of.
    pub(crate) fn class_jump(&mut self, chain: &ClassTests) {
        let v = self.get(chain.src);
        let other = self.blocks[chain.other.0 as usize];
        let object = self.b.create_block();
        let present = self.is_object(v);
        self.b.ins().brif(present, object, NO_ARGS, other, NO_ARGS);
        self.b.switch_to_block(object);
        let tid = self.b.ins().load(types::I32, mem(), v, 0);
        let first = ctx_offset::FIRST_CLASS;
        let first = self.b.ins().load(types::I32, fixed(), self.ctx, first);
        let class = self.b.ins().isub(tid, first);
        // (The one tested first is most expected.)
        let (expected, to) = chain.cases[0];
        let others = self.b.create_block();
        let is = (self.b.ins()).icmp_imm_s(IntCC::Equal, class, i64::from(expected));
        let to = self.blocks[to.0 as usize];
        self.b.ins().brif(is, to, NO_ARGS, others, NO_ARGS);
        self.b.switch_to_block(others);
        let instances = &self.h.prog.instances;
        let mut switch = Switch::new();
        for (class, to) in chain.targets(|c| &instances[c as usize]) {
            switch.set_entry(u128::from(class), self.blocks[to.0 as usize]);
        }
        switch.emit(&mut self.b, class, other);
    }

    /// Whether reference `v` is an object of one of the types `ids`.
    pub(crate) fn has_type(&mut self, v: Value, ids: &[TypeIds]) -> Value {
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
    pub(crate) fn class_of(&mut self, obj: Value) -> (Value, Value) {
        let ctx = self.ctx;
        let tid = self.b.ins().load(types::I32, mem(), obj, 0);
        let first = self
            .b
            .ins()
            .load(types::I32, fixed(), ctx, ctx_offset::FIRST_CLASS);
        let class = self.b.ins().isub(tid, first);
        let ok = self.b.ins().icmp_imm_u(
            IntCC::UnsignedLessThan,
            class,
            self.h.prog.n_classes() as i64,
        );
        let zero = self.i32c(0);
        let class = self.b.ins().select(ok, class, zero);
        (class, ok)
    }

    /// `table[i]` from the `u32` table at context offset `off` when `ok`,
    /// otherwise `u32::MAX`. `i` must be in bounds either way (it is
    /// computed from a clamped class index).
    pub(crate) fn table_func(&mut self, off: i32, i: Value, ok: Value) -> Value {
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
    pub(crate) fn itable(&mut self, obj: Value, iface: u32) -> (Value, Value) {
        let (class, ok) = self.class_of(obj);
        let row = self.table_entry(ctx_offset::ITABLES, class);
        let [slot, _] = self.h.prog.ifaces.get(iface);
        let slot = self.b.ins().iadd_imm_s(row, slot as i64);
        let owner = self.table_entry(ctx_offset::ITABLES, slot);
        let own = self.b.ins().icmp(IntCC::Equal, owner, class);
        let slot = self.b.ins().iadd_imm_s(slot, 1);
        let place = self.table_entry(ctx_offset::ITABLES, slot);
        (place, self.b.ins().band(ok, own))
    }

    /// The address of field `member` of interface `iface` in `obj`, in the
    /// current block; goes to `slow` when the object has no such field, or
    /// one of another representation than `t`'s.
    pub(crate) fn iface_field(
        &mut self,
        obj: Value,
        (iface, member): (u32, u32),
        t: MTy,
        slow: ir::Block,
    ) -> Value {
        let elem = field_elem(t);
        let (place, ok) = self.itable(obj, iface);
        let [_, n_methods] = self.h.prog.ifaces.get(iface);
        let i = place_at(self, place, n_methods + member);
        let code = self.table_entry(ctx_offset::ITABLES, i);
        // (The offset, when the kind is the expected one.)
        let kind = crate::runtime::native::field_kind(elem.size(), elem.is_ref());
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
    pub(crate) fn call_dispatch(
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
        // (`dst` keeps what it had when the call fails, for the handler.)
        let result = dst.map(|d| {
            let t = self.ty(d);
            (d, t, self.b.append_block_param(join, clif_ty(t)))
        });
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
            let mut sig = Signature::new(crate::jit::internal_call_conv(
                self.m.isa().default_call_conv(),
            ));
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
            let r = r.map(BlockArg::Value);
            self.b.ins().jump(join, r.as_slice());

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
        let r = result.map(|(_, t, _)| BlockArg::Value(from_raw(&mut self.b, t, r)));
        self.b.ins().jump(join, r.as_slice());

        self.b.set_cold_block(slow);
        self.b.switch_to_block(slow);
        let addr = self.raw_array(args);
        let n = self.i32c(args.len() as i64);
        let mut vals = vec![ctx];
        vals.extend_from_slice(leading);
        vals.push(addr);
        vals.push(n);
        let r = self.rt1(h, &vals);
        let r = result.map(|(_, t, _)| BlockArg::Value(from_raw(&mut self.b, t, r)));
        self.b.ins().jump(join, r.as_slice());

        self.b.switch_to_block(join);
        self.check_pending();
        if let Some((d, _, r)) = result {
            self.set(d, r);
        }
    }

    /// Records a pending error and continues at the error target.
    pub(crate) fn fail(&mut self, code: u32) {
        let c = self.i32c(code as i64);
        self.b.ins().store(mem(), c, self.ctx, ctx_offset::PENDING);
        let loc = self.i32c(self.cur_loc as i64);
        self.b.ins().jump(self.err, &[ir::BlockArg::Value(loc)]);
    }

    /// Branches to a fresh block that records `code` when `cond` is set;
    /// continues in another fresh block otherwise.
    pub(crate) fn fail_if(&mut self, cond: Value, code: u32) {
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
    pub(crate) fn fail_call(&mut self, cond: Value, h: Helper, args: &[Value]) {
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
    pub(crate) fn tick(&mut self) {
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
    pub(crate) fn check_pending(&mut self) {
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

    pub(crate) fn call_helper(&mut self, id: FuncId, args: &[Value]) -> Value {
        let fref = self.m.declare_func_in_func(id, self.b.func);
        let call = self.b.ins().call(fref, args);
        self.b.inst_results(call)[0]
    }

    /// Write barrier for storing reference `v` into heap object `container`:
    /// 1. Marks `container`'s page dirty in its `ArenaHeader` (remembered set
    ///    for generational sticky-mark minor GC; branchless, 5 instructions).
    /// 2. Shades `v` while an incremental major marking cycle is active.
    pub(crate) fn barrier(&mut self, container: Value, v: Value) {
        let mask = self
            .b
            .ins()
            .iconst(types::I64, !(crate::gc::ARENA_SIZE as i64 - 1));
        let arena = self.b.ins().band(container, mask);
        let off = self.b.ins().isub(container, arena);
        let page = self
            .b
            .ins()
            .ushr_imm_u(off, i64::from(crate::gc::PAGE_SHIFT));
        let dirty_addr = self.b.ins().iadd(arena, page);
        let one = self.b.ins().iconst(types::I8, 1);
        self.b
            .ins()
            .store(mem(), one, dirty_addr, crate::gc::ARENA_DIRTY_OFFSET as i32);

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

    pub(crate) fn rt(&mut self, h: Helper, args: &[Value]) -> Option<Value> {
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
    pub(crate) fn spill_roots(&mut self) -> Vec<u32> {
        let (Some((_, offsets)), Some(live)) = (&self.roots, &self.live_across) else {
            return Vec::new();
        };
        live.view()
            .iter()
            .filter_map(|v| offsets[v.0 as usize])
            .collect()
    }

    /// Records the stack map of `call`: the places listed by
    /// [`Ctx::spill_roots`].
    pub(crate) fn stack_map(&mut self, call: ir::Inst, spilled: &[u32]) {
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

    pub(crate) fn rt1(&mut self, h: Helper, args: &[Value]) -> Value {
        self.rt(h, args).expect("helper result")
    }

    /// A helper's `I32` result as a boolean.
    pub(crate) fn nonzero(&mut self, x: Value) -> Value {
        self.b.ins().icmp_imm_s(IntCC::NotEqual, x, 0)
    }

    /// Whether reference `v` is `null` or `undefined`.
    pub(crate) fn is_nullish(&mut self, v: Value) -> Value {
        self.b
            .ins()
            .icmp_imm_u(IntCC::UnsignedLessThanOrEqual, v, NULL as i64)
    }

    /// Whether reference `v` is an object (not `null` or `undefined`).
    pub(crate) fn is_object(&mut self, v: Value) -> Value {
        self.b
            .ins()
            .icmp_imm_u(IntCC::UnsignedGreaterThan, v, NULL as i64)
    }

    /// Stores raw values in a new stack array and returns its address.
    pub(crate) fn raw_array(&mut self, vars: &[mir::Var]) -> Value {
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

    pub(crate) fn load_elem(&mut self, elem: ElemKind, addr: Value, off: i32) -> Value {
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

    pub(crate) fn store_elem(&mut self, elem: ElemKind, v: Value, addr: Value, off: i32) {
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
    /// bounds), minus the buffer header.
    pub(crate) fn elem_addr(&mut self, arr: Value, index: Value, elem: ElemKind) -> (Value, Value) {
        let buf = self.b.ins().load(types::I64, mem(), arr, BODY);
        let wide = self.b.ins().uextend(types::I64, index);
        let off = match elem.size() {
            1 => wide,
            s => self.b.ins().imul_imm_u(wide, s as i64),
        };
        (buf, self.b.ins().iadd(buf, off))
    }

    /// The length of the string literal (an ASCII one) that `v` always is.
    pub(crate) fn literal_len(&mut self, v: mir::Var) -> Option<u32> {
        if !self.f.is_non_null(v) {
            return None;
        }
        let f = self.f;
        let literals = self.literals.get_or_insert_with(|| {
            let defs = mir::def_counts(f);
            let insts = f.blocks.iter().flat_map(|b| &b.insts);
            insts
                .filter_map(|i| match *i {
                    Inst::Const {
                        dst,
                        value: Const::Str(s),
                    } => (defs[dst.0 as usize] == 1).then_some((dst, s)),
                    _ => None,
                })
                .collect()
        });
        self.h.prog.literal_len(*literals.get(&v)?)
    }

    /// `a === b` (an `I8`) where `b` is an ASCII string literal of `len`
    /// units: [`Self::str_equal`] with what is known of it left out.
    /// `missing`: whether `a` may be `null` or `undefined`.
    pub(crate) fn is_literal(&mut self, a: Value, b: Value, len: u32, missing: bool) -> Value {
        let same = self.b.ins().icmp(IntCC::Equal, a, b);
        // (Strings of at most one unit up to `0xFF` are the shared ones.)
        if len <= 1 {
            return same;
        }
        let join = self.b.create_block();
        self.b.append_block_param(join, types::I8);
        let yes = self.b.ins().iconst(types::I8, 1);
        let no = self.b.ins().iconst(types::I8, 0);
        let object = self.b.create_block();
        let slow = self.b.create_block();
        self.b
            .ins()
            .brif(same, join, &[BlockArg::Value(yes)], object, NO_ARGS);

        self.b.switch_to_block(object);
        if missing {
            let nullish = self.is_nullish(a);
            let length = self.b.create_block();
            self.b
                .ins()
                .brif(nullish, join, &[BlockArg::Value(no)], length, NO_ARGS);
            self.b.switch_to_block(length);
        }
        let la = self.b.ins().load(types::I32, mem(), a, AUX);
        let differ = self.b.ins().icmp_imm_s(IntCC::NotEqual, la, len as i64);
        self.b
            .ins()
            .brif(differ, join, &[BlockArg::Value(no)], slow, NO_ARGS);

        self.b.set_cold_block(slow);
        self.b.switch_to_block(slow);
        let ord = self.rt1(Helper::StrCmp, &[a, b]);
        let eq = self.b.ins().icmp_imm_s(IntCC::Equal, ord, 0);
        self.b.ins().jump(join, &[BlockArg::Value(eq)]);

        self.b.switch_to_block(join);
        self.b.block_params(join)[0]
    }

    /// `a === b` on strings (an `I8`): decided inline when they are the
    /// same object, differ in length, or are both one-byte strings of one
    /// unit (which are always the shared ones); otherwise by the runtime.
    /// `missing`: whether `a` and `b` may be `null` or `undefined`.
    pub(crate) fn str_equal(&mut self, a: Value, b: Value, missing: (bool, bool)) -> Value {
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
        let lo = match missing {
            (true, true) => Some(self.b.ins().umin(a, b)),
            (true, false) => Some(a),
            (false, true) => Some(b),
            (false, false) => None,
        };
        if let Some(lo) = lo {
            let nullish = self.is_nullish(lo);
            let lengths = self.b.create_block();
            self.b
                .ins()
                .brif(nullish, join, &[BlockArg::Value(no)], lengths, NO_ARGS);
            self.b.switch_to_block(lengths);
        }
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
    pub(crate) fn exact_i32(&mut self, x: Value) -> (Value, Option<Value>) {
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
    pub(crate) fn int_index(&mut self, x: Value, is_f64: bool) -> (Value, Value) {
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
    pub(crate) fn one_byte_unit(&mut self, s: Value, index: Value, slow: ir::Block) -> Value {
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

    /// A `Bytes*` intrinsic inline: a bounds check (the runtime reports a
    /// range outside the array), then an unaligned load or store of the
    /// value, byte-swapped when big endian.
    pub(crate) fn bytes_op(
        &mut self,
        ctx: Value,
        op: mir::Intrinsic,
        args: &[mir::Var],
        dst: Option<mir::Var>,
    ) {
        use mir::Intrinsic as I;
        let n = crate::runtime::bytes::width(op);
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

    /// Whether `index` (an `I32`) is outside `0..length` of a string or
    /// array.
    pub(crate) fn out_of_bounds(&mut self, obj: Value, index: Value) -> Value {
        let len = self.b.ins().load(types::I32, mem(), obj, AUX);
        self.b
            .ins()
            .icmp(IntCC::UnsignedGreaterThanOrEqual, index, len)
    }
}
