//! Isolated Windows FFI boundary for live iRacing shared memory, data-valid event signaling,
//! and broadcast window messages.
//!
//! This is the only module in the crate that uses `unsafe`. Every `unsafe` block carries an
//! explicit `// SAFETY:` justification, all OS handles/views are RAII-owned with `Drop`, and
//! live shared memory is copied exclusively via volatile reads (`std::ptr::read_volatile`) so no
//! Rust `&[u8]` ever aliases concurrently-mutated cross-process memory.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::ptr;
use std::sync::atomic::{Ordering, fence};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Memory::{
    FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile,
};
use windows_sys::Win32::System::Threading::{OpenEventW, WaitForSingleObject};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, RegisterWindowMessageW, SendNotifyMessageW,
};

use crate::broadcast::BroadcastPayload;
use crate::constants::{
    BROADCAST_MSG_NAME, DATA_VALID_EVENT_NAME, HEADER_BASE_SIZE, HEADER_SIZE, MEM_MAP_FILE,
    MEM_MAP_FILE_SIZE, VAR_BUFFER_SIZE, VAR_HEADER_SIZE,
};
use crate::error::{Error, Result};
use crate::header::{Header, VarBuffer, VarHeader};

const SYNCHRONIZE: u32 = 0x0010_0000;
const ERROR_FILE_NOT_FOUND: u32 = 2;
const MAX_TORN_READ_ATTEMPTS: usize = 4;
const SIM_STATUS_ADDR: ([u8; 4], u16) = ([127, 0, 0, 1], 32034);
const SIM_STATUS_TIMEOUT: Duration = Duration::from_millis(500);

fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Checks `http://127.0.0.1:32034/get_sim_status?object=simStatus` for an HTTP 2xx response
/// containing `running:1`, matching `IRSDK._check_sim_status` with a bounded total deadline.
pub(crate) fn check_sim_status() -> bool {
    check_sim_status_addr(SocketAddr::from(SIM_STATUS_ADDR))
}

fn check_sim_status_addr(addr: SocketAddr) -> bool {
    let deadline = Instant::now() + SIM_STATUS_TIMEOUT;
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, SIM_STATUS_TIMEOUT) else {
        return false;
    };

    let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(remaining));

    let req = format!(
        "GET /get_sim_status?object=simStatus HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(req.as_bytes()).is_err() {
        return false;
    }

    let mut response = Vec::with_capacity(512);
    let mut chunk = [0u8; 256];
    while response.len() < 4096 {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        if remaining.is_zero() {
            break;
        }
        let _ = stream.set_read_timeout(Some(remaining));
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if let Some(slice) = chunk.get(..n) {
                    response.extend_from_slice(slice);
                }
            }
            Err(_) => break,
        }
    }

    let text = String::from_utf8_lossy(&response);
    let Some((head, body)) = text
        .split_once("\r\n\r\n")
        .or_else(|| text.split_once("\n\n"))
    else {
        return false;
    };
    let status_ok = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .is_some_and(|code| (200..300).contains(&code));

    status_ok && body.contains("running:1")
}

/// RAII wrapper around a Win32 event handle (`Local\IRSDKDataValidEvent`).
#[derive(Debug)]
pub(crate) struct OwnedEventHandle {
    handle: HANDLE,
}

impl OwnedEventHandle {
    pub(crate) fn open_data_valid() -> Result<Option<Self>> {
        let wide = to_wide_nul(DATA_VALID_EVENT_NAME);
        // SAFETY: `wide` is a valid NUL-terminated UTF-16 buffer for the duration of the call.
        let handle = unsafe { OpenEventW(SYNCHRONIZE, 0, wide.as_ptr()) };
        if handle.is_null() {
            // SAFETY: `GetLastError` reads the calling thread's last-error slot with no preconditions.
            let code = unsafe { GetLastError() };
            if code == ERROR_FILE_NOT_FOUND {
                return Ok(None);
            }
            return Err(Error::Win32 {
                api: "OpenEventW",
                code,
            });
        }
        Ok(Some(Self { handle }))
    }

