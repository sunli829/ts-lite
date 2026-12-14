//! Compiles ECMAScript RegExp AST into flat bytecode IR with peephole
//! optimizations (possessive quantifier promotion, literal coalescing,
//! prefix analysis, and reversed lookbehind subprograms).

use crate::{
    ast::{Anchor, AsciiSet, Ast, CodePointSet, Flags},
    parser::Parsed,
};

/// Compiled character class supporting both O(1) ASCII bitset checks and
/// binary-searched full Unicode/BMP interval checks.
#[derive(Clone, Debug)]
pub(crate) struct CompiledClass {
    pub(crate) ascii: AsciiSet,
    pub(crate) set: CodePointSet,
    /// True when the class contains no code point >= 128.
    pub(crate) ascii_only: bool,
}

impl CompiledClass {
    pub(crate) fn from_set(set: CodePointSet) -> Self {
        let ascii = set.ascii_set();
        let ascii_only = set.ranges.last().is_none_or(|&(_, hi)| hi < 128);
        Self {
            ascii,
            set,
            ascii_only,
        }
    }

    pub(crate) fn from_single(cp: u32) -> Self {
        Self::from_set(CodePointSet::from_single(cp))
    }

    #[inline(always)]
    pub(crate) fn contains_ascii(&self, b: u8) -> bool {
        self.ascii.contains(b)
    }

    #[inline(always)]
    pub(crate) fn contains_cp(&self, cp: u32) -> bool {
        if cp < 128 {
            self.ascii.contains(cp as u8)
        } else if self.ascii_only {
            false
        } else {
            self.set.contains(cp)
        }
    }

    pub(crate) fn is_disjoint_from(&self, other: &Self) -> bool {
        if !self.ascii.is_disjoint(other.ascii) {
            return false;
        }
        if self.ascii_only || other.ascii_only {
            return true;
        }
        // Two-pointer overlap check on sorted ranges.
        let (mut i, mut j) = (0, 0);
        let a = &self.set.ranges;
        let b = &other.set.ranges;
        while i < a.len() && j < b.len() {
            if a[i].1 < b[j].0 {
                i += 1;
            } else if b[j].1 < a[i].0 {
                j += 1;
            } else {
                return false;
            }
        }
        true
    }
}

/// Bytecode instruction for the regex VM and Cranelift JIT.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Op {
    /// Match exact ASCII byte slice `bytes[off..off+len]` (forward only).
    Bytes { off: u32, len: u32 },
    /// Match a single exact code point.
    Char(u32),
    /// Match a single code point in `classes[idx]`.
    Class(u32),
    /// Match `count` consecutive code points in `classes[class]`.
    FixedClass { class: u32, count: u32 },
    /// Repeat `classes[class]` between `min` and `max` (`u32::MAX` =
    /// unbounded).
    RepeatClass {
        class: u32,
        min: u32,
        max: u32,
        greedy: bool,
        possessive: bool,
    },
    /// Zero-width anchor assertion.
    Anchor(Anchor),
    /// Record current position into capture slot `slot`.
    Save(u32),
    /// Reset capture slots `start..end` to `usize::MAX`.
    ClearSlots { start: u32, end: u32 },
    /// Record current position in `loop_pos[loop_id]`.
    LoopEnter { loop_id: u32 },
    /// Fail if current position equals `loop_pos[loop_id]`.
    LoopCheck { loop_id: u32 },
    /// Initialize loop counter `cnt[id] = 0`.
    CountInit { id: u32 },
    /// Branch based on loop counter `cnt[id]` vs `min`/`max`.
    CountBranch {
        id: u32,
        min: u32,
        max: u32,
        greedy: bool,
        body_pc: u32,
        exit_pc: u32,
    },
    /// Advance loop counter `cnt[id] += 1`, failing on empty optional match.
    CountStep { id: u32, min: u32, loop_id: u32 },
    /// Match backreference to capture groups `backref_groups[off..off+len]`.
    Backref { off: u32, len: u32, icase: bool },
    /// Run lookahead or lookbehind subprogram (`subprogs[subprog].behind`
    /// indicates direction).
    Lookaround {
        subprog: u32,
        positive: bool,
        clear_start: u32,
        clear_end: u32,
    },
    /// Unconditional jump to `pc`.
    Jump(u32),
    /// Fork: try `primary`, backtrack to `secondary` on failure.
    Split(u32, u32),
    /// Accept match.
    Match,
}

