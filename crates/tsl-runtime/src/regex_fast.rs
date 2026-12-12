//! Fast ASCII regular expression compiler and matcher for common ECMAScript
//! patterns (no backreferences, lookarounds, or Unicode property escapes).
//!
//! Any pattern using features outside this fast subset returns `None` from
//! [`FastRegex::compile`] and falls back seamlessly to `regress`, preserving
//! full ECMAScript compliance.

/// Maximum capture slots supported (`(MAX_GROUPS + 1) * 2`, i.e. full match +
/// up to 15 capture groups).
pub(crate) const MAX_SLOTS: usize = 32;

/// 128-bit ASCII byte membership set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AsciiSet([u64; 2]);

impl AsciiSet {
    const EMPTY: Self = Self([0, 0]);
    const ALL: Self = Self([u64::MAX, u64::MAX]);

    #[inline(always)]
    fn insert(&mut self, b: u8) {
        debug_assert!(b < 128);
        self.0[(b >> 6) as usize] |= 1u64 << (b & 63);
    }

    #[inline(always)]
    fn insert_icase(&mut self, b: u8, icase: bool) {
        self.insert(b);
        if icase {
            if b.is_ascii_lowercase() {
                self.insert(b - 32);
            } else if b.is_ascii_uppercase() {
                self.insert(b + 32);
            }
        }
    }

    #[inline(always)]
    fn contains(&self, b: u8) -> bool {
        debug_assert!(b < 128);
        ((self.0[(b >> 6) as usize] >> (b & 63)) & 1) != 0
    }

    #[inline(always)]
    fn union(&mut self, other: Self) {
        self.0[0] |= other.0[0];
        self.0[1] |= other.0[1];
    }

    #[inline(always)]
    fn invert(self) -> Self {
        Self([!self.0[0], !self.0[1]])
    }

    fn digits() -> Self {
        let mut s = Self::EMPTY;
        for b in b'0'..=b'9' {
            s.insert(b);
        }
        s
    }

    fn word() -> Self {
        let mut s = Self::EMPTY;
        for b in b'0'..=b'9' {
            s.insert(b);
        }
        for b in b'A'..=b'Z' {
            s.insert(b);
        }
        for b in b'a'..=b'z' {
            s.insert(b);
        }
        s.insert(b'_');
        s
    }

    fn space() -> Self {
        let mut s = Self::EMPTY;
        for &b in &[b' ', b'\t', b'\n', b'\r', 0x0B, 0x0C] {
            s.insert(b);
        }
        s
    }

    fn dot(dot_all: bool) -> Self {
        if dot_all {
            Self::ALL
        } else {
            let mut s = Self::ALL;
            s.0[0] &= !((1u64 << b'\n') | (1u64 << b'\r'));
            s
        }
    }

    fn single_byte(&self) -> Option<u8> {
        let count = self.0[0].count_ones() + self.0[1].count_ones();
        if count != 1 {
            return None;
        }
        if self.0[0] != 0 {
            Some(self.0[0].trailing_zeros() as u8)
        } else {
            Some(64 + self.0[1].trailing_zeros() as u8)
        }
    }
}

#[derive(Clone, Debug)]
enum Op {
    /// Literal byte slice in `lits[off..off + len]`.
    Bytes { off: u32, len: u32 },
    /// Single byte matching ASCII set.
    Class(AsciiSet),
    /// Exact `count` bytes matching `set` (no backtracking).
    FixedClass { set: AsciiSet, count: u32 },
    /// `min..=max` bytes matching `set` (`max == u32::MAX` means unbounded).
    /// When `possessive` is true, the following op cannot match `set`, so no
    /// backtracking is needed.
    RepeatClass {
        set: AsciiSet,
        min: u32,
        max: u32,
        greedy: bool,
        possessive: bool,
    },
    /// `^` (start of input, or start of line if `multiline`).
    Start { multiline: bool },
    /// `$` (end of input, or end of line if `multiline`).
    End { multiline: bool },
    /// `\b` / `\B`.
    WordBoundary { negated: bool },
    /// Record current position into capture slot `slot`.
    Save(u8),
    /// Unconditional jump.
    Jump(u32),
    /// Try `first`, backtrack to `second`.
    Split(u32, u32),
    /// Successful match.
    Match,
}

