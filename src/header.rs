use crate::constants::{
    DISK_SUB_HEADER_OFFSET, DISK_SUB_HEADER_SIZE, HEADER_BASE_SIZE, MAX_BUFS, VAR_BUFFER_SIZE,
    VAR_HEADER_SIZE,
};
use crate::error::{Error, Result};
use crate::value::{VarType, read_f64_le, read_i32_le, read_u8, read_u64_le};

/// Primary iRacing SDK header (`irsdk_header`), located at byte offset 0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub version: i32,
    pub status: i32,
    pub tick_rate: i32,
    pub session_info_update: i32,
    pub session_info_len: i32,
    pub session_info_offset: i32,
    pub num_vars: i32,
    pub var_header_offset: i32,
    pub num_buf: i32,
    pub buf_len: i32,
    pub cur_buf_tick_count: i32,
    pub cur_buf: u8,
    pub var_buf: Vec<VarBuffer>,
}

impl Header {
    /// Parses a `Header` from offset 0 of `data`.
    pub fn parse(data: &[u8]) -> Result<Self> {
        Self::parse_at(data, 0)
    }

    /// Parses a `Header` starting at `offset` within `data`.
    pub fn parse_at(data: &[u8], offset: usize) -> Result<Self> {
        let base_end = offset
            .checked_add(HEADER_BASE_SIZE)
            .ok_or(Error::OutOfBounds {
                context: "Header",
                offset,
                len: HEADER_BASE_SIZE,
                available: data.len(),
            })?;
        let base = data.get(offset..base_end).ok_or(Error::TruncatedData {
            context: "Header",
            needed: base_end,
            available: data.len(),
        })?;

        let version = read_i32_le(base, 0)?;
        let status = read_i32_le(base, 4)?;
        let tick_rate = read_i32_le(base, 8)?;
        let session_info_update = read_i32_le(base, 12)?;
        let session_info_len = read_i32_le(base, 16)?;
        let session_info_offset = read_i32_le(base, 20)?;
        let num_vars = read_i32_le(base, 24)?;
        let var_header_offset = read_i32_le(base, 28)?;
        let num_buf = read_i32_le(base, 32)?;
        let buf_len = read_i32_le(base, 36)?;
        let cur_buf_tick_count = read_i32_le(base, 40)?;
        let cur_buf = read_u8(base, 44)?;

        if num_buf < 0 {
            return Err(Error::InvalidHeader {
                detail: format!("negative num_buf: {num_buf}"),
            });
        }
        let num_buf_usize = usize::try_from(num_buf).map_err(|_| Error::InvalidHeader {
            detail: format!("invalid num_buf: {num_buf}"),
        })?;
        if num_buf_usize > MAX_BUFS {
            return Err(Error::InvalidHeader {
                detail: format!("num_buf ({num_buf_usize}) exceeds MAX_BUFS ({MAX_BUFS})"),
            });
        }
        if num_vars < 0 {
            return Err(Error::InvalidHeader {
                detail: format!("negative num_vars: {num_vars}"),
            });
        }
        if buf_len < 0 {
            return Err(Error::InvalidHeader {
                detail: format!("negative buf_len: {buf_len}"),
            });
        }
        if session_info_len < 0 || session_info_offset < 0 {
            return Err(Error::InvalidHeader {
                detail: format!(
                    "negative session info bounds: offset={session_info_offset}, len={session_info_len}"
                ),
            });
        }
        if var_header_offset < 0 {
            return Err(Error::InvalidHeader {
                detail: format!("negative var_header_offset: {var_header_offset}"),
            });
        }

        let mut var_buf = Vec::with_capacity(num_buf_usize);
        for i in 0..num_buf_usize {
            let vb_offset =
                base_end
                    .checked_add(i * VAR_BUFFER_SIZE)
                    .ok_or(Error::OutOfBounds {
                        context: "VarBuffer",
                        offset: base_end,
                        len: VAR_BUFFER_SIZE,
                        available: data.len(),
                    })?;
            var_buf.push(VarBuffer::parse_at(data, vb_offset, buf_len)?);
        }

        Ok(Self {
            version,
            status,
            tick_rate,
            session_info_update,
            session_info_len,
            session_info_offset,
            num_vars,
            var_header_offset,
            num_buf,
            buf_len,
            cur_buf_tick_count,
            cur_buf,
            var_buf,
        })
    }

