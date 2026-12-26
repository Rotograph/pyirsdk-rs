use std::collections::HashMap;
use std::fs;
use std::path::Path;

use crate::constants::StatusField;
use crate::error::{Error, Result};
use crate::header::{Header, VarHeader};
use crate::value::{VarValue, decode_var};
use crate::yaml_parser::{
    YamlValue, decode_session_info_raw, is_session_info_utf8, parse_yaml_section,
};

#[cfg(windows)]
use crate::broadcast::BroadcastPayload;
#[cfg(windows)]
use crate::constants::{
    CameraState, ChatCommandMode, FfbCommandMode, PitCommandMode, RpyPosMode, RpySrchMode,
    RpyStateMode, TelemCommandMode, VideoCaptureMode,
};
#[cfg(windows)]
use crate::win32::{BroadcastChannel, OwnedEventHandle, SharedMemoryView, check_sim_status};

#[derive(Debug)]
enum MemorySource {
    Snapshot(Vec<u8>),
    #[cfg(windows)]
    Live {
        view: SharedMemoryView,
        event: OwnedEventHandle,
    },
}

#[derive(Debug)]
struct FrozenBuffer {
    data: Vec<u8>,
    var_headers: Vec<VarHeader>,
    var_index: HashMap<String, usize>,
}

#[derive(Clone, Debug, Default)]
struct SessionInfoCacheEntry {
    data: Option<YamlValue>,
    data_last: Option<YamlValue>,
    data_binary: Option<Vec<u8>>,
    update: Option<i32>,
}

/// Live or snapshot-backed iRacing SDK client matching `kutu/pyirsdk`'s `IRSDK` class.
///
/// File and in-memory snapshot modes (`startup_from_file`, `startup_from_bytes`) are available on
/// all platforms with `#![forbid(unsafe_code)]`. Live simulator shared memory and broadcast
/// commands are available on Windows (`#[cfg(windows)]`).
#[derive(Debug, Default)]
pub struct IrSdk {
    initialized: bool,
    last_session_info_update: i32,
    source: Option<MemorySource>,
    header: Option<Header>,
    var_headers: Vec<VarHeader>,
    var_index: HashMap<String, usize>,
    var_headers_layout: Option<(i32, i32)>,
    frozen_buffer: Option<FrozenBuffer>,
    session_info_cache: HashMap<String, SessionInfoCacheEntry>,
    is_session_info_utf8_cached: Option<bool>,
    workaround_connected_state: u8,
    #[cfg(windows)]
    broadcast: BroadcastChannel,
}

impl IrSdk {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_initialized(&self) -> bool {
        self.initialized
    }

    /// Initializes from an in-memory snapshot (such as a dumped shared-memory file or `.ibt` image).
    pub fn startup_from_bytes(&mut self, data: Vec<u8>) -> Result<bool> {
        self.shutdown();
        let header = Header::parse(&data)?;
        let initialized = header.is_initialized();
        let var_headers = if initialized {
            header.parse_var_headers(&data)?
        } else {
            Vec::new()
        };
        let mut var_index = HashMap::with_capacity(var_headers.len());
        for (idx, vh) in var_headers.iter().enumerate() {
            var_index.insert(vh.name.clone(), idx);
        }

        let layout = if initialized {
            Some((header.num_vars, header.var_header_offset))
        } else {
            None
        };
        self.source = Some(MemorySource::Snapshot(data));
        self.header = Some(header);
        self.var_headers = var_headers;
        self.var_index = var_index;
        self.var_headers_layout = layout;
        self.initialized = initialized;
        Ok(self.initialized)
    }

    /// Initializes from a local dump/test file (`IRSDK.startup(test_file=...)`).
    pub fn startup_from_file(
        &mut self,
        test_file: impl AsRef<Path>,
        dump_to: Option<&Path>,
    ) -> Result<bool> {
        let data = fs::read(test_file)?;
        if let Some(dump_path) = dump_to {
            fs::write(dump_path, &data)?;
        }
        self.startup_from_bytes(data)
    }

    /// Connects to a live iRacing simulator instance on Windows (`IRSDK.startup()`).
    #[cfg(windows)]
    pub fn startup(&mut self) -> Result<bool> {
        self.startup_live(None)
    }

