//! ECMAScript Unicode helpers: character classes (`\d`, `\w`, `\s`, `.`),
//! line terminators, `\p{...}` property lookups, and `i`-flag case folding.

use std::sync::OnceLock;

use crate::{
    ast::{CodePointSet, MAX_BMP, MAX_UNICODE},
    unicode_data as data,
};

/// ECMAScript `LineTerminator` code points: LF, CR, LS (U+2028), PS (U+2029).
#[inline(always)]
pub(crate) fn is_line_terminator(cp: u32) -> bool {
    matches!(cp, 0x0A | 0x0D | 0x2028 | 0x2029)
}

/// ECMAScript ASCII word character `[0-9A-Za-z_]`.
#[inline(always)]
pub(crate) fn is_ascii_word(cp: u32) -> bool {
    matches!(cp, 0x30..=0x39 | 0x41..=0x5A | 0x5F | 0x61..=0x7A)
}

/// ECMAScript word character for `\b`/`\B` (includes U+017F `ſ` and U+212A `K`
/// when both `unicode` and `icase` are enabled).
#[inline(always)]
pub(crate) fn is_word_cp(cp: u32, unicode_icase: bool) -> bool {
    is_ascii_word(cp) || (unicode_icase && matches!(cp, 0x017F | 0x212A))
}

/// `\d`: ASCII digits `[0-9]`.
pub(crate) fn digits_set() -> CodePointSet {
    CodePointSet::from_range(b'0' as u32, b'9' as u32)
}

/// `\w`: `[0-9A-Za-z_]` (plus `ſ`/`K` when `unicode && icase`).
pub(crate) fn word_set(unicode_icase: bool) -> CodePointSet {
    let mut s = CodePointSet::empty();
    s.push_range(b'0' as u32, b'9' as u32);
    s.push_range(b'A' as u32, b'Z' as u32);
    s.push_range(b'_' as u32, b'_' as u32);
    s.push_range(b'a' as u32, b'z' as u32);
    if unicode_icase {
        s.push_range(0x017F, 0x017F);
        s.push_range(0x212A, 0x212A);
    }
    s.normalize();
    s
}

/// `\s`: ECMAScript `WhiteSpace` + `LineTerminator`.
pub(crate) fn space_set() -> CodePointSet {
    CodePointSet::from_sorted_slice(&[
        (0x0009, 0x000D),
        (0x0020, 0x0020),
        (0x00A0, 0x00A0),
        (0x1680, 0x1680),
        (0x2000, 0x200A),
        (0x2028, 0x2029),
        (0x202F, 0x202F),
        (0x205F, 0x205F),
        (0x3000, 0x3000),
        (0xFEFF, 0xFEFF),
    ])
}

/// `.`: all code points (or all except `LineTerminator` when `!dot_all`).
pub(crate) fn dot_set(dot_all: bool, is_unicode: bool) -> CodePointSet {
    let max_cp = if is_unicode { MAX_UNICODE } else { MAX_BMP };
    if dot_all {
        CodePointSet::from_range(0, max_cp)
    } else {
        CodePointSet::from_sorted_slice(&[(0x000A, 0x000A), (0x000D, 0x000D), (0x2028, 0x2029)])
            .invert(max_cp)
    }
}

/// Canonicalizes a single code point for ECMAScript `i`-flag equality.
#[inline]
pub(crate) fn canonicalize(cp: u32, is_unicode: bool) -> u32 {
    if cp < 128 {
        if is_unicode {
            // In Unicode mode, fold A-Z -> a-z (with K/S matching K/ſ).
            if (b'A' as u32..=b'Z' as u32).contains(&cp) {
                return cp + 32;
            }
            return cp;
        } else {
            // In legacy BMP mode, fold a-z -> A-Z (ASCII stays in ASCII).
            if (b'a' as u32..=b'z' as u32).contains(&cp) {
                return cp - 32;
            }
            return cp;
        }
    }
    let map = if is_unicode {
        unicode_canon_map()
    } else {
        legacy_canon_map()
    };
    match map.binary_search_by_key(&cp, |&(k, _)| k) {
        Ok(i) => map[i].1,
        Err(_) => cp,
    }
}

