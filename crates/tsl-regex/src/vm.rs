//! Pure-Rust ECMAScript RegExp backtracking VM.
//!
//! Always available regardless of platform or JIT support (including non-JIT
//! targets such as iOS). Supports ASCII, Latin-1, UCS-2 (legacy BMP), and
//! UTF-16 (`u`/`v` Unicode code-point) inputs, both forward and backward
//! (for lookbehind assertions).

use crate::{
    ast::Anchor,
    compiler::{Code, Op, Program},
    unicode,
};

/// Abstract text input supporting forward and reverse code-point traversal.
pub(crate) trait Input: Copy {
    fn len(self) -> usize;

    /// Reads the code point starting at `pos` and returns `(cp, next_pos)`.
    fn next_cp(self, pos: usize) -> Option<(u32, usize)>;

    /// Reads the code point ending at `pos` and returns `(cp, prev_pos)`.
    fn prev_cp(self, pos: usize) -> Option<(u32, usize)>;

    /// Fast forward match of an exact ASCII byte slice at `pos`.
    fn match_ascii_bytes(self, pos: usize, needle: &[u8]) -> Option<usize>;

    /// Scans forward from `pos` for the first position whose starting unit
    /// matches `byte` (`< 128`), or `None`.
    fn find_ascii_byte(self, pos: usize, byte: u8) -> Option<usize>;

    /// True if all units in `self` are ASCII (`< 128`).
    const IS_ASCII: bool = false;
}

/// Pure ASCII (`< 128`) byte slice input — fastest path.
#[derive(Clone, Copy)]
pub(crate) struct AsciiInput<'a>(pub(crate) &'a [u8]);

impl<'a> Input for AsciiInput<'a> {
    const IS_ASCII: bool = true;

    #[inline(always)]
    fn len(self) -> usize {
        self.0.len()
    }

    #[inline(always)]
    fn next_cp(self, pos: usize) -> Option<(u32, usize)> {
        self.0.get(pos).map(|&b| (b as u32, pos + 1))
    }

    #[inline(always)]
    fn prev_cp(self, pos: usize) -> Option<(u32, usize)> {
        if pos == 0 {
            None
        } else {
            Some((self.0[pos - 1] as u32, pos - 1))
        }
    }

    #[inline(always)]
    fn match_ascii_bytes(self, pos: usize, needle: &[u8]) -> Option<usize> {
        let end = pos + needle.len();
        if end <= self.0.len() && &self.0[pos..end] == needle {
            Some(end)
        } else {
            None
        }
    }

    #[inline(always)]
    fn find_ascii_byte(self, pos: usize, byte: u8) -> Option<usize> {
        self.0[pos..]
            .iter()
            .position(|&b| b == byte)
            .map(|i| pos + i)
    }
}

/// Latin-1 (`0..=255`) single-byte input.
#[derive(Clone, Copy)]
pub(crate) struct Latin1Input<'a>(pub(crate) &'a [u8]);

impl<'a> Input for Latin1Input<'a> {
    #[inline(always)]
    fn len(self) -> usize {
        self.0.len()
    }

    #[inline(always)]
    fn next_cp(self, pos: usize) -> Option<(u32, usize)> {
        self.0.get(pos).map(|&b| (b as u32, pos + 1))
    }

    #[inline(always)]
    fn prev_cp(self, pos: usize) -> Option<(u32, usize)> {
        if pos == 0 {
            None
        } else {
            Some((self.0[pos - 1] as u32, pos - 1))
        }
    }

    #[inline(always)]
    fn match_ascii_bytes(self, pos: usize, needle: &[u8]) -> Option<usize> {
        let end = pos + needle.len();
        if end <= self.0.len() && &self.0[pos..end] == needle {
            Some(end)
        } else {
            None
        }
    }

    #[inline(always)]
    fn find_ascii_byte(self, pos: usize, byte: u8) -> Option<usize> {
        self.0[pos..]
            .iter()
            .position(|&b| b == byte)
            .map(|i| pos + i)
    }
}

/// UCS-2 (16-bit code unit, non-unicode mode) input.
#[derive(Clone, Copy)]
pub(crate) struct Ucs2Input<'a>(pub(crate) &'a [u16]);

