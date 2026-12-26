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
    frozen_buffer: Option<Vec<u8>>,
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

        let snapshot = match self.source.as_ref().ok_or(Error::NotInitialized)? {
            MemorySource::Snapshot(bytes) => {
                let vb = header
                    .var_buf
                    .get(latest_idx)
                    .ok_or(Error::NotInitialized)?;
                slice_var_buffer(bytes, vb.buf_offset, header.buf_len)?.to_vec()
            }
            #[cfg(windows)]
            MemorySource::Live { view, event } => {
                let _ = event.wait(32);
                let fresh_header = view.read_header()?;
                let latest =
                    fresh_header
                        .latest_var_buf_index()
                        .ok_or_else(|| Error::InvalidHeader {
                            detail: "no var_buf available to freeze".to_string(),
                        })?;
                let (_tick, buf) = view.read_var_buffer_torn_checked(latest, &fresh_header)?;
                self.header = Some(fresh_header);
                buf
            }
        };

        self.frozen_buffer = Some(snapshot);
        Ok(())
    }

    /// Releases any previously frozen telemetry buffer.
    pub fn unfreeze_var_buffer_latest(&mut self) {
        self.frozen_buffer = None;
    }

    /// Reads a telemetry variable by name from the frozen buffer (if frozen) or the unfrozen
    /// 2nd-most-recent buffer (matching `pyirsdk`).
    pub fn get_var(&mut self, key: &str) -> Result<Option<VarValue>> {
        self.refresh_live_header()?;
        let Some(&idx) = self.var_index.get(key) else {
            return Ok(None);
        };
        let Some(vh) = self.var_headers.get(idx).cloned() else {
            return Ok(None);
        };

        if let Some(frozen) = self.frozen_buffer.as_deref() {
            return decode_var(frozen, 0, &vh).map(Some);
        }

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

    fn refresh_live_header(&mut self) -> Result<()> {
        #[cfg(windows)]
        if let Some(MemorySource::Live { view, .. }) = self.source.as_ref() {
            let fresh = view.read_header()?;
            let new_layout = (fresh.num_vars, fresh.var_header_offset);
            if fresh.is_initialized() && self.var_headers_layout != Some(new_layout) {
                let headers = view.read_var_headers(&fresh)?;
                let mut index = HashMap::with_capacity(headers.len());
                for (i, vh) in headers.iter().enumerate() {
                    index.insert(vh.name.clone(), i);
                }
                self.var_headers = headers;
                self.var_index = index;
                self.var_headers_layout = Some(new_layout);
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
    let s = format!("{v}");
    if !s.contains('.') && !s.contains('e') && !s.contains('E') {
        format!("{s}.0")
    } else {
        s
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