    /// Connects to a live iRacing simulator instance on Windows and optionally dumps the raw
    /// shared-memory buffer to `dump_to`.
    #[cfg(windows)]
    pub fn startup_live(&mut self, dump_to: Option<&Path>) -> Result<bool> {
        self.shutdown();
        if !check_sim_status() {
            return Ok(false);
        }
        let Some(event) = OwnedEventHandle::open_data_valid()? else {
            return Ok(false);
        };
        if !event.wait(32) {
            return Ok(false);
        }
        let Some(view) = SharedMemoryView::open_irsdk()? else {
            return Ok(false);
        };

        if let Some(dump_path) = dump_to {
            let mut full = vec![0u8; view.len()];
            view.read_volatile_into(0, &mut full)?;
            fs::write(dump_path, &full)?;
        }

        let header = view.read_header()?;
        let initialized = header.is_initialized();
        let var_headers = if initialized {
            view.read_var_headers(&header)?
        } else {
            Vec::new()
        };
        let mut var_index = HashMap::with_capacity(var_headers.len());
        for (idx, vh) in var_headers.iter().enumerate() {
            var_index.insert(vh.name.clone(), idx);
        }

        let layout = if initialized && !var_headers.is_empty() {
            Some((header.num_vars, header.var_header_offset))
        } else {
            None
        };
        self.source = Some(MemorySource::Live { view, event });
        self.header = Some(header);
        self.var_headers = var_headers;
        self.var_index = var_index;
        self.var_headers_layout = layout;
        self.initialized = initialized;
        Ok(self.initialized)
    }

    /// Releases handles, frozen buffers, and cached metadata (`IRSDK.shutdown`).
    pub fn shutdown(&mut self) {
        self.initialized = false;
        self.last_session_info_update = 0;
        self.source = None;
        self.header = None;
        self.var_headers.clear();
        self.var_index.clear();
        self.var_headers_layout = None;
        self.frozen_buffer = None;
        self.session_info_cache.clear();
        self.is_session_info_utf8_cached = None;
        self.workaround_connected_state = 0;
    }

    /// Returns the most recently read header, refreshing from live shared memory when connected.
    pub fn header(&mut self) -> Result<Option<&Header>> {
        self.refresh_live_header()?;
        Ok(self.header.as_ref())
    }

    /// Returns the current `session_info_update` counter.
    pub fn session_info_update(&mut self) -> Result<Option<i32>> {
        self.refresh_live_header()?;
        Ok(self.header.as_ref().map(|h| h.session_info_update))
    }

    pub fn var_headers(&self) -> &[VarHeader] {
        &self.var_headers
    }

    pub fn var_headers_names(&self) -> Vec<&str> {
        self.var_headers.iter().map(|vh| vh.name.as_str()).collect()
    }

    /// Checks whether the simulator is connected, reproducing `pyirsdk`'s 3-state workaround
    /// for brief status drops around session transitions.
    pub fn is_connected(&mut self) -> bool {
        if self.refresh_live_header().is_err() {
            return false;
        }
        let Some(status) = self.header.as_ref().map(|h| h.status) else {
            return false;
        };
        let connected_flag = StatusField::STATUS_CONNECTED.bits() as i32;
        let is_snapshot = matches!(self.source, Some(MemorySource::Snapshot(_)));

        if status == connected_flag {
            self.workaround_connected_state = 0;
        }
        if self.workaround_connected_state == 0 && status != connected_flag {
            self.workaround_connected_state = 1;
        }
        const SESSION_NUM_VAR: &str = "SessionNum"; // recorded-literal: iRacing SDK telemetry key from upstream irsdk.py
        if self.workaround_connected_state == 1 {
            let session_num_missing = matches!(self.get_var(SESSION_NUM_VAR), Ok(None));
            if session_num_missing || is_snapshot {
                self.workaround_connected_state = 2;
            }
        }
        if self.workaround_connected_state == 2
            && matches!(self.get_var(SESSION_NUM_VAR), Ok(Some(_)))
        {
            self.workaround_connected_state = 3;
        }

        self.header.is_some()
            && self.source.is_some()
            && (status == connected_flag || self.workaround_connected_state == 3)
    }

