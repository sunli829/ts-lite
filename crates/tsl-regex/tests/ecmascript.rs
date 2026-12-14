//! Comprehensive ECMAScript RegExp compliance and JIT-vs-VM parity test suite.

use tsl_regex::{Flags, Match, Regex, MAX_FAST_SLOTS};

fn flags(s: &str) -> Flags {
    Flags {
        icase: s.contains('i'),
        multiline: s.contains('m'),
        dot_all: s.contains('s'),
        unicode: s.contains('u'),
        unicode_sets: s.contains('v'),
    }
}

fn compile(pat: &str, f: &str) -> Regex {
    Regex::compile(pat, flags(f)).unwrap_or_else(|e| panic!("failed to compile /{pat}/{f}: {e}"))
}

fn exec_strs(pat: &str, f: &str, input: &str) -> Option<Vec<Option<String>>> {
    let re = compile(pat, f);
    let m = re.find_str(input, 0, false)?;
    Some(extract_utf16(input, &m))
}

fn extract_utf16(input: &str, m: &Match) -> Vec<Option<String>> {
    let units: Vec<u16> = input.encode_utf16().collect();
    let mut out = vec![Some(String::from_utf16_lossy(&units[m.range.clone()]))];
    for cap in &m.captures {
        out.push(
            cap.as_ref()
                .map(|r| String::from_utf16_lossy(&units[r.clone()])),
        );
    }
    out
}

fn some_strs(xs: &[Option<&str>]) -> Option<Vec<Option<String>>> {
    Some(xs.iter().map(|x| x.map(str::to_string)).collect())
}

#[test]
fn literals_and_escapes() {
    assert_eq!(
        exec_strs("hello", "", "say hello world"),
        some_strs(&[Some("hello")])
    );
    assert_eq!(exec_strs("hello", "", "say HELLO world"), None);
    assert_eq!(
        exec_strs("hello", "i", "say HELLO world"),
        some_strs(&[Some("HELLO")])
    );
    assert_eq!(
        exec_strs(r"\t\n\v\f\r\0", "", "\t\n\x0b\x0c\r\0"),
        some_strs(&[Some("\t\n\x0b\x0c\r\0")])
    );
    assert_eq!(exec_strs(r"\x41\u0042", "", "AB"), some_strs(&[Some("AB")]));
    assert_eq!(
        exec_strs(r"\cA\cz", "", "\x01\x1a"),
        some_strs(&[Some("\x01\x1a")])
    );
    assert_eq!(
        exec_strs(r"\u{1F600}", "u", "hi 😀!"),
        some_strs(&[Some("😀")])
    );
}

#[test]
fn anchors_multiline_and_word_boundaries() {
    assert_eq!(exec_strs("^abc$", "", "abc"), some_strs(&[Some("abc")]));
    assert_eq!(exec_strs("^abc$", "", "x\nabc"), None);
    assert_eq!(
        exec_strs("^abc$", "m", "x\nabc\ny"),
        some_strs(&[Some("abc")])
    );
    assert_eq!(
        exec_strs("^abc$", "m", "x\rabc\ry"),
        some_strs(&[Some("abc")])
    );
    assert_eq!(
        exec_strs("^abc$", "m", "x\u{2028}abc\u{2029}y"),
        some_strs(&[Some("abc")])
    );

    assert_eq!(
        exec_strs(r"\bword\b", "", "a word here"),
        some_strs(&[Some("word")])
    );
    assert_eq!(exec_strs(r"\bword\b", "", "awordhere"), None);
    assert_eq!(
        exec_strs(r"\Bword\B", "", "awordhere"),
        some_strs(&[Some("word")])
    );
    assert_eq!(exec_strs(r"\Bword\B", "", " word "), None);

    // Unicode + icase word boundary treats ſ (U+017F) and K (U+212A) as word
    // chars.
    assert_eq!(
        exec_strs(r"\b\w+\b", "iu", " \u{017F}\u{212A} "),
        some_strs(&[Some("\u{017F}\u{212A}")])
    );
    assert_eq!(exec_strs(r"\bs\b", "iu", "a\u{017F}"), None);
    assert_eq!(exec_strs(r"\bs\b", "i", "a\u{017F}"), None);
}