/// Expands `set` to be closed under ECMAScript `i`-flag case folding.
pub(crate) fn expand_case_fold(set: &mut CodePointSet, is_unicode: bool) {
    if set.ranges.is_empty() {
        return;
    }
    let mut additions: Vec<(u32, u32)> = Vec::new();
    // 1. ASCII A-Z <-> a-z (plus K/S -> K/ſ in Unicode mode).
    for &(lo, hi) in &set.ranges {
        if lo > b'z' as u32 {
            break;
        }
        let u0 = lo.max(b'A' as u32);
        let u1 = hi.min(b'Z' as u32);
        if u0 <= u1 {
            additions.push((u0 + 32, u1 + 32));
            if is_unicode {
                if u0 <= b'K' as u32 && b'K' as u32 <= u1 {
                    additions.push((0x212A, 0x212A));
                }
                if u0 <= b'S' as u32 && b'S' as u32 <= u1 {
                    additions.push((0x017F, 0x017F));
                }
            }
        }
        let l0 = lo.max(b'a' as u32);
        let l1 = hi.min(b'z' as u32);
        if l0 <= l1 {
            additions.push((l0 - 32, l1 - 32));
            if is_unicode {
                if l0 <= b'k' as u32 && b'k' as u32 <= l1 {
                    additions.push((0x212A, 0x212A));
                }
                if l0 <= b's' as u32 && b's' as u32 <= l1 {
                    additions.push((0x017F, 0x017F));
                }
            }
        }
    }
    // 2. Non-ASCII fold classes.
    let groups = if is_unicode {
        data::CASE_FOLD_UNICODE
    } else {
        data::CASE_FOLD_LEGACY
    };
    for grp in groups {
        if grp.iter().any(|&cp| set.contains(cp)) {
            for &cp in *grp {
                additions.push((cp, cp));
            }
        }
    }
    if !additions.is_empty() {
        set.ranges.extend(additions);
        set.normalize();
    }
}

fn build_canon_map(groups: &[&[u32]], is_unicode: bool) -> Vec<(u32, u32)> {
    let mut entries = Vec::new();
    for grp in groups {
        // Canonical target: lowest ASCII lowercase if present in Unicode mode,
        // else first element of the equivalence class.
        let canon = if is_unicode {
            grp.iter()
                .copied()
                .find(|&c| (b'a' as u32..=b'z' as u32).contains(&c))
                .unwrap_or(grp[0])
        } else {
            grp[0]
        };
        for &cp in *grp {
            if cp >= 128 {
                entries.push((cp, canon));
            }
        }
    }
    entries.sort_unstable_by_key(|&(k, _)| k);
    entries
}

fn unicode_canon_map() -> &'static [(u32, u32)] {
    static MAP: OnceLock<Vec<(u32, u32)>> = OnceLock::new();
    MAP.get_or_init(|| build_canon_map(data::CASE_FOLD_UNICODE, true))
}

fn legacy_canon_map() -> &'static [(u32, u32)] {
    static MAP: OnceLock<Vec<(u32, u32)>> = OnceLock::new();
    MAP.get_or_init(|| build_canon_map(data::CASE_FOLD_LEGACY, false))
}

/// Resolves an ECMAScript `\p{...}` property expression (`name` or
/// `key=value`).
pub(crate) fn lookup_property(spec: &str) -> Option<CodePointSet> {
    if let Some((k, v)) = spec.split_once('=') {
        match k {
            "General_Category" | "gc" => lookup_gc(v),
            "Script" | "sc" | "Script_Extensions" | "scx" => lookup_script(v),
            _ => None,
        }
    } else {
        lookup_binary(spec).or_else(|| lookup_gc(spec))
    }
}

fn union_all(slices: &[&[(u32, u32)]]) -> CodePointSet {
    let mut out = CodePointSet::empty();
    for s in slices {
        out.ranges.extend_from_slice(s);
    }
    out.normalize();
    out
}

