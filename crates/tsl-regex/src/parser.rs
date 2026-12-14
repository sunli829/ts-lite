//! Complete ECMAScript RegExp pattern parser (ES2024 + Annex B).
//!
//! Supports `i`, `m`, `s`, `u`, `v` flags, named & duplicate named capture
//! groups, forward/backward backreferences, lookahead and lookbehind,
//! `\p{...}`/`\P{...}` Unicode properties, `v`-mode nested character classes
//! with `--`/`&&`/`\q{...}`, and Annex B non-unicode compatibility.

use std::collections::{HashMap, HashSet};

use crate::{
    ast::{Anchor, Ast, CodePointSet, Flags, MAX_UNICODE},
    unicode,
};

/// Syntax error returned when compiling an invalid ECMAScript regular
/// expression.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub message: String,
}

impl Error {
    pub(crate) fn new(msg: impl Into<String>) -> Self {
        Self {
            message: msg.into(),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// Result of parsing a pattern.
pub(crate) struct Parsed {
    pub(crate) ast: Ast,
    pub(crate) num_groups: u32,
    /// Name of each capture group (`None` if unnamed), group 1 at index 0.
    pub(crate) group_names: Vec<Option<String>>,
}

pub(crate) fn parse(pattern: &[u32], flags: Flags) -> Result<Parsed, Error> {
    let scan = prescan_groups(pattern, flags)?;
    let mut p = Parser {
        src: pattern,
        pos: 0,
        flags,
        total_groups: scan.total,
        named_groups: scan.named,
        group_names: scan.names,
        next_group: 0,
    };
    let ast = p.parse_disjunction()?;
    if p.pos != p.src.len() {
        return Err(Error::new("unexpected ')'"));
    }
    Ok(Parsed {
        ast,
        num_groups: p.total_groups,
        group_names: p.group_names,
    })
}

struct Prescan {
    total: u32,
    named: HashMap<String, Vec<u32>>,
    names: Vec<Option<String>>,
}

/// Pre-scans capture groups to obtain total group count and named-group map
/// (needed for forward backreferences and Annex B `\k` / octal disambiguation).
fn prescan_groups(src: &[u32], flags: Flags) -> Result<Prescan, Error> {
    let mut total = 0u32;
    let mut named: HashMap<String, Vec<u32>> = HashMap::new();
    let mut names: Vec<Option<String>> = Vec::new();
    // Track duplicate group names per active branch scope so duplicate names in
    // different `|` branches are allowed while duplicates in the same sequence
    // are rejected (ES2025).
    let mut scope_stack: Vec<(HashSet<String>, Vec<HashSet<String>>)> =
        vec![(HashSet::new(), Vec::new())];
    let mut class_depth = 0u32;
    let mut i = 0usize;
    let v_mode = flags.unicode_sets;

    while i < src.len() {
        let c = src[i];
        if c == b'\\' as u32 {
            i += 2;
            continue;
        }
        if class_depth > 0 {
            if c == b']' as u32 {
                class_depth -= 1;
            } else if v_mode && c == b'[' as u32 {
                class_depth += 1;
            }
            i += 1;
            continue;
        }
        match c {
            0x5B /* [ */ => {
                class_depth = 1;
                i += 1;
            }
            0x7C /* | */ => {
                if let Some((cur, branches)) = scope_stack.last_mut() {
                    branches.push(std::mem::take(cur));
                }
                i += 1;
            }
            0x29 /* ) */ => {
                if scope_stack.len() > 1 {
                    let (cur, mut branches) = scope_stack.pop().expect("scope");
                    branches.push(cur);
                    let mut merged = HashSet::new();
                    for b in branches {
                        merged.extend(b);
                    }
                    let (parent_cur, _) = scope_stack.last_mut().expect("parent");
                    for name in merged {
                        if !parent_cur.insert(name.clone()) {
                            return Err(Error::new(format!("duplicate capture group name '{name}'")));
                        }
                    }
                }
                i += 1;
            }
            0x28 /* ( */ => {
                scope_stack.push((HashSet::new(), Vec::new()));
                if src.get(i + 1) == Some(&(b'?' as u32)) {
                    if src.get(i + 2) == Some(&(b'<' as u32))
                        && !matches!(src.get(i + 3).copied(), Some(0x3D | 0x21))
                    {
                        // Named capture group `(?<name>...)`
                        let mut j = i + 3;
                        let name = parse_group_name_slice(src, &mut j)?;
                        total += 1;
                        names.push(Some(name.clone()));
                        named.entry(name.clone()).or_default().push(total);
                        // Register name in enclosing (not inner) branch scope;
                        // will be checked when this group closes, or check now
                        // against parent? Checking against parent_cur at `(` is
                        // exact because a group's own name lives in its parent
                        // sequence.
                        let parent_idx = scope_stack.len() - 2;
                        if !scope_stack[parent_idx].0.insert(name.clone()) {
                            return Err(Error::new(format!(
                                "duplicate capture group name '{name}'"
                            )));
                        }
                        i = j;
                        continue;
                    }
                } else {
                    total += 1;
                    names.push(None);
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    Ok(Prescan {
        total,
        named,
        names,
    })
}

fn parse_group_name_slice(src: &[u32], pos: &mut usize) -> Result<String, Error> {
    let mut name = String::new();
    let start = *pos;
    while *pos < src.len() {
        let c = src[*pos];
        if c == b'>' as u32 {
            *pos += 1;
            if name.is_empty() {
                return Err(Error::new("empty capture group name"));
            }
            return Ok(name);
        }
        let cp = if c == b'\\' as u32 && src.get(*pos + 1) == Some(&(b'u' as u32)) {
            *pos += 2;
            parse_unicode_escape_slice(src, pos, true)?
        } else {
            *pos += 1;
            c
        };
        let Some(ch) = char::from_u32(cp) else {
            return Err(Error::new("invalid character in capture group name"));
        };
        let valid = if name.is_empty() {
            ch == '$' || ch == '_' || ch.is_alphabetic()
        } else {
            ch == '$' || ch == '_' || ch == '\u{200C}' || ch == '\u{200D}' || ch.is_alphanumeric()
        };
        if !valid {
            return Err(Error::new("invalid capture group name"));
        }
        name.push(ch);
    }
    let _ = start;
    Err(Error::new("unterminated capture group name"))
}

fn parse_unicode_escape_slice(
    src: &[u32],
    pos: &mut usize,
    allow_braced: bool,
) -> Result<u32, Error> {
    if allow_braced && src.get(*pos) == Some(&(b'{' as u32)) {
        *pos += 1;
        let mut val = 0u32;
        let mut digits = 0;
        while *pos < src.len() {
            let c = src[*pos];
            if c == b'}' as u32 {
                *pos += 1;
                if digits == 0 || val > MAX_UNICODE {
                    return Err(Error::new("invalid Unicode escape"));
                }
                return Ok(val);
            }
            let d = hex_val(c).ok_or_else(|| Error::new("invalid Unicode escape"))?;
            val = val.saturating_mul(16).saturating_add(d);
            digits += 1;
            *pos += 1;
        }
        return Err(Error::new("unterminated Unicode escape"));
    }
    let mut val = 0u32;
    for _ in 0..4 {
        let c = *src
            .get(*pos)
            .ok_or_else(|| Error::new("incomplete \\u escape"))?;
        let d = hex_val(c).ok_or_else(|| Error::new("invalid \\u escape"))?;
        val = (val << 4) | d;
        *pos += 1;
    }
    Ok(val)
}

#[inline]
fn hex_val(c: u32) -> Option<u32> {
    match c {
        0x30..=0x39 => Some(c - 0x30),
        0x41..=0x46 => Some(c - 0x41 + 10),
        0x61..=0x66 => Some(c - 0x61 + 10),
        _ => None,
    }
}

#[inline]
fn is_syntax_char(c: u32) -> bool {
    matches!(
        c,
        0x5E | 0x24
            | 0x5C
            | 0x2E
            | 0x2A
            | 0x2B
            | 0x3F
            | 0x28
            | 0x29
            | 0x5B
            | 0x5D
            | 0x7B
            | 0x7D
            | 0x7C
    )
}

#[inline]
fn is_v_class_syntax_char(c: u32) -> bool {
    matches!(
        c,
        0x28 | 0x29 | 0x5B | 0x5D | 0x7B | 0x7D | 0x2F | 0x2D | 0x5C | 0x7C
    )
}

#[inline]
fn is_v_double_punct(c: u32) -> bool {
    matches!(
        c,
        0x26 | 0x21
            | 0x23
            | 0x24
            | 0x25
            | 0x2A
            | 0x2B
            | 0x2C
            | 0x2E
            | 0x3A
            | 0x3B
            | 0x3C
            | 0x3D
            | 0x3E
            | 0x3F
            | 0x40
            | 0x5E
            | 0x60
            | 0x7E
    )
}

struct Parser<'a> {
    src: &'a [u32],
    pos: usize,
    flags: Flags,
    total_groups: u32,
    named_groups: HashMap<String, Vec<u32>>,
    group_names: Vec<Option<String>>,
    next_group: u32,
}

impl<'a> Parser<'a> {
    #[inline]
    fn peek(&self) -> Option<u32> {
        self.src.get(self.pos).copied()
    }

    #[inline]
    fn peek_at(&self, offset: usize) -> Option<u32> {
        self.src.get(self.pos + offset).copied()
    }

    #[inline]
    fn next(&mut self) -> Option<u32> {
        let c = self.peek()?;
        self.pos += 1;
        Some(c)
    }

    fn parse_disjunction(&mut self) -> Result<Ast, Error> {
        let mut alts = vec![self.parse_alternative()?];
        while self.peek() == Some(b'|' as u32) {
            self.pos += 1;
            alts.push(self.parse_alternative()?);
        }
        if alts.len() == 1 {
            Ok(alts.pop().expect("one alt"))
        } else {
            Ok(Ast::Alt(alts))
        }
    }

    fn parse_alternative(&mut self) -> Result<Ast, Error> {
        let mut terms = Vec::new();
        while let Some(c) = self.peek() {
            if c == b'|' as u32 || c == b')' as u32 {
                break;
            }
            terms.push(self.parse_term()?);
        }
        match terms.len() {
            0 => Ok(Ast::Empty),
            1 => Ok(terms.pop().expect("one term")),
            _ => Ok(Ast::Seq(terms)),
        }
    }

    fn parse_term(&mut self) -> Result<Ast, Error> {
        let (atom, quantifiable) = self.parse_atom()?;
        if let Some((min, max, greedy)) = self.try_parse_quantifier()? {
            if !quantifiable {
                return Err(Error::new("nothing to repeat"));
            }
            Ok(Ast::Repeat {
                body: Box::new(atom),
                min,
                max,
                greedy,
            })
        } else {
            Ok(atom)
        }
    }

    fn try_parse_quantifier(&mut self) -> Result<Option<(u32, Option<u32>, bool)>, Error> {
        let (min, max) = match self.peek() {
            Some(0x2A /* * */) => {
                self.pos += 1;
                (0, None)
            }
            Some(0x2B /* + */) => {
                self.pos += 1;
                (1, None)
            }
            Some(0x3F /* ? */) => {
                self.pos += 1;
                (0, Some(1))
            }
            Some(0x7B /* { */) => {
                let save = self.pos;
                self.pos += 1;
                let Some(n) = self.parse_decimal_digits() else {
                    self.pos = save;
                    if self.flags.is_unicode() {
                        return Err(Error::new("lone quantifier bracket"));
                    }
                    return Ok(None);
                };
                match self.peek() {
                    Some(0x7D /* } */) => {
                        self.pos += 1;
                        (n, Some(n))
                    }
                    Some(0x2C /* , */) => {
                        self.pos += 1;
                        if self.peek() == Some(0x7D) {
                            self.pos += 1;
                            (n, None)
                        } else if let Some(m) = self.parse_decimal_digits() {
                            if self.peek() == Some(0x7D) {
                                self.pos += 1;
                                if m < n {
                                    return Err(Error::new(
                                        "numbers out of order in {} quantifier",
                                    ));
                                }
                                (n, Some(m))
                            } else {
                                self.pos = save;
                                if self.flags.is_unicode() {
                                    return Err(Error::new("incomplete quantifier"));
                                }
                                return Ok(None);
                            }
                        } else {
                            self.pos = save;
                            if self.flags.is_unicode() {
                                return Err(Error::new("incomplete quantifier"));
                            }
                            return Ok(None);
                        }
                    }
                    _ => {
                        self.pos = save;
                        if self.flags.is_unicode() {
                            return Err(Error::new("incomplete quantifier"));
                        }
                        return Ok(None);
                    }
                }
            }
            _ => return Ok(None),
        };
        let greedy = if self.peek() == Some(b'?' as u32) {
            self.pos += 1;
            false
        } else {
            true
        };
        Ok(Some((min, max, greedy)))
    }

    fn parse_decimal_digits(&mut self) -> Option<u32> {
        let start = self.pos;
        let mut val = 0u32;
        while let Some(c) = self.peek() {
            if !(0x30..=0x39).contains(&c) {
                break;
            }
            self.pos += 1;
            val = val.saturating_mul(10).saturating_add(c - 0x30);
        }
        (self.pos > start).then_some(val)
    }

    /// Returns `(ast, quantifiable)`.
    fn parse_atom(&mut self) -> Result<(Ast, bool), Error> {
        let c = self
            .next()
            .ok_or_else(|| Error::new("unexpected end of pattern"))?;
        match c {
            0x5E /* ^ */ => {
                let a = if self.flags.multiline {
                    Anchor::StartOfLine
                } else {
                    Anchor::StartOfInput
                };
                Ok((Ast::Anchor(a), false))
            }
            0x24 /* $ */ => {
                let a = if self.flags.multiline {
                    Anchor::EndOfLine
                } else {
                    Anchor::EndOfInput
                };
                Ok((Ast::Anchor(a), false))
            }
            0x2E /* . */ => Ok((
                Ast::Class(unicode::dot_set(self.flags.dot_all, self.flags.is_unicode())),
                true,
            )),
            0x2A | 0x2B | 0x3F => Err(Error::new("nothing to repeat")),
            0x7B | 0x7D | 0x5D => {
                if self.flags.is_unicode() {
                    return Err(Error::new("lone quantifier or closing bracket"));
                }
                Ok((self.char_atom(c), true))
            }
            0x28 /* ( */ => self.parse_group(),
            0x5B /* [ */ => {
                let node = if self.flags.unicode_sets {
                    self.parse_v_class()?
                } else {
                    Ast::Class(self.parse_class()?)
                };
                Ok((node, true))
            }
            0x5C /* \ */ => self.parse_escape(),
            cp => Ok((self.char_atom(cp), true)),
        }
    }

    fn char_atom(&self, cp: u32) -> Ast {
        if self.flags.icase {
            let mut set = CodePointSet::from_single(cp);
            set.case_fold(self.flags.is_unicode());
            if let Some(single) = set.single_cp() {
                Ast::Char(single)
            } else {
                Ast::Class(set)
            }
        } else {
            Ast::Char(cp)
        }
    }

    fn parse_group(&mut self) -> Result<(Ast, bool), Error> {
        if self.peek() == Some(b'?' as u32) {
            self.pos += 1;
            let next = self
                .next()
                .ok_or_else(|| Error::new("unterminated group"))?;
            match next {
                0x3A /* : */ => {
                    let body = self.parse_disjunction()?;
                    self.expect_rparen()?;
                    Ok((
                        Ast::Group {
                            index: None,
                            body: Box::new(body),
                        },
                        true,
                    ))
                }
                0x3D /* = */ => {
                    let body = self.parse_disjunction()?;
                    self.expect_rparen()?;
                    // Annex B allows quantifying lookaheads in non-unicode mode.
                    Ok((
                        Ast::Lookaround {
                            positive: true,
                            behind: false,
                            body: Box::new(body),
                        },
                        !self.flags.is_unicode(),
                    ))
                }
                0x21 /* ! */ => {
                    let body = self.parse_disjunction()?;
                    self.expect_rparen()?;
                    Ok((
                        Ast::Lookaround {
                            positive: false,
                            behind: false,
                            body: Box::new(body),
                        },
                        !self.flags.is_unicode(),
                    ))
                }
                0x3C /* < */ => match self.peek() {
                    Some(0x3D /* = */) => {
                        self.pos += 1;
                        let body = self.parse_disjunction()?;
                        self.expect_rparen()?;
                        Ok((
                            Ast::Lookaround {
                                positive: true,
                                behind: true,
                                body: Box::new(body),
                            },
                            false,
                        ))
                    }
                    Some(0x21 /* ! */) => {
                        self.pos += 1;
                        let body = self.parse_disjunction()?;
                        self.expect_rparen()?;
                        Ok((
                            Ast::Lookaround {
                                positive: false,
                                behind: true,
                                body: Box::new(body),
                            },
                            false,
                        ))
                    }
                    _ => {
                        let _name = parse_group_name_slice(self.src, &mut self.pos)?;
                        self.next_group += 1;
                        let idx = self.next_group;
                        let body = self.parse_disjunction()?;
                        self.expect_rparen()?;
                        Ok((
                            Ast::Group {
                                index: Some(idx),
                                body: Box::new(body),
                            },
                            true,
                        ))
                    }
                },
                // ES2025 pattern modifiers `(?ims-ims:...)`
                0x69 | 0x6D | 0x73 | 0x2D => {
                    self.pos -= 1;
                    let saved_flags = self.flags;
                    let mut add = [false; 3]; // i, m, s
                    let mut rem = [false; 3];
                    let mut in_rem = false;
                    loop {
                        let ch = self
                            .next()
                            .ok_or_else(|| Error::new("unterminated modifier group"))?;
                        match ch {
                            0x3A /* : */ => break,
                            0x2D /* - */ if !in_rem => in_rem = true,
                            0x69 | 0x6D | 0x73 => {
                                let idx = match ch {
                                    0x69 => 0,
                                    0x6D => 1,
                                    _ => 2,
                                };
                                if in_rem && add[idx] {
                                    return Err(Error::new("repeated modifier flag"));
                                }
                                let arr = if in_rem { &mut rem } else { &mut add };
                                if arr[idx] {
                                    return Err(Error::new("repeated modifier flag"));
                                }
                                arr[idx] = true;
                            }
                            _ => return Err(Error::new("invalid group modifier")),
                        }
                    }
                    if !add.iter().any(|&b| b) && !rem.iter().any(|&b| b) {
                        return Err(Error::new("empty modifier group"));
                    }
                    if add[0] {
                        self.flags.icase = true;
                    }
                    if rem[0] {
                        self.flags.icase = false;
                    }
                    if add[1] {
                        self.flags.multiline = true;
                    }
                    if rem[1] {
                        self.flags.multiline = false;
                    }
                    if add[2] {
                        self.flags.dot_all = true;
                    }
                    if rem[2] {
                        self.flags.dot_all = false;
                    }
                    let body = self.parse_disjunction()?;
                    self.flags = saved_flags;
                    self.expect_rparen()?;
                    Ok((
                        Ast::Group {
                            index: None,
                            body: Box::new(body),
                        },
                        true,
                    ))
                }
                _ => Err(Error::new("invalid group")),
            }
        } else {
            self.next_group += 1;
            let idx = self.next_group;
            let body = self.parse_disjunction()?;
            self.expect_rparen()?;
            Ok((
                Ast::Group {
                    index: Some(idx),
                    body: Box::new(body),
                },
                true,
            ))
        }
    }

    fn expect_rparen(&mut self) -> Result<(), Error> {
        if self.next() == Some(b')' as u32) {
            Ok(())
        } else {
            Err(Error::new("unterminated group"))
        }
    }

    fn parse_escape(&mut self) -> Result<(Ast, bool), Error> {
        let c = self
            .next()
            .ok_or_else(|| Error::new("\\ at end of pattern"))?;
        match c {
            0x62 /* b */ => Ok((Ast::Anchor(Anchor::WordBoundary), false)),
            0x42 /* B */ => Ok((Ast::Anchor(Anchor::NonWordBoundary), false)),
            0x64 /* d */ => Ok((Ast::Class(unicode::digits_set()), true)),
            0x44 /* D */ => Ok((
                Ast::Class(unicode::digits_set().invert(self.flags.max_cp())),
                true,
            )),
            0x77 /* w */ => Ok((
                Ast::Class(unicode::word_set(self.flags.is_unicode() && self.flags.icase)),
                true,
            )),
            0x57 /* W */ => Ok((
                Ast::Class(
                    unicode::word_set(self.flags.is_unicode() && self.flags.icase)
                        .invert(self.flags.max_cp()),
                ),
                true,
            )),
            0x73 /* s */ => Ok((Ast::Class(unicode::space_set()), true)),
            0x53 /* S */ => Ok((
                Ast::Class(unicode::space_set().invert(self.flags.max_cp())),
                true,
            )),
            0x74 /* t */ => Ok((Ast::Char(0x09), true)),
            0x6E /* n */ => Ok((Ast::Char(0x0A), true)),
            0x76 /* v */ => Ok((Ast::Char(0x0B), true)),
            0x66 /* f */ => Ok((Ast::Char(0x0C), true)),
            0x72 /* r */ => Ok((Ast::Char(0x0D), true)),
            0x63 /* c */ => self.parse_control_escape(false),
            0x78 /* x */ => {
                if let Some(v) = self.try_parse_hex(2) {
                    Ok((self.char_atom(v), true))
                } else if self.flags.is_unicode() {
                    Err(Error::new("invalid \\x escape"))
                } else {
                    Ok((self.char_atom(b'x' as u32), true))
                }
            }
            0x75 /* u */ => {
                if let Some(cp) = self.try_parse_u_escape()? {
                    Ok((self.char_atom(cp), true))
                } else if self.flags.is_unicode() {
                    Err(Error::new("invalid \\u escape"))
                } else {
                    Ok((self.char_atom(b'u' as u32), true))
                }
            }
            0x70 | 0x50 /* p / P */ => {
                if self.flags.is_unicode() {
                    let negated = c == 0x50;
                    let mut set = self.parse_unicode_property(negated)?;
                    if self.flags.icase && !self.flags.unicode_sets {
                        set.case_fold(true);
                    } else if self.flags.icase && self.flags.unicode_sets {
                        // In `v` mode with `i`, case-folding happens before
                        // negation for `\P` (already handled in `parse_unicode_property`).
                    }
                    Ok((Ast::Class(set), true))
                } else {
                    Ok((self.char_atom(c), true))
                }
            }
            0x6B /* k */ => {
                if self.flags.is_unicode() || !self.named_groups.is_empty() {
                    if self.next() != Some(b'<' as u32) {
                        return Err(Error::new("invalid named backreference"));
                    }
                    let name = parse_group_name_slice(self.src, &mut self.pos)?;
                    let Some(indices) = self.named_groups.get(&name) else {
                        return Err(Error::new(format!(
                            "unknown capture group name '{name}'"
                        )));
                    };
                    Ok((
                        Ast::Backref {
                            groups: indices.clone(),
                            icase: self.flags.icase,
                        },
                        true,
                    ))
                } else {
                    Ok((self.char_atom(b'k' as u32), true))
                }
            }
            0x30 /* 0 */ => {
                if self.peek().is_some_and(|d| (0x30..=0x39).contains(&d)) {
                    if self.flags.is_unicode() {
                        return Err(Error::new("invalid decimal escape in unicode mode"));
                    }
                    let v = self.parse_legacy_octal(0);
                    Ok((self.char_atom(v), true))
                } else {
                    Ok((Ast::Char(0), true))
                }
            }
            0x31..=0x39 => {
                let save = self.pos;
                let mut n = c - 0x30;
                while let Some(d) = self.peek() {
                    if !(0x30..=0x39).contains(&d) {
                        break;
                    }
                    self.pos += 1;
                    n = n.saturating_mul(10).saturating_add(d - 0x30);
                }
                if n <= self.total_groups {
                    Ok((
                        Ast::Backref {
                            groups: vec![n],
                            icase: self.flags.icase,
                        },
                        true,
                    ))
                } else if self.flags.is_unicode() {
                    Err(Error::new("invalid backreference"))
                } else {
                    // Legacy octal escape in Annex B.
                    self.pos = save;
                    if c <= 0x37 {
                        let v = self.parse_legacy_octal(c - 0x30);
                        Ok((self.char_atom(v), true))
                    } else {
                        Ok((Ast::Char(c), true))
                    }
                }
            }
            other => {
                if self.flags.is_unicode() && !is_syntax_char(other) && other != b'/' as u32 {
                    return Err(Error::new("invalid escape in unicode mode"));
                }
                Ok((self.char_atom(other), true))
            }
        }
    }

    fn parse_control_escape(&mut self, in_class: bool) -> Result<(Ast, bool), Error> {
        if let Some(ch) = self.peek() {
            if (0x41..=0x5A).contains(&ch) || (0x61..=0x7A).contains(&ch) {
                self.pos += 1;
                return Ok((Ast::Char(ch % 32), true));
            }
            if !self.flags.is_unicode()
                && in_class
                && ((0x30..=0x39).contains(&ch) || ch == b'_' as u32)
            {
                self.pos += 1;
                return Ok((Ast::Char(ch % 32), true));
            }
        }
        if self.flags.is_unicode() {
            Err(Error::new("invalid control escape"))
        } else {
            // Annex B: lone `\c` matches literal `\` followed by `c`.
            self.pos -= 1; // put 'c' back
            Ok((Ast::Char(b'\\' as u32), true))
        }
    }

    fn parse_legacy_octal(&mut self, first: u32) -> u32 {
        let mut v = first;
        for _ in 0..2 {
            let Some(d) = self.peek() else { break };
            if !(0x30..=0x37).contains(&d) {
                break;
            }
            let next = v * 8 + (d - 0x30);
            if next > 255 {
                break;
            }
            v = next;
            self.pos += 1;
        }
        v
    }

    fn try_parse_hex(&mut self, n: usize) -> Option<u32> {
        let save = self.pos;
        let mut val = 0u32;
        for _ in 0..n {
            let c = self.next()?;
            let Some(d) = hex_val(c) else {
                self.pos = save;
                return None;
            };
            val = (val << 4) | d;
        }
        Some(val)
    }

    fn try_parse_u_escape(&mut self) -> Result<Option<u32>, Error> {
        if self.flags.is_unicode() && self.peek() == Some(b'{' as u32) {
            let cp = parse_unicode_escape_slice(self.src, &mut self.pos, true)?;
            return Ok(Some(cp));
        }
        let Some(first) = self.try_parse_hex(4) else {
            return Ok(None);
        };
        // Combine UTF-16 surrogate pair in `u`/`v` mode (`\uD83D\uDE00`).
        if self.flags.is_unicode()
            && (0xD800..=0xDBFF).contains(&first)
            && self.peek() == Some(b'\\' as u32)
            && self.peek_at(1) == Some(b'u' as u32)
        {
            let save = self.pos;
            self.pos += 2;
            if let Some(second) = self.try_parse_hex(4) {
                if (0xDC00..=0xDFFF).contains(&second) {
                    let cp = 0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00);
                    return Ok(Some(cp));
                }
            }
            self.pos = save;
        }
        Ok(Some(first))
    }

    fn parse_unicode_property(&mut self, negated: bool) -> Result<CodePointSet, Error> {
        if self.next() != Some(b'{' as u32) {
            return Err(Error::new("expected '{' after \\p or \\P"));
        }
        let mut spec = String::new();
        while let Some(c) = self.next() {
            if c == b'}' as u32 {
                let mut set = unicode::lookup_property(&spec)
                    .ok_or_else(|| Error::new(format!("unknown Unicode property '{spec}'")))?;
                if self.flags.unicode_sets && self.flags.icase {
                    set.case_fold(true);
                }
                if negated {
                    set = set.invert(MAX_UNICODE);
                }
                return Ok(set);
            }
            let Some(ch) = char::from_u32(c) else {
                return Err(Error::new("invalid Unicode property name"));
            };
            spec.push(ch);
        }
        Err(Error::new("unterminated \\p{...}"))
    }

    /// Parses standard / `u`-mode character class `[...]` or `[^...]`.
    fn parse_class(&mut self) -> Result<CodePointSet, Error> {
        let negated = if self.peek() == Some(b'^' as u32) {
            self.pos += 1;
            true
        } else {
            false
        };
        let mut set = CodePointSet::empty();
        while let Some(c) = self.peek() {
            if c == b']' as u32 {
                self.pos += 1;
                set.normalize();
                if self.flags.icase {
                    set.case_fold(self.flags.is_unicode());
                }
                if negated {
                    set = set.invert(self.flags.max_cp());
                }
                return Ok(set);
            }
            let item = self.parse_class_atom()?;
            if self.peek() == Some(b'-' as u32) && self.peek_at(1).is_some_and(|n| n != b']' as u32)
            {
                let save = self.pos;
                self.pos += 1; // consume '-'
                let end = self.parse_class_atom()?;
                match (item, end) {
                    (ClassAtom::Char(a), ClassAtom::Char(b)) => {
                        if a > b {
                            return Err(Error::new("range out of order in character class"));
                        }
                        set.push_range(a, b);
                    }
                    (lhs, rhs) => {
                        if self.flags.is_unicode() {
                            return Err(Error::new("invalid character class range"));
                        }
                        // Annex B: `[\d-a]` adds `\d`, literal `-`, and `a`.
                        let _ = save;
                        lhs.add_to(&mut set);
                        set.push_range(b'-' as u32, b'-' as u32);
                        rhs.add_to(&mut set);
                    }
                }
            } else {
                item.add_to(&mut set);
            }
        }
        Err(Error::new("unterminated character class"))
    }

    fn parse_class_atom(&mut self) -> Result<ClassAtom, Error> {
        let c = self
            .next()
            .ok_or_else(|| Error::new("unterminated character class"))?;
        if c != b'\\' as u32 {
            return Ok(ClassAtom::Char(c));
        }
        let e = self
            .next()
            .ok_or_else(|| Error::new("\\ at end of character class"))?;
        match e {
            0x64 /* d */ => Ok(ClassAtom::Set(unicode::digits_set())),
            0x44 /* D */ => Ok(ClassAtom::Set(
                unicode::digits_set().invert(self.flags.max_cp()),
            )),
            0x77 /* w */ => Ok(ClassAtom::Set(unicode::word_set(
                self.flags.is_unicode() && self.flags.icase,
            ))),
            0x57 /* W */ => Ok(ClassAtom::Set(
                unicode::word_set(self.flags.is_unicode() && self.flags.icase)
                    .invert(self.flags.max_cp()),
            )),
            0x73 /* s */ => Ok(ClassAtom::Set(unicode::space_set())),
            0x53 /* S */ => Ok(ClassAtom::Set(
                unicode::space_set().invert(self.flags.max_cp()),
            )),
            0x62 /* b */ => Ok(ClassAtom::Char(0x08)),
            0x74 /* t */ => Ok(ClassAtom::Char(0x09)),
            0x6E /* n */ => Ok(ClassAtom::Char(0x0A)),
            0x76 /* v */ => Ok(ClassAtom::Char(0x0B)),
            0x66 /* f */ => Ok(ClassAtom::Char(0x0C)),
            0x72 /* r */ => Ok(ClassAtom::Char(0x0D)),
            0x2D /* - */ => Ok(ClassAtom::Char(b'-' as u32)),
            0x63 /* c */ => match self.parse_control_escape(true)? {
                (Ast::Char(cp), _) => Ok(ClassAtom::Char(cp)),
                _ => unreachable!(),
            },
            0x78 /* x */ => {
                if let Some(v) = self.try_parse_hex(2) {
                    Ok(ClassAtom::Char(v))
                } else if self.flags.is_unicode() {
                    Err(Error::new("invalid \\x escape in character class"))
                } else {
                    Ok(ClassAtom::Char(b'x' as u32))
                }
            }
            0x75 /* u */ => {
                if let Some(cp) = self.try_parse_u_escape()? {
                    Ok(ClassAtom::Char(cp))
                } else if self.flags.is_unicode() {
                    Err(Error::new("invalid \\u escape in character class"))
                } else {
                    Ok(ClassAtom::Char(b'u' as u32))
                }
            }
            0x70 | 0x50 /* p / P */ => {
                if self.flags.is_unicode() {
                    Ok(ClassAtom::Set(self.parse_unicode_property(e == 0x50)?))
                } else {
                    Ok(ClassAtom::Char(e))
                }
            }
            0x30..=0x37 => {
                if self.flags.is_unicode() {
                    if e == 0x30 && !self.peek().is_some_and(|d| (0x30..=0x39).contains(&d)) {
                        Ok(ClassAtom::Char(0))
                    } else {
                        Err(Error::new("invalid decimal escape in character class"))
                    }
                } else {
                    Ok(ClassAtom::Char(self.parse_legacy_octal(e - 0x30)))
                }
            }
            other => {
                if self.flags.is_unicode()
                    && !is_syntax_char(other)
                    && other != b'/' as u32
                    && other != b'-' as u32
                {
                    return Err(Error::new("invalid escape in unicode character class"));
                }
                Ok(ClassAtom::Char(other))
            }
        }
    }

    /// Parses ES2024 `v`-mode (`unicodeSets`) character class supporting nested
    /// `[...]`, `--` subtraction, `&&` intersection, and `\q{...}` strings.
    fn parse_v_class(&mut self) -> Result<Ast, Error> {
        let (set, strings) = self.parse_v_class_inner()?;
        if strings.is_empty() {
            Ok(Ast::Class(set))
        } else {
            let mut alts = Vec::new();
            let mut has_empty = false;
            let mut long_strs: Vec<Vec<u32>> = Vec::new();
            for s in strings {
                if s.is_empty() {
                    has_empty = true;
                } else {
                    long_strs.push(s);
                }
            }
            // Longer strings first per ECMA-262 (sorted descending by length).
            long_strs.sort_by_key(|a| std::cmp::Reverse(a.len()));
            for s in long_strs {
                let seq: Vec<Ast> = s.into_iter().map(|cp| self.char_atom(cp)).collect();
                alts.push(Ast::Seq(seq));
            }
            if !set.is_empty() {
                alts.push(Ast::Class(set));
            }
            if has_empty {
                alts.push(Ast::Empty);
            }
            if alts.len() == 1 {
                Ok(alts.pop().expect("one"))
            } else {
                Ok(Ast::Alt(alts))
            }
        }
    }

    fn parse_v_class_inner(&mut self) -> Result<(CodePointSet, Vec<Vec<u32>>), Error> {
        let negated = if self.peek() == Some(b'^' as u32) {
            self.pos += 1;
            true
        } else {
            false
        };
        let mut set = CodePointSet::empty();
        let mut strings: Vec<Vec<u32>> = Vec::new();
        let mut op_mode: Option<u8> = None; // Some(b'-') for --, Some(b'&') for
                                            // &&
        let mut first = true;

        while let Some(c) = self.peek() {
            if c == b']' as u32 {
                self.pos += 1;
                set.normalize();
                if self.flags.icase {
                    set.case_fold(true);
                }
                if negated {
                    if !strings.is_empty() {
                        return Err(Error::new(
                            "negated character class cannot contain strings in v mode",
                        ));
                    }
                    set = set.invert(MAX_UNICODE);
                }
                return Ok((set, strings));
            }
            if !first
                && ((c == b'-' as u32 && self.peek_at(1) == Some(b'-' as u32))
                    || (c == b'&' as u32 && self.peek_at(1) == Some(b'&' as u32)))
            {
                let op = c as u8;
                if let Some(prev) = op_mode {
                    if prev != op {
                        return Err(Error::new("cannot mix && and -- in character class"));
                    }
                } else {
                    op_mode = Some(op);
                }
                self.pos += 2;
                let (rhs_set, rhs_strs) = self.parse_v_operand()?;
                if op == b'-' {
                    set.subtract_with(&rhs_set);
                    strings.retain(|s| !rhs_strs.contains(s));
                } else {
                    set.intersect_with(&rhs_set);
                    strings.retain(|s| rhs_strs.contains(s));
                }
                continue;
            }
            if op_mode.is_some() {
                return Err(Error::new("expected set operator in character class"));
            }
            let (op_set, op_strs) = self.parse_v_operand()?;
            if first {
                set = op_set;
                strings = op_strs;
                first = false;
            } else {
                set.union_with(&op_set);
                for s in op_strs {
                    if !strings.contains(&s) {
                        strings.push(s);
                    }
                }
            }
        }
        Err(Error::new("unterminated v-mode character class"))
    }

    fn parse_v_operand(&mut self) -> Result<(CodePointSet, Vec<Vec<u32>>), Error> {
        let c = self
            .peek()
            .ok_or_else(|| Error::new("unterminated character class"))?;
        if c == b'[' as u32 {
            self.pos += 1;
            return self.parse_v_class_inner();
        }
        if c == b'\\' as u32 && self.peek_at(1) == Some(b'q' as u32) {
            self.pos += 2;
            return self.parse_v_string_literal();
        }
        // Check reserved double punctuators in `v` mode.
        if is_v_double_punct(c) && self.peek_at(1) == Some(c) {
            return Err(Error::new("unescaped double punctuator in v mode"));
        }
        if is_v_class_syntax_char(c) && c != b'\\' as u32 {
            return Err(Error::new("unescaped syntax character in v mode class"));
        }
        let atom = self.parse_v_atom()?;
        if self.peek() == Some(b'-' as u32)
            && self
                .peek_at(1)
                .is_some_and(|n| n != b']' as u32 && n != b'-' as u32)
        {
            self.pos += 1;
            let end = self.parse_v_atom()?;
            match (atom, end) {
                (ClassAtom::Char(a), ClassAtom::Char(b)) if a <= b => {
                    let mut s = CodePointSet::from_range(a, b);
                    if self.flags.icase {
                        s.case_fold(true);
                    }
                    Ok((s, Vec::new()))
                }
                _ => Err(Error::new("invalid range in v mode character class")),
            }
        } else {
            let mut s = CodePointSet::empty();
            atom.add_to(&mut s);
            if self.flags.icase {
                s.case_fold(true);
            }
            Ok((s, Vec::new()))
        }
    }

    fn parse_v_atom(&mut self) -> Result<ClassAtom, Error> {
        let c = self
            .peek()
            .ok_or_else(|| Error::new("unterminated character class"))?;
        if c != b'\\' as u32 {
            if is_v_class_syntax_char(c) {
                return Err(Error::new("unescaped character in v mode class"));
            }
            self.pos += 1;
            return Ok(ClassAtom::Char(c));
        }
        // In v mode, escaped punctuators like `\&`, `\!`, `\/` are valid.
        if let Some(e) = self.peek_at(1) {
            if is_v_double_punct(e) || is_v_class_syntax_char(e) {
                self.pos += 2;
                return Ok(ClassAtom::Char(e));
            }
        }
        self.parse_class_atom()
    }

    fn parse_v_string_literal(&mut self) -> Result<(CodePointSet, Vec<Vec<u32>>), Error> {
        if self.next() != Some(b'{' as u32) {
            return Err(Error::new("expected '{' after \\q"));
        }
        let mut set = CodePointSet::empty();
        let mut strs = Vec::new();
        let mut cur = Vec::new();
        loop {
            let c = self
                .peek()
                .ok_or_else(|| Error::new("unterminated \\q{...}"))?;
            if c == b'}' as u32 || c == b'|' as u32 {
                self.pos += 1;
                if cur.len() == 1 {
                    set.push_range(cur[0], cur[0]);
                } else {
                    strs.push(std::mem::take(&mut cur));
                }
                cur.clear();
                if c == b'}' as u32 {
                    set.normalize();
                    return Ok((set, strs));
                }
            } else {
                match self.parse_v_atom()? {
                    ClassAtom::Char(cp) => cur.push(cp),
                    ClassAtom::Set(_) => return Err(Error::new("class escape inside \\q{...}")),
                }
            }
        }
    }
}

enum ClassAtom {
    Char(u32),
    Set(CodePointSet),
}

impl ClassAtom {
    fn add_to(self, set: &mut CodePointSet) {
        match self {
            ClassAtom::Char(cp) => set.push_range(cp, cp),
            ClassAtom::Set(other) => set.union_with(&other),
        }
    }
}
