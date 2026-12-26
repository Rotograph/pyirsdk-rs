use std::collections::BTreeMap;

use yaml_rust2::{Yaml, YamlLoader};

use crate::error::{Error, Result};

const UTF8_SIGN: &[u8] = b"---\nWeekendInfo:\n Encoding: UTF8";

/// Exact Windows-1252 mapping for byte range `0x80..=0x9F`.
/// Undefined CP1252 positions (`0x81`, `0x8D`, `0x8F`, `0x90`, `0x9D`) map to U+FFFD
/// (matching Python's `cp1252` with `errors='replace'`), though `YAML_TRANSLATER` maps
/// them to ASCII space before decoding in `decode_session_info_for_yaml`.
const CP1252_80_9F: [char; 32] = [
    '\u{20AC}', '\u{FFFD}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{FFFD}', '\u{017D}', '\u{FFFD}',
    '\u{FFFD}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}', '\u{0153}', '\u{FFFD}', '\u{017E}', '\u{0178}',
];

/// Parsed YAML session-info value matching `CustomYamlSafeLoader` (timestamps remain strings).
#[derive(Clone, Debug, PartialEq)]
pub enum YamlValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
    Seq(Vec<YamlValue>),
    Map(BTreeMap<String, YamlValue>),
}

impl YamlValue {
    pub fn get(&self, key: &str) -> Option<&Self> {
        match self {
            Self::Map(map) => map.get(key),
            _ => None,
        }
    }

