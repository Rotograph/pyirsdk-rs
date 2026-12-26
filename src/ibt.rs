use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::constants::{DISK_SUB_HEADER_OFFSET, DISK_SUB_HEADER_SIZE};
use crate::error::{Error, Result};
use crate::header::{DiskSubHeader, Header, VarHeader};
use crate::value::{VarValue, decode_var};
use crate::yaml_parser::{
    YamlValue, decode_session_info_raw, is_session_info_utf8, parse_yaml_document,
    parse_yaml_section,
};

/// Offline `.ibt` telemetry file reader matching `kutu/pyirsdk`'s `IBT` class.
///
/// All header fields, variable headers, record count, and data buffer offsets are validated on open
/// so subsequent reads never panic on malformed or truncated inputs.
#[derive(Clone, Debug)]
pub struct Ibt {
    file_name: Option<PathBuf>,
    data: Vec<u8>,
    header: Header,
    disk_header: DiskSubHeader,
    var_headers: Vec<VarHeader>,
    var_index: HashMap<String, usize>,
    data_offset: usize,
    buf_len: usize,
    record_count: usize,
}

impl Ibt {
    /// Opens and validates an `.ibt` file from disk.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path_ref = path.as_ref();
        let data = fs::read(path_ref)?;
        let mut ibt = Self::from_bytes(data)?;
        ibt.file_name = Some(path_ref.to_path_buf());
        Ok(ibt)
    }

    /// Parses and validates an `.ibt` image from an in-memory byte vector.
    pub fn from_bytes(data: Vec<u8>) -> Result<Self> {
        let min_len = DISK_SUB_HEADER_OFFSET + DISK_SUB_HEADER_SIZE;
        if data.len() < min_len {
            return Err(Error::TruncatedData {
                context: "IBT file header + disk sub-header",
                needed: min_len,
                available: data.len(),
            });
        }

        let header = Header::parse(&data)?;
        let disk_header = DiskSubHeader::parse(&data)?;

        let first_buf = header.var_buf.first().ok_or_else(|| Error::InvalidHeader {
            detail: "IBT header contains zero var_buf entries".to_string(),
        })?;

        let record_count = usize::try_from(disk_header.session_record_count).map_err(|_| {
            Error::InvalidHeader {
                detail: format!(
                    "negative session_record_count: {}",
                    disk_header.session_record_count
                ),
            }
        })?;

        let buf_len = usize::try_from(header.buf_len).map_err(|_| Error::InvalidHeader {
            detail: format!("negative buf_len: {}", header.buf_len),
        })?;

        let data_offset =
            usize::try_from(first_buf.buf_offset).map_err(|_| Error::InvalidHeader {
                detail: format!("negative var_buf[0].buf_offset: {}", first_buf.buf_offset),
            })?;

        if data_offset > data.len() {
            return Err(Error::OutOfBounds {
                context: "IBT var_buf[0].buf_offset",
                offset: data_offset,
                len: 0,
                available: data.len(),
            });
        }

        if record_count > 0 && buf_len == 0 {
            return Err(Error::InvalidHeader {
                detail: format!("zero buf_len with non-zero session_record_count ({record_count})"),
            });
        }

        let total_sample_bytes = record_count.checked_mul(buf_len).ok_or_else(|| {
            Error::InvalidHeader {
                detail: format!(
                    "sample buffer size overflow: record_count={record_count}, buf_len={buf_len}"
                ),
            }
        })?;
        let samples_end =
            data_offset
                .checked_add(total_sample_bytes)
                .ok_or(Error::OutOfBounds {
                    context: "IBT sample data",
                    offset: data_offset,
                    len: total_sample_bytes,
                    available: data.len(),
                })?;
        if samples_end > data.len() {
            return Err(Error::OutOfBounds {
                context: "IBT sample data",
                offset: data_offset,
                len: total_sample_bytes,
                available: data.len(),
            });
        }

        // Validate session_info bounds if non-empty.
        if header.session_info_len > 0 {
            let _ = header.session_info_slice(&data)?;
        }

        let var_headers = header.parse_var_headers(&data)?;
        let mut var_index = HashMap::with_capacity(var_headers.len());
        for (idx, vh) in var_headers.iter().enumerate() {
            let vh_off = usize::try_from(vh.offset).map_err(|_| Error::InvalidVarHeader {
                name: vh.name.clone(),
                detail: format!("negative offset {}", vh.offset),
            })?;
            let vh_count = usize::try_from(vh.count).map_err(|_| Error::InvalidVarHeader {
                name: vh.name.clone(),
                detail: format!("negative count {}", vh.count),
            })?;
            let vh_bytes = vh_count
                .checked_mul(vh.var_type.byte_size())
                .ok_or_else(|| Error::InvalidVarHeader {
                    name: vh.name.clone(),
                    detail: format!("byte size overflow for count {vh_count}"),
                })?;
            let vh_end = vh_off
                .checked_add(vh_bytes)
                .ok_or_else(|| Error::InvalidVarHeader {
                    name: vh.name.clone(),
                    detail: "offset + size overflow".to_string(),
                })?;
            if vh_end > buf_len {
                return Err(Error::InvalidVarHeader {
                    name: vh.name.clone(),
                    detail: format!(
                        "variable range {vh_off}..{vh_end} exceeds row buf_len {buf_len}"
                    ),
                });
            }
            var_index.insert(vh.name.clone(), idx);
        }

        Ok(Self {
            file_name: None,
            data,
            header,
            disk_header,
            var_headers,
            var_index,
            data_offset,
            buf_len,
            record_count,
        })
    }

    /// Consumes the reader and releases its underlying buffer.
    pub fn close(self) {
        drop(self);
    }

    /// Original file path if opened with [`Ibt::open`].
    pub fn file_name(&self) -> Option<&Path> {
        self.file_name.as_deref()
    }

    pub fn header(&self) -> &Header {
        &self.header
    }

    pub fn disk_header(&self) -> &DiskSubHeader {
        &self.disk_header
    }

    pub fn record_count(&self) -> usize {
        self.record_count
    }

    /// Matches `IBT.var_header_buffer_tick`.
    pub fn var_header_buffer_tick(&self) -> Option<i32> {
        self.header.var_buf.first().map(|vb| vb.tick_count)
    }

    pub fn var_headers(&self) -> &[VarHeader] {
        &self.var_headers
    }

    /// Matches `IBT.var_headers_names`.
    pub fn var_headers_names(&self) -> Vec<&str> {
        self.var_headers.iter().map(|vh| vh.name.as_str()).collect()
    }

    pub fn var_header(&self, name: &str) -> Option<&VarHeader> {
        let &idx = self.var_index.get(name)?;
        self.var_headers.get(idx)
    }

    /// Reads a single telemetry sample at `index` for variable `key`.
    ///
    /// Returns `Ok(None)` if `index >= record_count` or `key` is unknown (fixing `pyirsdk`'s
    /// chained-comparison bounds check `0 > index >= session_record_count`).
    pub fn get(&self, index: usize, key: &str) -> Result<Option<VarValue>> {
        if index >= self.record_count {
            return Ok(None);
        }
        let Some(vh) = self.var_header(key) else {
            return Ok(None);
        };
        let row_offset = self
            .data_offset
            .checked_add(index.checked_mul(self.buf_len).ok_or(Error::OutOfBounds {
                context: "IBT row offset",
                offset: self.data_offset,
                len: self.buf_len,
                available: self.data.len(),
            })?)
            .ok_or(Error::OutOfBounds {
                context: "IBT row offset",
                offset: self.data_offset,
                len: self.buf_len,
                available: self.data.len(),
            })?;
        decode_var(&self.data, row_offset, vh).map(Some)
    }

    /// Reads the final sample (`record_count - 1`) for `key`, matching `ibt[key]`.
    pub fn get_latest(&self, key: &str) -> Result<Option<VarValue>> {
        let Some(last_idx) = self.record_count.checked_sub(1) else {
            return Ok(None);
        };
        self.get(last_idx, key)
    }

    /// Reads all samples (column read) for `key` across `0..record_count`, matching `IBT.get_all`.
    pub fn get_all(&self, key: &str) -> Result<Option<Vec<VarValue>>> {
        let Some(vh) = self.var_header(key) else {
            return Ok(None);
        };
        let mut results = Vec::with_capacity(self.record_count);
        for i in 0..self.record_count {
            let row_offset = self.data_offset + i * self.buf_len;
            results.push(decode_var(&self.data, row_offset, vh)?);
        }
        Ok(Some(results))
    }

    /// Returns whether the embedded session info declares `Encoding: UTF8`.
    pub fn is_session_info_utf8(&self) -> Result<bool> {
        let slice = self.header.session_info_slice(&self.data)?;
        Ok(is_session_info_utf8(slice))
    }

    /// Returns the decoded session info YAML string (UTF-8 or CP1252).
    pub fn session_info_raw(&self) -> Result<String> {
        let slice = self.header.session_info_slice(&self.data)?;
        let utf8 = is_session_info_utf8(slice);
        Ok(decode_session_info_raw(slice, utf8))
    }

    /// Parses a single top-level YAML section by `key` from the `.ibt` session info.
    pub fn session_info(&self, key: &str) -> Result<Option<YamlValue>> {
        let slice = self.header.session_info_slice(&self.data)?;
        parse_yaml_section(slice, key)
    }

    /// Parses the entire embedded YAML session info document.
    pub fn session_info_all(&self) -> Result<YamlValue> {
        let slice = self.header.session_info_slice(&self.data)?;
        parse_yaml_document(slice)
    }
}
