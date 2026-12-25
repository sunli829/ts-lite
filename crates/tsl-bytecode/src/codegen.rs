//! MIR to bytecode.

use std::{collections::HashMap, fmt};

use tsl_mir::{self as mir, BinOp, CmpOp, Const, ElemKind, Inst, MTy, Terminator, UnOp};

use crate::{Class, ExtOp, Function, Handler, HostSig, LoopEntry, Op, Program, Reg, NO_REG};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodegenError(pub String);

impl fmt::Display for CodegenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CodegenError {}

/// Functions whose registers are allocated before their code is generated
/// (the allocations of a whole large program would take much memory).
const REGALLOC_BATCH: usize = 8192;

/// Generates bytecode for a whole program.
pub fn generate(prog: &mir::Program) -> Result<Program, CodegenError> {
    let mut consts = Consts::default();
    let mut funcs = Vec::with_capacity(prog.funcs.len());
    // (Registers on several threads; the code in order, sharing constants.)
    for batch in prog.funcs.chunks(REGALLOC_BATCH) {
        let allocs = tsl_diagnostics::timing::part("bytecode: regalloc", || {
            mir::par::map(batch, |_, f| crate::regalloc::allocate(f))
        });
        for (f, alloc) in batch.iter().zip(allocs) {
            funcs.push(gen_function(f, alloc, &mut consts)?);
        }
    }
    let n_ifaces = prog.n_ifaces;
    // Rows of the classes, then of the built-in types.
    let rows = prog.classes.len() + mir::BUILTIN_ROWS as usize + prog.array_types.len();
    let itable_index = crate::ItableIndex::new(
        rows,
        n_ifaces as usize,
        prog.itables
            .iter()
            .enumerate()
            .map(|(i, t)| (t.class, t.iface, i as u32)),
    );
    let mut itables = Vec::new();
    for t in &prog.itables {
        let mut fields = Vec::new();
        for &(off, elem) in &t.fields {
            // (Size 0: a property the class does not have, read by name.)
            fields.push(match off {
                mir::ABSENT_FIELD => (0, 0, false),
                _ => (field_offset("<itable>", off)?, elem.size(), elem.is_ref()),
            });
        }
        itables.push(crate::ITable {
            fields,
            methods: t.methods.iter().map(|f| f.0).collect(),
        });
    }
    if n_ifaces > u16::MAX as u32 {
        return Err(CodegenError("too many interfaces".into()));
    }
    Ok(Program {
        funcs,
        errors: prog.errors,
        n_ifaces,
        itables,
        itable_index,
        ifaces: prog.ifaces.clone(),
        array_types: prog.array_types.iter().map(|t| t.name.clone()).collect(),
        array_checks: prog
            .array_types
            .iter()
            .map(|t| (t.check, t.index_checks.clone()))
            .collect(),
        classes: prog
            .classes
            .iter()
            .map(|c| Class {
                name: c.name.clone(),
                kind: c.kind,
                parent: c.parent,
                size: c.size,
                ptr_offsets: c.ptr_offsets.clone(),
                vtable: c.vtable.iter().map(|f| f.0).collect(),
                fields: c
                    .field_names
                    .iter()
                    .zip(&c.fields)
                    .zip(&c.field_casts)
                    .map(|((n, (off, k)), cast)| (n.clone(), *off, *k, cast.clone()))
                    .collect(),
                methods: c.methods.clone(),
                init: c.initial_words(),
            })
            .collect(),
        consts: consts.list,
        strings: prog.strings.clone(),
        globals: prog.globals.clone(),
        init: prog.init.0,
        casts: prog.casts.clone(),
        types: prog.types.clone(),
        key_lists: prog
            .key_lists
            .iter()
            .map(|l| l.iter().map(|k| k.0).collect())
            .collect(),
        n_ics: prog.n_ics,
        source_files: prog.source_files.clone(),
        inline_locs: prog.inline_locs.clone(),
        hosts: prog
            .hosts
            .iter()
            .map(|h| HostSig {
                name: h.name.clone(),
                params: h.params.clone(),
                ret: h.ret,
            })
            .collect(),
    })
}

/// `x` as a narrower operand field, or an error naming `what` in function
/// `f` when it does not fit.
fn fit<T: TryFrom<usize>>(f: &mir::Function, x: usize, what: &str) -> Result<T, CodegenError> {
    T::try_from(x).map_err(|_| CodegenError(format!("in `{}`: too many {what} ({x})", f.name)))
}

fn gen_function(
    f: &mir::Function,
    alloc: crate::regalloc::RegAlloc,
    consts: &mut Consts,
) -> Result<Function, CodegenError> {
    if alloc.n_regs >= NO_REG as u32 {
        return Err(CodegenError(format!(
            "function `{}` needs {} registers; the limit is {}",
            f.name, alloc.n_regs, NO_REG
        )));
    }
    let reg = |v: mir::Var| -> Reg { alloc.map[v.0 as usize] };
    let const_bools = single_const_bools(f);
    let mut line_table: Vec<(u32, mir::SourceLoc)> = Vec::new();
    let mut null_sites: Vec<(u32, u8, u32)> = Vec::new();
    let mut record_loc = |pc: u32, loc: mir::SourceLoc| {
        if line_table.last().is_none_or(|&(_, prev)| prev != loc) {
            line_table.push((pc, loc));
        }
    };
    let mut block_start = vec![0u32; f.blocks.len()];
    let mut block_end = vec![0u32; f.blocks.len()];
    // (instruction index, target block) of jumps to patch.
    let mut fixups: Vec<(usize, usize)> = Vec::new();

    // Relative 16-bit jump offsets are safe whenever the total emitted code
    // stays well within i16::MAX (32,767 instructions).
    let est_ops: usize = f.blocks.iter().map(|b| b.insts.len() + 2).sum();
    let allow_rel_jumps = est_ops <= 30_000;

    let mut em = Emitter {
        f,
        map: &alloc.map,
        const_bools: &const_bools,
        consts,
        code: Vec::new(),
        ext: Vec::new(),
        arg_pool: Vec::new(),
    };

    for (bi, block) in f.blocks.iter().enumerate() {
        block_start[bi] = em.code.len() as u32;
        // Fuse a trailing `Compare` (and optionally a preceding `Const::I32`)
        // into `Terminator::Branch` when the boolean destination is not live
        // out.
        let (fused_cmp, fused_cmp_imm, end_inst) =
            fuse_branch_compare(block, &alloc.live.live_out[bi], allow_rel_jumps);
        let mut ii = 0usize;
        while ii < end_inst {
            // Peephole: `c = Const::I32(v); d = Add|Sub(I32, a, c)` ->
            // `AddI32Imm`.
            if ii + 1 < end_inst {
                if let Some((dst, a_var, imm)) =
                    add_imm_peephole(block, &alloc.live.live_out[bi], ii)
                {
                    let pc = em.code.len() as u32;
                    em.code.push(Op::AddI32Imm {
                        d: reg(dst),
                        a: reg(a_var),
                        imm,
                    });
                    record_loc(pc, block.loc_at(ii + 1));
                    ii += 2;
                    continue;
                }
            }
            let inst_pc = em.code.len() as u32;
            let inst_loc = block.loc_at(ii);
            let inst = &block.insts[ii];
            ii += 1;
            em.gen_inst(inst)?;
            if em.code.len() as u32 > inst_pc {
                record_loc(inst_pc, inst_loc);
            }
            // A null check followed by the one array or field instruction
            // that uses its object: the instruction checks (see
            // `Op::checks_null`).
            if let (Inst::CheckNonNull { src, .. }, true) =
                (inst, ii < end_inst && em.code.len() as u32 > inst_pc)
            {
                let next_pc = em.code.len();
                let check = em.code[next_pc - 1];
                em.gen_inst(&block.insts[ii])?;
                ii += 1;
                let fusable =
                    em.code.len() == next_pc + 1 && em.code[next_pc].checks_null(reg(*src));
                if let (Op::CheckNonNull { what, aux, .. }, true) = (check, fusable) {
                    em.code.remove(next_pc - 1);
                    null_sites.push((next_pc as u32 - 1, what, aux));
                } else if em.code.len() > next_pc {
                    record_loc(next_pc as u32, block.loc_at(ii - 1));
                }
            }
        }
        let next = bi + 1;
        let term_pc = em.code.len() as u32;
        gen_term(
            &mut em.code,
            &alloc.map,
            &block.term,
            next,
            (fused_cmp, fused_cmp_imm),
            &mut fixups,
        );
        if em.code.len() as u32 > term_pc {
            record_loc(term_pc, block.term_loc);
        }
        block_end[bi] = em.code.len() as u32;
    }
    let handlers = merge_handlers(f, &alloc.map, &block_start, &block_end);
    debug_assert!(null_sites.is_sorted_by_key(|s| s.0));
    let is_target = patch_jumps(&mut em.code, &handlers, fixups, &block_start);
    fuse_loop_backedges(&mut em.code, &is_target);
    let loops = loop_entries(&em.code, &block_start, &alloc);
    Ok(Function {
        dyn_sig: f.dyn_sig.clone(),
        name: f.name.clone(),
        n_regs: alloc.n_regs,
        n_params: f.params.len() as u32,
        param_tys: f.params.iter().map(|p| f.vars[p.0 as usize]).collect(),
        ret: f.ret,
        code: em.code,
        ext: em.ext,
        arg_pool: em.arg_pool,
        ptr_regs: alloc.ptr_regs,
        captures: f.captures.clone(),
        handlers,
        source: f.source,
        line_table,
        null_sites,
        loops,
    })
}