#[test]
fn quantifiers_greedy_lazy_and_empty_loops() {
    assert_eq!(exec_strs("a+", "", "baaaac"), some_strs(&[Some("aaaa")]));
    assert_eq!(exec_strs("a+?", "", "baaaac"), some_strs(&[Some("a")]));
    assert_eq!(
        exec_strs("a{2,4}", "", "baaaaac"),
        some_strs(&[Some("aaaa")])
    );
    assert_eq!(
        exec_strs("a{2,4}?", "", "baaaaac"),
        some_strs(&[Some("aa")])
    );
    assert_eq!(exec_strs("a{0}", "", "aaa"), some_strs(&[Some("")]));

    // ECMA-262 empty-match loop termination and capture clearing.
    assert_eq!(
        exec_strs("(a*)*", "", "aa"),
        some_strs(&[Some("aa"), Some("aa")])
    );
    assert_eq!(exec_strs("(a*)*", "", ""), some_strs(&[Some(""), None]));
    assert_eq!(exec_strs("(a*)?", "", ""), some_strs(&[Some(""), None]));
    assert_eq!(
        exec_strs("(a?){2}", "", "a"),
        some_strs(&[Some("a"), Some("")])
    );
    assert_eq!(
        exec_strs("(a?){2,4}", "", "a"),
        some_strs(&[Some("a"), Some("")])
    );
    assert_eq!(
        exec_strs("(?:(a)|(b)){2}", "", "ab"),
        some_strs(&[Some("ab"), None, Some("b")])
    );
    assert_eq!(
        exec_strs("(?:(a)|(b))+", "", "aba"),
        some_strs(&[Some("aba"), Some("a"), None])
    );
    // In ECMA-262 RepeatMatcher, empty branch `""` fails optional iteration and
    // backtracks into branch `a`, matching `"aaa"`.
    assert_eq!(exec_strs("(?:|a)*", "", "aaa"), some_strs(&[Some("aaa")]));

    // Large bounded quantifier exercises runtime loop counters without bytecode
    // blowup.
    let s50 = "ab".repeat(50);
    let s49 = "ab".repeat(49);
    assert_eq!(
        exec_strs("^(ab){50}$", "", &s50),
        some_strs(&[Some(&s50), Some("ab")])
    );
    assert_eq!(exec_strs("^(ab){50}$", "", &s49), None);
    assert_eq!(
        exec_strs("(ab){30,50}?", "", &s50),
        some_strs(&[Some(&"ab".repeat(30)), Some("ab")])
    );
}

#[test]
fn character_classes_and_dotall() {
    assert_eq!(exec_strs(".", "", "\n"), None);
    assert_eq!(exec_strs(".", "", "\r"), None);
    assert_eq!(exec_strs(".", "", "\u{2028}"), None);
    assert_eq!(exec_strs(".", "s", "\n"), some_strs(&[Some("\n")]));
    assert_eq!(
        exec_strs(".", "s", "\u{2029}"),
        some_strs(&[Some("\u{2029}")])
    );

    // Empty class `[]` never matches; `[^]` matches anything including
    // newlines.
    assert_eq!(exec_strs("[]", "", "a"), None);
    assert_eq!(exec_strs("[^]", "", "\n"), some_strs(&[Some("\n")]));

    // ECMAScript whitespace includes NBSP, ideographic space, BOM.
    assert_eq!(
        exec_strs(r"\s+", "", " \t\n\u{00A0}\u{3000}\u{FEFF}x"),
        some_strs(&[Some(" \t\n\u{00A0}\u{3000}\u{FEFF}")])
    );
    assert_eq!(
        exec_strs(r"\D+", "", "123abc456"),
        some_strs(&[Some("abc")])
    );
    assert_eq!(
        exec_strs(r"\W+", "", "abc---def"),
        some_strs(&[Some("---")])
    );
    assert_eq!(
        exec_strs(r"\S+", "", "  hello  "),
        some_strs(&[Some("hello")])
    );
}

