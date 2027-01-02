//! `encodeURIComponent` and its like: characters as `%XX` escapes of their
//! UTF-8 bytes, and back.

use crate::runtime::string::{StrBuilder, Units};

/// ASCII characters, by code.
type Set = [bool; 128];

/// The characters `encodeURIComponent` leaves as they are, if `component`,
/// or `encodeURI`.
pub fn kept(component: bool) -> &'static Set {
    const COMPONENT: Set = with_alphanumeric(b"-_.!~*'()");
    const URI: Set = with_alphanumeric(b"-_.!~*'();,/?:@&=+$#");
    if component {
        &COMPONENT
    } else {
        &URI
    }
}

/// Whether `text` has only characters that are `kept`.
pub fn is_encoded(text: &Units<'_>, kept: &Set) -> bool {
    match text {
        Units::One(text) => text.iter().all(|&c| c < 128 && kept[usize::from(c)]),
        Units::Two(text) => text.iter().all(|&c| c < 128 && kept[usize::from(c)]),
    }
}

/// `text` with the characters that are not `kept` as escapes; `None` when it
/// has half of a surrogate pair.
pub fn encode(text: &Units<'_>, kept: &Set) -> Option<String> {
    let mut out = String::with_capacity(text.len() * 3);
    let mut i = 0;
    while i < text.len() {
        let c = text.at(i) as u32;
        i += 1;
        if c < 128 && kept[c as usize] {
            out.push(c as u8 as char);
            continue;
        }
        let c = match c {
            0xD800..=0xDBFF if i < text.len() => {
                let low = text.at(i) as u32;
                i += 1;
                let low = low.checked_sub(0xDC00).filter(|&low| low < 0x400)?;
                0x10000 + ((c - 0xD800) << 10) + low
            }
            c => c,
        };
        let mut utf8 = [0; 4];
        for &byte in char::from_u32(c)?.encode_utf8(&mut utf8).as_bytes() {
            let digit = |d: u8| char::from(b"0123456789ABCDEF"[usize::from(d)]);
            out.extend(['%', digit(byte >> 4), digit(byte & 15)]);
        }
    }
    Some(out)
}

/// Whether `text` has escapes.
pub fn has_escapes(text: &Units<'_>) -> bool {
    match text {
        Units::One(text) => text.contains(&b'%'),
        Units::Two(text) => text.contains(&u16::from(b'%')),
    }
}

/// `text` with its escapes as characters, unless it is no `component`: then
/// those that separate the parts of a URI stay. `None` when one is malformed.
pub fn decode(text: &Units<'_>, component: bool) -> Option<StrBuilder> {
    let reserved: &[u8] = if component { b"" } else { b";/?:@&=+$,#" };
    let hex = |i: usize| {
        let c = u8::try_from((i < text.len()).then(|| text.at(i))?).ok()?;
        char::from(c).to_digit(16)
    };
    let byte = |i: usize| {
        let escape = i < text.len() && text.at(i) == u16::from(b'%');
        escape.then_some(())?;
        Some((hex(i + 1)? << 4 | hex(i + 2)?) as u8)
    };
    let mut out = StrBuilder::new();
    let mut i = 0;
    while i < text.len() {
        if text.at(i) != u16::from(b'%') {
            out.push_unit(text.at(i));
            i += 1;
            continue;
        }
        let first = byte(i)?;
        let n = match first {
            0..=0x7F => {
                if reserved.contains(&first) {
                    (i..i + 3).for_each(|k| out.push_unit(text.at(k)));
                } else {
                    out.push_unit(u16::from(first));
                }
                i += 3;
                continue;
            }
            0xC0..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF7 => 4,
            _ => return None,
        };
        let mut utf8 = [first, 0, 0, 0];
        for (k, next) in utf8[..n].iter_mut().enumerate().skip(1) {
            *next = byte(i + 3 * k)?;
        }
        // (Checks that they are one character, as short as can be.)
        let c = std::str::from_utf8(&utf8[..n]).ok()?.chars().next()?;
        out.push_code_point(c as u32);
        i += 3 * n;
    }
    Some(out)
}

/// The ASCII letters and digits, and the characters of `more`.
const fn with_alphanumeric(more: &[u8]) -> Set {
    let mut set = [false; 128];
    let mut c = 0;
    while c < set.len() {
        set[c] = (c as u8).is_ascii_alphanumeric();
        c += 1;
    }
    let mut i = 0;
    while i < more.len() {
        set[more[i] as usize] = true;
        i += 1;
    }
    set
}
