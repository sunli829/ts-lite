//! Project configuration file (`tslite.json`, design doc M4.5).
//!
//! Parsed with a small zero-dependency JSON reader (which allows comments
//! and trailing commas) so `tsl-cli` stays
//! lightweight even when built without optional standard-library features.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ProjectConfig {
    pub entry: Option<String>,
    pub no_jit: Option<bool>,
    pub no_std: Option<bool>,
    pub exts: Vec<String>,
    pub ext_dirs: Vec<String>,
    pub decls: Vec<String>,
    pub gc_stw: Option<bool>,
    pub gc_verify: Option<bool>,
}

/// Discovers `tslite.json` from `explicit` or the current working directory.
pub fn load_config(explicit: Option<&str>) -> Result<Option<(PathBuf, ProjectConfig)>, String> {
    let path = PathBuf::from(explicit.unwrap_or("tslite.json"));
    if !path.exists() {
        return match explicit {
            Some(p) => Err(format!("config file `{p}` not found")),
            None => Ok(None),
        };
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
    let cfg = parse_config(&text).map_err(|e| format!("invalid `{}`: {e}", path.display()))?;
    Ok(Some((path, cfg)))
}

/// Resolves relative paths from `tslite.json` against the config file's parent
/// directory.
pub fn resolve_rel(base_file: &Path, rel: &str) -> String {
    let p = Path::new(rel);
    if p.is_absolute() {
        return rel.to_string();
    }
    match base_file.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.join(p).to_string_lossy().into_owned(),
        _ => rel.to_string(),
    }
}

/// Parses a JSON document.
pub(crate) fn parse_json(src: &str) -> Result<JsonVal, String> {
    JsonParser::new(src).parse_root()
}

