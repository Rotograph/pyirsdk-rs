use std::collections::BTreeMap;

use yaml_rust2::parser::{Event, Parser};
use yaml_rust2::scanner::TScalarStyle;

use crate::error::{Error, Result};

const UTF8_SIGN: &[u8] = b"---\nWeekendInfo:\n Encoding: UTF8";
const MAX_YAML_DEPTH: usize = 64;
const MAX_YAML_NODES: usize = 100_000;

/// Exact Windows-1252 mapping for byte range `0x80..=0x9F`.
/// Undefined CP1252 positions (`0x81`, `0x8D`, `0x8F`, `0x90`, `0x9D`) map to U+FFFD
/// (matching Python's `cp1252` with `errors='replace'`), though `YAML_TRANSLATER` maps
/// them to ASCII space before decoding in `sanitize_yaml_bytes`.
const CP1252_80_9F: [char; 32] = [
    '\u{20AC}', '\u{FFFD}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{FFFD}', '\u{017D}', '\u{FFFD}',
    '\u{FFFD}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}', '\u{0153}', '\u{FFFD}', '\u{017E}', '\u{0178}',
];

/// Parsed YAML session-info value matching PyYAML's `CustomYamlSafeLoader`
/// (YAML 1.1 implicit scalar resolution with timestamps left as strings, and last-key-wins on
/// duplicate mapping keys).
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

enum ContainerFrame {
    Seq(Vec<YamlValue>),
    Map {
        entries: BTreeMap<String, YamlValue>,
        pending_key: Option<String>,
    },
}

/// Iteratively parses the first YAML document with strict depth/node bounds, alias rejection,
/// last-key-wins duplicate handling, and PyYAML `CustomYamlSafeLoader` scalar resolution.
fn parse_yaml_str(src: &str) -> Result<YamlValue> {
    let mut parser = Parser::new_from_str(src);
    let mut stack: Vec<ContainerFrame> = Vec::new();
    let mut root: Option<YamlValue> = None;
    let mut in_doc = false;
    let mut nodes: usize = 0;

    let bump_nodes = |nodes: &mut usize| -> Result<()> {
        *nodes = nodes.saturating_add(1);
        if *nodes > MAX_YAML_NODES {
            return Err(Error::YamlParse(format!(
                "YAML node count exceeds limit ({MAX_YAML_NODES})"
            )));
        }
        Ok(())
    };

    let push_value = |val: YamlValue,
                      stack: &mut Vec<ContainerFrame>,
                      root: &mut Option<YamlValue>|
     -> Result<()> {
        match stack.last_mut() {
            Some(ContainerFrame::Seq(items)) => items.push(val),
            Some(ContainerFrame::Map {
                entries,
                pending_key,
            }) => {
                if let Some(key) = pending_key.take() {
                    entries.insert(key, val);
                } else {
                    *pending_key = Some(yaml_value_to_key_string(&val)?);
                }
            }
            None => *root = Some(val),
        }
        Ok(())
    };

    loop {
        let (ev, _) = parser
            .next_token()
            .map_err(|err| Error::YamlParse(err.to_string()))?;

        match ev {
            Event::StreamStart | Event::Nothing => {}
            Event::StreamEnd => break,
            Event::DocumentStart => {
                if root.is_some() {
                    break;
                }
                in_doc = true;
            }
            Event::DocumentEnd => {
                if in_doc {
                    break;
                }
            }
            Event::Alias(_) => {
                return Err(Error::YamlParse(
                    "YAML aliases are not permitted in session info".to_string(),
                ));
            }
            Event::SequenceStart(_, _) => {
                bump_nodes(&mut nodes)?;
                if stack.len() >= MAX_YAML_DEPTH {
                    return Err(Error::YamlParse(format!(
                        "YAML nesting depth exceeds limit ({MAX_YAML_DEPTH})"
                    )));
                }
                stack.push(ContainerFrame::Seq(Vec::new()));
            }
            Event::SequenceEnd => {
                let Some(ContainerFrame::Seq(items)) = stack.pop() else {
                    return Err(Error::YamlParse("unexpected SequenceEnd".to_string()));
                };
                push_value(YamlValue::Seq(items), &mut stack, &mut root)?;
            }
            Event::MappingStart(_, _) => {
                bump_nodes(&mut nodes)?;
                if stack.len() >= MAX_YAML_DEPTH {
                    return Err(Error::YamlParse(format!(
                        "YAML nesting depth exceeds limit ({MAX_YAML_DEPTH})"
                    )));
                }
                stack.push(ContainerFrame::Map {
                    entries: BTreeMap::new(),
                    pending_key: None,
                });
            }
            Event::MappingEnd => {
                let Some(ContainerFrame::Map {
                    mut entries,
                    pending_key,
                }) = stack.pop()
                else {
                    return Err(Error::YamlParse("unexpected MappingEnd".to_string()));
                };
                if let Some(dangling) = pending_key {
                    entries.insert(dangling, YamlValue::Null);
                }
                push_value(YamlValue::Map(entries), &mut stack, &mut root)?;
            }
            Event::Scalar(text, style, _anchor, tag) => {
                bump_nodes(&mut nodes)?;
                let val = resolve_scalar(text, style, tag.as_ref().map(|t| t.suffix.as_str()));
                push_value(val, &mut stack, &mut root)?;
            }
        }
    }

    Ok(root.unwrap_or(YamlValue::Null))
}