#[test]
fn case_folding_legacy_vs_unicode() {
    // Kelvin sign (U+212A) and long s (U+017F): only fold to ASCII k/s in `iu`
    // mode!
    assert_eq!(exec_strs("k", "i", "\u{212A}"), None);
    assert_eq!(
        exec_strs("k", "iu", "\u{212A}"),
        some_strs(&[Some("\u{212A}")])
    );
    assert_eq!(exec_strs("\u{212A}", "iu", "k"), some_strs(&[Some("k")]));
    assert_eq!(exec_strs("s", "i", "\u{017F}"), None);
    assert_eq!(
        exec_strs("s", "iu", "\u{017F}"),
        some_strs(&[Some("\u{017F}")])
    );

    // Greek sigma (Σ/σ/ς)
    assert_eq!(exec_strs("Σ", "iu", "ς"), some_strs(&[Some("ς")]));
    assert_eq!(exec_strs("σ", "i", "Σ"), some_strs(&[Some("Σ")]));

    // Cyrillic & Latin-1
    assert_eq!(exec_strs("я", "i", "Я"), some_strs(&[Some("Я")]));
    assert_eq!(exec_strs("é", "i", "É"), some_strs(&[Some("É")]));

    // Astral Deseret case folding (U+10400 <-> U+10428) in `iu` mode.
    assert_eq!(
        exec_strs("\u{10400}", "iu", "\u{10428}"),
        some_strs(&[Some("\u{10428}")])
    );
}

#[test]
fn captures_named_groups_and_backreferences() {
    let re = compile(r"(?<year>\d{4})-(?<month>\d{2})-(?<day>\d{2})", "");
    assert_eq!(
        re.group_names(),
        &[
            Some("year".to_string()),
            Some("month".to_string()),
            Some("day".to_string())
        ]
    );
    assert_eq!(
        exec_strs(
            r"(?<year>\d{4})-(?<month>\d{2})-(?<day>\d{2})",
            "",
            "2026-12-31"
        ),
        some_strs(&[Some("2026-12-31"), Some("2026"), Some("12"), Some("31")])
    );

    // Basic & case-insensitive backreferences.
    assert_eq!(
        exec_strs(r"(\w+)=\1", "", "foo=foo"),
        some_strs(&[Some("foo=foo"), Some("foo")])
    );
    assert_eq!(exec_strs(r"(\w+)=\1", "", "foo=FOO"), None);
    assert_eq!(
        exec_strs(r"(\w+)=\1", "i", "foo=FOO"),
        some_strs(&[Some("foo=FOO"), Some("foo")])
    );
    assert_eq!(
        exec_strs(r"(?<tag>\w+)>.*</\k<tag>>", "", "div>hi</div>"),
        some_strs(&[Some("div>hi</div>"), Some("div")])
    );

    // Unmatched capture backreference matches empty string per ECMA-262.
    assert_eq!(
        exec_strs(r"(a)?\1b", "", "b"),
        some_strs(&[Some("b"), None])
    );

    // ES2025 duplicate named capture groups across alternations.
    assert_eq!(
        exec_strs(r"(?:(?<x>a)|(?<x>b))-\k<x>", "", "b-b"),
        some_strs(&[Some("b-b"), None, Some("b")])
    );
    assert_eq!(
        exec_strs(r"(?:(?<x>a)|(?<x>b))-\k<x>", "", "a-a"),
        some_strs(&[Some("a-a"), Some("a"), None])
    );
    assert_eq!(exec_strs(r"(?:(?<x>a)|(?<x>b))-\k<x>", "", "a-b"), None);

    // Duplicate named capture groups in the SAME sequence must be rejected.
    assert!(Regex::compile(r"(?<x>a)(?<x>b)", flags("")).is_err());
    assert!(Regex::compile(r"(?<x>(?<x>a))", flags("")).is_err());
}