impl<'a> Input for Ucs2Input<'a> {
    #[inline(always)]
    fn len(self) -> usize {
        self.0.len()
    }

    #[inline(always)]
    fn next_cp(self, pos: usize) -> Option<(u32, usize)> {
        self.0.get(pos).map(|&u| (u as u32, pos + 1))
    }

    #[inline(always)]
    fn prev_cp(self, pos: usize) -> Option<(u32, usize)> {
        if pos == 0 {
            None
        } else {
            Some((self.0[pos - 1] as u32, pos - 1))
        }
    }

    #[inline(always)]
    fn match_ascii_bytes(self, pos: usize, needle: &[u8]) -> Option<usize> {
        let end = pos + needle.len();
        if end > self.0.len() {
            return None;
        }
        let slice = &self.0[pos..end];
        for i in 0..needle.len() {
            if slice[i] != needle[i] as u16 {
                return None;
            }
        }
        Some(end)
    }

    #[inline(always)]
    fn find_ascii_byte(self, pos: usize, byte: u8) -> Option<usize> {
        let target = byte as u16;
        self.0[pos..]
            .iter()
            .position(|&u| u == target)
            .map(|i| pos + i)
    }
}

/// UTF-16 (`u`/`v` Unicode code-point mode) input with surrogate pair decoding.
#[derive(Clone, Copy)]
pub(crate) struct Utf16Input<'a>(pub(crate) &'a [u16]);

#[inline(always)]
fn is_lead(u: u16) -> bool {
    (0xD800..=0xDBFF).contains(&u)
}

#[inline(always)]
fn is_trail(u: u16) -> bool {
    (0xDC00..=0xDFFF).contains(&u)
}

#[inline(always)]
fn combine_surrogates(hi: u16, lo: u16) -> u32 {
    0x10000 + (((hi as u32 - 0xD800) << 10) | (lo as u32 - 0xDC00))
}

impl<'a> Input for Utf16Input<'a> {
    #[inline(always)]
    fn len(self) -> usize {
        self.0.len()
    }

    #[inline(always)]
    fn next_cp(self, pos: usize) -> Option<(u32, usize)> {
        let u = *self.0.get(pos)?;
        if is_lead(u) {
            if let Some(&lo) = self.0.get(pos + 1) {
                if is_trail(lo) {
                    return Some((combine_surrogates(u, lo), pos + 2));
                }
            }
        }
        Some((u as u32, pos + 1))
    }

    #[inline(always)]
    fn prev_cp(self, pos: usize) -> Option<(u32, usize)> {
        if pos == 0 {
            return None;
        }
        let u = self.0[pos - 1];
        if is_trail(u) && pos >= 2 {
            let hi = self.0[pos - 2];
            if is_lead(hi) {
                return Some((combine_surrogates(hi, u), pos - 2));
            }
        }
        Some((u as u32, pos - 1))
    }

    #[inline(always)]
    fn match_ascii_bytes(self, pos: usize, needle: &[u8]) -> Option<usize> {
        let end = pos + needle.len();
        if end > self.0.len() {
            return None;
        }
        let slice = &self.0[pos..end];
        for i in 0..needle.len() {
            if slice[i] != needle[i] as u16 {
                return None;
            }
        }
        Some(end)
    }

    #[inline(always)]
    fn find_ascii_byte(self, pos: usize, byte: u8) -> Option<usize> {
        let target = byte as u16;
        self.0[pos..]
            .iter()
            .position(|&u| u == target)
            .map(|i| pos + i)
    }
}

/// Undo trail entry for O(1) backtracking without cloning state vectors.
#[derive(Clone, Copy)]
enum Trail {
    Slot(u32, usize),
    LoopPos(u32, usize),
    LoopCnt(u32, u32),
}