    /// Freezes a consistent copy of the latest telemetry variable buffer.
    ///
    /// On Windows live shared memory, waits for the data-valid event and uses a torn-read retry
    /// loop checking `tick_count` and `tick_count_begin` around the volatile copy.
    pub fn freeze_var_buffer_latest(&mut self) -> Result<()> {
        self.unfreeze_var_buffer_latest();
        self.refresh_live_header()?;

        let header = self.header.as_ref().ok_or(Error::NotInitialized)?;
        let Some(latest_idx) = header.latest_var_buf_index() else {
            return Err(Error::InvalidHeader {
                detail: "no var_buf available to freeze".to_string(),
            });
        };

        let data = match self.source.as_ref().ok_or(Error::NotInitialized)? {
            MemorySource::Snapshot(bytes) => {
                let vb = header
                    .var_buf
                    .get(latest_idx)
                    .ok_or(Error::NotInitialized)?;
                slice_var_buffer(bytes, vb.buf_offset, header.buf_len)?.to_vec()
            }
            #[cfg(windows)]
            MemorySource::Live { .. } => self.freeze_live_var_buffer()?,
        };

        self.frozen_buffer = Some(FrozenBuffer {
            data,
            var_headers: self.var_headers.clone(),
            var_index: self.var_index.clone(),
        });
        Ok(())
    }

    #[cfg(windows)]
    fn freeze_live_var_buffer(&mut self) -> Result<Vec<u8>> {
        let Some(MemorySource::Live { view, event }) = self.source.as_ref() else {
            return Err(Error::NotInitialized);
        };
        let _ = event.wait(32);
        let fresh_header = view.read_header()?;
        let latest = fresh_header
            .latest_var_buf_index()
            .ok_or_else(|| Error::InvalidHeader {
                detail: "no var_buf available to freeze".to_string(),
            })?;
        let (_tick, buf) = view.read_var_buffer_torn_checked(latest, &fresh_header)?;
        let new_layout = (fresh_header.num_vars, fresh_header.var_header_offset);
        let updated_headers =
            if fresh_header.is_initialized() && self.var_headers_layout != Some(new_layout) {
                Some(view.read_var_headers(&fresh_header)?)
            } else {
                None
            };
        if let Some(headers) = updated_headers {
            self.install_var_headers(headers, Some(new_layout));
        }
        self.header = Some(fresh_header);
        Ok(buf)
    }

    /// Releases any previously frozen telemetry buffer.
    pub fn unfreeze_var_buffer_latest(&mut self) {
        self.frozen_buffer = None;
    }

    /// Reads a telemetry variable by name from the frozen buffer (if frozen) or the unfrozen
    /// 2nd-most-recent buffer (matching `pyirsdk`).
    pub fn get_var(&mut self, key: &str) -> Result<Option<VarValue>> {
        if let Some(frozen) = self.frozen_buffer.as_ref() {
            let Some(&idx) = frozen.var_index.get(key) else {
                return Ok(None);
            };
            let Some(vh) = frozen.var_headers.get(idx) else {
                return Ok(None);
            };
            return decode_var(&frozen.data, 0, vh).map(Some);
        }

        self.refresh_live_header()?;
        let Some(&idx) = self.var_index.get(key) else {
            return Ok(None);
        };
        let Some(vh) = self.var_headers.get(idx).cloned() else {
            return Ok(None);
        };

        let header = self.header.as_ref().ok_or(Error::NotInitialized)?;
        let Some(buf_idx) = header.unfrozen_var_buf_index() else {
            return Ok(None);
        };

        match self.source.as_ref().ok_or(Error::NotInitialized)? {
            MemorySource::Snapshot(bytes) => {
                let vb = header.var_buf.get(buf_idx).ok_or(Error::NotInitialized)?;
                let buf_offset =
                    usize::try_from(vb.buf_offset).map_err(|_| Error::InvalidHeader {
                        detail: format!("negative var_buf.buf_offset: {}", vb.buf_offset),
                    })?;
                decode_var(bytes, buf_offset, &vh).map(Some)
            }
            #[cfg(windows)]
            MemorySource::Live { view, .. } => {
                let (_tick, buf) = view.read_var_buffer_torn_checked(buf_idx, header)?;
                decode_var(&buf, 0, &vh).map(Some)
            }
        }
    }