#[derive(Clone, Debug)]
pub(crate) struct FastRegex {
    ops: Vec<Op>,
    lits: Vec<u8>,
    /// Number of capture slots `(groups + 1) * 2`.
    pub(crate) slots: usize,
    /// True if pattern is anchored at input start (`^` without `m`).
    anchored_start: bool,
    /// Optional exact required first byte (for instant rejection / memchr scan).
    first_byte: Option<u8>,
    /// Optional first-byte ASCII set (when not a single byte).
    first_set: Option<AsciiSet>,
}

// ----- Parser AST -----

enum Node {
    Empty,
    Seq(Vec<Node>),
    Alt(Vec<Node>),
    Byte(u8),
    Class(AsciiSet),
    Start,
    End,
    WordBoundary(bool),
    Group {
        index: Option<u8>,
        body: Box<Node>,
    },
    Repeat {
        body: Box<Node>,
        min: u32,
        max: Option<u32>,
        greedy: bool,
    },
}

struct Parser<'a> {
    src: &'a [u8],
    pos: usize,
    icase: bool,
    dot_all: bool,
    groups: u8,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        Some(b)
    }

    fn parse_alt(&mut self) -> Option<Node> {
        let mut branches = vec![self.parse_seq()?];
        while self.peek() == Some(b'|') {
            self.pos += 1;
            branches.push(self.parse_seq()?);
        }
        if branches.len() == 1 {
            Some(branches.pop().expect("one branch"))
        } else {
            Some(Node::Alt(branches))
        }
    }

    fn parse_seq(&mut self) -> Option<Node> {
        let mut items = Vec::new();
        while let Some(b) = self.peek() {
            if b == b'|' || b == b')' {
                break;
            }
            let atom = self.parse_atom()?;
            let item = self.parse_quantifier(atom)?;
            items.push(item);
        }
        match items.len() {
            0 => Some(Node::Empty),
            1 => Some(items.pop().expect("one item")),
            _ => Some(Node::Seq(items)),
        }
    }

    fn parse_atom(&mut self) -> Option<Node> {
        let b = self.next()?;
        if b >= 0x80 {
            return None;
        }
        match b {
            b'^' => Some(Node::Start),
            b'$' => Some(Node::End),
            b'.' => Some(Node::Class(AsciiSet::dot(self.dot_all))),
            b'(' => self.parse_group(),
            b'[' => self.parse_class(),
            b'\\' => self.parse_escape(),
            b'*' | b'+' | b'?' | b')' => None,
            b'{' => {
                // Lone `{` when not a valid quantifier is a literal in non-u JS,
                // but bail out to `regress` to stay 100% exact.
                None
            }
            lit => {
                if self.icase && lit.is_ascii_alphabetic() {
                    let mut set = AsciiSet::EMPTY;
                    set.insert_icase(lit, true);
                    Some(Node::Class(set))
                } else {
                    Some(Node::Byte(lit))
                }
            }
        }
    }

    fn parse_group(&mut self) -> Option<Node> {
        let index = if self.peek() == Some(b'?') {
            self.pos += 1;
            match self.next()? {
                b':' => None,
                b'<' => {
                    // Named capture group `(?<name>...)` (reject lookbehind `(?<=`, `(?<!`).
                    if matches!(self.peek(), Some(b'=' | b'!')) {
                        return None;
                    }
                    while let Some(c) = self.next() {
                        if c == b'>' {
                            break;
                        }
                        if c >= 0x80 {
                            return None;
                        }
                    }
                    self.groups += 1;
                    if (self.groups as usize + 1) * 2 > MAX_SLOTS {
                        return None;
                    }
                    Some(self.groups)
                }
                _ => return None,
            }
        } else {
            self.groups += 1;
            if (self.groups as usize + 1) * 2 > MAX_SLOTS {
                return None;
            }
            Some(self.groups)
        };
        let body = self.parse_alt()?;
        if self.next() != Some(b')') {
            return None;
        }
        Some(Node::Group {
            index,
            body: Box::new(body),
        })
    }

    fn parse_escape(&mut self) -> Option<Node> {
        let b = self.next()?;
        if b >= 0x80 {
            return None;
        }
        match b {
            b'd' => Some(Node::Class(AsciiSet::digits())),
            b'D' => Some(Node::Class(AsciiSet::digits().invert())),
            b'w' => Some(Node::Class(AsciiSet::word())),
            b'W' => Some(Node::Class(AsciiSet::word().invert())),
            b's' => Some(Node::Class(AsciiSet::space())),
            b'S' => Some(Node::Class(AsciiSet::space().invert())),
            b'b' => Some(Node::WordBoundary(false)),
            b'B' => Some(Node::WordBoundary(true)),
            b't' => Some(Node::Byte(b'\t')),
            b'n' => Some(Node::Byte(b'\n')),
            b'r' => Some(Node::Byte(b'\r')),
            b'f' => Some(Node::Byte(0x0C)),
            b'v' => Some(Node::Byte(0x0B)),
            b'0' if !self.peek().is_some_and(|c| c.is_ascii_digit()) => Some(Node::Byte(0)),
            b'x' => {
                let v = self.parse_hex(2)?;
                if v >= 0x80 {
                    return None;
                }
                Some(self.lit_node(v as u8))
            }
            b'u' => {
                if self.peek() == Some(b'{') {
                    return None;
                }
                let v = self.parse_hex(4)?;
                if v >= 0x80 {
                    return None;
                }
                Some(self.lit_node(v as u8))
            }
            b'1'..=b'9' | b'k' | b'c' | b'p' | b'P' => None,
            lit => Some(self.lit_node(lit)),
        }
    }

    fn lit_node(&self, lit: u8) -> Node {
        if self.icase && lit.is_ascii_alphabetic() {
            let mut set = AsciiSet::EMPTY;
            set.insert_icase(lit, true);
            Node::Class(set)
        } else {
            Node::Byte(lit)
        }
    }

    fn parse_hex(&mut self, digits: usize) -> Option<u32> {
        let mut v = 0u32;
        for _ in 0..digits {
            let c = self.next()?;
            let d = match c {
                b'0'..=b'9' => (c - b'0') as u32,
                b'a'..=b'f' => (c - b'a' + 10) as u32,
                b'A'..=b'F' => (c - b'A' + 10) as u32,
                _ => return None,
            };
            v = (v << 4) | d;
        }
        Some(v)
    }

    fn parse_class(&mut self) -> Option<Node> {
        let negated = if self.peek() == Some(b'^') {
            self.pos += 1;
            true
        } else {
            false
        };
        let mut set = AsciiSet::EMPTY;
        while let Some(b) = self.peek() {
            if b == b']' {
                self.pos += 1;
                if negated {
                    set = set.invert();
                }
                return Some(Node::Class(set));
            }
            let item = self.parse_class_atom()?;
            if self.peek() == Some(b'-') && self.src.get(self.pos + 1).is_some_and(|&c| c != b']') {
                let start = match item {
                    ClassAtom::Byte(c) => c,
                    ClassAtom::Set(_) => return None,
                };
                self.pos += 1;
                let end = match self.parse_class_atom()? {
                    ClassAtom::Byte(c) => c,
                    ClassAtom::Set(_) => return None,
                };
                if start > end {
                    return None;
                }
                for c in start..=end {
                    set.insert_icase(c, self.icase);
                }
            } else {
                match item {
                    ClassAtom::Byte(c) => set.insert_icase(c, self.icase),
                    ClassAtom::Set(s) => set.union(s),
                }
            }
        }
        None
    }

    fn parse_class_atom(&mut self) -> Option<ClassAtom> {
        let b = self.next()?;
        if b >= 0x80 {
            return None;
        }
        if b != b'\\' {
            return Some(ClassAtom::Byte(b));
        }
        let e = self.next()?;
        if e >= 0x80 {
            return None;
        }
        match e {
            b'd' => Some(ClassAtom::Set(AsciiSet::digits())),
            b'D' => Some(ClassAtom::Set(AsciiSet::digits().invert())),
            b'w' => Some(ClassAtom::Set(AsciiSet::word())),
            b'W' => Some(ClassAtom::Set(AsciiSet::word().invert())),
            b's' => Some(ClassAtom::Set(AsciiSet::space())),
            b'S' => Some(ClassAtom::Set(AsciiSet::space().invert())),
            b'b' => Some(ClassAtom::Byte(0x08)),
            b't' => Some(ClassAtom::Byte(b'\t')),
            b'n' => Some(ClassAtom::Byte(b'\n')),
            b'r' => Some(ClassAtom::Byte(b'\r')),
            b'f' => Some(ClassAtom::Byte(0x0C)),
            b'v' => Some(ClassAtom::Byte(0x0B)),
            b'0' if !self.peek().is_some_and(|c| c.is_ascii_digit()) => Some(ClassAtom::Byte(0)),
            b'x' => {
                let v = self.parse_hex(2)?;
                (v < 0x80).then_some(ClassAtom::Byte(v as u8))
            }
            b'u' => {
                if self.peek() == Some(b'{') {
                    return None;
                }
                let v = self.parse_hex(4)?;
                (v < 0x80).then_some(ClassAtom::Byte(v as u8))
            }
            b'1'..=b'9' | b'c' | b'p' | b'P' => None,
            lit => Some(ClassAtom::Byte(lit)),
        }
    }

    fn parse_quantifier(&mut self, atom: Node) -> Option<Node> {
        let (min, max) = match self.peek() {
            Some(b'*') => {
                self.pos += 1;
                (0, None)
            }
            Some(b'+') => {
                self.pos += 1;
                (1, None)
            }
            Some(b'?') => {
                self.pos += 1;
                (0, Some(1))
            }
            Some(b'{') => {
                let save = self.pos;
                self.pos += 1;
                let Some(n) = self.parse_uint() else {
                    self.pos = save;
                    return None;
                };
                let max = match self.next() {
                    Some(b'}') => Some(n),
                    Some(b',') => {
                        if self.peek() == Some(b'}') {
                            self.pos += 1;
                            None
                        } else {
                            let m = self.parse_uint()?;
                            if self.next() != Some(b'}') || m < n {
                                return None;
                            }
                            Some(m)
                        }
                    }
                    _ => return None,
                };
                (n, max)
            }
            _ => return Some(atom),
        };
        let greedy = if self.peek() == Some(b'?') {
            self.pos += 1;
            false
        } else {
            true
        };
        // Reject chained quantifiers or quantified assertions.
        if matches!(
            atom,
            Node::Start | Node::End | Node::WordBoundary(_) | Node::Empty | Node::Repeat { .. }
        ) {
            return None;
        }
        Some(Node::Repeat {
            body: Box::new(atom),
            min,
            max,
            greedy,
        })
    }

    fn parse_uint(&mut self) -> Option<u32> {
        let start = self.pos;
        let mut v = 0u32;
        while let Some(c) = self.peek() {
            if !c.is_ascii_digit() {
                break;
            }
            self.pos += 1;
            v = v.checked_mul(10)?.checked_add((c - b'0') as u32)?;
        }
        (self.pos > start).then_some(v)
    }
}