/// Backtracking choice point on the VM stack.
#[derive(Clone, Copy)]
enum Frame {
    /// Jump to `pc` at `pos` after rolling back trail to `trail_len`.
    Branch {
        pc: u32,
        pos: usize,
        trail_len: usize,
    },
    /// Backtrack a greedy `RepeatClass` one code point toward `min_pos`.
    GreedyClass {
        next_pc: u32,
        cur_pos: usize,
        min_pos: usize,
        behind: bool,
        trail_len: usize,
    },
    /// Expand a lazy `RepeatClass` by one more code point (up to `rem`
    /// remaining).
    LazyClass {
        next_pc: u32,
        class: u32,
        pos: usize,
        rem: u32,
        behind: bool,
        trail_len: usize,
    },
}

struct VmState<'s> {
    slots: &'s mut [usize],
    loop_pos: Vec<usize>,
    loop_cnt: Vec<u32>,
    trail: Vec<Trail>,
    frames: Vec<Frame>,
}

impl<'s> VmState<'s> {
    fn new(prog: &Program, slots: &'s mut [usize]) -> Self {
        Self {
            slots,
            loop_pos: vec![usize::MAX; prog.num_loops as usize],
            loop_cnt: vec![0; prog.num_counters as usize],
            trail: Vec::new(),
            frames: Vec::new(),
        }
    }

    #[inline(always)]
    fn write_slot(&mut self, slot: u32, val: usize, record: bool) {
        let idx = slot as usize;
        let old = self.slots[idx];
        if old != val {
            if record {
                self.trail.push(Trail::Slot(slot, old));
            }
            self.slots[idx] = val;
        }
    }

    #[inline(always)]
    fn write_loop_pos(&mut self, id: u32, val: usize, record: bool) {
        let idx = id as usize;
        let old = self.loop_pos[idx];
        if old != val {
            if record {
                self.trail.push(Trail::LoopPos(id, old));
            }
            self.loop_pos[idx] = val;
        }
    }

    #[inline(always)]
    fn write_loop_cnt(&mut self, id: u32, val: u32, record: bool) {
        let idx = id as usize;
        let old = self.loop_cnt[idx];
        if old != val {
            if record {
                self.trail.push(Trail::LoopCnt(id, old));
            }
            self.loop_cnt[idx] = val;
        }
    }

    #[inline(always)]
    fn rollback(&mut self, target_len: usize) {
        while self.trail.len() > target_len {
            match self.trail.pop().expect("trail") {
                Trail::Slot(s, old) => self.slots[s as usize] = old,
                Trail::LoopPos(id, old) => self.loop_pos[id as usize] = old,
                Trail::LoopCnt(id, old) => self.loop_cnt[id as usize] = old,
            }
        }
    }
}

/// Runs `prog` against `input` starting at `start` (`sticky` constrains match
/// to begin at `start`). Writes capture slots into `out_slots` (`len >=
/// prog.num_slots`) and returns `true` on match.
pub(crate) fn find_into<I: Input>(
    prog: &Program,
    input: I,
    start: usize,
    sticky: bool,
    out_slots: &mut [usize],
) -> bool {
    let len = input.len();
    if start > len {
        return false;
    }
    let n_slots = prog.num_slots as usize;
    debug_assert!(out_slots.len() >= n_slots);

    // Sticky or anchored-at-start: at most one starting position.
    if sticky || prog.anchored_start {
        if prog.anchored_start && start != 0 {
            return false;
        }
        if let Some(b) = prog.first_byte {
            let Some((cp, _)) = input.next_cp(start) else {
                return false;
            };
            if cp != b as u32 {
                return false;
            }
        } else if I::IS_ASCII {
            if let Some(ref set) = prog.first_ascii {
                let Some((cp, _)) = input.next_cp(start) else {
                    return false;
                };
                if !set.contains(cp as u8) {
                    return false;
                }
            }
        }
        out_slots[..n_slots].fill(usize::MAX);
        let mut st = VmState::new(prog, &mut out_slots[..n_slots]);
        return exec_code(prog, &prog.main, input, start, &mut st, 0, false);
    }

    out_slots[..n_slots].fill(usize::MAX);
    let mut st = VmState::new(prog, &mut out_slots[..n_slots]);
    let mut pos = start;

    loop {
        // Fast prefix skipping before invoking the VM.
        if let Some(b) = prog.first_byte {
            let Some(next) = input.find_ascii_byte(pos, b) else {
                return false;
            };
            pos = next;
        } else if I::IS_ASCII {
            if let Some(ref set) = prog.first_ascii {
                loop {
                    let Some((cp, next)) = input.next_cp(pos) else {
                        return false;
                    };
                    if set.contains(cp as u8) {
                        break;
                    }
                    pos = next;
                }
            }
        }

        st.frames.clear();
        st.trail.clear();
        if exec_code(prog, &prog.main, input, pos, &mut st, 0, false) {
            return true;
        }
        // Reset slots/loop state that may have been dirtied without frames.
        st.slots.fill(usize::MAX);
        if !st.loop_pos.is_empty() {
            st.loop_pos.fill(usize::MAX);
        }
        if !st.loop_cnt.is_empty() {
            st.loop_cnt.fill(0);
        }

        if pos >= len {
            return false;
        }
        // Advance by one code point (or one code unit in non-unicode mode).
        pos = match input.next_cp(pos) {
            Some((_, next)) => next,
            None => return false,
        };
    }
}