fn lookup_gc(name: &str) -> Option<CodePointSet> {
    let s = match name {
        "L" | "Letter" => union_all(&[
            data::GC_LU,
            data::GC_LL,
            data::GC_LT,
            data::GC_LM,
            data::GC_LO,
        ]),
        "LC" | "Cased_Letter" => union_all(&[data::GC_LU, data::GC_LL, data::GC_LT]),
        "Lu" | "Uppercase_Letter" => CodePointSet::from_sorted_slice(data::GC_LU),
        "Ll" | "Lowercase_Letter" => CodePointSet::from_sorted_slice(data::GC_LL),
        "Lt" | "Titlecase_Letter" => CodePointSet::from_sorted_slice(data::GC_LT),
        "Lm" | "Modifier_Letter" => CodePointSet::from_sorted_slice(data::GC_LM),
        "Lo" | "Other_Letter" => CodePointSet::from_sorted_slice(data::GC_LO),
        "M" | "Mark" | "Combining_Mark" => union_all(&[data::GC_MN, data::GC_MC, data::GC_ME]),
        "Mn" | "Nonspacing_Mark" => CodePointSet::from_sorted_slice(data::GC_MN),
        "Mc" | "Spacing_Mark" => CodePointSet::from_sorted_slice(data::GC_MC),
        "Me" | "Enclosing_Mark" => CodePointSet::from_sorted_slice(data::GC_ME),
        "N" | "Number" => union_all(&[data::GC_ND, data::GC_NL, data::GC_NO]),
        "Nd" | "Decimal_Number" | "digit" => CodePointSet::from_sorted_slice(data::GC_ND),
        "Nl" | "Letter_Number" => CodePointSet::from_sorted_slice(data::GC_NL),
        "No" | "Other_Number" => CodePointSet::from_sorted_slice(data::GC_NO),
        "P" | "Punctuation" | "punct" => union_all(&[
            data::GC_PC,
            data::GC_PD,
            data::GC_PS,
            data::GC_PE,
            data::GC_PI,
            data::GC_PF,
            data::GC_PO,
        ]),
        "Pc" | "Connector_Punctuation" => CodePointSet::from_sorted_slice(data::GC_PC),
        "Pd" | "Dash_Punctuation" => CodePointSet::from_sorted_slice(data::GC_PD),
        "Ps" | "Open_Punctuation" => CodePointSet::from_sorted_slice(data::GC_PS),
        "Pe" | "Close_Punctuation" => CodePointSet::from_sorted_slice(data::GC_PE),
        "Pi" | "Initial_Punctuation" => CodePointSet::from_sorted_slice(data::GC_PI),
        "Pf" | "Final_Punctuation" => CodePointSet::from_sorted_slice(data::GC_PF),
        "Po" | "Other_Punctuation" => CodePointSet::from_sorted_slice(data::GC_PO),
        "S" | "Symbol" => union_all(&[data::GC_SM, data::GC_SC, data::GC_SK, data::GC_SO]),
        "Sm" | "Math_Symbol" => CodePointSet::from_sorted_slice(data::GC_SM),
        "Sc" | "Currency_Symbol" => CodePointSet::from_sorted_slice(data::GC_SC),
        "Sk" | "Modifier_Symbol" => CodePointSet::from_sorted_slice(data::GC_SK),
        "So" | "Other_Symbol" => CodePointSet::from_sorted_slice(data::GC_SO),
        "Z" | "Separator" => union_all(&[data::GC_ZS, data::GC_ZL, data::GC_ZP]),
        "Zs" | "Space_Separator" => CodePointSet::from_sorted_slice(data::GC_ZS),
        "Zl" | "Line_Separator" => CodePointSet::from_sorted_slice(data::GC_ZL),
        "Zp" | "Paragraph_Separator" => CodePointSet::from_sorted_slice(data::GC_ZP),
        "Cc" | "Control" | "cntrl" => CodePointSet::from_sorted_slice(data::GC_CC),
        "Cf" | "Format" => CodePointSet::from_sorted_slice(data::GC_CF),
        "Cs" | "Surrogate" => CodePointSet::from_range(0xD800, 0xDFFF),
        "Co" | "Private_Use" => CodePointSet::from_sorted_slice(data::GC_CO),
        "Cn" | "Unassigned" => assigned_set().invert(MAX_UNICODE),
        "C" | "Other" => {
            let mut s = union_all(&[data::GC_CC, data::GC_CF, data::GC_CO]);
            s.push_range(0xD800, 0xDFFF);
            s.union_with(&assigned_set().invert(MAX_UNICODE));
            s
        }
        _ => return None,
    };
    Some(s)
}

fn assigned_set() -> CodePointSet {
    let mut s = union_all(&[
        data::GC_LU,
        data::GC_LL,
        data::GC_LT,
        data::GC_LM,
        data::GC_LO,
        data::GC_MN,
        data::GC_MC,
        data::GC_ME,
        data::GC_ND,
        data::GC_NL,
        data::GC_NO,
        data::GC_PC,
        data::GC_PD,
        data::GC_PS,
        data::GC_PE,
        data::GC_PI,
        data::GC_PF,
        data::GC_PO,
        data::GC_SM,
        data::GC_SC,
        data::GC_SK,
        data::GC_SO,
        data::GC_ZS,
        data::GC_ZL,
        data::GC_ZP,
        data::GC_CC,
        data::GC_CF,
        data::GC_CO,
    ]);
    s.push_range(0xD800, 0xDFFF);
    s.normalize();
    s
}