enum ClassAtom {
    Byte(u8),
    Set(AsciiSet),
}

// ----- Compiler -----

struct Compiler {
    ops: Vec<Op>,
    lits: Vec<u8>,
    multiline: bool,
}

impl Compiler {
    fn compile_node(&mut self, node: &Node) -> Option<()> {
        match node {
            Node::Empty => Some(()),
            Node::Byte(b) => {
                self.push_byte(*b);
                Some(())
            }
            Node::Class(set) => {
                if let Some(b) = set.single_byte() {
                    self.push_byte(b);
                } else {
                    self.ops.push(Op::Class(*set));
                }
                Some(())
            }
            Node::Start => {
                self.ops.push(Op::Start {
                    multiline: self.multiline,
                });
                Some(())
            }
            Node::End => {
                self.ops.push(Op::End {
                    multiline: self.multiline,
                });
                Some(())
            }
            Node::WordBoundary(neg) => {
                self.ops.push(Op::WordBoundary { negated: *neg });
                Some(())
            }
            Node::Seq(items) => {
                for item in items {
                    self.compile_node(item)?;
                }
                Some(())
            }
            Node::Group { index, body } => {
                if let Some(idx) = index {
                    self.ops.push(Op::Save(idx * 2));
                }
                self.compile_node(body)?;
                if let Some(idx) = index {
                    self.ops.push(Op::Save(idx * 2 + 1));
                }
                Some(())
            }
            Node::Alt(branches) => {
                let mut jumps = Vec::with_capacity(branches.len());
                for (i, branch) in branches.iter().enumerate() {
                    let is_last = i + 1 == branches.len();
                    let split_pc = if !is_last {
                        let pc = self.ops.len();
                        self.ops.push(Op::Split((pc + 1) as u32, 0));
                        Some(pc)
                    } else {
                        None
                    };
                    self.compile_node(branch)?;
                    if !is_last {
                        jumps.push(self.ops.len());
                        self.ops.push(Op::Jump(0));
                    }
                    if let Some(spc) = split_pc {
                        let next_pc = self.ops.len() as u32;
                        if let Op::Split(_, ref mut second) = self.ops[spc] {
                            *second = next_pc;
                        }
                    }
                }
                let end_pc = self.ops.len() as u32;
                for jpc in jumps {
                    self.ops[jpc] = Op::Jump(end_pc);
                }
                Some(())
            }
            Node::Repeat {
                body,
                min,
                max,
                greedy,
            } => {
                // Fast path: repeating a single byte or ASCII character class.
                let set = match body.as_ref() {
                    Node::Byte(b) => {
                        let mut s = AsciiSet::EMPTY;
                        s.insert(*b);
                        Some(s)
                    }
                    Node::Class(s) => Some(*s),
                    _ => None,
                };
                if let Some(set) = set {
                    if *max == Some(*min) {
                        if *min > 0 {
                            if let Some(b) = set.single_byte() {
                                if *min <= 16 {
                                    for _ in 0..*min {
                                        self.push_byte(b);
                                    }
                                    return Some(());
                                }
                            }
                            self.ops.push(Op::FixedClass { set, count: *min });
                        }
                    } else {
                        self.ops.push(Op::RepeatClass {
                            set,
                            min: *min,
                            max: max.unwrap_or(u32::MAX),
                            greedy: *greedy,
                            possessive: false,
                        });
                    }
                    return Some(());
                }
                // General quantified sub-expression: only handle when it has
                // no capturing groups, no nested repeats (avoids catastrophic
                // backtracking), and consumes at least 1 byte.
                if has_captures(body) || has_repeat(body) || !min_bytes(body) {
                    return None;
                }
                let max_unroll = 8u32;
                if *min > max_unroll || max.is_some_and(|m| m > max_unroll) {
                    return None;
                }
                for _ in 0..*min {
                    self.compile_node(body)?;
                }
                match max {
                    Some(m) => {
                        for _ in *min..*m {
                            let split_pc = self.ops.len();
                            self.ops.push(Op::Split(0, 0));
                            let body_pc = self.ops.len() as u32;
                            self.compile_node(body)?;
                            let after_pc = self.ops.len() as u32;
                            self.ops[split_pc] = if *greedy {
                                Op::Split(body_pc, after_pc)
                            } else {
                                Op::Split(after_pc, body_pc)
                            };
                        }
                    }
                    None => {
                        let loop_pc = self.ops.len();
                        self.ops.push(Op::Split(0, 0));
                        let body_pc = self.ops.len() as u32;
                        self.compile_node(body)?;
                        self.ops.push(Op::Jump(loop_pc as u32));
                        let after_pc = self.ops.len() as u32;
                        self.ops[loop_pc] = if *greedy {
                            Op::Split(body_pc, after_pc)
                        } else {
                            Op::Split(after_pc, body_pc)
                        };
                    }
                }
                Some(())
            }
        }
    }