    pub(crate) fn wait(&self, timeout_ms: u32) -> bool {
        // SAFETY: `self.handle` is a valid, open Win32 event handle owned by `self`.
        let status = unsafe { WaitForSingleObject(self.handle, timeout_ms) };
        status == WAIT_OBJECT_0
    }
}

impl Drop for OwnedEventHandle {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: `self.handle` was returned by `OpenEventW` and is closed exactly once on drop.
            let _ = unsafe { CloseHandle(self.handle) };
            self.handle = ptr::null_mut();
        }
    }
}

/// RAII wrapper around a read-only Win32 shared-memory mapping (`Local\IRSDKMemMapFileName`).
pub(crate) struct SharedMemoryView {
    mapping: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    len: usize,
}

impl std::fmt::Debug for SharedMemoryView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedMemoryView")
            .field("mapping", &self.mapping)
            .field("view", &self.view.Value)
            .field("len", &self.len)
            .finish()
    }
}

impl SharedMemoryView {
    pub(crate) fn open_irsdk() -> Result<Option<Self>> {
        let wide = to_wide_nul(MEM_MAP_FILE);
        // SAFETY: `wide` is a valid NUL-terminated UTF-16 buffer for the duration of the call.
        let mapping = unsafe { OpenFileMappingW(FILE_MAP_READ, 0, wide.as_ptr()) };
        if mapping.is_null() {
            // SAFETY: `GetLastError` reads the calling thread's last-error slot with no preconditions.
            let code = unsafe { GetLastError() };
            if code == ERROR_FILE_NOT_FOUND {
                return Ok(None);
            }
            return Err(Error::Win32 {
                api: "OpenFileMappingW",
                code,
            });
        }

        // SAFETY: `mapping` is a valid read-only file mapping handle; mapping `MEM_MAP_FILE_SIZE`
        // bytes from offset 0 returns a view pointer or null on failure.
        let view = unsafe { MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, MEM_MAP_FILE_SIZE) };
        if view.Value.is_null() {
            // SAFETY: `GetLastError` has no preconditions, and `mapping` is valid and unowned on error.
            let code = unsafe {
                let err = GetLastError();
                let _ = CloseHandle(mapping);
                err
            };
            return Err(Error::Win32 {
                api: "MapViewOfFile",
                code,
            });
        }

