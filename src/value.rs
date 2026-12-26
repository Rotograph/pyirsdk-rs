use crate::error::{Error, Result};
use crate::header::VarHeader;

/// Telemetry variable element type matching `VAR_TYPE_MAP = ['c', '?', 'i', 'I', 'f', 'd']`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum VarType {
    Char = 0,
    Bool = 1,
    Int = 2,
    BitField = 3,
    Float = 4,
    Double = 5,
}

impl VarType {
    pub const fn from_raw(raw: i32) -> Result<Self> {
        match raw {
            0 => Ok(Self::Char),
            1 => Ok(Self::Bool),
            2 => Ok(Self::Int),
            3 => Ok(Self::BitField),
            4 => Ok(Self::Float),
            5 => Ok(Self::Double),
            other => Err(Error::InvalidVarType(other)),
        }
    }

    pub const fn as_raw(self) -> i32 {
        self as i32
    }

    pub const fn byte_size(self) -> usize {
        match self {
            Self::Char | Self::Bool => 1,
            Self::Int | Self::BitField | Self::Float => 4,
            Self::Double => 8,
        }
    }

    pub const fn format_char(self) -> char {
        match self {
            Self::Char => 'c',
            Self::Bool => '?',
            Self::Int => 'i',
            Self::BitField => 'I',
            Self::Float => 'f',
            Self::Double => 'd',
        }
    }
}

impl TryFrom<i32> for VarType {
    type Error = Error;

    fn try_from(value: i32) -> Result<Self> {
        Self::from_raw(value)
    }
}

/// Decoded telemetry variable value (scalar when `count == 1`, array otherwise).
#[derive(Clone, Debug, PartialEq)]
pub enum VarValue {
    Char(u8),
    Bool(bool),
    Int(i32),
    BitField(u32),
    Float(f32),
    Double(f64),
    CharArray(Vec<u8>),
    BoolArray(Vec<bool>),
    IntArray(Vec<i32>),
    BitFieldArray(Vec<u32>),
    FloatArray(Vec<f32>),
    DoubleArray(Vec<f64>),
}

impl VarValue {
    pub const fn as_char(&self) -> Option<u8> {
        match *self {
            Self::Char(v) => Some(v),
            _ => None,
        }
    }

    pub const fn as_bool(&self) -> Option<bool> {
        match *self {
            Self::Bool(v) => Some(v),
            _ => None,
        }
    }

    pub const fn as_i32(&self) -> Option<i32> {
        match *self {
            Self::Int(v) => Some(v),
            _ => None,
        }
    }

    pub const fn as_u32(&self) -> Option<u32> {
        match *self {
            Self::BitField(v) => Some(v),
            _ => None,
        }
    }

    pub const fn as_f32(&self) -> Option<f32> {
        match *self {
            Self::Float(v) => Some(v),
            _ => None,
        }
    }