fn lookup_binary(name: &str) -> Option<CodePointSet> {
    let s = match name {
        "ASCII" => CodePointSet::from_range(0, 0x7F),
        "ASCII_Hex_Digit" | "AHex" => {
            CodePointSet::from_sorted_slice(&[(0x30, 0x39), (0x41, 0x46), (0x61, 0x66)])
        }
        "Any" => CodePointSet::from_range(0, MAX_UNICODE),
        "Assigned" => assigned_set(),
        "Alphabetic" | "Alpha" => CodePointSet::from_sorted_slice(data::BIN_ALPHABETIC),
        "Bidi_Control" | "Bidi_C" => CodePointSet::from_sorted_slice(data::BIN_BIDI_CONTROL),
        "Case_Ignorable" | "CI" => CodePointSet::from_sorted_slice(data::BIN_CASE_IGNORABLE),
        "Cased" => CodePointSet::from_sorted_slice(data::BIN_CASED),
        "Changes_When_Casefolded" | "CWCF" => {
            CodePointSet::from_sorted_slice(data::BIN_CHANGES_WHEN_CASEFOLDED)
        }
        "Changes_When_Casemapped" | "CWCM" => {
            CodePointSet::from_sorted_slice(data::BIN_CHANGES_WHEN_CASEMAPPED)
        }
        "Changes_When_Lowercased" | "CWL" => {
            CodePointSet::from_sorted_slice(data::BIN_CHANGES_WHEN_LOWERCASED)
        }
        "Changes_When_NFKC_Casefolded" | "CWKCF" => {
            CodePointSet::from_sorted_slice(data::BIN_CHANGES_WHEN_NFKC_CASEFOLDED)
        }
        "Changes_When_Titlecased" | "CWT" => {
            CodePointSet::from_sorted_slice(data::BIN_CHANGES_WHEN_TITLECASED)
        }
        "Changes_When_Uppercased" | "CWU" => {
            CodePointSet::from_sorted_slice(data::BIN_CHANGES_WHEN_UPPERCASED)
        }
        "Dash" => CodePointSet::from_sorted_slice(data::BIN_DASH),
        "Default_Ignorable_Code_Point" | "DI" => {
            CodePointSet::from_sorted_slice(data::BIN_DEFAULT_IGNORABLE_CODE_POINT)
        }
        "Deprecated" | "Dep" => CodePointSet::from_sorted_slice(data::BIN_DEPRECATED),
        "Diacritic" | "Dia" => CodePointSet::from_sorted_slice(data::BIN_DIACRITIC),
        "Emoji" => CodePointSet::from_sorted_slice(data::BIN_EMOJI),
        "Emoji_Component" | "EComp" => CodePointSet::from_sorted_slice(data::BIN_EMOJI_COMPONENT),
        "Emoji_Modifier" | "EMod" => CodePointSet::from_sorted_slice(data::BIN_EMOJI_MODIFIER),
        "Emoji_Modifier_Base" | "EBase" => {
            CodePointSet::from_sorted_slice(data::BIN_EMOJI_MODIFIER_BASE)
        }
        "Emoji_Presentation" | "EPres" => {
            CodePointSet::from_sorted_slice(data::BIN_EMOJI_PRESENTATION)
        }
        "Extended_Pictographic" | "ExtPict" => {
            CodePointSet::from_sorted_slice(data::BIN_EXTENDED_PICTOGRAPHIC)
        }
        "Extender" | "Ext" => CodePointSet::from_sorted_slice(data::BIN_EXTENDER),
        "Grapheme_Base" | "Gr_Base" => CodePointSet::from_sorted_slice(data::BIN_GRAPHEME_BASE),
        "Grapheme_Extend" | "Gr_Ext" => CodePointSet::from_sorted_slice(data::BIN_GRAPHEME_EXTEND),
        "Hex_Digit" | "Hex" => CodePointSet::from_sorted_slice(data::BIN_HEX_DIGIT),
        "ID_Continue" | "IDC" => CodePointSet::from_sorted_slice(data::BIN_ID_CONTINUE),
        "ID_Start" | "IDS" => CodePointSet::from_sorted_slice(data::BIN_ID_START),
        "IDS_Binary_Operator" | "IDSB" => {
            CodePointSet::from_sorted_slice(data::BIN_IDS_BINARY_OPERATOR)
        }
        "IDS_Trinary_Operator" | "IDST" => {
            CodePointSet::from_sorted_slice(data::BIN_IDS_TRINARY_OPERATOR)
        }
        "Ideographic" | "Ideo" => CodePointSet::from_sorted_slice(data::BIN_IDEOGRAPHIC),
        "Join_Control" | "Join_C" => CodePointSet::from_sorted_slice(data::BIN_JOIN_CONTROL),
        "Logical_Order_Exception" | "LOE" => {
            CodePointSet::from_sorted_slice(data::BIN_LOGICAL_ORDER_EXCEPTION)
        }
        "Lowercase" | "Lower" => CodePointSet::from_sorted_slice(data::BIN_LOWERCASE),
        "Math" => CodePointSet::from_sorted_slice(data::BIN_MATH),
        "Noncharacter_Code_Point" | "NChar" => {
            CodePointSet::from_sorted_slice(data::BIN_NONCHARACTER_CODE_POINT)
        }
        "Pattern_Syntax" | "Pat_Syn" => CodePointSet::from_sorted_slice(data::BIN_PATTERN_SYNTAX),
        "Pattern_White_Space" | "Pat_WS" => {
            CodePointSet::from_sorted_slice(data::BIN_PATTERN_WHITE_SPACE)
        }
        "Quotation_Mark" | "QMark" => CodePointSet::from_sorted_slice(data::BIN_QUOTATION_MARK),
        "Radical" => CodePointSet::from_sorted_slice(data::BIN_RADICAL),
        "Regional_Indicator" | "RI" => {
            CodePointSet::from_sorted_slice(data::BIN_REGIONAL_INDICATOR)
        }
        "Sentence_Terminal" | "STerm" => {
            CodePointSet::from_sorted_slice(data::BIN_SENTENCE_TERMINAL)
        }
        "Soft_Dotted" | "SD" => CodePointSet::from_sorted_slice(data::BIN_SOFT_DOTTED),
        "Terminal_Punctuation" | "Term" => {
            CodePointSet::from_sorted_slice(data::BIN_TERMINAL_PUNCTUATION)
        }
        "Unified_Ideograph" | "UIdeo" => {
            CodePointSet::from_sorted_slice(data::BIN_UNIFIED_IDEOGRAPH)
        }
        "Uppercase" | "Upper" => CodePointSet::from_sorted_slice(data::BIN_UPPERCASE),
        "Variation_Selector" | "VS" => {
            CodePointSet::from_sorted_slice(data::BIN_VARIATION_SELECTOR)
        }
        "White_Space" | "space" => CodePointSet::from_sorted_slice(data::BIN_WHITE_SPACE),
        "XID_Continue" | "XIDC" => CodePointSet::from_sorted_slice(data::BIN_XID_CONTINUE),
        "XID_Start" | "XIDS" => CodePointSet::from_sorted_slice(data::BIN_XID_START),
        _ => return None,
    };
    Some(s)
}