        Ok(Some(Self {
            mapping,
            view,
            len: MEM_MAP_FILE_SIZE,
        }))
    }

    pub(crate) const fn len(&self) -> usize {
        self.len
    }

    /// Copies `dst.len()` bytes starting at `offset` using volatile reads so no Rust reference
    /// ever aliases concurrently-written OS shared memory.
    pub(crate) fn read_volatile_into(&self, offset: usize, dst: &mut [u8]) -> Result<()> {
        let end = offset.checked_add(dst.len()).ok_or(Error::OutOfBounds {
            context: "live shared memory",
            offset,
            len: dst.len(),
            available: self.len,
        })?;
        if end > self.len {
            return Err(Error::OutOfBounds {
                context: "live shared memory",
                offset,
                len: dst.len(),
                available: self.len,
            });
        }

        let base = self.view.Value.cast::<u8>();
        fence(Ordering::Acquire);
        for (i, slot) in dst.iter_mut().enumerate() {
            // SAFETY: `offset + i < end <= self.len`, and `self.view.Value` is a valid, mapped,
            // read-only shared-memory region of length `self.len` for the lifetime of `&self`.
            // Volatile byte read avoids creating a Rust slice aliasing concurrently mutated memory.
            *slot = unsafe { ptr::read_volatile(base.add(offset + i)) };
        }
        fence(Ordering::Acquire);
        Ok(())
    }

    pub(crate) fn read_header(&self) -> Result<Header> {
        let mut raw = [0u8; HEADER_SIZE];
        self.read_volatile_into(0, &mut raw)?;
        Header::parse(&raw)
    }

    pub(crate) fn read_var_headers(&self, header: &Header) -> Result<Vec<VarHeader>> {
        let num_vars = usize::try_from(header.num_vars).map_err(|_| Error::InvalidHeader {
            detail: format!("negative num_vars: {}", header.num_vars),
        })?;
        let base = usize::try_from(header.var_header_offset).map_err(|_| Error::InvalidHeader {
            detail: format!("negative var_header_offset: {}", header.var_header_offset),
        })?;
        let total = num_vars
            .checked_mul(VAR_HEADER_SIZE)
            .ok_or(Error::OutOfBounds {
                context: "live VarHeader array",
                offset: base,
                len: usize::MAX,
                available: self.len,
            })?;
        let end = base.checked_add(total).ok_or(Error::OutOfBounds {
            context: "live VarHeader array",
            offset: base,
            len: total,
            available: self.len,
        })?;
        if end > self.len {
            return Err(Error::OutOfBounds {
                context: "live VarHeader array",
                offset: base,
                len: total,
                available: self.len,
            });
        }
        let mut raw = vec![0u8; total];
        self.read_volatile_into(base, &mut raw)?;

        let mut headers = Vec::with_capacity(num_vars);
        for i in 0..num_vars {
            headers.push(VarHeader::parse_at(&raw, i * VAR_HEADER_SIZE)?);
        }
        Ok(headers)
    }

    pub(crate) fn read_session_info(&self, header: &Header) -> Result<Vec<u8>> {
        let start =
            usize::try_from(header.session_info_offset).map_err(|_| Error::InvalidHeader {
                detail: format!(
                    "negative session_info_offset: {}",
                    header.session_info_offset
                ),
            })?;
        let len = usize::try_from(header.session_info_len).map_err(|_| Error::InvalidHeader {
            detail: format!("negative session_info_len: {}", header.session_info_len),
        })?;
        let end = start.checked_add(len).ok_or(Error::OutOfBounds {
            context: "live session_info",
            offset: start,
            len,
            available: self.len,
        })?;
        if end > self.len {
            return Err(Error::OutOfBounds {
                context: "live session_info",
                offset: start,
                len,
                available: self.len,
            });
        }
        let mut raw = vec![0u8; len];
        self.read_volatile_into(start, &mut raw)?;
        Ok(raw)
    }

    /// Reads a telemetry buffer with torn-read detection across `tick_count` and `tick_count_begin`.
    pub(crate) fn read_var_buffer_torn_checked(
        &self,
        buf_index: usize,
        header: &Header,
    ) -> Result<(i32, Vec<u8>)> {
        let buf_len = usize::try_from(header.buf_len).map_err(|_| Error::InvalidHeader {
            detail: format!("negative header.buf_len: {}", header.buf_len),
        })?;
        if buf_len > self.len {
            return Err(Error::OutOfBounds {
                context: "live var_buf",
                offset: 0,
                len: buf_len,
                available: self.len,
            });
        }
        let desc_offset = HEADER_BASE_SIZE + buf_index * VAR_BUFFER_SIZE;
        let mut desc_raw = [0u8; VAR_BUFFER_SIZE];
        let mut payload = vec![0u8; buf_len];

        for _ in 0..MAX_TORN_READ_ATTEMPTS {
            self.read_volatile_into(desc_offset, &mut desc_raw)?;
            let before = VarBuffer::parse_at(&desc_raw, 0, header.buf_len)?;

            let buf_offset =
                usize::try_from(before.buf_offset).map_err(|_| Error::InvalidHeader {
                    detail: format!("negative var_buf.buf_offset: {}", before.buf_offset),
                })?;

            self.read_volatile_into(buf_offset, &mut payload)?;

            self.read_volatile_into(desc_offset, &mut desc_raw)?;
            let after = VarBuffer::parse_at(&desc_raw, 0, header.buf_len)?;

            let ticks_stable = before.tick_count == after.tick_count
                && before.tick_count_begin == after.tick_count_begin;
            let write_complete =
                after.tick_count_begin == 0 || after.tick_count == after.tick_count_begin;

            if ticks_stable && write_complete {
                return Ok((after.tick_count, payload));
            }
        }

        Err(Error::TornRead {
            attempts: MAX_TORN_READ_ATTEMPTS,
        })
    }
}