    /// Returns whether this header represents an initialized telemetry stream (`version >= 1 && !var_buf.is_empty()`).
    pub fn is_initialized(&self) -> bool {
        self.version >= 1 && !self.var_buf.is_empty()
    }

    /// Selects the index of the most recent buffer (highest `tick_count`, tie-breaking by lowest index).
    pub fn latest_var_buf_index(&self) -> Option<usize> {
        self.sorted_var_buf_indices().first().copied()
    }

    /// Selects the index of the 2nd most recent buffer (or 0 when only 1 buffer exists),
    /// matching `pyirsdk`'s unfrozen buffer selection.
    pub fn unfrozen_var_buf_index(&self) -> Option<usize> {
        let sorted = self.sorted_var_buf_indices();
        if sorted.is_empty() {
            return None;
        }
        let target = sorted.len().saturating_sub(1).min(1);
        sorted.get(target).copied()
    }

    /// Returns buffer indices sorted by `tick_count` descending (stable sort, matching Python's `sorted`).
    pub fn sorted_var_buf_indices(&self) -> Vec<usize> {
        let mut indices: Vec<usize> = (0..self.var_buf.len()).collect();
        indices.sort_by(|&a, &b| {
            let tick_a = self.var_buf.get(a).map_or(i32::MIN, |v| v.tick_count);
            let tick_b = self.var_buf.get(b).map_or(i32::MIN, |v| v.tick_count);
            tick_b.cmp(&tick_a)
        });
        indices
    }

    /// Returns the raw session info byte slice within `data`, validating bounds.
    pub fn session_info_slice<'a>(&self, data: &'a [u8]) -> Result<&'a [u8]> {
        let start =
            usize::try_from(self.session_info_offset).map_err(|_| Error::InvalidHeader {
                detail: format!("negative session_info_offset: {}", self.session_info_offset),
            })?;
        let len = usize::try_from(self.session_info_len).map_err(|_| Error::InvalidHeader {
            detail: format!("negative session_info_len: {}", self.session_info_len),
        })?;
        let end = start.checked_add(len).ok_or(Error::OutOfBounds {
            context: "session_info",
            offset: start,
            len,
            available: data.len(),
        })?;
        data.get(start..end).ok_or(Error::OutOfBounds {
            context: "session_info",
            offset: start,
            len,
            available: data.len(),
        })
    }

    /// Parses all `num_vars` `VarHeader` entries from `data` starting at `var_header_offset`.
    pub fn parse_var_headers(&self, data: &[u8]) -> Result<Vec<VarHeader>> {
        let num_vars = usize::try_from(self.num_vars).map_err(|_| Error::InvalidHeader {
            detail: format!("negative num_vars: {}", self.num_vars),
        })?;
        let base = usize::try_from(self.var_header_offset).map_err(|_| Error::InvalidHeader {
            detail: format!("negative var_header_offset: {}", self.var_header_offset),
        })?;

        let total_bytes = num_vars
            .checked_mul(VAR_HEADER_SIZE)
            .ok_or(Error::OutOfBounds {
                context: "VarHeader array",
                offset: base,
                len: usize::MAX,
                available: data.len(),
            })?;
        let end = base.checked_add(total_bytes).ok_or(Error::OutOfBounds {
            context: "VarHeader array",
            offset: base,
            len: total_bytes,
            available: data.len(),
        })?;
        if end > data.len() {
            return Err(Error::OutOfBounds {
                context: "VarHeader array",
                offset: base,
                len: total_bytes,
                available: data.len(),
            });
        }

        let mut headers = Vec::with_capacity(num_vars);
        for i in 0..num_vars {
            let offset = base + i * VAR_HEADER_SIZE;
            headers.push(VarHeader::parse_at(data, offset)?);
        }
        Ok(headers)
    }
}

/// Telemetry buffer descriptor (`irsdk_varBuf`, 16 bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VarBuffer {
    pub tick_count: i32,
    pub buf_offset: i32,
    pub tick_count_begin: i32,
    pub buf_len: i32,
}

impl VarBuffer {
    /// Parses a `VarBuffer` at `offset` within `data`.
    pub fn parse_at(data: &[u8], offset: usize, buf_len: i32) -> Result<Self> {
        let end = offset
            .checked_add(VAR_BUFFER_SIZE)
            .ok_or(Error::OutOfBounds {
                context: "VarBuffer",
                offset,
                len: VAR_BUFFER_SIZE,
                available: data.len(),
            })?;
        let slice = data.get(offset..end).ok_or(Error::TruncatedData {
            context: "VarBuffer",
            needed: end,
            available: data.len(),
        })?;

        Ok(Self {
            tick_count: read_i32_le(slice, 0)?,
            buf_offset: read_i32_le(slice, 4)?,
            tick_count_begin: read_i32_le(slice, 8)?,
            buf_len,
        })
    }
}