#[test]
fn lookahead_and_lookbehind() {
    // Positive & negative lookahead.
    assert_eq!(
        exec_strs(r"\d+(?=px)", "", "10em 25px"),
        some_strs(&[Some("25")])
    );
    assert_eq!(
        exec_strs(r"\d+(?!px)", "", "25px 10em"),
        some_strs(&[Some("2")])
    );

    // Atomic lookahead (ECMA-262: does NOT backtrack into lookahead after it
    // succeeds).
    assert_eq!(exec_strs(r"(?=(a|ab))\1c", "", "abc"), None);
    assert_eq!(
        exec_strs(r"(?=(ab|a))\1c", "", "abc"),
        some_strs(&[Some("abc"), Some("ab")])
    );

    // Negative lookahead discards captures made during failed attempt.
    assert_eq!(
        exec_strs(r"(?!(a)b)ac", "", "ac"),
        some_strs(&[Some("ac"), None])
    );

    // Positive & negative lookbehind (fixed and variable length).
    assert_eq!(
        exec_strs(r"(?<=\$)\d+", "", "€10 $42"),
        some_strs(&[Some("42")])
    );
    assert_eq!(
        exec_strs(r"(?<!\$)\b\d+", "", "$42 99"),
        some_strs(&[Some("99")])
    );
    assert_eq!(
        exec_strs(r"(?<=a+b)c", "", "aaabc"),
        some_strs(&[Some("c")])
    );
    assert_eq!(exec_strs(r"(?<=a+b)c", "", "bc"), None);

    // Captures & greedy right-to-left inside lookbehind.
    assert_eq!(
        exec_strs(r"(?<=(\d+)-(\w+))!", "", "123-abc!"),
        some_strs(&[Some("!"), Some("123"), Some("abc")])
    );
    assert_eq!(
        exec_strs(r"(?<=(\d+))x", "", "123x"),
        some_strs(&[Some("x"), Some("123")])
    );

    // Backreference inside lookbehind (in lookbehind, `\1` appears to the LEFT
    // of group 1!).
    assert_eq!(
        exec_strs(r"(?<=\1(\w))!", "", "aa!"),
        some_strs(&[Some("!"), Some("a")])
    );
    assert_eq!(exec_strs(r"(?<=\1(\w))!", "", "ab!"), None);

    // Lookbehind alternation ordering and greedy vs lazy inside lookbehind.
    assert_eq!(
        exec_strs(r"(?<=(a|ab))c", "", "abc"),
        some_strs(&[Some("c"), Some("ab")])
    );
    assert_eq!(
        exec_strs(r"(?<=(ab|a))c", "", "abc"),
        some_strs(&[Some("c"), Some("ab")])
    );
    assert_eq!(
        exec_strs(r"(?<=(\w+))x", "", "abcx"),
        some_strs(&[Some("x"), Some("abc")])
    );
    assert_eq!(
        exec_strs(r"(?<=(\w+?))x", "", "abcx"),
        some_strs(&[Some("x"), Some("c")])
    );

    // Nested lookahead inside lookbehind.
    assert_eq!(
        exec_strs(r"(?<=(?=a)\w)b", "", "ab"),
        some_strs(&[Some("b")])
    );
    assert_eq!(exec_strs(r"(?<=(?=a)\w)b", "", "cb"), None);
}