/// The fusion of the trailing compare of `block` into its branch:
/// `(fused_cmp, fused_cmp_imm, end_inst)`, the compare `(op, ty, lhs, rhs)` or
/// the compare with an immediate `(op, lhs, imm)` to fuse (at most one), and
/// the number of instructions to emit before the terminator.
#[allow(clippy::type_complexity)]
fn fuse_branch_compare(
    block: &mir::Block,
    live_out: &mir::live::VarSet,
    allow_rel_jumps: bool,
) -> (
    Option<(CmpOp, MTy, mir::Var, mir::Var)>,
    Option<(CmpOp, mir::Var, i16)>,
    usize,
) {
    let mut fused_cmp = if allow_rel_jumps {
        match (block.insts.last(), &block.term) {
            (
                Some(Inst::Compare {
                    dst,
                    op,
                    ty: ty @ (MTy::I32 | MTy::F64),
                    lhs,
                    rhs,
                }),
                Terminator::Branch { cond, .. },
            ) if cond == dst && !live_out.contains(*dst) => {
                let is_i32 = *ty == MTy::I32;
                let supported =
                    is_i32 || matches!(op, CmpOp::Lt | CmpOp::Le | CmpOp::Gt | CmpOp::Ge);
                supported.then_some((*op, *ty, *lhs, *rhs))
            }
            _ => None,
        }
    } else {
        None
    };
    let mut end_inst = if fused_cmp.is_some() {
        block.insts.len() - 1
    } else {
        block.insts.len()
    };
    // Try folding a trailing `Const::I32` immediately before the fused
    // `I32` comparison into `Jmp{Lt,Le,Ge,Gt}I32Imm`.
    let mut fused_cmp_imm: Option<(CmpOp, mir::Var, i16)> = None;
    if let Some((op, MTy::I32, lhs, rhs)) = fused_cmp {
        if matches!(op, CmpOp::Lt | CmpOp::Le | CmpOp::Gt | CmpOp::Ge) && end_inst >= 1 {
            if let Inst::Const {
                dst: c,
                value: Const::I32(v),
            } = block.insts[end_inst - 1]
            {
                if let Ok(imm) = i16::try_from(v) {
                    if !live_out.contains(c) && lhs != rhs {
                        if rhs == c {
                            fused_cmp_imm = Some((op, lhs, imm));
                            fused_cmp = None;
                            end_inst -= 1;
                        } else if lhs == c {
                            let swapped = match op {
                                CmpOp::Lt => CmpOp::Gt,
                                CmpOp::Le => CmpOp::Ge,
                                CmpOp::Gt => CmpOp::Lt,
                                CmpOp::Ge => CmpOp::Le,
                                _ => unreachable!(),
                            };
                            fused_cmp_imm = Some((swapped, rhs, imm));
                            fused_cmp = None;
                            end_inst -= 1;
                        }
                    }
                }
            }
        }
    }
    (fused_cmp, fused_cmp_imm, end_inst)
}

/// The peephole `c = Const::I32(v); d = Add|Sub(I32, a, c)` at `ii` in `block`
/// (with `c` dead after it) as `AddI32Imm` operands `(d, a, imm)`.
fn add_imm_peephole(
    block: &mir::Block,
    live_out: &mir::live::VarSet,
    ii: usize,
) -> Option<(mir::Var, mir::Var, i16)> {
    if let (
        Inst::Const {
            dst: c,
            value: Const::I32(v),
        },
        Inst::Binary {
            dst,
            op: op @ (BinOp::Add | BinOp::Sub),
            ty: MTy::I32,
            lhs,
            rhs,
        },
    ) = (&block.insts[ii], &block.insts[ii + 1])
    {
        if is_dead_after_inst(block, live_out, ii + 1, *c) {
            let fused = match op {
                BinOp::Add if rhs == c && lhs != c => i16::try_from(*v).ok().map(|imm| (*lhs, imm)),
                BinOp::Add if lhs == c && rhs != c => i16::try_from(*v).ok().map(|imm| (*rhs, imm)),
                BinOp::Sub if rhs == c && lhs != c => v
                    .checked_neg()
                    .and_then(|n| i16::try_from(n).ok())
                    .map(|imm| (*lhs, imm)),
                _ => None,
            };
            return fused.map(|(a_var, imm)| (*dst, a_var, imm));
        }
    }
    None
}

/// Emits the terminator `term` of the block before block `next`, with the
/// fused compare (see [`fuse_branch_compare`]); records the jumps to patch in
/// `fixups`.
#[allow(clippy::type_complexity)]
fn gen_term(
    code: &mut Vec<Op>,
    map: &[Reg],
    term: &Terminator,
    next: usize,
    fused: (
        Option<(CmpOp, MTy, mir::Var, mir::Var)>,
        Option<(CmpOp, mir::Var, i16)>,
    ),
    fixups: &mut Vec<(usize, usize)>,
) {
    let (fused_cmp, fused_cmp_imm) = fused;
    let reg = |v: mir::Var| -> Reg { map[v.0 as usize] };
    match term {
        Terminator::Jump(t) => {
            if t.0 as usize != next {
                fixups.push((code.len(), t.0 as usize));
                code.push(Op::Jmp { t: 0 });
            }
        }
        Terminator::Branch { cond, then, else_ } => {
            if let Some((op, a_var, imm)) = fused_cmp_imm {
                let a = reg(a_var);
                if then.0 as usize == next {
                    fixups.push((code.len(), else_.0 as usize));
                    code.push(jmp_cmp_imm(op, a, imm, false));
                } else {
                    fixups.push((code.len(), then.0 as usize));
                    code.push(jmp_cmp_imm(op, a, imm, true));
                    if else_.0 as usize != next {
                        fixups.push((code.len(), else_.0 as usize));
                        code.push(Op::Jmp { t: 0 });
                    }
                }
            } else if let Some((op, ty, lhs, rhs)) = fused_cmp {
                let (a, b) = (reg(lhs), reg(rhs));
                if then.0 as usize == next {
                    fixups.push((code.len(), else_.0 as usize));
                    code.push(jmp_cmp(op, ty, a, b, false));
                } else {
                    fixups.push((code.len(), then.0 as usize));
                    code.push(jmp_cmp(op, ty, a, b, true));
                    if else_.0 as usize != next {
                        fixups.push((code.len(), else_.0 as usize));
                        code.push(Op::Jmp { t: 0 });
                    }
                }
            } else {
                let c = reg(*cond);
                if then.0 as usize == next {
                    fixups.push((code.len(), else_.0 as usize));
                    code.push(Op::JmpIfNot { c, t: 0 });
                } else {
                    fixups.push((code.len(), then.0 as usize));
                    code.push(Op::JmpIf { c, t: 0 });
                    if else_.0 as usize != next {
                        fixups.push((code.len(), else_.0 as usize));
                        code.push(Op::Jmp { t: 0 });
                    }
                }
            }
        }
        Terminator::Return(Some(v)) => code.push(Op::Ret { s: reg(*v) }),
        Terminator::Return(None) => code.push(Op::RetVoid),
        Terminator::Throw(v) => code.push(Op::Throw { s: reg(*v) }),
        Terminator::Unreachable => code.push(Op::Unreachable),
    }
}