    pub fn get_index(&self, index: usize) -> Option<&Self> {
        match self {
            Self::Seq(seq) => seq.get(index),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }

    pub const fn as_i64(&self) -> Option<i64> {
        match *self {
            Self::Int(v) => Some(v),
            _ => None,
        }
    }

    pub const fn as_f64(&self) -> Option<f64> {
        match *self {
            Self::Float(v) => Some(v),
            Self::Int(v) => Some(v as f64),
            _ => None,
        }
    }

    pub const fn as_bool(&self) -> Option<bool> {
        match *self {
            Self::Bool(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_seq(&self) -> Option<&[YamlValue]> {
        match self {
            Self::Seq(seq) => Some(seq),
            _ => None,
        }
    }

    pub fn as_map(&self) -> Option<&BTreeMap<String, YamlValue>> {
        match self {
            Self::Map(map) => Some(map),
            _ => None,
        }
    }

    pub fn is_truthy(&self) -> bool {
        match self {
            Self::Null => false,
            Self::Bool(b) => *b,
            Self::Int(i) => *i != 0,
            Self::Float(f) => *f != 0.0,
            Self::String(s) => !s.is_empty(),
            Self::Seq(s) => !s.is_empty(),
            Self::Map(m) => !m.is_empty(),
        }
    }
}

/// Detects whether session info bytes declare `Encoding: UTF8`, matching `IRSDK.is_session_info_utf8`.
pub fn is_session_info_utf8(session_info: &[u8]) -> bool {
    session_info.starts_with(UTF8_SIGN)
}

/// Decodes raw session info bytes for text output (e.g. `parse_to`), stripping trailing NULs.
pub fn decode_session_info_raw(raw: &[u8], is_utf8: bool) -> String {
    let trimmed = trim_trailing_nuls(raw);
    if is_utf8 {
        String::from_utf8_lossy(trimmed).into_owned()
    } else {
        decode_cp1252(trimmed, false)
    }
}

/// Extracts a top-level YAML section matching `IRSDK._get_session_info_binary(key)`.
///
/// Looks for `\n{key}:\n` followed by `\n\n` and returns the bytes starting at `{key}:\n` up to `\n\n`.
pub fn extract_section_bytes<'a>(session_info: &'a [u8], key: &str) -> Option<&'a [u8]> {
    let mut start_needle = Vec::with_capacity(key.len() + 3);
    start_needle.push(b'\n');
    start_needle.extend_from_slice(key.as_bytes());
    start_needle.extend_from_slice(b":\n");

    let start_pos = find_subslice(session_info, &start_needle)?;
    let section_start = start_pos + 1;
    let rest = session_info.get(section_start..)?;
    let end_rel = find_subslice(rest, b"\n\n")?;
    rest.get(..end_rel)
}

/// Decodes and sanitizes raw section bytes matching `IRSDK._parse_yaml` preprocessing.
pub fn sanitize_yaml_bytes(raw: &[u8], is_utf8: bool) -> String {
    let trimmed = trim_trailing_nuls(raw);
    let decoded = if is_utf8 {
        String::from_utf8_lossy(trimmed).into_owned()
    } else {
        decode_cp1252(trimmed, true)
    };
    decoded.chars().filter(|&c| is_yaml_printable(c)).collect()
}

/// Applies the `pyirsdk` quote/comma escaping fixups to sanitized YAML text for `key`.
pub fn preprocess_section_yaml(yaml_src: &str, key: &str, is_utf8: bool) -> String {
    let mut out = String::with_capacity(yaml_src.len() + 32);
    let mut first = true;

    for raw_line in yaml_src.split('\n') {
        if !first {
            out.push('\n');
        }
        first = false;

        let mut line = raw_line.to_string();

        if is_utf8 {
            line = rewrite_utf8_double_quoted_line(&line);
        }

        const DRIVER_INFO_KEY: &str = "DriverInfo"; // recorded-literal: iRacing SDK YAML section name from upstream irsdk.py
        if key == DRIVER_INFO_KEY {
            let prefixes: &[&str] = if is_utf8 {
                &["DriverSetupName: "]
            } else {
                &[
                    "DriverSetupName: ",
                    "UserName: ",
                    "TeamName: ",
                    "AbbrevName: ",
                    "Initials: ",
                ]
            };
            line = rewrite_driver_info_line(&line, prefixes);
        }

        line = rewrite_leading_comma_line(&line);
        out.push_str(&line);
    }

    out
}

/// Parses a single top-level YAML section by `key` from raw `session_info` bytes,
/// returning `Ok(None)` when the section is absent (matching `IRSDK._parse_yaml`).
pub fn parse_yaml_section(session_info: &[u8], key: &str) -> Result<Option<YamlValue>> {
    let Some(section_bytes) = extract_section_bytes(session_info, key) else {
        return Ok(None);
    };
    if section_bytes.is_empty() {
        return Ok(None);
    }

    let is_utf8 = is_session_info_utf8(session_info);
    let sanitized = sanitize_yaml_bytes(section_bytes, is_utf8);
    let preprocessed = preprocess_section_yaml(&sanitized, key, is_utf8);

    let doc = parse_yaml_str(&preprocessed)?;
    match doc {
        YamlValue::Map(mut map) => Ok(map.remove(key)),
        YamlValue::Null => Ok(None),
        other => Ok(Some(other)),
    }
}

/// Parses an entire raw session-info YAML document (used by `Ibt::session_info_all`).
pub fn parse_yaml_document(session_info: &[u8]) -> Result<YamlValue> {
    let is_utf8 = is_session_info_utf8(session_info);
    let sanitized = sanitize_yaml_bytes(session_info, is_utf8);
    let preprocessed = preprocess_document_yaml(&sanitized, is_utf8);
    parse_yaml_str(&preprocessed)
}

fn preprocess_document_yaml(yaml_src: &str, is_utf8: bool) -> String {
    let mut out = String::with_capacity(yaml_src.len() + 64);
    let mut in_driver_info = false;
    let mut first = true;

    for raw_line in yaml_src.split('\n') {
        if !first {
            out.push('\n');
        }
        first = false;

        if !raw_line.starts_with(' ') && !raw_line.starts_with('\t') && raw_line.ends_with(':') {
            in_driver_info = raw_line == "DriverInfo:";
        }

        let mut line = raw_line.to_string();
        if is_utf8 {
            line = rewrite_utf8_double_quoted_line(&line);
        }
        if in_driver_info {
            let prefixes: &[&str] = if is_utf8 {
                &["DriverSetupName: "]
            } else {
                &[
                    "DriverSetupName: ",
                    "UserName: ",
                    "TeamName: ",
                    "AbbrevName: ",
                    "Initials: ",
                ]
            };
            line = rewrite_driver_info_line(&line, prefixes);
        }
        line = rewrite_leading_comma_line(&line);
        out.push_str(&line);
    }

    out
}

fn parse_yaml_str(src: &str) -> Result<YamlValue> {
    let docs = YamlLoader::load_from_str(src).map_err(|err| Error::YamlParse(err.to_string()))?;
    let Some(first_doc) = docs.into_iter().next() else {
        return Ok(YamlValue::Null);
    };
    convert_yaml(first_doc)
}

fn convert_yaml(node: Yaml) -> Result<YamlValue> {
    match node {
        Yaml::Null | Yaml::BadValue => Ok(YamlValue::Null),
        Yaml::Boolean(b) => Ok(YamlValue::Bool(b)),
        Yaml::Integer(i) => Ok(YamlValue::Int(i)),
        Yaml::Real(s) => match parse_yaml_float(&s) {
            Some(f) => Ok(YamlValue::Float(f)),
            None => Ok(YamlValue::String(s)),
        },
        Yaml::String(s) => Ok(YamlValue::String(s)),
        Yaml::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(convert_yaml(item)?);
            }
            Ok(YamlValue::Seq(out))
        }
        Yaml::Hash(entries) => {
            let mut map = BTreeMap::new();
            for (k, v) in entries {
                let key = yaml_key_to_string(k);
                map.insert(key, convert_yaml(v)?);
            }
            Ok(YamlValue::Map(map))
        }
        Yaml::Alias(_) => Ok(YamlValue::Null),
    }
}