    fn push_byte(&mut self, b: u8) {
        if let Some(Op::Bytes { off, len }) = self.ops.last_mut() {
            if (*off as usize) + (*len as usize) == self.lits.len() {
                self.lits.push(b);
                *len += 1;
                return;
            }
        }
        let off = self.lits.len() as u32;
        self.lits.push(b);
        self.ops.push(Op::Bytes { off, len: 1 });
    }
}

fn has_captures(node: &Node) -> bool {
    match node {
        Node::Group { index: Some(_), .. } => true,
        Node::Group { body, .. } | Node::Repeat { body, .. } => has_captures(body),
        Node::Seq(xs) | Node::Alt(xs) => xs.iter().any(has_captures),
        _ => false,
    }
}

/// Whether every match of `node` consumes at least 1 byte.
fn min_bytes(node: &Node) -> bool {
    match node {
        Node::Byte(_) | Node::Class(_) => true,
        Node::Group { body, .. } => min_bytes(body),
        Node::Seq(xs) => xs.iter().any(min_bytes),
        Node::Alt(xs) => !xs.is_empty() && xs.iter().all(min_bytes),
        Node::Repeat { body, min, .. } => *min > 0 && min_bytes(body),
        _ => false,
    }
}

fn has_repeat(node: &Node) -> bool {
    match node {
        Node::Repeat { .. } => true,
        Node::Group { body, .. } => has_repeat(body),
        Node::Seq(xs) | Node::Alt(xs) => xs.iter().any(has_repeat),
        _ => false,
    }
}