fn exec_code<I: Input>(
    prog: &Program,
    code: &Code,
    input: I,
    mut pos: usize,
    st: &mut VmState<'_>,
    base_frame: usize,
    always_record: bool,
) -> bool {
    let ops = &code.ops;
    let behind = code.behind;
    let mut pc = 0usize;

    loop {
        let matched = match ops[pc] {
            Op::Bytes { off, len } => {
                let needle = &prog.bytes[off as usize..(off + len) as usize];
                if let Some(next) = input.match_ascii_bytes(pos, needle) {
                    pos = next;
                    pc += 1;
                    true
                } else {
                    false
                }
            }
            Op::Char(expected) => {
                let step = if behind {
                    input.prev_cp(pos)
                } else {
                    input.next_cp(pos)
                };
                if let Some((cp, next)) = step {
                    if cp == expected {
                        pos = next;
                        pc += 1;
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            }
            Op::Class(cid) => {
                let step = if behind {
                    input.prev_cp(pos)
                } else {
                    input.next_cp(pos)
                };
                if let Some((cp, next)) = step {
                    let cls = &prog.classes[cid as usize];
                    let ok = if I::IS_ASCII {
                        cls.contains_ascii(cp as u8)
                    } else {
                        cls.contains_cp(cp)
                    };
                    if ok {
                        pos = next;
                        pc += 1;
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            }
            Op::FixedClass { class, count } => {
                let cls = &prog.classes[class as usize];
                let mut cur = pos;
                let mut ok = true;
                for _ in 0..count {
                    let step = if behind {
                        input.prev_cp(cur)
                    } else {
                        input.next_cp(cur)
                    };
                    if let Some((cp, next)) = step {
                        let m = if I::IS_ASCII {
                            cls.contains_ascii(cp as u8)
                        } else {
                            cls.contains_cp(cp)
                        };
                        if m {
                            cur = next;
                            continue;
                        }
                    }
                    ok = false;
                    break;
                }
                if ok {
                    pos = cur;
                    pc += 1;
                    true
                } else {
                    false
                }
            }
            Op::RepeatClass {
                class,
                min,
                max,
                greedy,
                possessive,
            } => {
                let cls = &prog.classes[class as usize];
                let mut cur = pos;
                let mut count = 0u32;
                // Consume mandatory `min` code points.
                let mut ok = true;
                while count < min {
                    let step = if behind {
                        input.prev_cp(cur)
                    } else {
                        input.next_cp(cur)
                    };
                    if let Some((cp, next)) = step {
                        let m = if I::IS_ASCII {
                            cls.contains_ascii(cp as u8)
                        } else {
                            cls.contains_cp(cp)
                        };
                        if m {
                            cur = next;
                            count += 1;
                            continue;
                        }
                    }
                    ok = false;
                    break;
                }
                if !ok {
                    false
                } else if greedy {
                    let min_pos = cur;
                    while count < max {
                        let step = if behind {
                            input.prev_cp(cur)
                        } else {
                            input.next_cp(cur)
                        };
                        if let Some((cp, next)) = step {
                            let m = if I::IS_ASCII {
                                cls.contains_ascii(cp as u8)
                            } else {
                                cls.contains_cp(cp)
                            };
                            if m {
                                cur = next;
                                count += 1;
                                continue;
                            }
                        }
                        break;
                    }
                    if !possessive && cur != min_pos {
                        st.frames.push(Frame::GreedyClass {
                            next_pc: (pc + 1) as u32,
                            cur_pos: cur,
                            min_pos,
                            behind,
                            trail_len: st.trail.len(),
                        });
                    }
                    pos = cur;
                    pc += 1;
                    true
                } else {
                    // Lazy: match `min`, push frame to expand one step at a
                    // time on backtrack.
                    let rem = if max == u32::MAX {
                        u32::MAX
                    } else {
                        max - count
                    };
                    if rem > 0 {
                        st.frames.push(Frame::LazyClass {
                            next_pc: (pc + 1) as u32,
                            class,
                            pos: cur,
                            rem,
                            behind,
                            trail_len: st.trail.len(),
                        });
                    }
                    pos = cur;
                    pc += 1;
                    true
                }
            }
            Op::Anchor(anchor) => {
                if check_anchor(anchor, input, pos, prog.unicode_icase) {
                    pc += 1;
                    true
                } else {
                    false
                }
            }
            Op::Save(slot) => {
                let record = always_record || st.frames.len() > base_frame;
                st.write_slot(slot, pos, record);
                pc += 1;
                true
            }
            Op::ClearSlots { start, end } => {
                let record = always_record || st.frames.len() > base_frame;
                for s in start..end {
                    st.write_slot(s, usize::MAX, record);
                }
                pc += 1;
                true
            }
            Op::LoopEnter { loop_id } => {
                let record = always_record || st.frames.len() > base_frame;
                st.write_loop_pos(loop_id, pos, record);
                pc += 1;
                true
            }
            Op::LoopCheck { loop_id } => {
                if st.loop_pos[loop_id as usize] == pos {
                    false
                } else {
                    pc += 1;
                    true
                }
            }
            Op::CountInit { id } => {
                let record = always_record || st.frames.len() > base_frame;
                st.write_loop_cnt(id, 0, record);
                pc += 1;
                true
            }
            Op::CountBranch {
                id,
                min,
                max,
                greedy,
                body_pc,
                exit_pc,
            } => {
                let c = st.loop_cnt[id as usize];
                if c < min {
                    pc = body_pc as usize;
                } else if c >= max {
                    pc = exit_pc as usize;
                } else if greedy {
                    st.frames.push(Frame::Branch {
                        pc: exit_pc,
                        pos,
                        trail_len: st.trail.len(),
                    });
                    pc = body_pc as usize;
                } else {
                    st.frames.push(Frame::Branch {
                        pc: body_pc,
                        pos,
                        trail_len: st.trail.len(),
                    });
                    pc = exit_pc as usize;
                }
                true
            }
            Op::CountStep { id, min, loop_id } => {
                let c = st.loop_cnt[id as usize];
                if c >= min && loop_id != u32::MAX && st.loop_pos[loop_id as usize] == pos {
                    false
                } else {
                    let record = always_record || st.frames.len() > base_frame;
                    st.write_loop_cnt(id, c + 1, record);
                    pc += 1;
                    true
                }
            }
            Op::Backref { off, len, icase } => {
                let groups = &prog.backref_groups[off as usize..(off + len) as usize];
                let mut found: Option<(usize, usize)> = None;
                for &g in groups {
                    let s = st.slots[(g * 2) as usize];
                    let e = st.slots[(g * 2 + 1) as usize];
                    if s != usize::MAX && e != usize::MAX {
                        found = Some((s, e));
                        break;
                    }
                }
                match found {
                    None => {
                        // Unmatched capture group matches empty string per
                        // ECMA-262.
                        pc += 1;
                        true
                    }
                    Some((cap_s, cap_e)) => {
                        if let Some(next_pos) = match_backref(
                            input,
                            pos,
                            cap_s,
                            cap_e,
                            behind,
                            icase,
                            prog.flags.is_unicode(),
                        ) {
                            pos = next_pos;
                            pc += 1;
                            true
                        } else {
                            false
                        }
                    }
                }
            }
            Op::Lookaround {
                subprog,
                positive,
                clear_start,
                clear_end,
                ..
            } => {
                let sub = &prog.subprogs[subprog as usize];
                let sub_base = st.frames.len();
                let saved_trail = st.trail.len();
                // Always record trail inside lookaround so we can cleanly
                // undo on negative lookaround or failed positive lookaround.
                let sub_ok = exec_code(prog, sub, input, pos, st, sub_base, true);
                // Lookaround is atomic in ECMA-262: discard inner choice
                // points.
                st.frames.truncate(sub_base);
                if positive {
                    if sub_ok {
                        pc += 1;
                        true
                    } else {
                        st.rollback(saved_trail);
                        false
                    }
                } else {
                    // Negative lookaround always discards any captures written
                    // inside it.
                    st.rollback(saved_trail);
                    if !sub_ok {
                        let record = always_record || st.frames.len() > base_frame;
                        for s in clear_start..clear_end {
                            st.write_slot(s, usize::MAX, record);
                        }
                        pc += 1;
                        true
                    } else {
                        false
                    }
                }
            }
            Op::Jump(target) => {
                pc = target as usize;
                true
            }
            Op::Split(primary, secondary) => {
                // Fast-reject primary if its first op cannot match here.
                if quick_reject(prog, ops, primary as usize, input, pos, behind) {
                    pc = secondary as usize;
                } else {
                    st.frames.push(Frame::Branch {
                        pc: secondary,
                        pos,
                        trail_len: st.trail.len(),
                    });
                    pc = primary as usize;
                }
                true
            }
            Op::Match => return true,
        };

        if matched {
            continue;
        }

        // Backtrack to the most recent choice point above `base_frame`.
        loop {
            if st.frames.len() <= base_frame {
                return false;
            }
            match st.frames.pop().expect("frame") {
                Frame::Branch {
                    pc: next_pc,
                    pos: next_pos,
                    trail_len,
                } => {
                    st.rollback(trail_len);
                    pc = next_pc as usize;
                    pos = next_pos;
                    break;
                }
                Frame::GreedyClass {
                    next_pc,
                    cur_pos,
                    min_pos,
                    behind: f_behind,
                    trail_len,
                } => {
                    st.rollback(trail_len);
                    // Step back one code point toward `min_pos`.
                    let stepped = if f_behind {
                        input.next_cp(cur_pos).map(|(_, p)| p)
                    } else {
                        input.prev_cp(cur_pos).map(|(_, p)| p)
                    };
                    let Some(new_pos) = stepped else {
                        continue;
                    };
                    if new_pos != min_pos {
                        st.frames.push(Frame::GreedyClass {
                            next_pc,
                            cur_pos: new_pos,
                            min_pos,
                            behind: f_behind,
                            trail_len,
                        });
                    }
                    pc = next_pc as usize;
                    pos = new_pos;
                    break;
                }
                Frame::LazyClass {
                    next_pc,
                    class,
                    pos: cur_pos,
                    rem,
                    behind: f_behind,
                    trail_len,
                } => {
                    st.rollback(trail_len);
                    let cls = &prog.classes[class as usize];
                    let step = if f_behind {
                        input.prev_cp(cur_pos)
                    } else {
                        input.next_cp(cur_pos)
                    };
                    let Some((cp, next_pos)) = step else {
                        continue;
                    };
                    let ok = if I::IS_ASCII {
                        cls.contains_ascii(cp as u8)
                    } else {
                        cls.contains_cp(cp)
                    };
                    if !ok {
                        continue;
                    }
                    let next_rem = if rem == u32::MAX { u32::MAX } else { rem - 1 };
                    if next_rem > 0 {
                        st.frames.push(Frame::LazyClass {
                            next_pc,
                            class,
                            pos: next_pos,
                            rem: next_rem,
                            behind: f_behind,
                            trail_len,
                        });
                    }
                    pc = next_pc as usize;
                    pos = next_pos;
                    break;
                }
            }
        }
    }
}

/// Checks if the instruction at `pc` is guaranteed to fail immediately at `pos`
/// (avoiding pushing a useless backtrack frame on `Split`).
#[inline(always)]
fn quick_reject<I: Input>(
    prog: &Program,
    ops: &[Op],
    pc: usize,
    input: I,
    pos: usize,
    behind: bool,
) -> bool {
    match ops[pc] {
        Op::Bytes { off, len } => {
            let needle = &prog.bytes[off as usize..(off + len) as usize];
            input.match_ascii_bytes(pos, needle).is_none()
        }
        Op::Char(expected) => {
            let step = if behind {
                input.prev_cp(pos)
            } else {
                input.next_cp(pos)
            };
            step.is_none_or(|(cp, _)| cp != expected)
        }
        Op::Class(cid) | Op::FixedClass { class: cid, .. } => {
            let step = if behind {
                input.prev_cp(pos)
            } else {
                input.next_cp(pos)
            };
            let cls = &prog.classes[cid as usize];
            step.is_none_or(|(cp, _)| {
                if I::IS_ASCII {
                    !cls.contains_ascii(cp as u8)
                } else {
                    !cls.contains_cp(cp)
                }
            })
        }
        Op::RepeatClass {
            class: cid, min, ..
        } if min > 0 => {
            let step = if behind {
                input.prev_cp(pos)
            } else {
                input.next_cp(pos)
            };
            let cls = &prog.classes[cid as usize];
            step.is_none_or(|(cp, _)| {
                if I::IS_ASCII {
                    !cls.contains_ascii(cp as u8)
                } else {
                    !cls.contains_cp(cp)
                }
            })
        }
        _ => false,
    }
}

#[inline(always)]
fn check_anchor<I: Input>(anchor: Anchor, input: I, pos: usize, unicode_icase: bool) -> bool {
    match anchor {
        Anchor::StartOfInput => pos == 0,
        Anchor::EndOfInput => pos == input.len(),
        Anchor::StartOfLine => {
            pos == 0
                || input
                    .prev_cp(pos)
                    .is_some_and(|(cp, _)| unicode::is_line_terminator(cp))
        }
        Anchor::EndOfLine => {
            pos == input.len()
                || input
                    .next_cp(pos)
                    .is_some_and(|(cp, _)| unicode::is_line_terminator(cp))
        }
        Anchor::WordBoundary | Anchor::NonWordBoundary => {
            let prev_w = input
                .prev_cp(pos)
                .is_some_and(|(cp, _)| unicode::is_word_cp(cp, unicode_icase));
            let next_w = input
                .next_cp(pos)
                .is_some_and(|(cp, _)| unicode::is_word_cp(cp, unicode_icase));
            if matches!(anchor, Anchor::WordBoundary) {
                prev_w != next_w
            } else {
                prev_w == next_w
            }
        }
    }
}

fn match_backref<I: Input>(
    input: I,
    mut pos: usize,
    cap_s: usize,
    cap_e: usize,
    behind: bool,
    icase: bool,
    is_unicode: bool,
) -> Option<usize> {
    if behind {
        let mut cur = cap_e;
        while cur > cap_s {
            let (c1, prev_cap) = input.prev_cp(cur)?;
            let (c2, prev_pos) = input.prev_cp(pos)?;
            if !cp_eq(c1, c2, icase, is_unicode) {
                return None;
            }
            cur = prev_cap;
            pos = prev_pos;
        }
        Some(pos)
    } else {
        let mut cur = cap_s;
        while cur < cap_e {
            let (c1, next_cap) = input.next_cp(cur)?;
            let (c2, next_pos) = input.next_cp(pos)?;
            if !cp_eq(c1, c2, icase, is_unicode) {
                return None;
            }
            cur = next_cap;
            pos = next_pos;
        }
        Some(pos)
    }
}

#[inline(always)]
fn cp_eq(a: u32, b: u32, icase: bool, is_unicode: bool) -> bool {
    if a == b {
        return true;
    }
    if !icase {
        return false;
    }
    unicode::canonicalize(a, is_unicode) == unicode::canonicalize(b, is_unicode)
}