fn parse_yaml_float(s: &str) -> Option<f64> {
    match s {
        ".inf" | ".Inf" | ".INF" | "+.inf" | "+.Inf" | "+.INF" => Some(f64::INFINITY),
        "-.inf" | "-.Inf" | "-.INF" => Some(f64::NEG_INFINITY),
        ".nan" | ".NaN" | ".NAN" => Some(f64::NAN),
        other => other.parse::<f64>().ok(),
    }
}

fn yaml_key_to_string(key: Yaml) -> String {
    match key {
        Yaml::String(s) => s,
        Yaml::Integer(i) => i.to_string(),
        Yaml::Real(s) => s,
        Yaml::Boolean(b) => b.to_string(),
        Yaml::Null | Yaml::BadValue | Yaml::Alias(_) => String::new(),
        Yaml::Array(_) | Yaml::Hash(_) => format!("{key:?}"),
    }
}

fn trim_trailing_nuls(raw: &[u8]) -> &[u8] {
    let end = raw.iter().rposition(|&b| b != 0).map_or(0, |idx| idx + 1);
    raw.get(..end).unwrap_or(&[])
}

fn decode_cp1252(bytes: &[u8], translate_undefined: bool) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        let b = if translate_undefined && matches!(b, 0x81 | 0x8D | 0x8F | 0x90 | 0x9D) {
            b' '
        } else {
            b
        };
        let ch = if (0x80..=0x9F).contains(&b) {
            CP1252_80_9F
                .get(usize::from(b - 0x80))
                .copied()
                .unwrap_or('\u{FFFD}')
        } else {
            char::from(b)
        };
        out.push(ch);
    }
    out
}

/// Exact character predicate matching PyYAML's `Reader.NON_PRINTABLE` complement.
fn is_yaml_printable(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n'
            | '\r'
            | '\u{0020}'..='\u{007E}'
            | '\u{0085}'
            | '\u{00A0}'..='\u{D7FF}'
            | '\u{E000}'..='\u{FFFD}'
            | '\u{10000}'..='\u{10FFFF}'
    )
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn escape_double_quoted_value(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len() + 2);
    escaped.push('"');
    for ch in value.chars() {
        if ch == '"' || ch == '\\' {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped.push('"');
    escaped
}

/// Mirrors `re.sub(r'(?P<key>^\s*\w+: )"(?P<value>.*)"$', escape, yaml_src, flags=re.M)`.
fn rewrite_utf8_double_quoted_line(line: &str) -> String {
    let trimmed_start = line.trim_start();
    let indent_len = line.len() - trimmed_start.len();

    let Some(colon_rel) = trimmed_start.find(": ") else {
        return line.to_string();
    };
    let key_part = trimmed_start.get(..colon_rel).unwrap_or("");
    if key_part.is_empty() || !key_part.chars().all(is_word_char) {
        return line.to_string();
    }

    let val_start = indent_len + colon_rel + 2;
    let rest = line.get(val_start..).unwrap_or("");
    if rest.len() >= 2 && rest.starts_with('"') && rest.ends_with('"') {
        let inner = rest.get(1..rest.len() - 1).unwrap_or("");
        let prefix = line.get(..val_start).unwrap_or("");
        let mut out = String::with_capacity(line.len() + 4);
        out.push_str(prefix);
        out.push_str(&escape_double_quoted_value(inner));
        out
    } else {
        line.to_string()
    }
}

/// Mirrors `DriverInfo` field quoting in `IRSDK._parse_yaml`.
fn rewrite_driver_info_line(line: &str, prefixes: &[&str]) -> String {
    let mut best: Option<(usize, usize)> = None;
    for &pat in prefixes {
        if let Some(pos) = line.find(pat) {
            let val_start = pos + pat.len();
            if val_start < line.len() && best.is_none_or(|(best_pos, _)| pos < best_pos) {
                best = Some((pos, val_start));
            }
        }
    }

    let Some((_, val_start)) = best else {
        return line.to_string();
    };
    let prefix = line.get(..val_start).unwrap_or("");
    let value = line.get(val_start..).unwrap_or("");
    let mut out = String::with_capacity(line.len() + 4);
    out.push_str(prefix);
    out.push_str(&escape_double_quoted_value(value));
    out
}

/// Mirrors `re.sub(r'(?P<key>\w+: )(?P<value>,.*)', escape, yaml_src)`.
fn rewrite_leading_comma_line(line: &str) -> String {
    let mut search_from = 0;
    while let Some(rel) = line.get(search_from..).and_then(|s| s.find(": ,")) {
        let colon_pos = search_from + rel;
        let before = line.get(..colon_pos).unwrap_or("");
        if let Some(prev_ch) = before.chars().next_back()
            && is_word_char(prev_ch)
        {
            let val_start = colon_pos + 2;
            let prefix = line.get(..val_start).unwrap_or("");
            let value = line.get(val_start..).unwrap_or("");
            let mut out = String::with_capacity(line.len() + 4);
            out.push_str(prefix);
            out.push_str(&escape_double_quoted_value(value));
            return out;
        }
        search_from = colon_pos + 3;
    }
    line.to_string()
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}