/// The exception handler ranges of `f` (merging adjacent ranges with the same
/// target), from the code range of each block.
fn merge_handlers(
    f: &mir::Function,
    map: &[Reg],
    block_start: &[u32],
    block_end: &[u32],
) -> Vec<Handler> {
    let reg = |v: mir::Var| -> Reg { map[v.0 as usize] };
    let mut handlers: Vec<Handler> = Vec::new();
    for (bi, block) in f.blocks.iter().enumerate() {
        let Some((target, var)) = block.handler else {
            continue;
        };
        let h = Handler {
            start: block_start[bi],
            end: block_end[bi],
            target: block_start[target.0 as usize],
            reg: reg(var),
        };
        if h.start == h.end {
            continue;
        }
        match handlers.last_mut() {
            Some(last) if last.end == h.start && last.target == h.target && last.reg == h.reg => {
                last.end = h.end;
            }
            _ => handlers.push(h),
        }
    }
    handlers
}

/// Patches the jumps in `fixups` to their target blocks; returns which
/// instructions are jump or handler targets.
fn patch_jumps(
    code: &mut [Op],
    handlers: &[Handler],
    fixups: Vec<(usize, usize)>,
    block_start: &[u32],
) -> Vec<bool> {
    let mut is_target = vec![false; code.len()];
    for h in handlers {
        if (h.start as usize) < is_target.len() {
            is_target[h.start as usize] = true;
        }
        if (h.end as usize) < is_target.len() {
            is_target[h.end as usize] = true;
        }
        if (h.target as usize) < is_target.len() {
            is_target[h.target as usize] = true;
        }
    }
    for (at, block) in fixups {
        let target = block_start[block];
        if (target as usize) < is_target.len() {
            is_target[target as usize] = true;
        }
        match &mut code[at] {
            Op::Jmp { t } | Op::JmpIf { t, .. } | Op::JmpIfNot { t, .. } => *t = target,
            Op::JmpLtI32 { rel, .. }
            | Op::JmpLeI32 { rel, .. }
            | Op::JmpGeI32 { rel, .. }
            | Op::JmpGtI32 { rel, .. }
            | Op::JmpEqI32 { rel, .. }
            | Op::JmpNeI32 { rel, .. }
            | Op::JmpLtF64 { rel, .. }
            | Op::JmpNotLtF64 { rel, .. }
            | Op::JmpLeF64 { rel, .. }
            | Op::JmpNotLeF64 { rel, .. }
            | Op::JmpLtI32Imm { rel, .. }
            | Op::JmpLeI32Imm { rel, .. }
            | Op::JmpGeI32Imm { rel, .. }
            | Op::JmpGtI32Imm { rel, .. } => {
                let delta = target as isize - (at as isize + 1);
                *rel = i16::try_from(delta).expect("relative jump exceeds i16 range");
            }
            _ => unreachable!("fixup on a non-jump"),
        }
    }
    is_target
}

/// The code of a function being generated by [`gen_function`], with what
/// instruction selection needs.
struct Emitter<'a> {
    f: &'a mir::Function,
    /// The register of each MIR variable.
    map: &'a [Reg],
    /// The variables that hold a single boolean constant.
    const_bools: &'a HashMap<mir::Var, bool>,
    /// The constant pool of the program.
    consts: &'a mut Consts,
    code: Vec<Op>,
    ext: Vec<ExtOp>,
    arg_pool: Vec<Reg>,
}