pub fn parse_config(src: &str) -> Result<ProjectConfig, String> {
    let val = JsonParser::new(src).parse_root()?;
    let JsonVal::Obj(map) = val else {
        return Err("top-level JSON value must be an object".into());
    };
    let mut cfg = ProjectConfig::default();
    for (k, v) in map {
        match k.as_str() {
            "entry" => cfg.entry = Some(expect_str(v, "entry")?),
            "noJit" => cfg.no_jit = Some(expect_bool(v, "noJit")?),
            "noStd" => cfg.no_std = Some(expect_bool(v, "noStd")?),
            "exts" => cfg.exts = expect_str_array(v, "exts")?,
            "extDirs" => cfg.ext_dirs = expect_str_array(v, "extDirs")?,
            "decls" => cfg.decls = expect_str_array(v, "decls")?,
            "gc" => {
                let JsonVal::Obj(g) = v else {
                    return Err("`gc` must be an object".into());
                };
                for (gk, gv) in g {
                    match gk.as_str() {
                        "stw" => cfg.gc_stw = Some(expect_bool(gv, "gc.stw")?),
                        "verify" => cfg.gc_verify = Some(expect_bool(gv, "gc.verify")?),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    Ok(cfg)
}

fn expect_str(v: JsonVal, key: &str) -> Result<String, String> {
    match v {
        JsonVal::Str(s) => Ok(s),
        _ => Err(format!("`{key}` must be a string")),
    }
}

fn expect_bool(v: JsonVal, key: &str) -> Result<bool, String> {
    match v {
        JsonVal::Bool(b) => Ok(b),
        _ => Err(format!("`{key}` must be a boolean")),
    }
}

fn expect_str_array(v: JsonVal, key: &str) -> Result<Vec<String>, String> {
    let JsonVal::Arr(items) = v else {
        return Err(format!("`{key}` must be an array of strings"));
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        out.push(expect_str(item, key)?);
    }
    Ok(out)
}

pub(crate) enum JsonVal {
    Null,
    Bool(bool),
    Num,
    Str(String),
    Arr(Vec<JsonVal>),
    Obj(BTreeMap<String, JsonVal>),
}

struct JsonParser<'a> {
    src: &'a str,
    /// The bytes of `src`.
    b: &'a [u8],
    i: usize,
}

impl<'a> JsonParser<'a> {
    fn new(s: &'a str) -> Self {
        Self {
            src: s,
            b: s.as_bytes(),
            i: 0,
        }
    }

    /// Skips blanks and comments (JSONC).
    fn skip_ws(&mut self) {
        loop {
            let rest = &self.src[self.i..];
            let blank = rest.len() - rest.trim_start_matches([' ', '\t', '\r', '\n']).len();
            self.i += match () {
                _ if blank > 0 => blank,
                _ if rest.starts_with("//") => rest.find('\n').unwrap_or(rest.len()),
                _ if rest.starts_with("/*") => match rest.find("*/") {
                    Some(end) => end + 2,
                    None => rest.len(),
                },
                _ => return,
            };
        }
    }

    fn parse_root(&mut self) -> Result<JsonVal, String> {
        let v = self.parse_value()?;
        self.skip_ws();
        if self.i != self.b.len() {
            return Err(format!("unexpected trailing content at byte {}", self.i));
        }
        Ok(v)
    }

    fn parse_value(&mut self) -> Result<JsonVal, String> {
        self.skip_ws();
        let Some(&c) = self.b.get(self.i) else {
            return Err("unexpected end of JSON".into());
        };
        match c {
            b'{' => self.parse_obj(),
            b'[' => self.parse_arr(),
            b'"' => Ok(JsonVal::Str(self.parse_str()?)),
            b't' => self.eat(b"true").map(|()| JsonVal::Bool(true)),
            b'f' => self.eat(b"false").map(|()| JsonVal::Bool(false)),
            b'n' => self.eat(b"null").map(|()| JsonVal::Null),
            b'-' | b'0'..=b'9' => {
                while self.i < self.b.len()
                    && matches!(
                        self.b[self.i],
                        b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9'
                    )
                {
                    self.i += 1;
                }
                Ok(JsonVal::Num)
            }
            _ => Err(format!("unexpected character at byte {}", self.i)),
        }
    }

    fn eat(&mut self, lit: &[u8]) -> Result<(), String> {
        if self.b[self.i..].starts_with(lit) {
            self.i += lit.len();
            Ok(())
        } else {
            Err(format!(
                "expected `{}` at byte {}",
                String::from_utf8_lossy(lit),
                self.i
            ))
        }
    }

    fn parse_str(&mut self) -> Result<String, String> {
        if self.b.get(self.i) != Some(&b'"') {
            return Err(format!("expected `\"` at byte {}", self.i));
        }
        self.i += 1;
        let mut out = String::new();
        loop {
            let rest = &self.src[self.i..];
            let Some(n) = rest.find(['"', '\\']) else {
                return Err("unterminated string".into());
            };
            out.push_str(&rest[..n]);
            self.i += n + 1;
            if rest.as_bytes()[n] == b'"' {
                return Ok(out);
            }
            out.push(self.parse_escape()?);
        }
    }

    /// The rest of an escape sequence, after its `\\`.
    fn parse_escape(&mut self) -> Result<char, String> {
        let Some(esc) = self.src[self.i..].chars().next() else {
            return Err("unterminated escape".into());
        };
        self.i += esc.len_utf8();
        Ok(match esc {
            '"' | '\\' | '/' => esc,
            'b' => '\u{8}',
            'f' => '\u{c}',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'u' => {
                let first = self.parse_hex4()?;
                // (Two of them for a character outside the BMP.)
                let pair =
                    (0xd800..0xdc00).contains(&first) && self.src[self.i..].starts_with("\\u");
                let mut units = vec![first];
                if pair {
                    self.i += 2;
                    units.push(self.parse_hex4()?);
                }
                match char::decode_utf16(units).next() {
                    Some(Ok(c)) => c,
                    _ => return Err(format!("lone surrogate before byte {}", self.i)),
                }
            }
            _ => return Err(format!("unsupported escape `\\{esc}`")),
        })
    }

    fn parse_hex4(&mut self) -> Result<u16, String> {
        let digits = self.src.get(self.i..self.i + 4);
        let digits = digits.filter(|d| d.bytes().all(|b| b.is_ascii_hexdigit()));
        let unit = digits.and_then(|d| u16::from_str_radix(d, 16).ok());
        self.i += 4;
        unit.ok_or_else(|| format!("expected four hex digits before byte {}", self.i))
    }

    fn parse_arr(&mut self) -> Result<JsonVal, String> {
        self.i += 1; // '['
        let mut items = Vec::new();
        loop {
            self.skip_ws();
            if self.b.get(self.i) == Some(&b']') {
                self.i += 1;
                return Ok(JsonVal::Arr(items));
            }
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.b.get(self.i) {
                Some(&b',') => self.i += 1,
                Some(&b']') => {
                    self.i += 1;
                    return Ok(JsonVal::Arr(items));
                }
                _ => return Err(format!("expected `,` or `]` at byte {}", self.i)),
            }
        }
    }

    fn parse_obj(&mut self) -> Result<JsonVal, String> {
        self.i += 1; // '{'
        let mut map = BTreeMap::new();
        loop {
            self.skip_ws();
            if self.b.get(self.i) == Some(&b'}') {
                self.i += 1;
                return Ok(JsonVal::Obj(map));
            }
            let key = self.parse_str()?;
            self.skip_ws();
            if self.b.get(self.i) != Some(&b':') {
                return Err(format!("expected `:` at byte {}", self.i));
            }
            self.i += 1;
            let val = self.parse_value()?;
            map.insert(key, val);
            self.skip_ws();
            match self.b.get(self.i) {
                Some(&b',') => self.i += 1,
                Some(&b'}') => {
                    self.i += 1;
                    return Ok(JsonVal::Obj(map));
                }
                _ => return Err(format!("expected `,` or `}}` at byte {}", self.i)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tslite_json_with_comments() {
        let cfg = parse_config(
            r#"{
              // project settings
              "entry": "src/main.ts",
              "noJit": false,
              "exts": ["ext/foo.dll"],
              "extDirs": ["ext"],
              "gc": { "stw": true, "verify": true }
            }"#,
        )
        .unwrap();
        assert_eq!(cfg.entry.as_deref(), Some("src/main.ts"));
        assert_eq!(cfg.no_jit, Some(false));
        assert_eq!(cfg.exts, ["ext/foo.dll"]);
        assert_eq!(cfg.ext_dirs, ["ext"]);
        assert_eq!(cfg.gc_stw, Some(true));
        assert_eq!(cfg.gc_verify, Some(true));
    }

    fn parse_text(src: &str) -> Result<String, String> {
        match parse_json(src)? {
            JsonVal::Str(s) => Ok(s),
            _ => Err("not a string".into()),
        }
    }

    #[test]
    fn strings_keep_their_characters() {
        assert_eq!(parse_text(r#""目录/é.ts""#).unwrap(), "目录/é.ts");
        assert_eq!(
            parse_text(r#""\u76ee\ud83d\ude00\t\"""#).unwrap(),
            "目😀\t\""
        );
        for bad in [r#""\ud83d""#, r#""\u12""#, r#""\u目""#, r#""\目""#, r#""a"#] {
            assert!(parse_text(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn comments_and_trailing_commas() {
        let src = "{ // a comment\n \"a\": \"//x\", /* b */ \"c\": [1, 2,],\n}";
        let JsonVal::Obj(map) = parse_json(src).unwrap() else {
            panic!("not an object");
        };
        assert!(matches!(&map["a"], JsonVal::Str(s) if s == "//x"));
        assert!(matches!(&map["c"], JsonVal::Arr(xs) if xs.len() == 2));
    }
}