/// A compiled bytecode sequence (main pattern or a lookaround assertion).
#[derive(Clone, Debug)]
pub(crate) struct Code {
    pub(crate) ops: Vec<Op>,
    pub(crate) behind: bool,
}

/// Fully compiled ECMAScript regular expression program.
#[derive(Clone, Debug)]
pub(crate) struct Program {
    pub(crate) main: Code,
    pub(crate) subprogs: Vec<Code>,
    pub(crate) classes: Vec<CompiledClass>,
    pub(crate) bytes: Vec<u8>,
    pub(crate) backref_groups: Vec<u32>,
    pub(crate) flags: Flags,
    pub(crate) num_groups: u32,
    pub(crate) num_slots: u32,
    pub(crate) num_loops: u32,
    pub(crate) num_counters: u32,
    pub(crate) group_names: Vec<Option<String>>,
    /// True if match can only start at index 0 (not multiline `^`).
    pub(crate) anchored_start: bool,
    /// Exact required first ASCII byte (valid for all inputs), if any.
    pub(crate) first_byte: Option<u8>,
    /// Allowed first ASCII bytes on pure-ASCII input, if constrained.
    pub(crate) first_ascii: Option<AsciiSet>,
    /// True if `\b`/`\B` treats `ſ` (U+017F) and `K` (U+212A) as word chars.
    pub(crate) unicode_icase: bool,
}

const UNROLL_LIMIT: u32 = 16;

pub(crate) fn compile(parsed: Parsed, flags: Flags) -> Program {
    let mut c = Compiler {
        subprogs: Vec::new(),
        classes: Vec::new(),
        bytes: Vec::new(),
        backref_groups: Vec::new(),
        num_loops: 0,
        num_counters: 0,
    };

    let mut ops = Vec::new();
    ops.push(Op::Save(0));
    c.emit(&parsed.ast, false, &mut ops);
    ops.push(Op::Save(1));
    ops.push(Op::Match);

    let mut main = Code { ops, behind: false };
    mark_possessive(&mut main.ops, &c.classes, &c.bytes);
    for sub in &mut c.subprogs {
        mark_possessive(&mut sub.ops, &c.classes, &c.bytes);
    }

    let (anchored_start, first_byte, first_ascii) = analyze_prefix(&main.ops, &c.classes, &c.bytes);

    let num_groups = parsed.num_groups;
    let num_slots = (num_groups + 1) * 2;
    Program {
        main,
        subprogs: c.subprogs,
        classes: c.classes,
        bytes: c.bytes,
        backref_groups: c.backref_groups,
        flags,
        num_groups,
        num_slots,
        num_loops: c.num_loops,
        num_counters: c.num_counters,
        group_names: parsed.group_names,
        anchored_start,
        first_byte,
        first_ascii,
        unicode_icase: flags.is_unicode() && flags.icase,
    }
}

struct Compiler {
    subprogs: Vec<Code>,
    classes: Vec<CompiledClass>,
    bytes: Vec<u8>,
    backref_groups: Vec<u32>,
    num_loops: u32,
    num_counters: u32,
}

impl Compiler {
    fn add_class(&mut self, class: CompiledClass) -> u32 {
        let id = self.classes.len() as u32;
        self.classes.push(class);
        id
    }