#[test]
fn surrogates_and_tricky_backtracking() {
    // Surrogate pair vs lone surrogate in UCS-2 vs UTF-16 (`u` mode).
    let pair: [u16; 2] = [0xD83D, 0xDE00];
    let lone_hi: [u16; 1] = [0xD83D];
    let lone_lo: [u16; 1] = [0xDE00];

    let re_hi_ucs2 = compile(r"\uD83D", "");
    assert_eq!(
        re_hi_ucs2.find_ucs2(&pair, 0, false).map(|m| m.range),
        Some(0..1)
    );

    let re_hi_u = compile(r"\uD83D", "u");
    assert_eq!(re_hi_u.find_utf16(&pair, 0, false), None);
    assert_eq!(
        re_hi_u.find_utf16(&lone_hi, 0, false).map(|m| m.range),
        Some(0..1)
    );

    let re_lo_u = compile(r"\uDE00", "u");
    assert_eq!(re_lo_u.find_utf16(&pair, 0, false), None);
    assert_eq!(
        re_lo_u.find_utf16(&lone_lo, 0, false).map(|m| m.range),
        Some(0..1)
    );

    // Forward backreference, nested captures, lazy quantifier empty-loop.
    assert_eq!(
        exec_strs(r"(\2a|(b))+", "", "baaa"),
        some_strs(&[Some("baaa"), Some("a"), None])
    );
    assert_eq!(
        exec_strs(r"(a)(?:(b)|(c))\2\3", "", "abb"),
        some_strs(&[Some("abb"), Some("a"), Some("b"), None])
    );
    assert_eq!(
        exec_strs(r"(a)(?:(b)|(c))\2\3", "", "acc"),
        some_strs(&[Some("acc"), Some("a"), None, Some("c")])
    );
    assert_eq!(
        exec_strs(r"((a)|(b)){2}", "", "ab"),
        some_strs(&[Some("ab"), Some("b"), None, Some("b")])
    );
    assert_eq!(
        exec_strs(r"(a*?){2,4}", "", "aaa"),
        some_strs(&[Some("aa"), Some("a")])
    );
    assert_eq!(
        exec_strs(r"[^a-z]+", "i", "AbCd123EfG"),
        some_strs(&[Some("123")])
    );
    assert_eq!(
        exec_strs(r"[\w&&[a-z]]+", "v", "A1b2c3"),
        some_strs(&[Some("b")])
    );
    assert_eq!(
        exec_strs(r"[\p{Letter}--\p{ASCII}]+", "v", "abc你好世界123"),
        some_strs(&[Some("你好世界")])
    );
    assert_eq!(
        exec_strs(r"[\q{abc|ab|}]x", "v", "x"),
        some_strs(&[Some("x")])
    );
    assert_eq!(
        exec_strs(r"[\q{abc|ab|}]x", "v", "abx"),
        some_strs(&[Some("abx")])
    );
    assert_eq!(exec_strs(r"(?-m:^b)", "m", "a\nb"), None);
    assert_eq!(exec_strs(r"^$", "m", "\n"), some_strs(&[Some("")]));
}

#[test]
fn unicode_mode_and_properties() {
    // Astral emoji: 2 UTF-16 code units in non-u mode, 1 code point in u mode.
    assert_eq!(exec_strs("^..$", "", "😀"), some_strs(&[Some("😀")]));
    assert_eq!(exec_strs("^.$", "", "😀"), None);
    assert_eq!(exec_strs("^.$", "u", "😀"), some_strs(&[Some("😀")]));
    assert_eq!(exec_strs("^..$", "u", "😀"), None);

    // Surrogate pair in pattern combines in `u` mode.
    assert_eq!(
        exec_strs(r"\uD83D\uDE00", "u", "😀"),
        some_strs(&[Some("😀")])
    );

    // Unicode property escapes `\p{...}` and `\P{...}`.
    assert_eq!(
        exec_strs(r"\p{L}+", "u", "123こんにちは!"),
        some_strs(&[Some("こんにちは")])
    );
    assert_eq!(
        exec_strs(r"\p{Script=Han}+", "u", "abc漢字123"),
        some_strs(&[Some("漢字")])
    );
    assert_eq!(
        exec_strs(r"\p{sc=Greek}+", "u", "aβγδz"),
        some_strs(&[Some("βγδ")])
    );
    assert_eq!(
        exec_strs(r"\p{Emoji}+", "u", "hi 😀🚀!"),
        some_strs(&[Some("😀🚀")])
    );
    assert_eq!(
        exec_strs(r"\P{ASCII}+", "u", "abc你好def"),
        some_strs(&[Some("你好")])
    );
    assert_eq!(
        exec_strs(r"\p{ASCII_Hex_Digit}+", "u", "zz1aF9gg"),
        some_strs(&[Some("1aF9")])
    );

    // Strict `u` mode syntax errors.
    assert!(Regex::compile(r"\a", flags("u")).is_err());
    assert!(Regex::compile(r"a{", flags("u")).is_err());
    assert!(Regex::compile(r"\1", flags("u")).is_err());
    assert!(Regex::compile(r"[\d-a]", flags("u")).is_err());
    assert!(Regex::compile(r"\p{NoSuchProp}", flags("u")).is_err());
    assert!(Regex::compile(r"a", flags("uv")).is_err());
}