    /// Returns whether the current session info declares `Encoding: UTF8`.
    pub fn is_session_info_utf8(&mut self) -> Result<bool> {
        if !self.initialized {
            return Ok(false);
        }
        if let Some(cached) = self.is_session_info_utf8_cached {
            return Ok(cached);
        }
        let raw = self.read_session_info_bytes()?;
        let utf8 = is_session_info_utf8(&raw);
        self.is_session_info_utf8_cached = Some(utf8);
        Ok(utf8)
    }

    /// Reads and caches a top-level YAML session-info section by `key`, matching `IRSDK._get_session_info`.
    pub fn get_session_info(&mut self, key: &str) -> Result<Option<YamlValue>> {
        if !self.initialized {
            return Ok(None);
        }
        self.refresh_live_header()?;
        let current_update = self.header.as_ref().map_or(0, |h| h.session_info_update);

        if self.last_session_info_update < current_update {
            self.last_session_info_update = current_update;
            for entry in self.session_info_cache.values_mut() {
                if let Some(prev) = entry.data.take() {
                    entry.data_last = Some(prev);
                }
            }
        }

        if let Some(existing) = self.session_info_cache.get(key)
            && let Some(data) = existing.data.as_ref()
        {
            return Ok(Some(data.clone()));
        }

        let session_bytes = self.read_session_info_bytes()?;
        let section_opt = crate::yaml_parser::extract_section_bytes(&session_bytes, key);

        let entry = self.session_info_cache.entry(key.to_string()).or_default();
        let Some(section_bytes) = section_opt else {
            // Upstream IRSDK._parse_yaml returns data_last without assigning session_data['data'],
            // so _get_session_info returns None when a section disappears.
            return Ok(None);
        };
        if section_bytes.is_empty() {
            return Ok(None);
        }

        if entry.data_binary.as_deref() == Some(section_bytes)
            && let Some(prev) = entry.data_last.clone()
        {
            entry.data = Some(prev.clone());
            return Ok(Some(prev));
        }
        entry.data_binary = Some(section_bytes.to_vec());

        let parsed = parse_yaml_section(&session_bytes, key)?;
        if let Some(val) = parsed {
            if val.is_truthy() {
                entry.update = Some(self.last_session_info_update);
                entry.data = Some(val.clone());
                return Ok(Some(val));
            }
            if let Some(prev) = entry.data_last.clone() {
                entry.data = Some(prev.clone());
                return Ok(Some(prev));
            }
            entry.data = Some(val.clone());
            return Ok(Some(val));
        }

        Ok(entry.data.clone())
    }

    /// Returns the `session_info_update` value at which `key` was last parsed (`IRSDK.get_session_info_update_by_key`).
    pub fn get_session_info_update_by_key(&self, key: &str) -> Option<i32> {
        self.session_info_cache.get(key).and_then(|e| e.update)
    }

    /// Formats the raw decoded session info followed by sorted `name` + value telemetry lines,
    /// matching `IRSDK.parse_to` without writing to disk.
    pub fn parse_to_string(&mut self) -> Result<String> {
        if !self.initialized {
            return Ok(String::new());
        }
        let session_bytes = self.read_session_info_bytes()?;
        let is_utf8 = self.is_session_info_utf8()?;
        let mut output = decode_session_info_raw(&session_bytes, is_utf8);

        let mut names: Vec<String> = self.var_headers.iter().map(|vh| vh.name.clone()).collect();
        names.sort_by_key(|a| a.to_lowercase());

        let mut lines = Vec::with_capacity(names.len());
        for name in &names {
            if let Some(val) = self.get_var(name)? {
                lines.push(format!("{name:32}{}", format_var_value_for_dump(&val)));
            }
        }
        output.push_str(&lines.join("\n"));
        Ok(output)
    }

    /// Writes the raw decoded session info followed by sorted `name` + value telemetry lines to `to_file`,
    /// matching `IRSDK.parse_to`.
    pub fn parse_to(&mut self, to_file: impl AsRef<Path>) -> Result<()> {
        if !self.initialized {
            return Ok(());
        }
        let output = self.parse_to_string()?;
        fs::write(to_file, output)?;
        Ok(())
    }

    #[cfg(windows)]
    fn install_var_headers(&mut self, headers: Vec<VarHeader>, layout: Option<(i32, i32)>) {
        let mut index = HashMap::with_capacity(headers.len());
        for (i, vh) in headers.iter().enumerate() {
            index.insert(vh.name.clone(), i);
        }
        self.var_headers = headers;
        self.var_index = index;
        self.var_headers_layout = layout;
    }