    fn add_bytes(&mut self, slice: &[u8]) -> (u32, u32) {
        let off = self.bytes.len() as u32;
        self.bytes.extend_from_slice(slice);
        (off, slice.len() as u32)
    }

    fn alloc_loop(&mut self) -> u32 {
        let id = self.num_loops;
        self.num_loops += 1;
        id
    }

    fn alloc_counter(&mut self) -> u32 {
        let id = self.num_counters;
        self.num_counters += 1;
        id
    }

    fn emit(&mut self, ast: &Ast, behind: bool, ops: &mut Vec<Op>) {
        match ast {
            Ast::Empty => {}
            Ast::Char(cp) => {
                if !behind && *cp < 128 {
                    let (off, len) = self.add_bytes(&[*cp as u8]);
                    ops.push(Op::Bytes { off, len });
                } else {
                    ops.push(Op::Char(*cp));
                }
            }
            Ast::Class(set) => {
                if let Some(cp) = set.single_cp() {
                    if !behind && cp < 128 {
                        let (off, len) = self.add_bytes(&[cp as u8]);
                        ops.push(Op::Bytes { off, len });
                    } else {
                        ops.push(Op::Char(cp));
                    }
                } else {
                    let id = self.add_class(CompiledClass::from_set(set.clone()));
                    ops.push(Op::Class(id));
                }
            }
            Ast::Anchor(a) => ops.push(Op::Anchor(*a)),
            Ast::Seq(items) => {
                if behind {
                    for item in items.iter().rev() {
                        self.emit(item, true, ops);
                    }
                } else {
                    let mut i = 0;
                    while i < items.len() {
                        // Coalesce consecutive exact ASCII characters into one
                        // Op::Bytes.
                        if let Some(b) = exact_ascii_byte(&items[i]) {
                            let mut run = vec![b];
                            let mut j = i + 1;
                            while j < items.len() {
                                if let Some(b2) = exact_ascii_byte(&items[j]) {
                                    run.push(b2);
                                    j += 1;
                                } else {
                                    break;
                                }
                            }
                            let (off, len) = self.add_bytes(&run);
                            ops.push(Op::Bytes { off, len });
                            i = j;
                        } else {
                            self.emit(&items[i], false, ops);
                            i += 1;
                        }
                    }
                }
            }
            Ast::Alt(branches) => {
                if branches.is_empty() {
                    return;
                }
                if branches.len() == 1 {
                    self.emit(&branches[0], behind, ops);
                    return;
                }
                let mut jumps_to_end = Vec::with_capacity(branches.len() - 1);
                for (idx, branch) in branches.iter().enumerate() {
                    let is_last = idx + 1 == branches.len();
                    if is_last {
                        self.emit(branch, behind, ops);
                    } else {
                        let split_pc = ops.len();
                        ops.push(Op::Split(0, 0));
                        let branch_pc = ops.len() as u32;
                        self.emit(branch, behind, ops);
                        let jmp_pc = ops.len();
                        ops.push(Op::Jump(0));
                        jumps_to_end.push(jmp_pc);
                        let next_pc = ops.len() as u32;
                        ops[split_pc] = Op::Split(branch_pc, next_pc);
                    }
                }
                let end_pc = ops.len() as u32;
                for jmp_pc in jumps_to_end {
                    ops[jmp_pc] = Op::Jump(end_pc);
                }
            }
            Ast::Group { index, body } => {
                if let Some(g) = *index {
                    let s0 = g * 2;
                    let s1 = g * 2 + 1;
                    if behind {
                        // Walking backward: we hit the end of the group first,
                        // then the start.
                        ops.push(Op::Save(s1));
                        self.emit(body, true, ops);
                        ops.push(Op::Save(s0));
                    } else {
                        ops.push(Op::Save(s0));
                        self.emit(body, false, ops);
                        ops.push(Op::Save(s1));
                    }
                } else {
                    self.emit(body, behind, ops);
                }
            }
            Ast::Backref { groups, icase } => {
                let off = self.backref_groups.len() as u32;
                self.backref_groups.extend_from_slice(groups);
                ops.push(Op::Backref {
                    off,
                    len: groups.len() as u32,
                    icase: *icase,
                });
            }
            Ast::Lookaround {
                positive,
                behind: inner_behind,
                body,
            } => {
                let mut sub_ops = Vec::new();
                self.emit(body, *inner_behind, &mut sub_ops);
                sub_ops.push(Op::Match);
                let subprog = self.subprogs.len() as u32;
                self.subprogs.push(Code {
                    ops: sub_ops,
                    behind: *inner_behind,
                });
                let (clear_start, clear_end) = cap_slot_range(body).unwrap_or((0, 0));
                ops.push(Op::Lookaround {
                    subprog,
                    positive: *positive,
                    clear_start,
                    clear_end,
                });
            }
            Ast::Repeat {
                body,
                min,
                max,
                greedy,
            } => {
                self.emit_repeat(body, *min, *max, *greedy, behind, ops);
            }
        }
    }