/// Computes the set of possible next bytes accepted starting at `pc`, or
/// `None` if unknown / may accept any byte. Returns `Some(AsciiSet::EMPTY)`
/// when only end-of-input (`End { multiline: false }`) is accepted.
fn next_first_set(ops: &[Op], lits: &[u8], mut pc: usize, depth: u8) -> Option<AsciiSet> {
    if depth > 4 {
        return None;
    }
    while pc < ops.len() {
        match ops[pc] {
            Op::Save(_) => pc += 1,
            Op::Jump(target) => pc = target as usize,
            Op::End { multiline: false } => return Some(AsciiSet::EMPTY),
            Op::Bytes { off, len } if len > 0 => {
                let mut s = AsciiSet::EMPTY;
                s.insert(lits[off as usize]);
                return Some(s);
            }
            Op::Class(set) | Op::FixedClass { set, .. } => return Some(set),
            Op::RepeatClass { set, min, .. } if min > 0 => return Some(set),
            Op::Split(a, b) => {
                let sa = next_first_set(ops, lits, a as usize, depth + 1)?;
                let sb = next_first_set(ops, lits, b as usize, depth + 1)?;
                let mut u = sa;
                u.union(sb);
                return Some(u);
            }
            _ => return None,
        }
    }
    None
}

fn mark_possessive(ops: &mut [Op], lits: &[u8]) {
    for pc in 0..ops.len() {
        if let Op::RepeatClass {
            set, greedy: true, ..
        } = ops[pc]
        {
            if let Some(next_set) = next_first_set(ops, lits, pc + 1, 0) {
                if (set.0[0] & next_set.0[0]) == 0 && (set.0[1] & next_set.0[1]) == 0 {
                    if let Op::RepeatClass {
                        ref mut possessive, ..
                    } = ops[pc]
                    {
                        *possessive = true;
                    }
                }
            }
        }
    }
}