fn yaml_value_to_key_string(val: &YamlValue) -> Result<String> {
    match val {
        YamlValue::Null => Ok("None".to_string()),
        YamlValue::Bool(b) => Ok(if *b {
            "True".to_string()
        } else {
            "False".to_string()
        }),
        YamlValue::Int(i) => Ok(i.to_string()),
        YamlValue::Float(f) => Ok(f.to_string()),
        YamlValue::String(s) => Ok(s.clone()),
        YamlValue::Seq(_) | YamlValue::Map(_) => Err(Error::YamlParse(
            "unhashable YAML mapping key (sequence or mapping)".to_string(),
        )),
    }
}

/// Resolves a YAML scalar using PyYAML `CustomYamlSafeLoader` rules
/// (YAML 1.1 implicit null/bool/int/float with timestamp resolver removed).
fn resolve_scalar(text: String, style: TScalarStyle, tag_suffix: Option<&str>) -> YamlValue {
    if let Some(suffix) = tag_suffix {
        match suffix {
            "str" => return YamlValue::String(text),
            "null" => return YamlValue::Null,
            "bool" => {
                if let Some(b) = parse_yaml11_bool(&text) {
                    return YamlValue::Bool(b);
                }
            }
            "int" => {
                if let Some(i) = parse_yaml11_int(&text) {
                    return YamlValue::Int(i);
                }
            }
            "float" => {
                if let Some(f) = parse_yaml11_float(&text) {
                    return YamlValue::Float(f);
                }
            }
            _ => {}
        }
    }

    if style != TScalarStyle::Plain {
        return YamlValue::String(text);
    }

    if matches!(text.as_str(), "" | "~" | "null" | "Null" | "NULL") {
        return YamlValue::Null;
    }
    if let Some(b) = parse_yaml11_bool(&text) {
        return YamlValue::Bool(b);
    }
    if let Some(i) = parse_yaml11_int(&text) {
        return YamlValue::Int(i);
    }
    if let Some(f) = parse_yaml11_float(&text) {
        return YamlValue::Float(f);
    }
    YamlValue::String(text)
}

fn parse_yaml11_bool(s: &str) -> Option<bool> {
    match s {
        "yes" | "Yes" | "YES" | "true" | "True" | "TRUE" | "on" | "On" | "ON" => Some(true),
        "no" | "No" | "NO" | "false" | "False" | "FALSE" | "off" | "Off" | "OFF" => Some(false),
        _ => None,
    }
}