    fn emit_repeat(
        &mut self,
        body: &Ast,
        min: u32,
        max: Option<u32>,
        greedy: bool,
        behind: bool,
        ops: &mut Vec<Op>,
    ) {
        if max == Some(0) {
            return;
        }
        // Fast path: repeating a single char or character class.
        if let Some(class) = single_char_class(body) {
            if max == Some(min) {
                if min == 1 {
                    self.emit(body, behind, ops);
                } else if !behind && min <= 8 {
                    if let Some(cp) = class.set.single_cp() {
                        if cp < 128 {
                            let buf = vec![cp as u8; min as usize];
                            let (off, len) = self.add_bytes(&buf);
                            ops.push(Op::Bytes { off, len });
                            return;
                        }
                    }
                    let cid = self.add_class(class);
                    ops.push(Op::FixedClass {
                        class: cid,
                        count: min,
                    });
                } else {
                    let cid = self.add_class(class);
                    ops.push(Op::FixedClass {
                        class: cid,
                        count: min,
                    });
                }
                return;
            }
            let cid = self.add_class(class);
            ops.push(Op::RepeatClass {
                class: cid,
                min,
                max: max.unwrap_or(u32::MAX),
                greedy,
                possessive: false,
            });
            return;
        }

        let caps = cap_slot_range(body);
        let nullable = can_match_empty(body);

        // Fast path for non-nullable `body+` (1..inf): single copy of body, no
        // loop guard.
        if min == 1 && max.is_none() && !nullable {
            let body_pc = ops.len() as u32;
            if let Some((start, end)) = caps {
                ops.push(Op::ClearSlots { start, end });
            }
            self.emit(body, behind, ops);
            let split_pc = ops.len();
            ops.push(Op::Split(0, 0));
            let exit_pc = ops.len() as u32;
            ops[split_pc] = if greedy {
                Op::Split(body_pc, exit_pc)
            } else {
                Op::Split(exit_pc, body_pc)
            };
            return;
        }

        // Large bounded repeat: use a runtime loop counter to avoid bytecode
        // blowup.
        let extra = max.map(|m| m.saturating_sub(min));
        if min > UNROLL_LIMIT || extra.is_some_and(|e| e > UNROLL_LIMIT) {
            let cnt_id = self.alloc_counter();
            let loop_id = if nullable {
                self.alloc_loop()
            } else {
                u32::MAX
            };
            ops.push(Op::CountInit { id: cnt_id });
            let check_pc = ops.len();
            ops.push(Op::CountBranch {
                id: cnt_id,
                min,
                max: max.unwrap_or(u32::MAX),
                greedy,
                body_pc: 0,
                exit_pc: 0,
            });
            let body_pc = ops.len() as u32;
            if let Some((start, end)) = caps {
                ops.push(Op::ClearSlots { start, end });
            }
            if nullable {
                ops.push(Op::LoopEnter { loop_id });
            }
            self.emit(body, behind, ops);
            ops.push(Op::CountStep {
                id: cnt_id,
                min,
                loop_id,
            });
            ops.push(Op::Jump(check_pc as u32));
            let exit_pc = ops.len() as u32;
            ops[check_pc] = Op::CountBranch {
                id: cnt_id,
                min,
                max: max.unwrap_or(u32::MAX),
                greedy,
                body_pc,
                exit_pc,
            };
            return;
        }

        // Emit `min` mandatory iterations (empty match allowed per ECMA-262).
        for _ in 0..min {
            if let Some((start, end)) = caps {
                ops.push(Op::ClearSlots { start, end });
            }
            self.emit(body, behind, ops);
        }

        match max {
            None => {
                // Unbounded tail: 0..inf optional iterations.
                let start_pc = ops.len();
                ops.push(Op::Split(0, 0));
                let body_pc = ops.len() as u32;
                if let Some((start, end)) = caps {
                    ops.push(Op::ClearSlots { start, end });
                }
                let loop_id = if nullable {
                    let id = self.alloc_loop();
                    ops.push(Op::LoopEnter { loop_id: id });
                    Some(id)
                } else {
                    None
                };
                self.emit(body, behind, ops);
                if let Some(id) = loop_id {
                    ops.push(Op::LoopCheck { loop_id: id });
                }
                ops.push(Op::Jump(start_pc as u32));
                let exit_pc = ops.len() as u32;
                ops[start_pc] = if greedy {
                    Op::Split(body_pc, exit_pc)
                } else {
                    Op::Split(exit_pc, body_pc)
                };
            }
            Some(m) => {
                let extra = m - min;
                if extra == 0 {
                    return;
                }
                let mut patch_splits = Vec::with_capacity(extra as usize);
                let need_guard = nullable && (caps.is_some() || extra > 1);
                for _ in 0..extra {
                    let split_pc = ops.len();
                    ops.push(Op::Split(0, 0));
                    let body_pc = ops.len() as u32;
                    patch_splits.push((split_pc, body_pc));
                    if let Some((start, end)) = caps {
                        ops.push(Op::ClearSlots { start, end });
                    }
                    let loop_id = if need_guard {
                        let id = self.alloc_loop();
                        ops.push(Op::LoopEnter { loop_id: id });
                        Some(id)
                    } else {
                        None
                    };
                    self.emit(body, behind, ops);
                    if let Some(id) = loop_id {
                        ops.push(Op::LoopCheck { loop_id: id });
                    }
                }
                let exit_pc = ops.len() as u32;
                for (split_pc, body_pc) in patch_splits {
                    ops[split_pc] = if greedy {
                        Op::Split(body_pc, exit_pc)
                    } else {
                        Op::Split(exit_pc, body_pc)
                    };
                }
            }
        }
    }
}