/// Computes `(anchored_start, first_byte, first_set)` from the compiled ops.
fn analyze_prefix(ops: &[Op], lits: &[u8]) -> (bool, Option<u8>, Option<AsciiSet>) {
    let mut i = 0;
    let mut anchored = false;
    while i < ops.len() {
        match ops[i] {
            Op::Save(_) => i += 1,
            Op::Start { multiline: false } => {
                anchored = true;
                i += 1;
            }
            Op::Bytes { off, len } if len > 0 => {
                return (anchored, Some(lits[off as usize]), None);
            }
            Op::Class(set) | Op::FixedClass { set, .. } => {
                return (anchored, set.single_byte(), Some(set));
            }
            Op::RepeatClass { set, min, .. } if min > 0 => {
                return (anchored, set.single_byte(), Some(set));
            }
            _ => break,
        }
    }
    (anchored, None, None)
}

#[inline(always)]
fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Fast 8-byte-at-a-time ASCII check.
#[inline]
pub(crate) fn is_ascii_fast(b: &[u8]) -> bool {
    let mut i = 0;
    let len = b.len();
    while i + 8 <= len {
        // SAFETY: `i + 8 <= len`.
        let word = unsafe { (b.as_ptr().add(i) as *const u64).read_unaligned() };
        if (word & 0x8080_8080_8080_8080) != 0 {
            return false;
        }
        i += 8;
    }
    while i < len {
        if b[i] >= 0x80 {
            return false;
        }
        i += 1;
    }
    true
}