    fn refresh_live_header(&mut self) -> Result<()> {
        #[cfg(windows)]
        if let Some(MemorySource::Live { view, .. }) = self.source.as_ref() {
            let fresh = view.read_header()?;
            let new_layout = (fresh.num_vars, fresh.var_header_offset);
            let updated_headers =
                if fresh.is_initialized() && self.var_headers_layout != Some(new_layout) {
                    Some(view.read_var_headers(&fresh)?)
                } else {
                    None
                };
            if let Some(headers) = updated_headers {
                self.install_var_headers(headers, Some(new_layout));
            }
            self.header = Some(fresh);
        }
        Ok(())
    }

    fn read_session_info_bytes(&self) -> Result<Vec<u8>> {
        let header = self.header.as_ref().ok_or(Error::NotInitialized)?;
        match self.source.as_ref().ok_or(Error::NotInitialized)? {
            MemorySource::Snapshot(bytes) => Ok(header.session_info_slice(bytes)?.to_vec()),
            #[cfg(windows)]
            MemorySource::Live { view, .. } => view.read_session_info(header),
        }
    }

    // --- Windows broadcast commands ---

    #[cfg(windows)]
    pub fn cam_switch_pos(&mut self, position: i32, group: i32, camera: i32) -> Result<bool> {
        self.broadcast
            .send(BroadcastPayload::cam_switch_pos(position, group, camera))
    }

    #[cfg(windows)]
    pub fn cam_switch_num(&mut self, car_number: &str, group: i32, camera: i32) -> Result<bool> {
        let payload = BroadcastPayload::cam_switch_num(car_number, group, camera)?;
        self.broadcast.send(payload)
    }

    #[cfg(windows)]
    pub fn cam_set_state(&mut self, camera_state: CameraState) -> Result<bool> {
        self.broadcast
            .send(BroadcastPayload::cam_set_state(camera_state))
    }

    #[cfg(windows)]
    pub fn replay_set_play_speed(&mut self, speed: i32, slow_motion: bool) -> Result<bool> {
        self.broadcast
            .send(BroadcastPayload::replay_set_play_speed(speed, slow_motion))
    }

    #[cfg(windows)]
    pub fn replay_set_play_position(
        &mut self,
        pos_mode: RpyPosMode,
        frame_num: i32,
    ) -> Result<bool> {
        self.broadcast
            .send(BroadcastPayload::replay_set_play_position(
                pos_mode, frame_num,
            ))
    }

    #[cfg(windows)]
    pub fn replay_search(&mut self, search_mode: RpySrchMode) -> Result<bool> {
        self.broadcast
            .send(BroadcastPayload::replay_search(search_mode))
    }

    #[cfg(windows)]
    pub fn replay_set_state(&mut self, state_mode: RpyStateMode) -> Result<bool> {
        self.broadcast
            .send(BroadcastPayload::replay_set_state(state_mode))
    }

    #[cfg(windows)]
    pub fn reload_all_textures(&mut self) -> Result<bool> {
        self.broadcast.send(BroadcastPayload::reload_all_textures())
    }

    #[cfg(windows)]
    pub fn reload_texture(&mut self, car_idx: i32) -> Result<bool> {
        self.broadcast
            .send(BroadcastPayload::reload_texture(car_idx))
    }

    #[cfg(windows)]
    pub fn chat_command(&mut self, mode: ChatCommandMode) -> Result<bool> {
        self.broadcast.send(BroadcastPayload::chat_command(mode))
    }

    #[cfg(windows)]
    pub fn chat_command_macro(&mut self, macro_num: i32) -> Result<bool> {
        self.broadcast
            .send(BroadcastPayload::chat_command_macro(macro_num))
    }

    #[cfg(windows)]
    pub fn pit_command(&mut self, mode: PitCommandMode, var: i32) -> Result<bool> {
        self.broadcast
            .send(BroadcastPayload::pit_command(mode, var))
    }

    #[cfg(windows)]
    pub fn telem_command(&mut self, mode: TelemCommandMode) -> Result<bool> {
        self.broadcast.send(BroadcastPayload::telem_command(mode))
    }