/// Matches PyYAML `tag:yaml.org,2002:int` grammar:
/// - `[-+]?0b[0-1_]+`
/// - `[-+]?0[0-7_]+`
/// - `[-+]?(?:0|[1-9][0-9_]*)`
/// - `[-+]?0x[0-9a-fA-F_]+`
/// - `[-+]?[1-9][0-9_]*(?::[0-5]?[0-9])+`
fn parse_yaml11_int(s: &str) -> Option<i64> {
    if s.is_empty() {
        return None;
    }
    let (neg, rest) = match s.as_bytes().first() {
        Some(b'-') => (true, s.get(1..)?),
        Some(b'+') => (false, s.get(1..)?),
        _ => (false, s),
    };
    if rest.is_empty() {
        return None;
    }

    // Sexagesimal (base-60) integer, e.g. `1:30` -> 90
    if rest.contains(':') {
        let mut parts = rest.split(':');
        let head = parts.next()?;
        if !is_yaml_nonzero_dec(head) {
            return None;
        }
        let mut acc: i128 = parse_digits_radix(head, 10)?;
        let mut part_count = 0usize;
        for part in parts {
            part_count += 1;
            if !is_yaml_sexagesimal_part(part) {
                return None;
            }
            let v: i128 = part.parse().ok()?;
            acc = acc.checked_mul(60)?.checked_add(v)?;
        }
        if part_count == 0 {
            return None;
        }
        let signed = if neg { acc.checked_neg()? } else { acc };
        return i64::try_from(signed).ok();
    }

    if let Some(bin) = rest.strip_prefix("0b") {
        if bin.is_empty() || !bin.bytes().all(|b| matches!(b, b'0' | b'1' | b'_')) {
            return None;
        }
        let mag = parse_digits_radix(bin, 2)?;
        return signed_i128_to_i64(mag, neg);
    }

    if let Some(hex) = rest.strip_prefix("0x") {
        if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit() || b == b'_') {
            return None;
        }
        let mag = parse_digits_radix(hex, 16)?;
        return signed_i128_to_i64(mag, neg);
    }

    if rest == "0" {
        return Some(0);
    }

    if let Some(oct) = rest.strip_prefix('0') {
        if oct.is_empty() || !oct.bytes().all(|b| matches!(b, b'0'..=b'7' | b'_')) {
            return None;
        }
        let mag = parse_digits_radix(oct, 8)?;
        return signed_i128_to_i64(mag, neg);
    }

    if is_yaml_nonzero_dec(rest) {
        let mag = parse_digits_radix(rest, 10)?;
        return signed_i128_to_i64(mag, neg);
    }

    None
}

/// Matches PyYAML `tag:yaml.org,2002:float` grammar:
/// - `[-+]?(?:[0-9][0-9_]*)\.[0-9_]*(?:[eE][-+][0-9]+)?`
/// - `\.[0-9][0-9_]*(?:[eE][-+][0-9]+)?` (note: NO leading sign!)
/// - `[-+]?[0-9][0-9_]*(?::[0-5]?[0-9])+\.[0-9_]*`
/// - `[-+]?\.(?:inf|Inf|INF)`
/// - `\.(?:nan|NaN|NAN)`
fn parse_yaml11_float(s: &str) -> Option<f64> {
    match s {
        ".inf" | ".Inf" | ".INF" | "+.inf" | "+.Inf" | "+.INF" => return Some(f64::INFINITY),
        "-.inf" | "-.Inf" | "-.INF" => return Some(f64::NEG_INFINITY),
        ".nan" | ".NaN" | ".NAN" => return Some(f64::NAN),
        _ => {}
    }

    // Branch 2: leading `.` with NO sign (`\.[0-9][0-9_]*(?:[eE][-+][0-9]+)?`)
    if let Some(after_dot) = s.strip_prefix('.') {
        let (frac, exp_opt) = split_yaml_exp(after_dot)?;
        let first = frac.as_bytes().first().copied()?;
        if !first.is_ascii_digit() || !frac.bytes().all(|b| b.is_ascii_digit() || b == b'_') {
            return None;
        }
        let cleaned = build_clean_float_str(false, "0", frac, exp_opt);
        return cleaned.parse::<f64>().ok();
    }

    let (neg, rest) = match s.as_bytes().first() {
        Some(b'-') => (true, s.get(1..)?),
        Some(b'+') => (false, s.get(1..)?),
        _ => (false, s),
    };

    let (int_part, after_dot) = rest.split_once('.')?;

    // Branch 3: sexagesimal float `[-+]?[0-9][0-9_]*(?::[0-5]?[0-9])+\.[0-9_]*`
    if int_part.contains(':') {
        if !after_dot.bytes().all(|b| b.is_ascii_digit() || b == b'_') {
            return None;
        }
        let mut parts = int_part.split(':');
        let head = parts.next()?;
        if !is_yaml_dec_digits_start(head) {
            return None;
        }
        let mut acc: f64 = strip_underscores(head).parse::<f64>().ok()?;
        let mut count = 0usize;
        for part in parts {
            count += 1;
            if !is_yaml_sexagesimal_part(part) {
                return None;
            }
            let v: f64 = part.parse().ok()?;
            acc = acc * 60.0 + v;
        }
        if count == 0 {
            return None;
        }
        let frac_str = format!("0.{}", strip_underscores(after_dot));
        let frac: f64 = frac_str.parse().ok()?;
        let total = acc + frac;
        return Some(if neg { -total } else { total });
    }

    // Branch 1: `[-+]?(?:[0-9][0-9_]*)\.[0-9_]*(?:[eE][-+][0-9]+)?`
    if !is_yaml_dec_digits_start(int_part) {
        return None;
    }
    let (frac, exp_opt) = split_yaml_exp(after_dot)?;
    if !frac.bytes().all(|b| b.is_ascii_digit() || b == b'_') {
        return None;
    }
    let cleaned = build_clean_float_str(neg, int_part, frac, exp_opt);
    cleaned.parse::<f64>().ok()
}