/// Variable metadata entry (`irsdk_varHeader`, 144 bytes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VarHeader {
    pub var_type: VarType,
    pub offset: i32,
    pub count: i32,
    pub count_as_time: bool,
    pub name: String,
    pub desc: String,
    pub unit: String,
}

impl VarHeader {
    /// Parses a `VarHeader` at `offset` within `data`.
    pub fn parse_at(data: &[u8], offset: usize) -> Result<Self> {
        let end = offset
            .checked_add(VAR_HEADER_SIZE)
            .ok_or(Error::OutOfBounds {
                context: "VarHeader",
                offset,
                len: VAR_HEADER_SIZE,
                available: data.len(),
            })?;
        let slice = data.get(offset..end).ok_or(Error::TruncatedData {
            context: "VarHeader",
            needed: end,
            available: data.len(),
        })?;

        let raw_type = read_i32_le(slice, 0)?;
        let var_type = VarType::from_raw(raw_type)?;
        let var_offset = read_i32_le(slice, 4)?;
        let count = read_i32_le(slice, 8)?;
        let count_as_time = read_u8(slice, 12)? != 0;

        let name = decode_fixed_latin1(slice.get(16..48).ok_or(Error::TruncatedData {
            context: "VarHeader.name",
            needed: 48,
            available: slice.len(),
        })?);
        let desc = decode_fixed_latin1(slice.get(48..112).ok_or(Error::TruncatedData {
            context: "VarHeader.desc",
            needed: 112,
            available: slice.len(),
        })?);
        let unit = decode_fixed_latin1(slice.get(112..144).ok_or(Error::TruncatedData {
            context: "VarHeader.unit",
            needed: 144,
            available: slice.len(),
        })?);

        if var_offset < 0 {
            return Err(Error::InvalidVarHeader {
                name,
                detail: format!("negative offset: {var_offset}"),
            });
        }
        if count < 0 {
            return Err(Error::InvalidVarHeader {
                name,
                detail: format!("negative count: {count}"),
            });
        }

        Ok(Self {
            var_type,
            offset: var_offset,
            count,
            count_as_time,
            name,
            desc,
            unit,
        })
    }
}

/// Disk sub-header (`irsdk_diskSubHeader`, 32 bytes at offset 112 in `.ibt` files).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DiskSubHeader {
    pub session_start_date: u64,
    pub session_start_time: f64,
    pub session_end_time: f64,
    pub session_lap_count: i32,
    pub session_record_count: i32,
}

impl DiskSubHeader {
    /// Parses a `DiskSubHeader` at the standard `.ibt` offset (`112`).
    pub fn parse(data: &[u8]) -> Result<Self> {
        Self::parse_at(data, DISK_SUB_HEADER_OFFSET)
    }

    /// Parses a `DiskSubHeader` starting at `offset` within `data`.
    pub fn parse_at(data: &[u8], offset: usize) -> Result<Self> {
        let end = offset
            .checked_add(DISK_SUB_HEADER_SIZE)
            .ok_or(Error::OutOfBounds {
                context: "DiskSubHeader",
                offset,
                len: DISK_SUB_HEADER_SIZE,
                available: data.len(),
            })?;
        let slice = data.get(offset..end).ok_or(Error::TruncatedData {
            context: "DiskSubHeader",
            needed: end,
            available: data.len(),
        })?;

        Ok(Self {
            session_start_date: read_u64_le(slice, 0)?,
            session_start_time: read_f64_le(slice, 8)?,
            session_end_time: read_f64_le(slice, 16)?,
            session_lap_count: read_i32_le(slice, 24)?,
            session_record_count: read_i32_le(slice, 28)?,
        })
    }
}

/// Decodes a fixed-width NUL-padded byte slice matching `bytes.strip(b'\x00').decode('latin-1')`.
fn decode_fixed_latin1(raw: &[u8]) -> String {
    let start = raw.iter().position(|&b| b != 0).unwrap_or(raw.len());
    let end = raw
        .iter()
        .rposition(|&b| b != 0)
        .map_or(start, |idx| idx + 1);
    let trimmed = raw.get(start..end).unwrap_or(&[]);
    trimmed.iter().map(|&b| char::from(b)).collect()
}