impl Emitter<'_> {
    /// Selects the bytecode instruction(s) for one MIR instruction.
    fn gen_inst(&mut self, inst: &Inst) -> Result<(), CodegenError> {
        match inst {
            Inst::Const { .. }
            | Inst::Copy { .. }
            | Inst::Intrinsic { .. }
            | Inst::Math { .. }
            | Inst::Unary { .. }
            | Inst::Binary { .. }
            | Inst::Compare { .. }
            | Inst::Convert { .. }
            | Inst::Concat { .. }
            | Inst::GlobalGet { .. }
            | Inst::GlobalSet { .. }
            | Inst::ToIndex { .. } => self.gen_scalar(inst),
            Inst::Call { .. }
            | Inst::CallVirtual { .. }
            | Inst::DynCall { .. }
            | Inst::CallClosure { .. }
            | Inst::CallIface { .. }
            | Inst::CallHost { .. } => self.gen_call(inst),
            Inst::StrLen { .. }
            | Inst::StrIndex { .. }
            | Inst::StrCodeUnit { .. }
            | Inst::StrCodePointStr { .. }
            | Inst::StrCharLen { .. }
            | Inst::ArrayNew { .. }
            | Inst::ArrayTag { .. }
            | Inst::ArrayStoreCheck { .. }
            | Inst::ArrayLen { .. }
            | Inst::ArrayGet { .. }
            | Inst::ArraySet { .. }
            | Inst::ArrayPush { .. }
            | Inst::ArrayPop { .. } => self.gen_string_array(inst),
            Inst::NewObject { .. }
            | Inst::FieldGet { .. }
            | Inst::FieldSet { .. }
            | Inst::BoxNew { .. }
            | Inst::BoxGet { .. }
            | Inst::BoxSet { .. }
            | Inst::CaptureGet { .. }
            | Inst::CaptureSet { .. }
            | Inst::NewClosure { .. }
            | Inst::BoxPrim { .. }
            | Inst::UnboxPrim { .. } => self.gen_object(inst),
            Inst::TypeTest { .. }
            | Inst::TypeOf { .. }
            | Inst::ValueEq { .. }
            | Inst::CheckNonNull { .. }
            | Inst::CheckedCast { .. }
            | Inst::DynGet { .. }
            | Inst::DictNew { .. }
            | Inst::DictGet { .. }
            | Inst::DictSet { .. }
            | Inst::DictDelete { .. }
            | Inst::DictHas { .. }
            | Inst::DictKeys { .. }
            | Inst::DynIndex { .. }
            | Inst::InstanceOf { .. }
            | Inst::IfaceGet { .. }
            | Inst::IfaceSet { .. } => self.gen_dynamic(inst),
        }
    }
    /// Selects the instruction for a constant, copy, arithmetic, comparison,
    /// conversion, concatenation or global access.
    fn gen_scalar(&mut self, inst: &Inst) -> Result<(), CodegenError> {
        let (f, map, const_bools) = (self.f, self.map, self.const_bools);
        let consts = &mut *self.consts;
        let (code, ext, arg_pool) = (&mut self.code, &mut self.ext, &mut self.arg_pool);
        let reg = |v: mir::Var| -> Reg { map[v.0 as usize] };
        let pool = |regs: &[mir::Var], arg_pool: &mut Vec<Reg>| -> u32 {
            let start = arg_pool.len() as u32;
            arg_pool.extend(regs.iter().map(|&v| reg(v)));
            start
        };
        let push_ext = |ext: &mut Vec<ExtOp>, op: ExtOp| -> Op {
            let idx = ext.len() as u32;
            ext.push(op);
            Op::Ext { idx }
        };
        match inst {
            Inst::Const { dst, value } => {
                let d = reg(*dst);
                code.push(match *value {
                    Const::Bool(b) => Op::ConstI32 { d, v: b as i32 },
                    Const::I32(v) => Op::ConstI32 { d, v },
                    Const::I64(v) => const_k(consts, d, v as u64),
                    Const::F64(v) => const_k(consts, d, v.to_bits()),
                    Const::F32(v) => const_k(consts, d, v.to_bits() as u64),
                    Const::Str(s) => Op::ConstStr { d, s: s.0 },
                    Const::Null => Op::ConstI32 {
                        d,
                        v: tsl_runtime::NULL as i32,
                    },
                    Const::Undefined => Op::ConstI32 {
                        d,
                        v: tsl_runtime::UNDEFINED as i32,
                    },
                });
            }
            Inst::Copy { dst, src } => {
                let (d, s) = (reg(*dst), reg(*src));
                if d != s {
                    code.push(Op::Mov { d, s });
                }
            }
            Inst::Intrinsic { dst, op, args }
                if (dst.is_some() || is_bytes_store(*op))
                    && bytes_inst(*op, args, const_bools).is_some() =>
            {
                let kind = bytes_inst(*op, args, const_bools).expect("checked");
                code.push(match (op, dst) {
                    (mir::Intrinsic::BytesElemIndex, Some(d)) => Op::ElemIndex {
                        d: reg(*d),
                        i: reg(args[0]),
                        len: reg(args[1]),
                    },
                    (mir::Intrinsic::BytesElemSlot, Some(d)) => Op::ElemSlot {
                        d: reg(*d),
                        i: reg(args[0]),
                        len: reg(args[1]),
                    },
                    (op, Some(d)) if !is_bytes_store(*op) => Op::BytesGet {
                        d: reg(*d),
                        b: reg(args[0]),
                        o: reg(args[1]),
                        kind,
                    },
                    _ => Op::BytesSet {
                        b: reg(args[0]),
                        o: reg(args[1]),
                        v: reg(args[2]),
                        kind,
                    },
                });
            }
            Inst::Intrinsic { dst, op, args } => {
                if args.len() > crate::MAX_INTRINSIC_ARGS {
                    return Err(CodegenError(format!(
                        "in `{}`: too many intrinsic operands ({})",
                        f.name,
                        args.len()
                    )));
                }
                let n = args.len() as u8;
                let args = pool(args, arg_pool);
                code.push(push_ext(
                    ext,
                    ExtOp::Intrinsic {
                        d: dst.map(reg).unwrap_or(NO_REG),
                        op: *op,
                        args,
                        n,
                    },
                ));
            }
            Inst::Math { dst, op, a, b } => code.push(Op::Math {
                d: reg(*dst),
                op: *op,
                a: reg(*a),
                b: reg(*b),
            }),
            Inst::Unary { dst, op, ty, src } => {
                let (d, s) = (reg(*dst), reg(*src));
                code.push(match (op, ty) {
                    (UnOp::Neg, MTy::I32) => Op::NegI32 { d, s },
                    (UnOp::Neg, MTy::I64) => Op::NegI64 { d, s },
                    (UnOp::Neg, MTy::F64) => Op::NegF64 { d, s },
                    (UnOp::Neg, MTy::F32) => Op::NegF32 { d, s },
                    (UnOp::BitNot, MTy::I32) => Op::BitNotI32 { d, s },
                    (UnOp::BitNot, MTy::I64) => Op::BitNotI64 { d, s },
                    (UnOp::Not, MTy::Bool) => Op::NotBool { d, s },
                    _ => return Err(unsupported(&f.name, inst)),
                });
            }
            Inst::Binary {
                dst,
                op,
                ty,
                lhs,
                rhs,
            } => {
                let (d, a, b) = (reg(*dst), reg(*lhs), reg(*rhs));
                code.push(binary(*op, *ty, d, a, b).ok_or_else(|| unsupported(&f.name, inst))?);
            }
            Inst::Compare {
                dst,
                op,
                ty,
                lhs,
                rhs,
            } => {
                let d = reg(*dst);
                let (op, a, b) = match op {
                    CmpOp::Gt => (CmpOp::Lt, reg(*rhs), reg(*lhs)),
                    CmpOp::Ge => (CmpOp::Le, reg(*rhs), reg(*lhs)),
                    op => (*op, reg(*lhs), reg(*rhs)),
                };
                code.push(compare(op, *ty, d, a, b).ok_or_else(|| unsupported(&f.name, inst))?);
                // References compare by identity.
            }
            Inst::Convert { dst, op, src } => code.push(Op::Conv {
                op: *op,
                d: reg(*dst),
                s: reg(*src),
            }),
            Inst::Concat { dst, parts } => {
                let args = pool(parts, arg_pool);
                let kinds = mir::concat_kinds(parts.iter().map(|p| f.vars[p.0 as usize]));
                for k in 0..4 {
                    arg_pool.push((kinds >> (16 * k)) as Reg);
                }
                code.push(push_ext(
                    ext,
                    ExtOp::Concat {
                        d: reg(*dst),
                        args,
                        n: fit(f, parts.len(), "concatenated values")?,
                    },
                ));
            }
            Inst::GlobalGet { dst, global } => code.push(Op::GlobalGet {
                d: reg(*dst),
                g: *global,
            }),
            Inst::GlobalSet { global, src } => code.push(Op::GlobalSet {
                g: *global,
                s: reg(*src),
            }),
            Inst::ToIndex { dst, src } => code.push(Op::ToIndex {
                d: reg(*dst),
                s: reg(*src),
            }),
            _ => unreachable!("not a scalar instruction"),
        }
        Ok(())
    }

    /// Selects the instruction for a string or array operation.
    fn gen_string_array(&mut self, inst: &Inst) -> Result<(), CodegenError> {
        let (f, map) = (self.f, self.map);
        let (code, ext, arg_pool) = (&mut self.code, &mut self.ext, &mut self.arg_pool);
        let reg = |v: mir::Var| -> Reg { map[v.0 as usize] };
        let pool = |regs: &[mir::Var], arg_pool: &mut Vec<Reg>| -> u32 {
            let start = arg_pool.len() as u32;
            arg_pool.extend(regs.iter().map(|&v| reg(v)));
            start
        };
        let push_ext = |ext: &mut Vec<ExtOp>, op: ExtOp| -> Op {
            let idx = ext.len() as u32;
            ext.push(op);
            Op::Ext { idx }
        };
        match inst {
            Inst::StrLen { dst, string } => code.push(Op::StrLen {
                d: reg(*dst),
                s: reg(*string),
            }),
            Inst::StrIndex { dst, string, index } => {
                let (d, s, i) = (reg(*dst), reg(*string), reg(*index));
                code.push(match f.vars[index.0 as usize] {
                    MTy::F64 => Op::StrIndexF64 { d, s, i },
                    _ => Op::StrIndex { d, s, i },
                });
            }
            Inst::StrCodeUnit { dst, string, index } => code.push(Op::StrCodeUnit {
                d: reg(*dst),
                s: reg(*string),
                i: reg(*index),
            }),
            Inst::StrCodePointStr { dst, string, index } => code.push(Op::StrCodePointStr {
                d: reg(*dst),
                s: reg(*string),
                i: reg(*index),
            }),
            Inst::StrCharLen { dst, string, index } => code.push(Op::StrCharLen {
                d: reg(*dst),
                s: reg(*string),
                i: reg(*index),
            }),
            Inst::ArrayNew {
                dst,
                elem,
                items,
                ty,
            } => {
                let args = pool(items, arg_pool);
                let n = u16::try_from(items.len()).map_err(|_| {
                    CodegenError(format!(
                        "in `{}`: array literal with more than 65535 elements",
                        f.name
                    ))
                })?;
                code.push(push_ext(
                    ext,
                    ExtOp::ArrNew {
                        d: reg(*dst),
                        size: elem.size(),
                        is_ref: elem.is_ref(),
                        prim: elem.prim_tag(),
                        args,
                        n,
                        ty: *ty,
                    },
                ));
            }
            Inst::ArrayTag { array, ty } => code.push(push_ext(
                ext,
                ExtOp::ArrTag {
                    a: reg(*array),
                    ty: *ty,
                },
            )),
            Inst::ArrayStoreCheck {
                array,
                index,
                value,
                ty,
            } => code.push(push_ext(
                ext,
                ExtOp::ArrStoreCheck {
                    a: reg(*array),
                    i: reg(*index),
                    v: reg(*value),
                    ty: *ty,
                },
            )),
            Inst::ArrayLen { dst, array } => code.push(Op::ArrLen {
                d: reg(*dst),
                a: reg(*array),
            }),
            Inst::ArrayGet {
                dst,
                array,
                index,
                elem,
                checked,
            } => {
                let (d, a, i) = (reg(*dst), reg(*array), reg(*index));
                code.push(if *checked {
                    Op::ArrGet { d, a, i }
                } else if elem.is_ref() {
                    Op::ArrGetRefFast { d, a, i }
                } else {
                    match elem.size() {
                        1 => Op::ArrGetU8Fast { d, a, i },
                        4 => Op::ArrGetI32Fast { d, a, i },
                        _ => Op::ArrGetF64Fast { d, a, i },
                    }
                });
            }
            Inst::ArraySet {
                array,
                index,
                value,
                elem,
                checked,
                ..
            } => {
                let (a, i, v) = (reg(*array), reg(*index), reg(*value));
                code.push(if *checked {
                    Op::ArrSet { a, i, v }
                } else if elem.is_ref() {
                    Op::ArrSetRefFast { a, i, v }
                } else {
                    match elem.size() {
                        1 => Op::ArrSetU8Fast { a, i, v },
                        4 => Op::ArrSetI32Fast { a, i, v },
                        _ => Op::ArrSetF64Fast { a, i, v },
                    }
                });
            }
            Inst::ArrayPush {
                dst, array, value, ..
            } => code.push(Op::ArrPush {
                d: dst.map(reg).unwrap_or(NO_REG),
                a: reg(*array),
                v: reg(*value),
            }),
            Inst::ArrayPop { dst, array, .. } => code.push(Op::ArrPop {
                d: reg(*dst),
                a: reg(*array),
            }),
            _ => unreachable!("not a string or array instruction"),
        }
        Ok(())
    }

    /// Selects the instruction for an object field, box, capture or closure
    /// operation.
    fn gen_object(&mut self, inst: &Inst) -> Result<(), CodegenError> {
        let (f, map) = (self.f, self.map);
        let (code, ext, arg_pool) = (&mut self.code, &mut self.ext, &mut self.arg_pool);
        let reg = |v: mir::Var| -> Reg { map[v.0 as usize] };
        let pool = |regs: &[mir::Var], arg_pool: &mut Vec<Reg>| -> u32 {
            let start = arg_pool.len() as u32;
            arg_pool.extend(regs.iter().map(|&v| reg(v)));
            start
        };
        let push_ext = |ext: &mut Vec<ExtOp>, op: ExtOp| -> Op {
            let idx = ext.len() as u32;
            ext.push(op);
            Op::Ext { idx }
        };
        match inst {
            Inst::NewObject { dst, class } => code.push(Op::New {
                d: reg(*dst),
                class: *class,
            }),
            Inst::FieldGet {
                dst,
                object,
                offset,
                elem,
                ..
            } => {
                let (d, o, off) = (reg(*dst), reg(*object), field_offset(&f.name, *offset)?);
                code.push(match elem {
                    ElemKind::Ref | ElemKind::NullableRef => Op::FGetRef { d, o, off },
                    e => match e.size() {
                        1 => Op::FGet8 { d, o, off },
                        4 => Op::FGet32 { d, o, off },
                        _ => Op::FGet64 { d, o, off },
                    },
                });
            }
            Inst::FieldSet {
                object,
                offset,
                value,
                elem,
                ..
            } => {
                let (o, v, off) = (reg(*object), reg(*value), field_offset(&f.name, *offset)?);
                code.push(match elem.size() {
                    _ if elem.is_ref() => Op::FSetRef { o, off, v },
                    1 => Op::FSet8 { o, off, v },
                    4 => Op::FSet32 { o, off, v },
                    _ => Op::FSet64 { o, off, v },
                });
            }
            Inst::BoxNew { dst, is_ref } => code.push(Op::BoxNew {
                d: reg(*dst),
                is_ref: *is_ref,
            }),
            Inst::BoxGet { dst, boxed } => code.push(Op::BoxGet {
                d: reg(*dst),
                b: reg(*boxed),
            }),
            Inst::BoxSet { boxed, value } => code.push(
                if matches!(f.vars[value.0 as usize], mir::MTy::Ref | mir::MTy::Str) {
                    Op::BoxSetRef {
                        b: reg(*boxed),
                        v: reg(*value),
                    }
                } else {
                    Op::BoxSet {
                        b: reg(*boxed),
                        v: reg(*value),
                    }
                },
            ),
            Inst::CaptureGet { dst, env, index } => code.push(Op::CapGet {
                d: reg(*dst),
                env: reg(*env),
                idx: u16::try_from(*index)
                    .map_err(|_| CodegenError("too many captured variables".into()))?,
            }),
            Inst::CaptureSet { env, index, value } => {
                let idx = u16::try_from(*index)
                    .map_err(|_| CodegenError("too many captured variables".into()))?;
                code.push(
                    if matches!(f.vars[value.0 as usize], mir::MTy::Ref | mir::MTy::Str) {
                        Op::CapSetRef {
                            env: reg(*env),
                            idx,
                            v: reg(*value),
                        }
                    } else {
                        Op::CapSet {
                            env: reg(*env),
                            idx,
                            v: reg(*value),
                        }
                    },
                );
            }
            Inst::NewClosure {
                dst,
                func,
                captures,
            } => {
                let args = pool(captures, arg_pool);
                let n = u16::try_from(captures.len())
                    .map_err(|_| CodegenError("too many captured variables".into()))?;
                code.push(push_ext(
                    ext,
                    ExtOp::NewClo {
                        d: reg(*dst),
                        func: func.0,
                        args,
                        n,
                    },
                ));
            }
            Inst::BoxPrim { dst, kind, src } => code.push(Op::BoxPrim {
                d: reg(*dst),
                s: reg(*src),
                kind: *kind,
            }),
            Inst::UnboxPrim { dst, src } => code.push(Op::UnboxPrim {
                d: reg(*dst),
                s: reg(*src),
                kind: f.vars[dst.0 as usize].prim().expect("a primitive"),
            }),
            _ => unreachable!("not an object instruction"),
        }
        Ok(())
    }

    /// Selects the instruction for a call.
    fn gen_call(&mut self, inst: &Inst) -> Result<(), CodegenError> {
        let (f, map) = (self.f, self.map);
        let (code, ext, arg_pool) = (&mut self.code, &mut self.ext, &mut self.arg_pool);
        let reg = |v: mir::Var| -> Reg { map[v.0 as usize] };
        let pool = |regs: &[mir::Var], arg_pool: &mut Vec<Reg>| -> u32 {
            let start = arg_pool.len() as u32;
            arg_pool.extend(regs.iter().map(|&v| reg(v)));
            start
        };
        let push_ext = |ext: &mut Vec<ExtOp>, op: ExtOp| -> Op {
            let idx = ext.len() as u32;
            ext.push(op);
            Op::Ext { idx }
        };
        match inst {
            Inst::Call { dst, func, args } => {
                let d = dst.map(reg).unwrap_or(NO_REG);
                let args = pool(args, arg_pool);
                if let (Ok(func16), Ok(args16)) = (u16::try_from(func.0), u16::try_from(args)) {
                    code.push(Op::Call {
                        d,
                        func: func16,
                        args: args16,
                    });
                } else {
                    code.push(push_ext(
                        ext,
                        ExtOp::Call {
                            d,
                            func: func.0,
                            args,
                        },
                    ));
                }
            }
            Inst::CallVirtual { dst, slot, args } => {
                let d = dst.map(reg).unwrap_or(NO_REG);
                let args = pool(args, arg_pool);
                if let (Ok(slot16), Ok(args16)) = (u16::try_from(*slot), u16::try_from(args)) {
                    code.push(Op::CallVirt {
                        d,
                        slot: slot16,
                        args: args16,
                    });
                } else {
                    code.push(push_ext(
                        ext,
                        ExtOp::CallVirt {
                            d,
                            slot: *slot,
                            args,
                        },
                    ));
                }
            }
            Inst::DynCall {
                dst,
                callee,
                name,
                args,
            } => {
                let mut all = vec![*callee];
                all.extend_from_slice(args);
                let pooled = pool(&all, arg_pool);
                code.push(push_ext(
                    ext,
                    ExtOp::DynCall {
                        d: reg(*dst),
                        args: pooled,
                        n: fit(f, all.len(), "arguments")?,
                        name: name.map(|n| n.0).unwrap_or(u32::MAX),
                    },
                ));
            }
            Inst::CallClosure { dst, args } => {
                let args = pool(args, arg_pool);
                code.push(Op::CallClo {
                    d: dst.map(reg).unwrap_or(NO_REG),
                    args,
                });
            }
            Inst::CallIface {
                dst,
                iface,
                method,
                args,
            } => {
                let args = pool(args, arg_pool);
                code.push(push_ext(
                    ext,
                    ExtOp::ICall {
                        d: dst.map(reg).unwrap_or(NO_REG),
                        iface: *iface as u16,
                        method: fit(f, *method as usize, "interface methods")?,
                        args,
                    },
                ));
            }
            Inst::CallHost { dst, host, args } => {
                let args = pool(args, arg_pool);
                code.push(push_ext(
                    ext,
                    ExtOp::CallHost {
                        d: dst.map(reg).unwrap_or(NO_REG),
                        host: *host,
                        args,
                    },
                ));
            }
            _ => unreachable!("not a call"),
        }
        Ok(())
    }

    /// Selects the instruction for a type test, cast, dynamic access, interface
    /// member or dictionary operation.
    fn gen_dynamic(&mut self, inst: &Inst) -> Result<(), CodegenError> {
        let (f, map) = (self.f, self.map);
        let (code, ext, arg_pool) = (&mut self.code, &mut self.ext, &mut self.arg_pool);
        let reg = |v: mir::Var| -> Reg { map[v.0 as usize] };
        let pool = |regs: &[mir::Var], arg_pool: &mut Vec<Reg>| -> u32 {
            let start = arg_pool.len() as u32;
            arg_pool.extend(regs.iter().map(|&v| reg(v)));
            start
        };
        let push_ext = |ext: &mut Vec<ExtOp>, op: ExtOp| -> Op {
            let idx = ext.len() as u32;
            ext.push(op);
            Op::Ext { idx }
        };
        match inst {
            Inst::TypeTest {
                dst,
                src,
                test:
                    test @ (mir::TypeTest::Undefined | mir::TypeTest::Null | mir::TypeTest::Nullish),
            } if f.vars[src.0 as usize].prim().is_none() => code.push(Op::NullTest {
                d: reg(*dst),
                s: reg(*src),
                test: match test {
                    mir::TypeTest::Undefined => 0,
                    mir::TypeTest::Null => 1,
                    _ => 2,
                },
            }),
            Inst::TypeTest { dst, src, test } => code.push(push_ext(
                ext,
                ExtOp::TypeTest {
                    d: reg(*dst),
                    s: reg(*src),
                    test: *test,
                    prim: f.vars[src.0 as usize].prim(),
                },
            )),
            Inst::TypeOf { dst, src } => code.push(Op::TypeOf {
                d: reg(*dst),
                s: reg(*src),
                prim: f.vars[src.0 as usize].prim(),
            }),
            Inst::ValueEq {
                dst,
                lhs,
                rhs,
                equal,
            } => code.push(Op::ValueEq {
                d: reg(*dst),
                a: reg(*lhs),
                b: reg(*rhs),
                equal: *equal,
            }),
            Inst::CheckNonNull { src, op, key } => {
                use tsl_runtime::null_use as null_key;
                let op = match op {
                    mir::NullOp::Use => tsl_runtime::null_use::USE,
                    mir::NullOp::Read => tsl_runtime::null_use::READ,
                    mir::NullOp::Write => tsl_runtime::null_use::WRITE,
                    mir::NullOp::Call => tsl_runtime::null_use::CALL,
                };
                let (k, aux) = match *key {
                    mir::NullKey::None => (null_key::KEY_NONE, 0),
                    mir::NullKey::Name(s) => (null_key::KEY_NAME, s.0),
                    mir::NullKey::Index(i) => match f.vars[i.0 as usize] {
                        mir::MTy::F64 => (null_key::KEY_INDEX_F64, reg(i) as u32),
                        _ => (null_key::KEY_INDEX_I32, reg(i) as u32),
                    },
                };
                code.push(Op::CheckNonNull {
                    s: reg(*src),
                    what: op | (k << 2),
                    aux,
                })
            }
            Inst::CheckedCast { dst, src, target } => code.push(push_ext(
                ext,
                ExtOp::CheckedCast {
                    d: reg(*dst),
                    s: reg(*src),
                    t: *target,
                },
            )),
            Inst::DynGet {
                dst,
                object,
                name,
                ic,
            } => code.push(push_ext(
                ext,
                ExtOp::DynGet {
                    d: reg(*dst),
                    o: reg(*object),
                    name: name.0,
                    ic: *ic,
                },
            )),
            Inst::DictNew {
                dst,
                elem,
                keys,
                values,
            } => {
                let args = pool(values, arg_pool);
                code.push(push_ext(
                    ext,
                    ExtOp::DictNew {
                        d: reg(*dst),
                        size: elem.size(),
                        is_ref: elem.is_ref(),
                        prim: elem.prim_tag(),
                        keys: *keys,
                        args,
                        n: fit(f, values.len(), "dictionary entries")?,
                    },
                ));
            }
            Inst::DictGet { dst, dict, key } => code.push(Op::DictGet {
                d: reg(*dst),
                o: reg(*dict),
                k: reg(*key),
            }),
            Inst::DictSet { dict, key, value } => code.push(Op::DictSet {
                o: reg(*dict),
                k: reg(*key),
                v: reg(*value),
            }),
            Inst::DictDelete { dst, dict, key } => code.push(Op::DictDelete {
                d: reg(*dst),
                o: reg(*dict),
                k: reg(*key),
            }),
            Inst::DictHas { dst, dict, key } => code.push(Op::DictHas {
                d: reg(*dst),
                o: reg(*dict),
                k: reg(*key),
            }),
            Inst::DictKeys { dst, dict } => code.push(Op::DictKeys {
                d: reg(*dst),
                o: reg(*dict),
            }),
            Inst::DynIndex { dst, object, index } => code.push(Op::DynIndex {
                d: reg(*dst),
                o: reg(*object),
                i: reg(*index),
            }),
            Inst::InstanceOf { dst, object, class } => code.push(push_ext(
                ext,
                ExtOp::InstOf {
                    d: reg(*dst),
                    o: reg(*object),
                    class: *class,
                },
            )),
            Inst::IfaceGet {
                dst,
                object,
                iface,
                member,
                ..
            } => code.push(push_ext(
                ext,
                ExtOp::IGet {
                    d: reg(*dst),
                    o: reg(*object),
                    // (`generate` checks that interface ids fit.)
                    iface: *iface as u16,
                    member: fit(f, *member as usize, "interface members")?,
                },
            )),
            Inst::IfaceSet {
                object,
                iface,
                member,
                value,
                ..
            } => code.push(push_ext(
                ext,
                ExtOp::ISet {
                    o: reg(*object),
                    // (`generate` checks that interface ids fit.)
                    iface: *iface as u16,
                    member: fit(f, *member as usize, "interface members")?,
                    v: reg(*value),
                },
            )),
            _ => unreachable!("not a dynamic instruction"),
        }
        Ok(())
    }
}