#[test]
fn unicode_sets_v_mode() {
    // Nested classes, subtraction (`--`), intersection (`&&`).
    assert_eq!(
        exec_strs(r"[[a-z]--[aeiou]]+", "v", "a1bcd2e"),
        some_strs(&[Some("bcd")])
    );
    assert_eq!(
        exec_strs(r"[\p{ASCII}&&\p{Letter}]+", "v", "123Héllo456"),
        some_strs(&[Some("H")])
    );
    assert_eq!(
        exec_strs(r"[\p{ASCII}--[0-9]]+", "v", "123abc456"),
        some_strs(&[Some("abc")])
    );

    // String literals `\q{...}` matched longest-first.
    assert_eq!(
        exec_strs(r"[\q{a|ab|abc}]", "v", "abc"),
        some_strs(&[Some("abc")])
    );
    assert_eq!(
        exec_strs(r"[\q{foo|bar}]", "vi", "FOO"),
        some_strs(&[Some("FOO")])
    );

    // Negated class with multi-codepoint strings is a syntax error in `v` mode.
    assert!(Regex::compile(r"[^\q{ab}]", flags("v")).is_err());
}

#[test]
fn es2025_pattern_modifiers() {
    assert_eq!(
        exec_strs("(?i:abc)def", "", "ABCdef"),
        some_strs(&[Some("ABCdef")])
    );
    assert_eq!(exec_strs("(?i:abc)def", "", "ABCDEF"), None);
    assert_eq!(
        exec_strs("(?-i:abc)def", "i", "abcDEF"),
        some_strs(&[Some("abcDEF")])
    );
    assert_eq!(exec_strs("(?-i:abc)def", "i", "ABCdef"), None);
    assert_eq!(exec_strs("(?s:.).", "", "\na"), some_strs(&[Some("\na")]));
    assert_eq!(exec_strs("(?s:.).", "", "\n\n"), None);
    assert_eq!(
        exec_strs("(?m:^abc)", "", "x\nabc"),
        some_strs(&[Some("abc")])
    );

    // Invalid modifier groups.
    assert!(Regex::compile("(?ii:a)", flags("")).is_err());
    assert!(Regex::compile("(?i-i:a)", flags("")).is_err());
    assert!(Regex::compile("(?-:a)", flags("")).is_err());
}

#[test]
fn annex_b_compatibility() {
    assert_eq!(exec_strs("{", "", "a{b"), some_strs(&[Some("{")]));
    assert_eq!(exec_strs("}", "", "a}b"), some_strs(&[Some("}")]));
    assert_eq!(exec_strs("]", "", "a]b"), some_strs(&[Some("]")]));
    assert_eq!(exec_strs("a{x}", "", "a{x}"), some_strs(&[Some("a{x}")]));
    assert_eq!(exec_strs(r"\a", "", "a"), some_strs(&[Some("a")]));
    assert_eq!(exec_strs(r"\k", "", "k"), some_strs(&[Some("k")]));
    assert_eq!(exec_strs(r"\101", "", "A"), some_strs(&[Some("A")]));
    assert_eq!(exec_strs(r"[\d-a]", "", "-"), some_strs(&[Some("-")]));
    assert_eq!(exec_strs(r"(?=a)*b", "", "b"), some_strs(&[Some("b")]));
}

