//! MIR to bytecode.

use std::fmt;

use tsl_mir::{self as mir, BinOp, CmpOp, Const, ElemKind, Inst, MTy, Terminator, UnOp};

use crate::{Class, Function, Handler, HostSig, Op, Program, Reg, NO_REG};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodegenError(pub String);

impl fmt::Display for CodegenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CodegenError {}

/// Generates bytecode for a whole program.
pub fn generate(prog: &mir::Program) -> Result<Program, CodegenError> {
    let mut consts = Vec::new();
    let funcs = prog
        .funcs
        .iter()
        .map(|f| gen_function(f, &mut consts))
        .collect::<Result<_, _>>()?;
    let n_ifaces = prog.n_ifaces;
    let mut itable_index = vec![u32::MAX; prog.classes.len() * n_ifaces as usize];
    let mut itables = Vec::new();
    for t in &prog.itables {
        itable_index[(t.class * n_ifaces + t.iface) as usize] = itables.len() as u32;
        let mut fields = Vec::new();
        for &(off, elem) in &t.fields {
            fields.push((
                field_offset("<itable>", off)?,
                elem.size(),
                elem == ElemKind::Ref,
                elem.is_ref(),
            ));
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
        classes: prog
            .classes
            .iter()
            .map(|c| Class {
                name: c.name.clone(),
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
            })
            .collect(),
        consts,
        strings: prog.strings.clone(),
        globals: prog.globals.clone(),
        init: prog.init.0,
        casts: prog.casts.clone(),
        json_types: prog.json_types.clone(),
        key_lists: prog
            .key_lists
            .iter()
            .map(|l| l.iter().map(|k| k.0).collect())
            .collect(),
        n_ics: prog.n_ics,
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

fn gen_function(f: &mir::Function, consts: &mut Vec<u64>) -> Result<Function, CodegenError> {
    let alloc = crate::regalloc::allocate(f);
    if alloc.n_regs >= NO_REG as u32 {
        return Err(CodegenError(format!(
            "function `{}` needs {} registers; the limit is {}",
            f.name, alloc.n_regs, NO_REG
        )));
    }
    let reg = |v: mir::Var| -> Reg { alloc.map[v.0 as usize] };
    let mut code: Vec<Op> = Vec::new();
    let mut arg_pool: Vec<Reg> = Vec::new();
    let mut block_start = vec![0u32; f.blocks.len()];
    let mut block_end = vec![0u32; f.blocks.len()];
    // (instruction index, target block) of jumps to patch.
    let mut fixups: Vec<(usize, usize)> = Vec::new();

    let pool = |regs: &[mir::Var], arg_pool: &mut Vec<Reg>| -> u32 {
        let start = arg_pool.len() as u32;
        arg_pool.extend(regs.iter().map(|&v| reg(v)));
        start
    };

    for (bi, block) in f.blocks.iter().enumerate() {
        block_start[bi] = code.len() as u32;
        // Fuse a trailing `Compare` into `Terminator::Branch` when the
        // boolean destination is not live out of the block.
        let fused_cmp = match (block.insts.last(), &block.term) {
            (
                Some(Inst::Compare {
                    dst,
                    op,
                    ty: ty @ (MTy::I32 | MTy::F64),
                    lhs,
                    rhs,
                }),
                Terminator::Branch { cond, .. },
            ) if cond == dst && !alloc.live.live_out[bi].contains(*dst) => {
                let is_i32 = *ty == MTy::I32;
                let supported =
                    is_i32 || matches!(op, CmpOp::Lt | CmpOp::Le | CmpOp::Gt | CmpOp::Ge);
                supported.then_some((*op, *ty, *lhs, *rhs))
            }
            _ => None,
        };
        let end_inst = if fused_cmp.is_some() {
            block.insts.len() - 1
        } else {
            block.insts.len()
        };
        for inst in &block.insts[..end_inst] {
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
                Inst::Intrinsic { dst, op, args } => {
                    let n = args.len() as u8;
                    let args = pool(args, &mut arg_pool);
                    code.push(Op::Intrinsic {
                        d: dst.map(reg).unwrap_or(NO_REG),
                        op: *op,
                        args,
                        n,
                    });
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
                    let args = pool(parts, &mut arg_pool);
                    let kinds = mir::concat_kinds(parts.iter().map(|p| f.vars[p.0 as usize]));
                    for k in 0..4 {
                        arg_pool.push((kinds >> (16 * k)) as Reg);
                    }
                    code.push(Op::Concat {
                        d: reg(*dst),
                        args,
                        n: parts.len() as u16,
                    });
                }
                Inst::GlobalGet { dst, global } => code.push(Op::GlobalGet {
                    d: reg(*dst),
                    g: *global,
                }),
                Inst::GlobalSet { global, src } => code.push(Op::GlobalSet {
                    g: *global,
                    s: reg(*src),
                }),
                Inst::Call { dst, func, args } => {
                    let args = pool(args, &mut arg_pool);
                    code.push(Op::Call {
                        d: dst.map(reg).unwrap_or(NO_REG),
                        func: func.0,
                        args,
                    });
                }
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
                Inst::StrCharAt { dst, string, index } => code.push(Op::StrCharAt {
                    d: reg(*dst),
                    s: reg(*string),
                    i: reg(*index),
                }),
                Inst::StrCharLen { dst, string, index } => code.push(Op::StrCharLen {
                    d: reg(*dst),
                    s: reg(*string),
                    i: reg(*index),
                }),
                Inst::ToIndex { dst, src } => code.push(Op::ToIndex {
                    d: reg(*dst),
                    s: reg(*src),
                }),
                Inst::ArrayNew { dst, elem, items } => {
                    let args = pool(items, &mut arg_pool);
                    code.push(Op::ArrNew {
                        d: reg(*dst),
                        size: elem.size(),
                        is_ref: elem.is_ref(),
                        prim: elem.prim_tag(),
                        args,
                        n: u16::try_from(items.len()).map_err(|_| {
                            CodegenError(format!(
                                "in `{}`: array literal with more than 65535 elements",
                                f.name
                            ))
                        })?,
                    });
                }
                Inst::ArrayLen { dst, array } => code.push(Op::ArrLen {
                    d: reg(*dst),
                    a: reg(*array),
                }),
                Inst::ArrayGet {
                    dst,
                    array,
                    index,
                    checked,
                    ..
                } => code.push(if *checked {
                    Op::ArrGet {
                        d: reg(*dst),
                        a: reg(*array),
                        i: reg(*index),
                    }
                } else {
                    Op::ArrGetFast {
                        d: reg(*dst),
                        a: reg(*array),
                        i: reg(*index),
                    }
                }),
                Inst::ArraySet {
                    array,
                    index,
                    value,
                    checked,
                    ..
                } => code.push(if *checked {
                    Op::ArrSet {
                        a: reg(*array),
                        i: reg(*index),
                        v: reg(*value),
                    }
                } else {
                    Op::ArrSetFast {
                        a: reg(*array),
                        i: reg(*index),
                        v: reg(*value),
                    }
                }),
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
                Inst::NewObject { dst, class } => code.push(Op::New {
                    d: reg(*dst),
                    class: *class,
                }),
                Inst::FieldGet {
                    dst,
                    object,
                    offset,
                    elem,
                } => {
                    let (d, o, off) = (reg(*dst), reg(*object), field_offset(&f.name, *offset)?);
                    code.push(match elem {
                        ElemKind::Ref => Op::FGetRef { d, o, off },
                        ElemKind::NullableRef => Op::FGetRefNull { d, o, off },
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
                } => {
                    let (o, v, off) = (reg(*object), reg(*value), field_offset(&f.name, *offset)?);
                    code.push(match elem.size() {
                        _ if elem.is_ref() => Op::FSetRef { o, off, v },
                        1 => Op::FSet8 { o, off, v },
                        4 => Op::FSet32 { o, off, v },
                        _ => Op::FSet64 { o, off, v },
                    });
                }
                Inst::CallVirtual { dst, slot, args } => {
                    let args = pool(args, &mut arg_pool);
                    code.push(Op::CallVirt {
                        d: dst.map(reg).unwrap_or(NO_REG),
                        slot: *slot,
                        args,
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
                    let args = pool(captures, &mut arg_pool);
                    code.push(Op::NewClo {
                        d: reg(*dst),
                        func: func.0,
                        args,
                        n: u16::try_from(captures.len())
                            .map_err(|_| CodegenError("too many captured variables".into()))?,
                    });
                }
                Inst::BoxPrim { dst, kind, src } => code.push(Op::BoxPrim {
                    d: reg(*dst),
                    s: reg(*src),
                    kind: *kind,
                }),
                Inst::UnboxPrim { dst, src } => code.push(Op::UnboxPrim {
                    d: reg(*dst),
                    s: reg(*src),
                }),
                Inst::TypeTest { dst, src, test } => code.push(Op::TypeTest {
                    d: reg(*dst),
                    s: reg(*src),
                    test: *test,
                }),
                Inst::TypeOf { dst, src } => code.push(Op::TypeOf {
                    d: reg(*dst),
                    s: reg(*src),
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
                Inst::CheckNonNull { src } => code.push(Op::CheckNonNull { s: reg(*src) }),
                Inst::CheckedCast { dst, src, target } => code.push(Op::CheckedCast {
                    d: reg(*dst),
                    s: reg(*src),
                    t: *target,
                }),
                Inst::JsonParse { dst, src, ty } => code.push(Op::JsonParse {
                    d: reg(*dst),
                    s: reg(*src),
                    t: *ty,
                }),
                Inst::DynGet {
                    dst,
                    object,
                    name,
                    ic,
                } => code.push(Op::DynGet {
                    d: reg(*dst),
                    o: reg(*object),
                    name: name.0,
                    ic: *ic,
                }),
                Inst::DynObject { dst, keys, values } => {
                    let args = pool(values, &mut arg_pool);
                    code.push(Op::DynObject {
                        d: reg(*dst),
                        keys: *keys,
                        args,
                        n: values.len() as u16,
                    });
                }
                Inst::DictNew {
                    dst,
                    elem,
                    keys,
                    values,
                } => {
                    let args = pool(values, &mut arg_pool);
                    code.push(Op::DictNew {
                        d: reg(*dst),
                        size: elem.size(),
                        is_ref: elem.is_ref(),
                        prim: elem.prim_tag(),
                        keys: *keys,
                        args,
                        n: values.len() as u16,
                    });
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
                Inst::ToError { dst, src } => code.push(Op::ToError {
                    d: reg(*dst),
                    s: reg(*src),
                }),
                Inst::DictKeys { dst, dict } => code.push(Op::DictKeys {
                    d: reg(*dst),
                    o: reg(*dict),
                }),
                Inst::DynDelete { dst, object, name } => code.push(Op::DynDelete {
                    d: reg(*dst),
                    o: reg(*object),
                    name: name.0,
                }),
                Inst::DynCall {
                    dst,
                    callee,
                    name,
                    args,
                } => {
                    let mut all = vec![*callee];
                    all.extend_from_slice(args);
                    let pooled = pool(&all, &mut arg_pool);
                    code.push(Op::DynCall {
                        d: reg(*dst),
                        args: pooled,
                        n: all.len() as u16,
                        name: name.map(|n| n.0).unwrap_or(u32::MAX),
                    });
                }
                Inst::DynIndex { dst, object, index } => code.push(Op::DynIndex {
                    d: reg(*dst),
                    o: reg(*object),
                    i: reg(*index),
                }),
                Inst::DynSetIndex {
                    object,
                    index,
                    value,
                } => code.push(Op::DynSetIndex {
                    o: reg(*object),
                    i: reg(*index),
                    v: reg(*value),
                }),
                Inst::DynSet {
                    object,
                    name,
                    value,
                    ic,
                } => code.push(Op::DynSet {
                    o: reg(*object),
                    name: name.0,
                    v: reg(*value),
                    ic: *ic,
                }),
                Inst::DynAdd { dst, lhs, rhs } => code.push(Op::DynAdd {
                    d: reg(*dst),
                    a: reg(*lhs),
                    b: reg(*rhs),
                }),
                Inst::CallClosure { dst, args } => {
                    let args = pool(args, &mut arg_pool);
                    code.push(Op::CallClo {
                        d: dst.map(reg).unwrap_or(NO_REG),
                        args,
                    });
                }
                Inst::InstanceOf { dst, object, class } => code.push(Op::InstOf {
                    d: reg(*dst),
                    o: reg(*object),
                    class: *class,
                }),
                Inst::IfaceGet {
                    dst,
                    object,
                    iface,
                    member,
                } => code.push(Op::IGet {
                    d: reg(*dst),
                    o: reg(*object),
                    iface: *iface as u16,
                    member: *member as u16,
                }),
                Inst::IfaceSet {
                    object,
                    iface,
                    member,
                    value,
                } => code.push(Op::ISet {
                    o: reg(*object),
                    iface: *iface as u16,
                    member: *member as u16,
                    v: reg(*value),
                }),
                Inst::CallIface {
                    dst,
                    iface,
                    method,
                    args,
                } => {
                    let args = pool(args, &mut arg_pool);
                    code.push(Op::ICall {
                        d: dst.map(reg).unwrap_or(NO_REG),
                        iface: *iface as u16,
                        method: *method as u16,
                        args,
                    });
                }
                Inst::CallHost { dst, host, args } => {
                    let args = pool(args, &mut arg_pool);
                    code.push(Op::CallHost {
                        d: dst.map(reg).unwrap_or(NO_REG),
                        host: *host,
                        args,
                    });
                }
            }
        }
        let next = bi + 1;
        match &block.term {
            Terminator::Jump(t) => {
                if t.0 as usize != next {
                    fixups.push((code.len(), t.0 as usize));
                    code.push(Op::Jmp { t: 0 });
                }
            }
            Terminator::Branch { cond, then, else_ } => {
                if let Some((op, ty, lhs, rhs)) = fused_cmp {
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
        block_end[bi] = code.len() as u32;
    }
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
    for (at, block) in fixups {
        let target = block_start[block];
        match &mut code[at] {
            Op::Jmp { t }
            | Op::JmpIf { t, .. }
            | Op::JmpIfNot { t, .. }
            | Op::JmpLtI32 { t, .. }
            | Op::JmpLeI32 { t, .. }
            | Op::JmpGeI32 { t, .. }
            | Op::JmpGtI32 { t, .. }
            | Op::JmpEqI32 { t, .. }
            | Op::JmpNeI32 { t, .. }
            | Op::JmpLtF64 { t, .. }
            | Op::JmpNotLtF64 { t, .. }
            | Op::JmpLeF64 { t, .. }
            | Op::JmpNotLeF64 { t, .. } => *t = target,
            _ => unreachable!("fixup on a non-jump"),
        }
    }
    Ok(Function {
        dyn_sig: f.dyn_sig.clone(),
        name: f.name.clone(),
        n_regs: alloc.n_regs,
        n_params: f.params.len() as u32,
        ret: f.ret,
        code,
        arg_pool,
        ptr_regs: alloc.ptr_regs,
        captures: f.captures.clone(),
        handlers,
    })
}

fn jmp_cmp(op: CmpOp, ty: MTy, a: Reg, b: Reg, jump_if_true: bool) -> Op {
    use CmpOp::*;
    match (ty, op, jump_if_true) {
        (MTy::I32, Lt, true) => Op::JmpLtI32 { a, b, t: 0 },
        (MTy::I32, Lt, false) => Op::JmpGeI32 { a, b, t: 0 },
        (MTy::I32, Le, true) => Op::JmpLeI32 { a, b, t: 0 },
        (MTy::I32, Le, false) => Op::JmpGtI32 { a, b, t: 0 },
        (MTy::I32, Gt, true) => Op::JmpGtI32 { a, b, t: 0 },
        (MTy::I32, Gt, false) => Op::JmpLeI32 { a, b, t: 0 },
        (MTy::I32, Ge, true) => Op::JmpGeI32 { a, b, t: 0 },
        (MTy::I32, Ge, false) => Op::JmpLtI32 { a, b, t: 0 },
        (MTy::I32, Eq, true) => Op::JmpEqI32 { a, b, t: 0 },
        (MTy::I32, Eq, false) => Op::JmpNeI32 { a, b, t: 0 },
        (MTy::I32, Ne, true) => Op::JmpNeI32 { a, b, t: 0 },
        (MTy::I32, Ne, false) => Op::JmpEqI32 { a, b, t: 0 },
        // IEEE-754 float: preserve NaN semantics by inverting via
        // `NotLt`/`NotLe`.
        (MTy::F64, Lt, true) => Op::JmpLtF64 { a, b, t: 0 },
        (MTy::F64, Lt, false) => Op::JmpNotLtF64 { a, b, t: 0 },
        (MTy::F64, Le, true) => Op::JmpLeF64 { a, b, t: 0 },
        (MTy::F64, Le, false) => Op::JmpNotLeF64 { a, b, t: 0 },
        (MTy::F64, Gt, true) => Op::JmpLtF64 { a: b, b: a, t: 0 },
        (MTy::F64, Gt, false) => Op::JmpNotLtF64 { a: b, b: a, t: 0 },
        (MTy::F64, Ge, true) => Op::JmpLeF64 { a: b, b: a, t: 0 },
        (MTy::F64, Ge, false) => Op::JmpNotLeF64 { a: b, b: a, t: 0 },
        _ => unreachable!("unsupported fused compare"),
    }
}

fn field_offset(func: &str, offset: u32) -> Result<u16, CodegenError> {
    u16::try_from(offset).map_err(|_| {
        CodegenError(format!(
            "in `{func}`: field offset {offset} exceeds 65535 bytes"
        ))
    })
}

fn const_k(consts: &mut Vec<u64>, d: Reg, bits: u64) -> Op {
    let k = match consts.iter().position(|&c| c == bits) {
        Some(i) => i as u32,
        None => {
            consts.push(bits);
            consts.len() as u32 - 1
        }
    };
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