fn lookup_script(name: &str) -> Option<CodePointSet> {
    let s = match name {
        "Common" | "Zyyy" => data::SC_COMMON,
        "Inherited" | "Zinh" | "Qaai" => data::SC_INHERITED,
        "Latin" | "Latn" => data::SC_LATIN,
        "Greek" | "Grek" => data::SC_GREEK,
        "Cyrillic" | "Cyrl" => data::SC_CYRILLIC,
        "Han" | "Hani" => data::SC_HAN,
        "Hiragana" | "Hira" => data::SC_HIRAGANA,
        "Katakana" | "Kana" => data::SC_KATAKANA,
        "Hangul" | "Hang" => data::SC_HANGUL,
        "Arabic" | "Arab" => data::SC_ARABIC,
        "Hebrew" | "Hebr" => data::SC_HEBREW,
        "Devanagari" | "Deva" => data::SC_DEVANAGARI,
        "Thai" => data::SC_THAI,
        "Bengali" | "Beng" => data::SC_BENGALI,
        "Armenian" | "Armn" => data::SC_ARMENIAN,
        "Georgian" | "Geor" => data::SC_GEORGIAN,
        "Tamil" | "Taml" => data::SC_TAMIL,
        "Telugu" | "Telu" => data::SC_TELUGU,
        "Kannada" | "Knda" => data::SC_KANNADA,
        "Malayalam" | "Mlym" => data::SC_MALAYALAM,
        "Gujarati" | "Gujr" => data::SC_GUJARATI,
        "Gurmukhi" | "Guru" => data::SC_GURMUKHI,
        "Myanmar" | "Mymr" => data::SC_MYANMAR,
        "Khmer" | "Khmr" => data::SC_KHMER,
        "Ethiopic" | "Ethi" => data::SC_ETHIOPIC,
        "Tibetan" | "Tibt" => data::SC_TIBETAN,
        "Lao" | "Laoo" => data::SC_LAO,
        "Sinhala" | "Sinh" => data::SC_SINHALA,
        "Bopomofo" | "Bopo" => data::SC_BOPOMOFO,
        _ => return None,
    };
    Some(CodePointSet::from_sorted_slice(s))
}