#[test]
fn sticky_and_start_offset() {
    let re = compile(r"\d+", "");
    let m1 = re.find_str("abc 123 456", 0, true);
    assert!(m1.is_none());
    let m2 = re
        .find_str("abc 123 456", 4, true)
        .expect("sticky match at 4");
    assert_eq!(m2.range, 4..7);
    let m3 = re
        .find_str("abc 123 456", 5, false)
        .expect("non-sticky at 5");
    assert_eq!(m3.range, 5..7);
    let m4 = re
        .find_str("abc 123 456", 7, false)
        .expect("non-sticky at 7");
    assert_eq!(m4.range, 8..11);
}

#[test]
fn jit_vs_vm_parity_and_jit_compilation() {
    // Benchmark log line pattern + diverse deterministic patterns that MUST JIT
    // when the `jit` feature is enabled, and MUST match the pure-Rust VM 100%.
    let log_pat =
        r"^(\d{4}-\d{2}-\d{2}) (\d{2}:\d{2}:\d{2})\s+(INFO|WARN|ERROR)\s+user=(\w+)\s+ms=(\d+)$";
    let log_re = compile(log_pat, "");
    #[cfg(all(feature = "jit", not(any(target_os = "ios", target_arch = "wasm32"))))]
    assert!(
        log_re.is_jit_compiled(),
        "log regex should compile to native JIT"
    );
    #[cfg(not(all(feature = "jit", not(any(target_os = "ios", target_arch = "wasm32")))))]
    assert!(
        !log_re.is_jit_compiled(),
        "no-JIT build must use pure-Rust VM"
    );

    let cases: &[(&str, &str, &[&str])] = &[
        (
            log_pat,
            "",
            &[
                "2026-04-01 12:34:56 INFO  user=alice ms=42",
                "2026-04-01 12:34:56 WARN  user=bob_99 ms=1234",
                "2026-04-01 12:34:56 ERROR user=root ms=0",
                "2026-04-01 12:34:56 DEBUG user=root ms=0",
                "not a log line",
                "",
            ],
        ),
        (
            r"user=(\w+)",
            "",
            &["foo user=alice bar", "user=123", "no match here", ""],
        ),
        (
            r"(foo)|(bar)|(baz)",
            "",
            &["xxfooyy", "xxbaryy", "xxbazyy", "xxquxyy"],
        ),
        (
            r"^\w+@\w+\.\w+$",
            "",
            &["a@b.c", "alice@example.com", "bad@", "@bad.com", "a@b"],
        ),
        (
            r"\b(INFO|WARN|ERROR)\b",
            "",
            &["level=INFO!", "MYINFO", "WARN: ok", "ERROR"],
        ),
        (
            r"^line\d+$",
            "m",
            &["foo\nline42\nbar", "line1", "xline1\n", "a\rline9\rb"],
        ),
        (
            r"[a-zA-Z_][a-zA-Z0-9_]{0,15}",
            "",
            &["123 _hello_world 456", "a", "0123456789"],
        ),
        (
            r"\d{10}",
            "",
            &["0123456789", "012345678", "xx9876543210yy"],
        ),
        (r"hello", "i", &["say HeLLo!", "nope", "HELLO"]),
    ];

    for &(pat, fl, inputs) in cases {
        let re = compile(pat, fl);
        let n = re.num_slots();
        assert!(n <= MAX_FAST_SLOTS);
        for &inp in inputs {
            let bytes = inp.as_bytes();
            for start in 0..=bytes.len() {
                for sticky in [false, true] {
                    let mut jit_slots = [usize::MAX; MAX_FAST_SLOTS];
                    let mut vm_slots = [usize::MAX; MAX_FAST_SLOTS];
                    let j_ok = re.find_into_ascii(bytes, start, sticky, &mut jit_slots);
                    let v_ok = re.find_into_ascii_vm(bytes, start, sticky, &mut vm_slots);
                    assert_eq!(
                        j_ok, v_ok,
                        "JIT vs VM mismatch on /{pat}/{fl} input={inp:?} start={start} sticky={sticky}"
                    );
                    if j_ok {
                        assert_eq!(
                            &jit_slots[..n],
                            &vm_slots[..n],
                            "JIT vs VM slot mismatch on /{pat}/{fl} input={inp:?} start={start} sticky={sticky}"
                        );
                    }
                }
            }
        }
    }
}