fn exact_ascii_byte(ast: &Ast) -> Option<u8> {
    match ast {
        Ast::Char(cp) if *cp < 128 => Some(*cp as u8),
        Ast::Class(s) => s.single_cp().filter(|&cp| cp < 128).map(|cp| cp as u8),
        _ => None,
    }
}

fn single_char_class(ast: &Ast) -> Option<CompiledClass> {
    match ast {
        Ast::Char(cp) => Some(CompiledClass::from_single(*cp)),
        Ast::Class(set) => Some(CompiledClass::from_set(set.clone())),
        _ => None,
    }
}

/// Returns the inclusive-exclusive capture slot range `(2*min_g, 2*(max_g+1))`
/// for all capturing groups inside `ast`, or `None` if `ast` contains none.
fn cap_slot_range(ast: &Ast) -> Option<(u32, u32)> {
    fn walk(ast: &Ast, lo: &mut u32, hi: &mut u32) {
        match ast {
            Ast::Group { index, body } => {
                if let Some(g) = *index {
                    *lo = (*lo).min(g);
                    *hi = (*hi).max(g);
                }
                walk(body, lo, hi);
            }
            Ast::Seq(xs) | Ast::Alt(xs) => {
                for x in xs {
                    walk(x, lo, hi);
                }
            }
            Ast::Repeat { body, .. } | Ast::Lookaround { body, .. } => walk(body, lo, hi),
            _ => {}
        }
    }
    let mut lo = u32::MAX;
    let mut hi = 0u32;
    walk(ast, &mut lo, &mut hi);
    if lo == u32::MAX {
        None
    } else {
        Some((lo * 2, (hi + 1) * 2))
    }
}