    #[cfg(windows)]
    pub fn ffb_command(&mut self, mode: FfbCommandMode, value: f64) -> Result<bool> {
        self.broadcast
            .send(BroadcastPayload::ffb_command(mode, value))
    }

    #[cfg(windows)]
    pub fn replay_search_session_time(
        &mut self,
        session_num: i32,
        session_time_ms: i32,
    ) -> Result<bool> {
        self.broadcast
            .send(BroadcastPayload::replay_search_session_time(
                session_num,
                session_time_ms,
            ))
    }

    #[cfg(windows)]
    pub fn video_capture(&mut self, mode: VideoCaptureMode) -> Result<bool> {
        self.broadcast.send(BroadcastPayload::video_capture(mode))
    }
}

fn slice_var_buffer(data: &[u8], buf_offset: i32, buf_len: i32) -> Result<&[u8]> {
    let start = usize::try_from(buf_offset).map_err(|_| Error::InvalidHeader {
        detail: format!("negative var_buf.buf_offset: {buf_offset}"),
    })?;
    let len = usize::try_from(buf_len).map_err(|_| Error::InvalidHeader {
        detail: format!("negative header.buf_len: {buf_len}"),
    })?;
    let end = start.checked_add(len).ok_or(Error::OutOfBounds {
        context: "var_buf slice",
        offset: start,
        len,
        available: data.len(),
    })?;
    data.get(start..end).ok_or(Error::OutOfBounds {
        context: "var_buf slice",
        offset: start,
        len,
        available: data.len(),
    })
}

fn format_py_byte(b: u8) -> String {
    match b {
        b'\\' => r"b'\\'".to_string(),
        b'\'' => r#"b"'""#.to_string(),
        b'\t' => r"b'\t'".to_string(),
        b'\n' => r"b'\n'".to_string(),
        b'\r' => r"b'\r'".to_string(),
        0x20..=0x7E => format!("b'{}'", char::from(b)),
        other => format!("b'\\x{other:02x}'"),
    }
}

fn format_py_bool(b: bool) -> &'static str {
    if b { "True" } else { "False" }
}

fn format_py_float(v: f64) -> String {
    if v.is_nan() {
        return "nan".to_string();
    }
    if v.is_infinite() {
        return if v.is_sign_negative() {
            "-inf".to_string()
        } else {
            "inf".to_string()
        };
    }
    if v == 0.0 {
        return if v.is_sign_negative() {
            "-0.0".to_string()
        } else {
            "0.0".to_string()
        };
    }

    // Match CPython's shortest round-half-to-even representation: Rust's `{v:e}`
    // breaks exact midpoint ties away from zero, whereas `{v:.*e}` rounds ties to even.
    let sci = format!("{v:e}");
    let even_sci = match sci.split_once('e') {
        Some((mant, _)) => {
            let sig_digits = mant.bytes().filter(u8::is_ascii_digit).count();
            if sig_digits > 0 {
                let cand = format!("{v:.*e}", sig_digits - 1);
                if cand.parse::<f64>().ok() == Some(v) {
                    cand
                } else {
                    sci
                }
            } else {
                sci
            }
        }
        None => sci,
    };

    let Some((raw_mant, exp_str)) = even_sci.split_once('e') else {
        return even_sci;
    };
    let (neg, unsigned_mant) = match raw_mant.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, raw_mant),
    };
    let Ok(exp) = exp_str.parse::<i32>() else {
        return even_sci;
    };

    let mut digits: String = unsigned_mant.chars().filter(char::is_ascii_digit).collect();
    while digits.len() > 1 && digits.ends_with('0') {
        digits.pop();
    }

    let abs = v.abs();
    let sign_prefix = if neg { "-" } else { "" };
    if !(1e-4..1e16).contains(&abs) {
        let formatted_mant = if digits.len() == 1 {
            digits
        } else {
            let (first, rest) = digits.split_at(1);
            format!("{first}.{rest}")
        };
        let (exp_sign, exp_abs) = if exp < 0 {
            ('-', exp.unsigned_abs())
        } else {
            ('+', exp.unsigned_abs())
        };
        return format!("{sign_prefix}{formatted_mant}e{exp_sign}{exp_abs:02}");
    }

    let dot_pos = 1 + exp;
    if dot_pos <= 0 {
        let zeros = "0".repeat(usize::try_from(-dot_pos).unwrap_or(0));
        format!("{sign_prefix}0.{zeros}{digits}")
    } else {
        let dot_usize = usize::try_from(dot_pos).unwrap_or(0);
        if dot_usize >= digits.len() {
            let zeros = "0".repeat(dot_usize - digits.len());
            format!("{sign_prefix}{digits}{zeros}.0")
        } else {
            let (int_part, frac_part) = digits.split_at(dot_usize);
            format!("{sign_prefix}{int_part}.{frac_part}")
        }
    }
}