impl FastRegex {
    /// Compiles `pattern` into a fast ASCII matcher, or returns `None` if the
    /// pattern uses features best handled by `regress`.
    pub(crate) fn compile(
        pattern: &str,
        icase: bool,
        multiline: bool,
        dot_all: bool,
        unicode: bool,
    ) -> Option<Self> {
        if unicode || !pattern.is_ascii() {
            return None;
        }
        let mut p = Parser {
            src: pattern.as_bytes(),
            pos: 0,
            icase,
            dot_all,
            groups: 0,
        };
        let ast = p.parse_alt()?;
        if p.pos != p.src.len() {
            return None;
        }
        let slots = (p.groups as usize + 1) * 2;
        let mut c = Compiler {
            ops: Vec::with_capacity(32),
            lits: Vec::with_capacity(32),
            multiline,
        };
        c.ops.push(Op::Save(0));
        c.compile_node(&ast)?;
        c.ops.push(Op::Save(1));
        c.ops.push(Op::Match);
        mark_possessive(&mut c.ops, &c.lits);
        let (anchored_start, first_byte, first_set) = analyze_prefix(&c.ops, &c.lits);
        Some(Self {
            ops: c.ops,
            lits: c.lits,
            slots,
            anchored_start,
            first_byte,
            first_set,
        })
    }

    /// Searches `text` (which must be ASCII) starting at `start` (anchored to
    /// `start` when `sticky` is true). Writes capture start/end pairs into
    /// `out[0..self.slots]` (`usize::MAX` for non-participating groups) and
    /// returns `true` on match.
    #[inline]
    pub(crate) fn find_into(
        &self,
        text: &[u8],
        start: usize,
        sticky: bool,
        out: &mut [usize; MAX_SLOTS],
    ) -> bool {
        let len = text.len();
        if start > len {
            return false;
        }
        if self.anchored_start {
            if start > 0 {
                return false;
            }
            if let Some(fb) = self.first_byte {
                if len == 0 || text[0] != fb {
                    return false;
                }
            } else if let Some(fs) = self.first_set {
                if len == 0 || !fs.contains(text[0]) {
                    return false;
                }
            }
            out[..self.slots].fill(usize::MAX);
            return self.exec_at(text, 0, 0, out);
        }
        if sticky {
            if let Some(fb) = self.first_byte {
                if start >= len || text[start] != fb {
                    return false;
                }
            } else if let Some(fs) = self.first_set {
                if start >= len || !fs.contains(text[start]) {
                    return false;
                }
            }
            out[..self.slots].fill(usize::MAX);
            return self.exec_at(text, start, 0, out);
        }
        let mut pos = start;
        if let Some(fb) = self.first_byte {
            while pos < len {
                if text[pos] == fb {
                    out[..self.slots].fill(usize::MAX);
                    if self.exec_at(text, pos, 0, out) {
                        return true;
                    }
                }
                pos += 1;
            }
            return false;
        }
        if let Some(fs) = self.first_set {
            while pos < len {
                if fs.contains(text[pos]) {
                    out[..self.slots].fill(usize::MAX);
                    if self.exec_at(text, pos, 0, out) {
                        return true;
                    }
                }
                pos += 1;
            }
            return false;
        }
        while pos <= len {
            out[..self.slots].fill(usize::MAX);
            if self.exec_at(text, pos, 0, out) {
                return true;
            }
            pos += 1;
        }
        false
    }