/// Conservatively returns true if `ast` could match an empty string.
fn can_match_empty(ast: &Ast) -> bool {
    match ast {
        Ast::Empty | Ast::Anchor(_) | Ast::Lookaround { .. } | Ast::Backref { .. } => true,
        Ast::Char(_) => false,
        Ast::Class(set) => set.is_empty(),
        Ast::Seq(items) => items.iter().all(can_match_empty),
        Ast::Alt(branches) => branches.iter().any(can_match_empty),
        Ast::Group { body, .. } => can_match_empty(body),
        Ast::Repeat { body, min, .. } => *min == 0 || can_match_empty(body),
    }
}

/// Peephole: marks greedy `RepeatClass` instructions as `possessive` when the
/// following instruction(s) cannot possibly match any code point in the class.
fn mark_possessive(ops: &mut [Op], classes: &[CompiledClass], bytes: &[u8]) {
    for pc in 0..ops.len() {
        let Op::RepeatClass {
            class,
            greedy: true,
            ..
        } = ops[pc]
        else {
            continue;
        };
        if is_following_disjoint(pc + 1, &classes[class as usize], ops, classes, bytes, 0) {
            if let Op::RepeatClass { possessive, .. } = &mut ops[pc] {
                *possessive = true;
            }
        }
    }
}

fn is_following_disjoint(
    mut pc: usize,
    rep_class: &CompiledClass,
    ops: &[Op],
    classes: &[CompiledClass],
    bytes: &[u8],
    depth: u32,
) -> bool {
    if depth > 6 {
        return false;
    }
    let mut steps = 0;
    while pc < ops.len() && steps < 16 {
        steps += 1;
        match ops[pc] {
            Op::Save(_) => pc += 1,
            Op::Jump(target) => pc = target as usize,
            Op::Match => return true,
            Op::Anchor(Anchor::EndOfInput) => return true,
            Op::Anchor(Anchor::EndOfLine) => {
                return !rep_class.contains_cp(0x0A)
                    && !rep_class.contains_cp(0x0D)
                    && !rep_class.contains_cp(0x2028)
                    && !rep_class.contains_cp(0x2029);
            }
            Op::Bytes { off, len } if len > 0 => {
                return !rep_class.contains_cp(bytes[off as usize] as u32);
            }
            Op::Char(cp) => return !rep_class.contains_cp(cp),
            Op::Class(c2) | Op::FixedClass { class: c2, .. } => {
                return rep_class.is_disjoint_from(&classes[c2 as usize]);
            }
            Op::RepeatClass { class: c2, min, .. } if min > 0 => {
                return rep_class.is_disjoint_from(&classes[c2 as usize]);
            }
            Op::Split(a, b) => {
                return is_following_disjoint(
                    a as usize,
                    rep_class,
                    ops,
                    classes,
                    bytes,
                    depth + 1,
                ) && is_following_disjoint(
                    b as usize,
                    rep_class,
                    ops,
                    classes,
                    bytes,
                    depth + 1,
                );
            }
            _ => return false,
        }
    }
    false
}