impl Drop for SharedMemoryView {
    fn drop(&mut self) {
        if !self.view.Value.is_null() {
            // SAFETY: `self.view` was returned by `MapViewOfFile` and is unmapped once on drop.
            let _ = unsafe { UnmapViewOfFile(self.view) };
            self.view = MEMORY_MAPPED_VIEW_ADDRESS {
                Value: ptr::null_mut(),
            };
        }
        if !self.mapping.is_null() {
            // SAFETY: `self.mapping` was returned by `OpenFileMappingW` and is closed once on drop.
            let _ = unsafe { CloseHandle(self.mapping) };
            self.mapping = ptr::null_mut();
        }
    }
}

/// Caches the Win32 `IRSDK_BROADCASTMSG` identifier and sends broadcast commands via `SendNotifyMessageW`.
#[derive(Debug, Default)]
pub(crate) struct BroadcastChannel {
    msg_id: Option<u32>,
}

impl BroadcastChannel {
    fn msg_id(&mut self) -> Result<u32> {
        if let Some(id) = self.msg_id {
            return Ok(id);
        }
        let wide = to_wide_nul(BROADCAST_MSG_NAME);
        // SAFETY: `wide` is a valid NUL-terminated UTF-16 string for the duration of the call.
        let id = unsafe { RegisterWindowMessageW(wide.as_ptr()) };
        if id == 0 {
            // SAFETY: `GetLastError` reads the calling thread's last-error slot with no preconditions.
            let code = unsafe { GetLastError() };
            return Err(Error::Win32 {
                api: "RegisterWindowMessageW",
                code,
            });
        }
        self.msg_id = Some(id);
        Ok(id)
    }

    pub(crate) fn send(&mut self, payload: BroadcastPayload) -> Result<bool> {
        let msg_id = self.msg_id()?;
        let (wparam, lparam) = broadcast_win32_params(payload);
        // SAFETY: `HWND_BROADCAST` and a registered window message ID are valid inputs to
        // `SendNotifyMessageW`; `wparam` and `lparam` are plain integer payloads (not pointers).
        let ok = unsafe { SendNotifyMessageW(HWND_BROADCAST, msg_id, wparam, lparam) };
        if ok == 0 {
            // SAFETY: `GetLastError` reads the calling thread's last-error slot with no preconditions.
            let code = unsafe { GetLastError() };
            return Err(Error::Win32 {
                api: "SendNotifyMessageW",
                code,
            });
        }
        Ok(true)
    }
}

const fn broadcast_win32_params(payload: BroadcastPayload) -> (usize, isize) {
    (payload.wparam as usize, payload.lparam as i32 as isize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    fn serve_once(response: &'static [u8]) -> (SocketAddr, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut req_buf = [0u8; 512];
                let _ = stream.read(&mut req_buf);
                let _ = stream.write_all(response);
                let _ = stream.flush();
            }
        });
        (addr, handle)
    }

    #[test]
    fn check_sim_status_requires_http_2xx_and_running_one() {
        let (addr, h) = serve_once(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nrunning:1");
        assert!(check_sim_status_addr(addr));
        h.join().unwrap();

        let (addr, h) =
            serve_once(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 9\r\n\r\nrunning:1");
        assert!(!check_sim_status_addr(addr));
        h.join().unwrap();

        let (addr, h) = serve_once(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nrunning:0");
        assert!(!check_sim_status_addr(addr));
        h.join().unwrap();

        let (addr, h) = serve_once(b"not-http-at-all running:1");
        assert!(!check_sim_status_addr(addr));
        h.join().unwrap();
    }

    #[test]
    fn broadcast_win32_params_sign_extends_lparam() {
        let payload = BroadcastPayload {
            wparam: 0x0001_0002,
            lparam: 0x8000_0001,
        };
        let (wparam, lparam) = broadcast_win32_params(payload);
        assert_eq!(wparam, 0x0001_0002usize);
        assert_eq!(lparam, i32::MIN as isize + 1);
        assert!(lparam < 0);
    }
}