    /// Recursive backtracking VM (straight-line patterns do zero recursion and
    /// zero heap allocations; splits/quantifiers recurse cleanly on the stack).
    #[inline]
    fn exec_at(
        &self,
        text: &[u8],
        mut pos: usize,
        mut pc: usize,
        slots: &mut [usize; MAX_SLOTS],
    ) -> bool {
        let ops = &self.ops;
        let lits = &self.lits;
        let len = text.len();
        loop {
            // SAFETY: `pc` is always a valid instruction index produced by
            // `Compiler`.
            match unsafe { ops.get_unchecked(pc) } {
                Op::Bytes { off, len: n } => {
                    let n = *n as usize;
                    if pos + n > len {
                        return false;
                    }
                    let off = *off as usize;
                    if unsafe {
                        text.get_unchecked(pos..pos + n) != lits.get_unchecked(off..off + n)
                    } {
                        return false;
                    }
                    pos += n;
                    pc += 1;
                }
                Op::Class(set) => {
                    if pos >= len || !set.contains(unsafe { *text.get_unchecked(pos) }) {
                        return false;
                    }
                    pos += 1;
                    pc += 1;
                }
                Op::FixedClass { set, count } => {
                    let n = *count as usize;
                    if pos + n > len {
                        return false;
                    }
                    let end = pos + n;
                    while pos < end {
                        if !set.contains(unsafe { *text.get_unchecked(pos) }) {
                            return false;
                        }
                        pos += 1;
                    }
                    pc += 1;
                }
                Op::RepeatClass {
                    set,
                    min,
                    max,
                    greedy,
                    possessive,
                } => {
                    let min = *min as usize;
                    let max = (*max as usize).min(len - pos);
                    if max < min {
                        return false;
                    }
                    // Consume required minimum first.
                    let req_end = pos + min;
                    while pos < req_end {
                        if !set.contains(unsafe { *text.get_unchecked(pos) }) {
                            return false;
                        }
                        pos += 1;
                    }
                    let min_pos = pos;
                    let max_end = pos + (max - min);
                    let next_pc = pc + 1;
                    if *greedy {
                        while pos < max_end && set.contains(unsafe { *text.get_unchecked(pos) }) {
                            pos += 1;
                        }
                        if *possessive || pos == min_pos {
                            pc = next_pc;
                            continue;
                        }
                        let saved = *slots;
                        loop {
                            if self.exec_at(text, pos, next_pc, slots) {
                                return true;
                            }
                            if pos == min_pos {
                                return false;
                            }
                            pos -= 1;
                            *slots = saved;
                        }
                    } else {
                        let saved = *slots;
                        loop {
                            if self.exec_at(text, pos, next_pc, slots) {
                                return true;
                            }
                            if pos >= max_end || !set.contains(unsafe { *text.get_unchecked(pos) })
                            {
                                return false;
                            }
                            pos += 1;
                            *slots = saved;
                        }
                    }
                }
                Op::Start { multiline } => {
                    let ok = pos == 0
                        || (*multiline
                            && matches!(unsafe { *text.get_unchecked(pos - 1) }, b'\n' | b'\r'));
                    if !ok {
                        return false;
                    }
                    pc += 1;
                }
                Op::End { multiline } => {
                    let ok = pos == len
                        || (*multiline
                            && matches!(unsafe { *text.get_unchecked(pos) }, b'\n' | b'\r'));
                    if !ok {
                        return false;
                    }
                    pc += 1;
                }
                Op::WordBoundary { negated } => {
                    let left = pos > 0 && is_word_byte(unsafe { *text.get_unchecked(pos - 1) });
                    let right = pos < len && is_word_byte(unsafe { *text.get_unchecked(pos) });
                    if (left != right) == *negated {
                        return false;
                    }
                    pc += 1;
                }
                Op::Save(slot) => {
                    slots[*slot as usize] = pos;
                    pc += 1;
                }
                Op::Jump(target) => {
                    pc = *target as usize;
                }
                Op::Split(first, second) => {
                    let first_pc = *first as usize;
                    // Fast reject when the first op of `first` cannot match at
                    // `pos` (avoids copying `slots` and recursing).
                    match unsafe { ops.get_unchecked(first_pc) } {
                        Op::Bytes { off, len: n } => {
                            let n = *n as usize;
                            let off = *off as usize;
                            if pos + n > len
                                || unsafe {
                                    text.get_unchecked(pos..pos + n)
                                        != lits.get_unchecked(off..off + n)
                                }
                            {
                                pc = *second as usize;
                                continue;
                            }
                        }
                        Op::Class(set)
                            if pos >= len || !set.contains(unsafe { *text.get_unchecked(pos) }) =>
                        {
                            pc = *second as usize;
                            continue;
                        }
                        _ => {}
                    }
                    let saved = *slots;
                    if self.exec_at(text, pos, first_pc, slots) {
                        return true;
                    }
                    *slots = saved;
                    pc = *second as usize;
                }
                Op::Match => return true,
            }
        }
    }
}