/// Returns whether `var` is definitely dead immediately after
/// `block.insts[inst_idx]`.
fn is_dead_after_inst(
    block: &mir::Block,
    live_out: &mir::live::VarSet,
    inst_idx: usize,
    var: mir::Var,
) -> bool {
    if block.insts[inst_idx].def() == Some(var) {
        return true;
    }
    for inst in &block.insts[inst_idx + 1..] {
        let mut used = false;
        inst.uses(|v| {
            if v == var {
                used = true;
            }
        });
        if used {
            return false;
        }
        if inst.def() == Some(var) {
            return true;
        }
    }
    let mut used_in_term = false;
    block.term.uses(|v| {
        if v == var {
            used_in_term = true;
        }
    });
    !used_in_term && !live_out.contains(var)
}

/// In-place peephole: replaces `AddI32Imm { d: i, a: i, imm: 1 }; Jmp { t: head
/// }` when `code[head]` is a loop-header `i32` bound check with a single fused
/// `Inc{Lt,Le}JmpI32{,Imm}` instruction jumping directly to the loop body,
/// followed by `Jmp { t: exit }` on loop completion.
fn fuse_loop_backedges(code: &mut [Op], is_target: &[bool]) {
    let len = code.len();
    for c in 0..len.saturating_sub(1) {
        if is_target[c + 1] {
            continue;
        }
        let Op::AddI32Imm { d, a, imm: 1 } = code[c] else {
            continue;
        };
        if d != a {
            continue;
        }
        let Op::Jmp { t } = code[c + 1] else {
            continue;
        };
        let h = t as usize;
        if h >= c || h + 1 >= len {
            continue;
        }
        let body_pc = h + 1;
        let Ok(body_rel) = i16::try_from(body_pc as isize - (c as isize + 1)) else {
            continue;
        };
        match code[h] {
            Op::JmpGeI32 { a: ja, b: jb, rel } if ja == d && jb != d => {
                let exit_pc = (h + 1).wrapping_add_signed(rel as isize) as u32;
                code[c] = Op::IncLtJmpI32 {
                    i: d,
                    lim: jb,
                    rel: body_rel,
                };
                code[c + 1] = Op::Jmp { t: exit_pc };
            }
            Op::JmpGtI32 { a: ja, b: jb, rel } if ja == d && jb != d => {
                let exit_pc = (h + 1).wrapping_add_signed(rel as isize) as u32;
                code[c] = Op::IncLeJmpI32 {
                    i: d,
                    lim: jb,
                    rel: body_rel,
                };
                code[c + 1] = Op::Jmp { t: exit_pc };
            }
            Op::JmpGeI32Imm { a: ja, imm, rel } if ja == d => {
                let exit_pc = (h + 1).wrapping_add_signed(rel as isize) as u32;
                code[c] = Op::IncLtJmpI32Imm {
                    i: d,
                    imm,
                    rel: body_rel,
                };
                code[c + 1] = Op::Jmp { t: exit_pc };
            }
            Op::JmpGtI32Imm { a: ja, imm, rel } if ja == d => {
                let exit_pc = (h + 1).wrapping_add_signed(rel as isize) as u32;
                code[c] = Op::IncLeJmpI32Imm {
                    i: d,
                    imm,
                    rel: body_rel,
                };
                code[c + 1] = Op::Jmp { t: exit_pc };
            }
            Op::JmpLtI32 { a: ja, b: jb, rel } if ja == d && jb != d => {
                if let Op::Jmp { t: exit_pc } = code[h + 1] {
                    let target_body = (h + 1).wrapping_add_signed(rel as isize);
                    if let Ok(brel) = i16::try_from(target_body as isize - (c as isize + 1)) {
                        if brel < 0 {
                            code[c] = Op::IncLtJmpI32 {
                                i: d,
                                lim: jb,
                                rel: brel,
                            };
                            code[c + 1] = Op::Jmp { t: exit_pc };
                        }
                    }
                }
            }
            Op::JmpLeI32 { a: ja, b: jb, rel } if ja == d && jb != d => {
                if let Op::Jmp { t: exit_pc } = code[h + 1] {
                    let target_body = (h + 1).wrapping_add_signed(rel as isize);
                    if let Ok(brel) = i16::try_from(target_body as isize - (c as isize + 1)) {
                        if brel < 0 {
                            code[c] = Op::IncLeJmpI32 {
                                i: d,
                                lim: jb,
                                rel: brel,
                            };
                            code[c + 1] = Op::Jmp { t: exit_pc };
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

/// The blocks that `code` jumps back to.
fn loop_entries(
    code: &[Op],
    block_start: &[u32],
    alloc: &crate::regalloc::RegAlloc,
) -> Box<[LoopEntry]> {
    let mut heads: Vec<u32> = Vec::new();
    for (pc, op) in code.iter().enumerate() {
        if let Some(t) = op.jump_target(pc as u32).filter(|t| *t as usize <= pc) {
            heads.push(t);
        }
    }
    heads.sort_unstable();
    heads.dedup();
    let entry = |pc: u32| {
        // (Blocks without code start where the next one does.)
        let block = block_start.partition_point(|&s| s < pc);
        (block_start.get(block) == Some(&pc)).then(|| LoopEntry {
            pc,
            block: block as u32,
            live: alloc.live.live_in[block]
                .iter()
                .map(|v| (v.0, alloc.map[v.0 as usize]))
                .collect(),
        })
    };
    heads.into_iter().filter_map(entry).collect()
}

fn jmp_cmp_imm(op: CmpOp, a: Reg, imm: i16, jump_if_true: bool) -> Op {
    use CmpOp::*;
    match (op, jump_if_true) {
        (Lt, true) => Op::JmpLtI32Imm { a, imm, rel: 0 },
        (Lt, false) => Op::JmpGeI32Imm { a, imm, rel: 0 },
        (Le, true) => Op::JmpLeI32Imm { a, imm, rel: 0 },
        (Le, false) => Op::JmpGtI32Imm { a, imm, rel: 0 },
        (Gt, true) => Op::JmpGtI32Imm { a, imm, rel: 0 },
        (Gt, false) => Op::JmpLeI32Imm { a, imm, rel: 0 },
        (Ge, true) => Op::JmpGeI32Imm { a, imm, rel: 0 },
        (Ge, false) => Op::JmpLtI32Imm { a, imm, rel: 0 },
        _ => unreachable!("unsupported immediate compare"),
    }
}

fn jmp_cmp(op: CmpOp, ty: MTy, a: Reg, b: Reg, jump_if_true: bool) -> Op {
    use CmpOp::*;
    match (ty, op, jump_if_true) {
        (MTy::I32, Lt, true) => Op::JmpLtI32 { a, b, rel: 0 },
        (MTy::I32, Lt, false) => Op::JmpGeI32 { a, b, rel: 0 },
        (MTy::I32, Le, true) => Op::JmpLeI32 { a, b, rel: 0 },
        (MTy::I32, Le, false) => Op::JmpGtI32 { a, b, rel: 0 },
        (MTy::I32, Gt, true) => Op::JmpGtI32 { a, b, rel: 0 },
        (MTy::I32, Gt, false) => Op::JmpLeI32 { a, b, rel: 0 },
        (MTy::I32, Ge, true) => Op::JmpGeI32 { a, b, rel: 0 },
        (MTy::I32, Ge, false) => Op::JmpLtI32 { a, b, rel: 0 },
        (MTy::I32, Eq, true) => Op::JmpEqI32 { a, b, rel: 0 },
        (MTy::I32, Eq, false) => Op::JmpNeI32 { a, b, rel: 0 },
        (MTy::I32, Ne, true) => Op::JmpNeI32 { a, b, rel: 0 },
        (MTy::I32, Ne, false) => Op::JmpEqI32 { a, b, rel: 0 },
        // IEEE-754 float: preserve NaN semantics by inverting via
        // `NotLt`/`NotLe`.
        (MTy::F64, Lt, true) => Op::JmpLtF64 { a, b, rel: 0 },
        (MTy::F64, Lt, false) => Op::JmpNotLtF64 { a, b, rel: 0 },
        (MTy::F64, Le, true) => Op::JmpLeF64 { a, b, rel: 0 },
        (MTy::F64, Le, false) => Op::JmpNotLeF64 { a, b, rel: 0 },
        (MTy::F64, Gt, true) => Op::JmpLtF64 { a: b, b: a, rel: 0 },
        (MTy::F64, Gt, false) => Op::JmpNotLtF64 { a: b, b: a, rel: 0 },
        (MTy::F64, Ge, true) => Op::JmpLeF64 { a: b, b: a, rel: 0 },
        (MTy::F64, Ge, false) => Op::JmpNotLeF64 { a: b, b: a, rel: 0 },
        _ => unreachable!("unsupported fused compare"),
    }
}

/// Whether `op` is a `native:bytes` store.
fn is_bytes_store(op: mir::Intrinsic) -> bool {
    use mir::Intrinsic as I;
    matches!(
        op,
        I::BytesSet8
            | I::BytesSet16
            | I::BytesSet32
            | I::BytesSetF32
            | I::BytesSetF64
            | I::BytesSetI64
    )
}

/// The variables of `f` defined once, by a boolean constant.
fn single_const_bools(f: &mir::Function) -> HashMap<mir::Var, bool> {
    let mut defs: HashMap<mir::Var, Option<bool>> = HashMap::default();
    for p in &f.params {
        defs.insert(*p, None);
    }
    for b in &f.blocks {
        for inst in &b.insts {
            if let Some(d) = inst.def() {
                let value = match inst {
                    Inst::Const {
                        value: Const::Bool(v),
                        ..
                    } => Some(*v),
                    _ => None,
                };
                defs.entry(d).and_modify(|e| *e = None).or_insert(value);
            }
        }
    }
    defs.into_iter()
        .filter_map(|(v, c)| c.map(|c| (v, c)))
        .collect()
}

/// The bytes kind of a `native:bytes` intrinsic with its own instruction
/// (a load or store whose byte order is a constant, or an index check;
/// 0 for the latter), or `None`.
fn bytes_inst(
    op: mir::Intrinsic,
    args: &[mir::Var],
    bools: &HashMap<mir::Var, bool>,
) -> Option<u8> {
    match op {
        mir::Intrinsic::BytesElemIndex | mir::Intrinsic::BytesElemSlot => Some(0),
        _ => {
            let little = *bools.get(args.last()?)?;
            crate::bytes_kind(op, little)
        }
    }
}

fn field_offset(func: &str, offset: u32) -> Result<u16, CodegenError> {
    u16::try_from(offset).map_err(|_| {
        CodegenError(format!(
            "in `{func}`: field offset {offset} exceeds 65535 bytes"
        ))
    })
}

/// The program's constant pool, each value once.
#[derive(Default)]
struct Consts {
    list: Vec<u64>,
    index: tsl_diagnostics::map::HashMap<u64, u32>,
}

fn const_k(consts: &mut Consts, d: Reg, bits: u64) -> Op {
    let k = *consts.index.entry(bits).or_insert_with(|| {
        consts.list.push(bits);
        consts.list.len() as u32 - 1
    });
    Op::ConstK { d, k }
}

fn unsupported(func: &str, inst: &Inst) -> CodegenError {
    CodegenError(format!("in `{func}`: no bytecode for {inst:?}"))
}

fn binary(op: BinOp, ty: MTy, d: Reg, a: Reg, b: Reg) -> Option<Op> {
    use BinOp::*;
    Some(match (ty, op) {
        (MTy::I32, Add) => Op::AddI32 { d, a, b },
        (MTy::I32, Sub) => Op::SubI32 { d, a, b },
        (MTy::I32, Mul) => Op::MulI32 { d, a, b },
        (MTy::I32, Div) => Op::DivI32 { d, a, b },
        (MTy::I32, Rem) => Op::RemI32 { d, a, b },
        (MTy::I32, Shl) => Op::ShlI32 { d, a, b },
        (MTy::I32, Shr) => Op::ShrI32 { d, a, b },
        (MTy::I32, UShr) => Op::UShrI32 { d, a, b },
        (MTy::I32, And) => Op::AndI32 { d, a, b },
        (MTy::I32, Or) => Op::OrI32 { d, a, b },
        (MTy::I32, Xor) => Op::XorI32 { d, a, b },
        (MTy::I64, Add) => Op::AddI64 { d, a, b },
        (MTy::I64, Sub) => Op::SubI64 { d, a, b },
        (MTy::I64, Mul) => Op::MulI64 { d, a, b },
        (MTy::I64, Div) => Op::DivI64 { d, a, b },
        (MTy::I64, Rem) => Op::RemI64 { d, a, b },
        (MTy::I64, Shl) => Op::ShlI64 { d, a, b },
        (MTy::I64, Shr) => Op::ShrI64 { d, a, b },
        (MTy::I64, UShr) => Op::UShrI64 { d, a, b },
        (MTy::I64, And) => Op::AndI64 { d, a, b },
        (MTy::I64, Or) => Op::OrI64 { d, a, b },
        (MTy::I64, Xor) => Op::XorI64 { d, a, b },
        (MTy::F64, Add) => Op::AddF64 { d, a, b },
        (MTy::F64, Sub) => Op::SubF64 { d, a, b },
        (MTy::F64, Mul) => Op::MulF64 { d, a, b },
        (MTy::F64, Div) => Op::DivF64 { d, a, b },
        (MTy::F64, Rem) => Op::RemF64 { d, a, b },
        (MTy::F64, Pow) => Op::PowF64 { d, a, b },
        (MTy::F32, Add) => Op::AddF32 { d, a, b },
        (MTy::F32, Sub) => Op::SubF32 { d, a, b },
        (MTy::F32, Mul) => Op::MulF32 { d, a, b },
        (MTy::F32, Div) => Op::DivF32 { d, a, b },
        (MTy::F32, Rem) => Op::RemF32 { d, a, b },
        (MTy::F32, Pow) => Op::PowF32 { d, a, b },
        _ => return None,
    })
}

fn compare(op: CmpOp, ty: MTy, d: Reg, a: Reg, b: Reg) -> Option<Op> {
    use CmpOp::*;
    Some(match (ty, op) {
        (MTy::I32 | MTy::Bool, Eq) => Op::EqI32 { d, a, b },
        (MTy::I32 | MTy::Bool, Ne) => Op::NeI32 { d, a, b },
        (MTy::I32, Lt) => Op::LtI32 { d, a, b },
        (MTy::I32, Le) => Op::LeI32 { d, a, b },
        (MTy::I64 | MTy::Ref, Eq) => Op::EqI64 { d, a, b },
        (MTy::I64 | MTy::Ref, Ne) => Op::NeI64 { d, a, b },
        (MTy::I64, Lt) => Op::LtI64 { d, a, b },
        (MTy::I64, Le) => Op::LeI64 { d, a, b },
        (MTy::F64, Eq) => Op::EqF64 { d, a, b },
        (MTy::F64, Ne) => Op::NeF64 { d, a, b },
        (MTy::F64, Lt) => Op::LtF64 { d, a, b },
        (MTy::F64, Le) => Op::LeF64 { d, a, b },
        (MTy::F32, Eq) => Op::EqF32 { d, a, b },
        (MTy::F32, Ne) => Op::NeF32 { d, a, b },
        (MTy::F32, Lt) => Op::LtF32 { d, a, b },
        (MTy::F32, Le) => Op::LeF32 { d, a, b },
        (MTy::Str, Eq) => Op::EqStr { d, a, b },
        (MTy::Str, Ne) => Op::NeStr { d, a, b },
        (MTy::Str, Lt) => Op::LtStr { d, a, b },
        (MTy::Str, Le) => Op::LeStr { d, a, b },
        _ => return None,
    })
}