fn split_yaml_exp(after_dot: &str) -> Option<(&str, Option<&str>)> {
    if let Some(pos) = after_dot.find(['e', 'E']) {
        let frac = after_dot.get(..pos)?;
        let exp = after_dot.get(pos + 1..)?;
        // PyYAML requires explicit `+` or `-` after `e`/`E` (`[eE][-+][0-9]+`)
        let first = exp.as_bytes().first().copied()?;
        if !matches!(first, b'+' | b'-') {
            return None;
        }
        let digits = exp.get(1..)?;
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Some((frac, Some(exp)))
    } else {
        Some((after_dot, None))
    }
}

fn build_clean_float_str(neg: bool, int_part: &str, frac: &str, exp_opt: Option<&str>) -> String {
    let mut out = String::with_capacity(int_part.len() + frac.len() + 8);
    if neg {
        out.push('-');
    }
    for b in int_part.bytes() {
        if b != b'_' {
            out.push(char::from(b));
        }
    }
    out.push('.');
    let mut had_frac = false;
    for b in frac.bytes() {
        if b != b'_' {
            out.push(char::from(b));
            had_frac = true;
        }
    }
    if !had_frac {
        out.push('0');
    }
    if let Some(exp) = exp_opt {
        out.push('e');
        out.push_str(exp);
    }
    out
}

fn is_yaml_nonzero_dec(s: &str) -> bool {
    let Some(first) = s.as_bytes().first().copied() else {
        return false;
    };
    matches!(first, b'1'..=b'9') && s.bytes().all(|b| b.is_ascii_digit() || b == b'_')
}

fn is_yaml_dec_digits_start(s: &str) -> bool {
    let Some(first) = s.as_bytes().first().copied() else {
        return false;
    };
    first.is_ascii_digit() && s.bytes().all(|b| b.is_ascii_digit() || b == b'_')
}

fn is_yaml_sexagesimal_part(s: &str) -> bool {
    match s.as_bytes() {
        [d] => d.is_ascii_digit(),
        [t, o] => matches!(t, b'0'..=b'5') && o.is_ascii_digit(),
        _ => false,
    }
}

fn strip_underscores(s: &str) -> String {
    s.bytes().filter(|&b| b != b'_').map(char::from).collect()
}

fn parse_digits_radix(s: &str, radix: u32) -> Option<i128> {
    let cleaned = strip_underscores(s);
    if cleaned.is_empty() {
        return None;
    }
    i128::from_str_radix(&cleaned, radix).ok()
}

fn signed_i128_to_i64(mag: i128, neg: bool) -> Option<i64> {
    let signed = if neg { mag.checked_neg()? } else { mag };
    i64::try_from(signed).ok()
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