/// Analyzes the entry of `main.ops` to extract start-anchor and prefix filters.
fn analyze_prefix(
    ops: &[Op],
    classes: &[CompiledClass],
    bytes: &[u8],
) -> (bool, Option<u8>, Option<AsciiSet>) {
    let mut pc = 0usize;
    let mut anchored_start = false;
    while pc < ops.len() {
        match ops[pc] {
            Op::Save(_) | Op::ClearSlots { .. } => pc += 1,
            Op::Anchor(Anchor::StartOfInput) => {
                anchored_start = true;
                pc += 1;
            }
            _ => break,
        }
    }
    let first_byte = required_first_ascii_byte(pc, ops, classes, bytes, 0);
    let first_ascii = possible_first_ascii(pc, ops, classes, bytes, 0);
    (anchored_start, first_byte, first_ascii)
}

/// Exact single ASCII byte (`< 128`) that MUST appear at the start of any match
/// (sound for both ASCII and non-ASCII inputs).
fn required_first_ascii_byte(
    mut pc: usize,
    ops: &[Op],
    classes: &[CompiledClass],
    bytes: &[u8],
    depth: u32,
) -> Option<u8> {
    if depth > 6 {
        return None;
    }
    let mut steps = 0;
    while pc < ops.len() && steps < 16 {
        steps += 1;
        match ops[pc] {
            Op::Save(_) | Op::ClearSlots { .. } | Op::LoopEnter { .. } => pc += 1,
            Op::Jump(target) => pc = target as usize,
            Op::Bytes { off, len } if len > 0 => return Some(bytes[off as usize]),
            Op::Char(cp) if cp < 128 => return Some(cp as u8),
            Op::Class(cid) | Op::FixedClass { class: cid, .. } => {
                let c = &classes[cid as usize];
                if c.ascii_only {
                    return c.ascii.single_byte();
                }
                return None;
            }
            Op::RepeatClass {
                class: cid, min, ..
            } if min > 0 => {
                let c = &classes[cid as usize];
                if c.ascii_only {
                    return c.ascii.single_byte();
                }
                return None;
            }
            Op::Split(a, b) => {
                let ba = required_first_ascii_byte(a as usize, ops, classes, bytes, depth + 1)?;
                let bb = required_first_ascii_byte(b as usize, ops, classes, bytes, depth + 1)?;
                return (ba == bb).then_some(ba);
            }
            _ => return None,
        }
    }
    None
}

/// Set of ASCII bytes that may start a match on pure-ASCII input.
fn possible_first_ascii(
    mut pc: usize,
    ops: &[Op],
    classes: &[CompiledClass],
    bytes: &[u8],
    depth: u32,
) -> Option<AsciiSet> {
    if depth > 6 {
        return None;
    }
    let mut steps = 0;
    while pc < ops.len() && steps < 16 {
        steps += 1;
        match ops[pc] {
            Op::Save(_) | Op::ClearSlots { .. } | Op::LoopEnter { .. } => pc += 1,
            Op::Jump(target) => pc = target as usize,
            Op::Bytes { off, len } if len > 0 => {
                let mut s = AsciiSet::EMPTY;
                s.insert(bytes[off as usize]);
                return Some(s);
            }
            Op::Char(cp) if cp < 128 => {
                let mut s = AsciiSet::EMPTY;
                s.insert(cp as u8);
                return Some(s);
            }
            Op::Char(_) => return Some(AsciiSet::EMPTY),
            Op::Class(cid) | Op::FixedClass { class: cid, .. } => {
                return Some(classes[cid as usize].ascii);
            }
            Op::RepeatClass {
                class: cid, min, ..
            } if min > 0 => {
                return Some(classes[cid as usize].ascii);
            }
            Op::Split(a, b) => {
                let mut sa = possible_first_ascii(a as usize, ops, classes, bytes, depth + 1)?;
                let sb = possible_first_ascii(b as usize, ops, classes, bytes, depth + 1)?;
                sa.union(sb);
                if sa == AsciiSet::ALL {
                    return None;
                }
                return Some(sa);
            }
            _ => return None,
        }
    }
    None
}