fn format_py_list(items: impl IntoIterator<Item = String>) -> String {
    let joined: Vec<String> = items.into_iter().collect();
    format!("[{}]", joined.join(", "))
}

fn format_var_value_for_dump(val: &VarValue) -> String {
    match val {
        VarValue::Char(b) => format_py_byte(*b),
        VarValue::Bool(b) => format_py_bool(*b).to_string(),
        VarValue::Int(v) => v.to_string(),
        VarValue::BitField(v) => v.to_string(),
        VarValue::Float(v) => format_py_float(f64::from(*v)),
        VarValue::Double(v) => format_py_float(*v),
        VarValue::CharArray(v) => format_py_list(v.iter().map(|&b| format_py_byte(b))),
        VarValue::BoolArray(v) => format_py_list(v.iter().map(|&b| format_py_bool(b).to_string())),
        VarValue::IntArray(v) => format_py_list(v.iter().map(ToString::to_string)),
        VarValue::BitFieldArray(v) => format_py_list(v.iter().map(ToString::to_string)),
        VarValue::FloatArray(v) => format_py_list(v.iter().map(|&f| format_py_float(f64::from(f)))),
        VarValue::DoubleArray(v) => format_py_list(v.iter().map(|&d| format_py_float(d))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constants::{HEADER_SIZE, VAR_HEADER_SIZE};
    use crate::value::VarType;

    fn build_min_snapshot(
        status: i32,
        session_info_update: i32,
        session_info: &[u8],
        vars: &[(&str, VarType, i32)],
        sample_bytes: &[u8],
    ) -> Vec<u8> {
        let var_header_offset = HEADER_SIZE;
        let var_headers_len = vars.len() * VAR_HEADER_SIZE;
        let session_info_offset = var_header_offset + var_headers_len;
        let buf_offset = session_info_offset + session_info.len();
        let buf_len = sample_bytes.len();

        let mut data = vec![0u8; buf_offset + buf_len];
        let write_i32 = |buf: &mut [u8], off: usize, val: i32| {
            buf[off..off + 4].copy_from_slice(&val.to_le_bytes());
        };
        write_i32(&mut data, 0, 2); // version
        write_i32(&mut data, 4, status);
        write_i32(&mut data, 8, 60); // tick_rate
        write_i32(&mut data, 12, session_info_update);
        write_i32(&mut data, 16, session_info.len() as i32);
        write_i32(&mut data, 20, session_info_offset as i32);
        write_i32(&mut data, 24, vars.len() as i32);
        write_i32(&mut data, 28, var_header_offset as i32);
        write_i32(&mut data, 32, 1); // num_buf
        write_i32(&mut data, 36, buf_len as i32);
        write_i32(&mut data, 40, 10); // cur_buf_tick_count
        // var_buf[0]
        write_i32(&mut data, 48, 10);
        write_i32(&mut data, 52, buf_offset as i32);
        write_i32(&mut data, 56, 10);

        for (i, &(name, vtype, off)) in vars.iter().enumerate() {
            let base = var_header_offset + i * VAR_HEADER_SIZE;
            write_i32(&mut data, base, vtype.as_raw());
            write_i32(&mut data, base + 4, off);
            write_i32(&mut data, base + 8, 1);
            data[base + 16..base + 16 + name.len()].copy_from_slice(name.as_bytes());
        }
        data[session_info_offset..session_info_offset + session_info.len()]
            .copy_from_slice(session_info);
        data[buf_offset..buf_offset + buf_len].copy_from_slice(sample_bytes);
        data
    }

    #[test]
    fn disappearing_cached_section_returns_none_after_update() {
        let snap_v1 = build_min_snapshot(
            1,
            1,
            b"---\nWeekendInfo:\n TrackName: spa\n\nDriverInfo:\n DriverCarIdx: 0\n\n",
            &[("SessionNum", VarType::Int, 0)],
            &1i32.to_le_bytes(),
        );
        let snap_v2 = build_min_snapshot(
            1,
            2,
            b"---\nDriverInfo:\n DriverCarIdx: 0\n\n",
            &[("SessionNum", VarType::Int, 0)],
            &1i32.to_le_bytes(),
        );

        let mut sdk = IrSdk::new();
        assert!(sdk.startup_from_bytes(snap_v1).unwrap());
        assert!(sdk.get_session_info("WeekendInfo").unwrap().is_some());
        assert_eq!(sdk.get_session_info_update_by_key("WeekendInfo"), Some(1));

        // Simulate a live header + shared-memory update where WeekendInfo disappears.
        sdk.header = Some(Header::parse(&snap_v2).unwrap());
        sdk.source = Some(MemorySource::Snapshot(snap_v2));

        assert_eq!(sdk.get_session_info("WeekendInfo").unwrap(), None);
        assert!(sdk.get_session_info("DriverInfo").unwrap().is_some());
    }

    #[test]
    fn frozen_buffer_keeps_frozen_var_headers_after_layout_change() {
        let mut sample = Vec::new();
        sample.extend_from_slice(&42.5f32.to_le_bytes()); // offset 0
        sample.extend_from_slice(&99.0f32.to_le_bytes()); // offset 4
        let snap = build_min_snapshot(
            1,
            1,
            b"---\nWeekendInfo:\n TrackName: test\n\n",
            &[("Speed", VarType::Float, 0)],
            &sample,
        );

        let mut sdk = IrSdk::new();
        assert!(sdk.startup_from_bytes(snap).unwrap());
        sdk.freeze_var_buffer_latest().unwrap();

        // Simulate a live layout change moving Speed from offset 0 to offset 4 while frozen.
        sdk.var_headers[0].offset = 4;

        // While frozen, Speed must still decode from offset 0 (42.5), not offset 4 (99.0).
        assert_eq!(sdk.get_var("Speed").unwrap(), Some(VarValue::Float(42.5)));

        // After unfreezing, Speed uses the updated live layout (offset 4 -> 99.0).
        sdk.unfreeze_var_buffer_latest();
        assert_eq!(sdk.get_var("Speed").unwrap(), Some(VarValue::Float(99.0)));
    }

    #[test]
    fn is_connected_does_not_treat_var_read_error_as_missing_session_num() {
        let mut snap = build_min_snapshot(
            0, // disconnected status
            1,
            b"---\nWeekendInfo:\n TrackName: test\n\n",
            &[("SessionNum", VarType::Int, 0)],
            &1i32.to_le_bytes(),
        );
        // Truncate the sample payload so reading SessionNum returns Err instead of Ok(None).
        snap.truncate(snap.len() - 2);

        let mut sdk = IrSdk::new();
        assert!(sdk.startup_from_bytes(snap).unwrap());
        // With is_snapshot == true, state advances 0 -> 1 -> 2, and SessionNum Err must NOT reach 3.
        assert!(!sdk.is_connected());
        assert_eq!(sdk.workaround_connected_state, 2);
    }

    #[test]
    fn format_py_float_matches_python_repr_thresholds() {
        assert_eq!(format_py_float(0.0), "0.0");
        assert_eq!(format_py_float(-0.0), "-0.0");
        assert_eq!(format_py_float(f64::NAN), "nan");
        assert_eq!(format_py_float(f64::INFINITY), "inf");
        assert_eq!(format_py_float(f64::NEG_INFINITY), "-inf");
        assert_eq!(format_py_float(1e-4), "0.0001");
        assert_eq!(format_py_float(1e-5), "1e-05");
        assert_eq!(format_py_float(-1.25e-5), "-1.25e-05");
        assert_eq!(format_py_float(5e-324), "5e-324");
        assert_eq!(format_py_float(1e16), "1e+16");
        assert_eq!(format_py_float(-1e16), "-1e+16");
        assert_eq!(
            format_py_float(9_999_999_999_999_998.0),
            "9999999999999998.0"
        );
        assert_eq!(format_py_float(4.0), "4.0");
        assert_eq!(
            format_py_float(f64::from(590.6114_f32)),
            "590.6113891601562"
        );
    }
}