    pub const fn as_f64(&self) -> Option<f64> {
        match *self {
            Self::Double(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_char_slice(&self) -> Option<&[u8]> {
        match self {
            Self::CharArray(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_bool_slice(&self) -> Option<&[bool]> {
        match self {
            Self::BoolArray(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_i32_slice(&self) -> Option<&[i32]> {
        match self {
            Self::IntArray(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_u32_slice(&self) -> Option<&[u32]> {
        match self {
            Self::BitFieldArray(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_f32_slice(&self) -> Option<&[f32]> {
        match self {
            Self::FloatArray(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_f64_slice(&self) -> Option<&[f64]> {
        match self {
            Self::DoubleArray(v) => Some(v),
            _ => None,
        }
    }
}

/// Decodes a telemetry variable from `data` starting at `base_offset + var_header.offset`.
///
/// Validates all offsets and byte counts against `data.len()` without panicking.
pub fn decode_var(data: &[u8], base_offset: usize, var_header: &VarHeader) -> Result<VarValue> {
    let var_offset_rel =
        usize::try_from(var_header.offset).map_err(|_| Error::InvalidVarHeader {
            name: var_header.name.clone(),
            detail: format!("negative offset {}", var_header.offset),
        })?;
    let count = usize::try_from(var_header.count).map_err(|_| Error::InvalidVarHeader {
        name: var_header.name.clone(),
        detail: format!("negative count {}", var_header.count),
    })?;

    let elem_size = var_header.var_type.byte_size();
    let total_bytes = count
        .checked_mul(elem_size)
        .ok_or_else(|| Error::InvalidVarHeader {
            name: var_header.name.clone(),
            detail: format!("byte size overflow for count {count}"),
        })?;

    let start = base_offset
        .checked_add(var_offset_rel)
        .ok_or(Error::OutOfBounds {
            context: "telemetry variable",
            offset: base_offset,
            len: total_bytes,
            available: data.len(),
        })?;
    let end = start.checked_add(total_bytes).ok_or(Error::OutOfBounds {
        context: "telemetry variable",
        offset: start,
        len: total_bytes,
        available: data.len(),
    })?;

    let slice = data.get(start..end).ok_or(Error::OutOfBounds {
        context: "telemetry variable",
        offset: start,
        len: total_bytes,
        available: data.len(),
    })?;

    decode_slice(slice, var_header.var_type, count)
}

fn decode_slice(slice: &[u8], var_type: VarType, count: usize) -> Result<VarValue> {
    match var_type {
        VarType::Char => {
            if count == 1 {
                let b = *slice.first().ok_or(Error::TruncatedData {
                    context: "char var",
                    needed: 1,
                    available: slice.len(),
                })?;
                Ok(VarValue::Char(b))
            } else {
                Ok(VarValue::CharArray(slice.to_vec()))
            }
        }
        VarType::Bool => {
            if count == 1 {
                let b = *slice.first().ok_or(Error::TruncatedData {
                    context: "bool var",
                    needed: 1,
                    available: slice.len(),
                })?;
                Ok(VarValue::Bool(b != 0))
            } else {
                Ok(VarValue::BoolArray(slice.iter().map(|&b| b != 0).collect()))
            }
        }
        VarType::Int => {
            if count == 1 {
                Ok(VarValue::Int(read_i32_le(slice, 0)?))
            } else {
                let (chunks, _) = slice.as_chunks::<4>();
                let out = chunks.iter().map(|&c| i32::from_le_bytes(c)).collect();
                Ok(VarValue::IntArray(out))
            }
        }
        VarType::BitField => {
            if count == 1 {
                Ok(VarValue::BitField(read_u32_le(slice, 0)?))
            } else {
                let (chunks, _) = slice.as_chunks::<4>();
                let out = chunks.iter().map(|&c| u32::from_le_bytes(c)).collect();
                Ok(VarValue::BitFieldArray(out))
            }
        }
        VarType::Float => {
            if count == 1 {
                Ok(VarValue::Float(read_f32_le(slice, 0)?))
            } else {
                let (chunks, _) = slice.as_chunks::<4>();
                let out = chunks.iter().map(|&c| f32::from_le_bytes(c)).collect();
                Ok(VarValue::FloatArray(out))
            }
        }
        VarType::Double => {
            if count == 1 {
                Ok(VarValue::Double(read_f64_le(slice, 0)?))
            } else {
                let (chunks, _) = slice.as_chunks::<8>();
                let out = chunks.iter().map(|&c| f64::from_le_bytes(c)).collect();
                Ok(VarValue::DoubleArray(out))
            }
        }
    }
}

pub(crate) fn read_u8(data: &[u8], offset: usize) -> Result<u8> {
    data.get(offset).copied().ok_or(Error::TruncatedData {
        context: "u8",
        needed: offset.saturating_add(1),
        available: data.len(),
    })
}

pub(crate) fn read_i32_le(data: &[u8], offset: usize) -> Result<i32> {
    let end = offset.checked_add(4).ok_or(Error::OutOfBounds {
        context: "i32",
        offset,
        len: 4,
        available: data.len(),
    })?;
    let bytes: [u8; 4] = data
        .get(offset..end)
        .and_then(|s| s.try_into().ok())
        .ok_or(Error::TruncatedData {
            context: "i32",
            needed: end,
            available: data.len(),
        })?;
    Ok(i32::from_le_bytes(bytes))
}

pub(crate) fn read_u32_le(data: &[u8], offset: usize) -> Result<u32> {
    let end = offset.checked_add(4).ok_or(Error::OutOfBounds {
        context: "u32",
        offset,
        len: 4,
        available: data.len(),
    })?;
    let bytes: [u8; 4] = data
        .get(offset..end)
        .and_then(|s| s.try_into().ok())
        .ok_or(Error::TruncatedData {
            context: "u32",
            needed: end,
            available: data.len(),
        })?;
    Ok(u32::from_le_bytes(bytes))
}

pub(crate) fn read_u64_le(data: &[u8], offset: usize) -> Result<u64> {
    let end = offset.checked_add(8).ok_or(Error::OutOfBounds {
        context: "u64",
        offset,
        len: 8,
        available: data.len(),
    })?;
    let bytes: [u8; 8] = data
        .get(offset..end)
        .and_then(|s| s.try_into().ok())
        .ok_or(Error::TruncatedData {
            context: "u64",
            needed: end,
            available: data.len(),
        })?;
    Ok(u64::from_le_bytes(bytes))
}

pub(crate) fn read_f32_le(data: &[u8], offset: usize) -> Result<f32> {
    let end = offset.checked_add(4).ok_or(Error::OutOfBounds {
        context: "f32",
        offset,
        len: 4,
        available: data.len(),
    })?;
    let bytes: [u8; 4] = data
        .get(offset..end)
        .and_then(|s| s.try_into().ok())
        .ok_or(Error::TruncatedData {
            context: "f32",
            needed: end,
            available: data.len(),
        })?;
    Ok(f32::from_le_bytes(bytes))
}

pub(crate) fn read_f64_le(data: &[u8], offset: usize) -> Result<f64> {
    let end = offset.checked_add(8).ok_or(Error::OutOfBounds {
        context: "f64",
        offset,
        len: 8,
        available: data.len(),
    })?;
    let bytes: [u8; 8] = data
        .get(offset..end)
        .and_then(|s| s.try_into().ok())
        .ok_or(Error::TruncatedData {
            context: "f64",
            needed: end,
            available: data.len(),
        })?;
    Ok(f64::from_le_bytes(bytes))
}
