#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use pyirsdk::{
    BroadcastMsg, BroadcastPayload, CameraState, DISK_SUB_HEADER_OFFSET, DISK_SUB_HEADER_SIZE,
    Error, FfbCommandMode, HEADER_BASE_SIZE, HEADER_SIZE, Header, Ibt, IrSdk, MAX_BUFS, RpyPosMode,
    StatusField, VAR_BUFFER_SIZE, VAR_HEADER_SIZE, VarType, VarValue, YamlValue, pad_car_num,
    yaml_parser::parse_yaml_section,
};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempFileGuard {
    path: PathBuf,
}

impl TempFileGuard {
    fn new(prefix: &str, ext: &str) -> Self {
        let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("pyirsdk_rs_{prefix}_{pid}_{id}.{ext}"));
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[derive(Clone)]
struct VarSpec {
    var_type: VarType,
    count: i32,
    count_as_time: bool,
    name: Vec<u8>,
    desc: Vec<u8>,
    unit: Vec<u8>,
}

impl VarSpec {
    fn new(var_type: VarType, count: i32, name: &str, desc: &str, unit: &str) -> Self {
        Self {
            var_type,
            count,
            count_as_time: false,
            name: name.as_bytes().to_vec(),
            desc: desc.as_bytes().to_vec(),
            unit: unit.as_bytes().to_vec(),
        }
    }

    fn with_raw_unit(mut self, unit: &[u8]) -> Self {
        self.unit = unit.to_vec();
        self
    }

    fn with_raw_desc(mut self, desc: &[u8]) -> Self {
        self.desc = desc.to_vec();
        self
    }

    fn with_count_as_time(mut self, flag: bool) -> Self {
        self.count_as_time = flag;
        self
    }

    fn byte_len(&self) -> usize {
        let c = usize::try_from(self.count).unwrap_or(0);
        c.saturating_mul(self.var_type.byte_size())
    }
}

struct SyntheticBuilder {
    version: i32,
    status: i32,
    tick_rate: i32,
    session_info_update: i32,
    cur_buf_tick_count: i32,
    cur_buf: u8,
    vars: Vec<VarSpec>,
    session_info: Vec<u8>,
    session_start_date: u64,
    session_start_time: f64,
    session_end_time: f64,
    session_lap_count: i32,
}

impl Default for SyntheticBuilder {
    fn default() -> Self {
        Self {
            version: 2,
            status: StatusField::STATUS_CONNECTED.bits() as i32,
            tick_rate: 60,
            session_info_update: 1,
            cur_buf_tick_count: 100,
            cur_buf: 0,
            vars: Vec::new(),
            session_info: Vec::new(),
            session_start_date: 1_750_000_000,
            session_start_time: 12.5,
            session_end_time: 180.75,
            session_lap_count: 5,
        }
    }
}

impl SyntheticBuilder {
    fn new() -> Self {
        Self::default()
    }

    fn status(mut self, status: i32) -> Self {
        self.status = status;
        self
    }

    fn session_info_update(mut self, update: i32) -> Self {
        self.session_info_update = update;
        self
    }

    fn add_var(mut self, spec: VarSpec) -> Self {
        self.vars.push(spec);
        self
    }

    fn session_info(mut self, bytes: impl Into<Vec<u8>>) -> Self {
        self.session_info = bytes.into();
        self
    }

    fn compute_layout(&self) -> (Vec<usize>, usize) {
        let mut offsets = Vec::with_capacity(self.vars.len());
        let mut cur = 0usize;
        for spec in &self.vars {
            offsets.push(cur);
            cur += spec.byte_len();
        }
        (offsets, cur)
    }

    fn write_var_headers(&self, buf: &mut Vec<u8>, offsets: &[usize]) {
        for (spec, &rel_off) in self.vars.iter().zip(offsets.iter()) {
            let mut entry = [0u8; VAR_HEADER_SIZE];
            write_i32_le(&mut entry, 0, spec.var_type.as_raw());
            write_i32_le(&mut entry, 4, rel_off as i32);
            write_i32_le(&mut entry, 8, spec.count);
            entry[12] = u8::from(spec.count_as_time);
            copy_fixed(&mut entry[16..48], &spec.name);
            copy_fixed(&mut entry[48..112], &spec.desc);
            copy_fixed(&mut entry[112..144], &spec.unit);
            buf.extend_from_slice(&entry);
        }
    }

    fn write_header(&self, buf: &mut [u8], layout: &HeaderLayout<'_>) {
        write_i32_le(buf, 0, self.version);
        write_i32_le(buf, 4, self.status);
        write_i32_le(buf, 8, self.tick_rate);
        write_i32_le(buf, 12, self.session_info_update);
        write_i32_le(buf, 16, layout.session_info_len);
        write_i32_le(buf, 20, layout.session_info_offset);
        write_i32_le(buf, 24, self.vars.len() as i32);
        write_i32_le(buf, 28, layout.var_header_offset);
        write_i32_le(buf, 32, layout.num_buf);
        write_i32_le(buf, 36, layout.buf_len);
        write_i32_le(buf, 40, self.cur_buf_tick_count);
        buf[44] = self.cur_buf;

        for (i, &(tick_count, buf_offset, tick_count_begin)) in layout.var_bufs.iter().enumerate() {
            let base = HEADER_BASE_SIZE + i * VAR_BUFFER_SIZE;
            write_i32_le(buf, base, tick_count);
            write_i32_le(buf, base + 4, buf_offset);
            write_i32_le(buf, base + 8, tick_count_begin);
        }
    }

    /// Builds a valid `.ibt` image containing `records` (each row length must equal computed `buf_len`).
    fn build_ibt(&self, records: &[Vec<u8>], tick_count: i32) -> Vec<u8> {
        let (offsets, buf_len) = self.compute_layout();
        let mut out = vec![0u8; DISK_SUB_HEADER_OFFSET + DISK_SUB_HEADER_SIZE];

        let var_header_offset = out.len();
        self.write_var_headers(&mut out, &offsets);

        let session_info_offset = out.len();
        out.extend_from_slice(&self.session_info);
        let session_info_len = self.session_info.len();

        let data_offset = out.len();
        for row in records {
            assert_eq!(row.len(), buf_len, "row length must match computed buf_len");
            out.extend_from_slice(row);
        }

        let var_bufs = [(tick_count, data_offset as i32, 0)];
        self.write_header(
            &mut out,
            &HeaderLayout {
                session_info_offset: session_info_offset as i32,
                session_info_len: session_info_len as i32,
                var_header_offset: var_header_offset as i32,
                num_buf: 1,
                buf_len: buf_len as i32,
                var_bufs: &var_bufs,
            },
        );

        write_u64_le(&mut out, DISK_SUB_HEADER_OFFSET, self.session_start_date);
        write_f64_le(
            &mut out,
            DISK_SUB_HEADER_OFFSET + 8,
            self.session_start_time,
        );
        write_f64_le(&mut out, DISK_SUB_HEADER_OFFSET + 16, self.session_end_time);
        write_i32_le(
            &mut out,
            DISK_SUB_HEADER_OFFSET + 24,
            self.session_lap_count,
        );
        write_i32_le(&mut out, DISK_SUB_HEADER_OFFSET + 28, records.len() as i32);

        out
    }

    /// Builds a multi-buffer `IRSDK` snapshot image.
    fn build_snapshot(&self, buffers: &[(i32, i32, Vec<u8>)]) -> Vec<u8> {
        let (offsets, buf_len) = self.compute_layout();
        let mut out = vec![0u8; HEADER_SIZE];

        let var_header_offset = out.len();
        self.write_var_headers(&mut out, &offsets);

        let session_info_offset = out.len();
        out.extend_from_slice(&self.session_info);
        let session_info_len = self.session_info.len();

        let mut vb_descs = Vec::with_capacity(buffers.len());
        for (tick_count, tick_count_begin, row) in buffers {
            assert_eq!(row.len(), buf_len, "buffer row length must match buf_len");
            let buf_offset = out.len() as i32;
            out.extend_from_slice(row);
            vb_descs.push((*tick_count, buf_offset, *tick_count_begin));
        }

        self.write_header(
            &mut out,
            &HeaderLayout {
                session_info_offset: session_info_offset as i32,
                session_info_len: session_info_len as i32,
                var_header_offset: var_header_offset as i32,
                num_buf: buffers.len() as i32,
                buf_len: buf_len as i32,
                var_bufs: &vb_descs,
            },
        );

        out
    }
}

struct HeaderLayout<'a> {
    session_info_offset: i32,
    session_info_len: i32,
    var_header_offset: i32,
    num_buf: i32,
    buf_len: i32,
    var_bufs: &'a [(i32, i32, i32)], // (tick_count, buf_offset, tick_count_begin)
}

fn write_i32_le(buf: &mut [u8], offset: usize, val: i32) {
    buf[offset..offset + 4].copy_from_slice(&val.to_le_bytes());
}

fn write_u64_le(buf: &mut [u8], offset: usize, val: u64) {
    buf[offset..offset + 8].copy_from_slice(&val.to_le_bytes());
}

fn write_f64_le(buf: &mut [u8], offset: usize, val: f64) {
    buf[offset..offset + 8].copy_from_slice(&val.to_le_bytes());
}

fn copy_fixed(dst: &mut [u8], src: &[u8]) {
    let n = dst.len().min(src.len());
    dst[..n].copy_from_slice(&src[..n]);
}

#[test]
fn multi_buffer_selection_and_freeze_unfreeze() {
    let builder = SyntheticBuilder::new()
        .add_var(VarSpec::new(VarType::Int, 1, "TickVal", "Tick value", ""))
        .session_info(b"---\nWeekendInfo:\n TrackName: test\n\n".to_vec());

    let buffers = vec![
        (100, 99, 1000i32.to_le_bytes().to_vec()),
        (300, 299, 3000i32.to_le_bytes().to_vec()),
        (200, 199, 2000i32.to_le_bytes().to_vec()),
    ];
    let snapshot = builder.build_snapshot(&buffers);

    let header = Header::parse(&snapshot).expect("valid snapshot header");
    assert_eq!(header.latest_var_buf_index(), Some(1));
    assert_eq!(header.unfrozen_var_buf_index(), Some(2));
    assert_eq!(header.sorted_var_buf_indices(), vec![1, 2, 0]);

    let mut sdk = IrSdk::new();
    assert!(
        sdk.startup_from_bytes(snapshot)
            .expect("startup_from_bytes should succeed")
    );
    assert!(sdk.is_initialized());

    // Unfrozen reads come from 2nd-most-recent buffer (tick 200 -> 2000).
    assert_eq!(
        sdk.get_var("TickVal").expect("read TickVal"),
        Some(VarValue::Int(2000))
    );

    // Freeze switches reads to the most-recent buffer (tick 300 -> 3000).
    sdk.freeze_var_buffer_latest().expect("freeze latest");
    assert_eq!(
        sdk.get_var("TickVal").expect("read frozen TickVal"),
        Some(VarValue::Int(3000))
    );

    // Unfreeze reverts reads back to 2nd-most-recent buffer (tick 200 -> 2000).
    sdk.unfreeze_var_buffer_latest();
    assert_eq!(
        sdk.get_var("TickVal").expect("read unfrozen TickVal"),
        Some(VarValue::Int(2000))
    );
}

#[test]
fn all_var_types_scalar_array_count_as_time_and_latin1_headers() {
    let builder = SyntheticBuilder::new()
        .add_var(VarSpec::new(
            VarType::Char,
            1,
            "CharScalar",
            "Single char",
            "",
        ))
        .add_var(
            VarSpec::new(VarType::Char, 3, "CharArr", "Char array", "").with_count_as_time(true),
        )
        .add_var(VarSpec::new(VarType::Bool, 1, "BoolScalar", "Flag", ""))
        .add_var(VarSpec::new(VarType::Bool, 4, "BoolArr", "Flags", ""))
        .add_var(VarSpec::new(VarType::Int, 1, "IntScalar", "Gear", ""))
        .add_var(VarSpec::new(VarType::Int, 3, "IntArr", "Ints", ""))
        .add_var(VarSpec::new(
            VarType::BitField,
            1,
            "BitsScalar",
            "Session flags",
            "",
        ))
        .add_var(VarSpec::new(
            VarType::BitField,
            3,
            "BitsArr",
            "Bit arrays",
            "",
        ))
        .add_var(
            VarSpec::new(VarType::Float, 1, "TrackTemp", "", "")
                .with_raw_desc(b"Temperatur \xDCber")
                .with_raw_unit(b"\xB0C"),
        )
        .add_var(
            VarSpec::new(VarType::Float, 4, "FloatArr", "Tire temps", "C")
                .with_count_as_time(false),
        )
        .add_var(VarSpec::new(
            VarType::Double,
            1,
            "DoubleScalar",
            "SessionTime",
            "s",
        ))
        .add_var(
            VarSpec::new(VarType::Double, 3, "DoubleArr", "Double array", "s")
                .with_count_as_time(true),
        )
        .session_info(b"---\nWeekendInfo:\n TrackName: types\n\n".to_vec());

    let mut row = Vec::new();
    row.push(b'Z');
    row.extend_from_slice(b"abc");
    row.push(1);
    row.extend_from_slice(&[1, 0, 1, 0]);
    row.extend_from_slice(&(-42i32).to_le_bytes());
    for v in [10i32, -20, 30] {
        row.extend_from_slice(&v.to_le_bytes());
    }
    row.extend_from_slice(&0xDEADBEEFu32.to_le_bytes());
    for v in [1u32, 2, 0x8000_0000] {
        row.extend_from_slice(&v.to_le_bytes());
    }
    row.extend_from_slice(&36.5f32.to_le_bytes());
    for v in [1.25f32, 2.5, 3.75, 4.0] {
        row.extend_from_slice(&v.to_le_bytes());
    }
    row.extend_from_slice(&123.456789f64.to_le_bytes());
    for v in [1.0f64, 2.5, -3.25] {
        row.extend_from_slice(&v.to_le_bytes());
    }

    let bytes = builder.build_ibt(&[row], 77);
    let ibt = Ibt::from_bytes(bytes).expect("valid ibt");

    assert_eq!(
        ibt.get(0, "CharScalar").expect("ok"),
        Some(VarValue::Char(b'Z'))
    );
    assert_eq!(
        ibt.get(0, "CharArr").expect("ok"),
        Some(VarValue::CharArray(b"abc".to_vec()))
    );
    assert_eq!(
        ibt.get(0, "BoolScalar").expect("ok"),
        Some(VarValue::Bool(true))
    );
    assert_eq!(
        ibt.get(0, "BoolArr").expect("ok"),
        Some(VarValue::BoolArray(vec![true, false, true, false]))
    );
    assert_eq!(
        ibt.get(0, "IntScalar").expect("ok"),
        Some(VarValue::Int(-42))
    );
    assert_eq!(
        ibt.get(0, "IntArr").expect("ok"),
        Some(VarValue::IntArray(vec![10, -20, 30]))
    );
    assert_eq!(
        ibt.get(0, "BitsScalar").expect("ok"),
        Some(VarValue::BitField(0xDEAD_BEEF))
    );
    assert_eq!(
        ibt.get(0, "BitsArr").expect("ok"),
        Some(VarValue::BitFieldArray(vec![1, 2, 0x8000_0000]))
    );
    assert_eq!(
        ibt.get(0, "TrackTemp").expect("ok"),
        Some(VarValue::Float(36.5))
    );
    assert_eq!(
        ibt.get(0, "FloatArr").expect("ok"),
        Some(VarValue::FloatArray(vec![1.25, 2.5, 3.75, 4.0]))
    );
    assert_eq!(
        ibt.get(0, "DoubleScalar").expect("ok"),
        Some(VarValue::Double(123.456789))
    );
    assert_eq!(
        ibt.get(0, "DoubleArr").expect("ok"),
        Some(VarValue::DoubleArray(vec![1.0, 2.5, -3.25]))
    );

    let char_arr_vh = ibt.var_header("CharArr").expect("CharArr header");
    assert!(char_arr_vh.count_as_time);
    let float_arr_vh = ibt.var_header("FloatArr").expect("FloatArr header");
    assert!(!float_arr_vh.count_as_time);
    let temp_vh = ibt.var_header("TrackTemp").expect("TrackTemp header");
    assert_eq!(temp_vh.unit, "\u{00B0}C");
    assert_eq!(temp_vh.desc, "Temperatur \u{00DC}ber");
}

#[test]
fn multi_record_ibt_open_read_session_info_and_close() {
    let yaml =
        b"---\nWeekendInfo:\n TrackName: spa\n\nSessionInfo:\n Sessions:\n - SessionNum: 0\n\n";
    let builder = SyntheticBuilder::new()
        .add_var(VarSpec::new(VarType::Int, 1, "Lap", "Current lap", ""))
        .add_var(VarSpec::new(VarType::Float, 1, "Speed", "Speed", "m/s"))
        .session_info(yaml.to_vec());

    let mut records = Vec::new();
    for i in 0..4i32 {
        let mut row = Vec::new();
        row.extend_from_slice(&(i + 1).to_le_bytes());
        row.extend_from_slice(&((i as f32) * 10.5).to_le_bytes());
        records.push(row);
    }

    let bytes = builder.build_ibt(&records, 555);
    let guard = TempFileGuard::new("multi_record", "ibt");
    fs::write(guard.path(), &bytes).expect("write temp ibt");

    let ibt = Ibt::open(guard.path()).expect("open temp ibt");
    assert_eq!(ibt.file_name(), Some(guard.path()));
    assert_eq!(ibt.header().version, 2);
    assert_eq!(ibt.disk_header().session_lap_count, 5);
    assert_eq!(ibt.disk_header().session_record_count, 4);
    assert_eq!(ibt.record_count(), 4);
    assert_eq!(ibt.var_header_buffer_tick(), Some(555));
    assert_eq!(ibt.var_headers_names(), vec!["Lap", "Speed"]);

    assert_eq!(ibt.get(0, "Lap").expect("get 0"), Some(VarValue::Int(1)));
    assert_eq!(
        ibt.get(2, "Speed").expect("get 2"),
        Some(VarValue::Float(21.0))
    );
    assert_eq!(ibt.get(4, "Lap").expect("oob get"), None);
    assert_eq!(ibt.get(99, "Lap").expect("oob get"), None);
    assert_eq!(ibt.get(0, "Unknown").expect("unknown key"), None);
    assert_eq!(
        ibt.get_latest("Lap").expect("latest"),
        Some(VarValue::Int(4))
    );
    assert_eq!(
        ibt.get_all("Lap").expect("get_all"),
        Some(vec![
            VarValue::Int(1),
            VarValue::Int(2),
            VarValue::Int(3),
            VarValue::Int(4),
        ])
    );
    assert_eq!(ibt.get_all("Missing").expect("get_all missing"), None);

    let raw = ibt.session_info_raw().expect("session_info_raw");
    assert!(raw.contains("TrackName: spa"));

    let weekend = ibt
        .session_info("WeekendInfo")
        .expect("WeekendInfo")
        .expect("present");
    assert_eq!(
        weekend.get("TrackName").and_then(|v| v.as_str()),
        Some("spa")
    );
    assert_eq!(ibt.session_info("NonExistent").expect("missing"), None);

    let all = ibt.session_info_all().expect("session_info_all");
    assert!(all.get("WeekendInfo").is_some());
    assert!(all.get("SessionInfo").is_some());

    ibt.close();
}

#[test]
fn malformed_and_corrupt_inputs_never_panic() {
    // Truncated header (< 48 bytes)
    assert!(Header::parse(&[0u8; 47]).is_err());
    assert!(Ibt::from_bytes(vec![0u8; 47]).is_err());
    // Truncated IBT (< 144 bytes)
    assert!(Ibt::from_bytes(vec![0u8; 143]).is_err());

    let valid_base = SyntheticBuilder::new()
        .add_var(VarSpec::new(VarType::Int, 1, "X", "", ""))
        .session_info(b"---\nWeekendInfo:\n TrackName: x\n\n".to_vec())
        .build_ibt(&[42i32.to_le_bytes().to_vec()], 1);

    // Negative num_buf
    let mut bad = valid_base.clone();
    write_i32_le(&mut bad, 32, -1);
    assert!(matches!(
        Ibt::from_bytes(bad),
        Err(Error::InvalidHeader { .. })
    ));

    // num_buf > MAX_BUFS
    let mut bad = valid_base.clone();
    write_i32_le(&mut bad, 32, (MAX_BUFS as i32) + 1);
    assert!(matches!(
        Ibt::from_bytes(bad),
        Err(Error::InvalidHeader { .. })
    ));

    // Negative var_header_offset
    let mut bad = valid_base.clone();
    write_i32_le(&mut bad, 28, -4);
    assert!(matches!(
        Ibt::from_bytes(bad),
        Err(Error::InvalidHeader { .. })
    ));

    // Out-of-bounds var_header_offset
    let mut bad = valid_base.clone();
    write_i32_le(&mut bad, 28, 999_999);
    assert!(matches!(
        Ibt::from_bytes(bad),
        Err(Error::OutOfBounds { .. })
    ));

    // Negative var_buf[0].buf_offset
    let mut bad = valid_base.clone();
    write_i32_le(&mut bad, HEADER_BASE_SIZE + 4, -10);
    assert!(matches!(
        Ibt::from_bytes(bad),
        Err(Error::InvalidHeader { .. })
    ));

    // Out-of-bounds var_buf[0].buf_offset
    let mut bad = valid_base.clone();
    write_i32_le(&mut bad, HEADER_BASE_SIZE + 4, 999_999);
    assert!(matches!(
        Ibt::from_bytes(bad),
        Err(Error::OutOfBounds { .. })
    ));

    // Truncated sample data (session_record_count exceeds file size)
    let mut bad = valid_base.clone();
    write_i32_le(&mut bad, DISK_SUB_HEADER_OFFSET + 28, 50);
    assert!(matches!(
        Ibt::from_bytes(bad),
        Err(Error::OutOfBounds { .. })
    ));

    // Integer overflow in record_count * buf_len
    let mut bad = valid_base.clone();
    write_i32_le(&mut bad, 36, i32::MAX);
    write_i32_le(&mut bad, DISK_SUB_HEADER_OFFSET + 28, i32::MAX);
    assert!(Ibt::from_bytes(bad).is_err());

    // Invalid var_type (-1, 6, 99)
    for raw_type in [-1i32, 6, 99] {
        let mut bad = valid_base.clone();
        write_i32_le(
            &mut bad,
            DISK_SUB_HEADER_OFFSET + DISK_SUB_HEADER_SIZE,
            raw_type,
        );
        assert!(matches!(
            Ibt::from_bytes(bad),
            Err(Error::InvalidVarType(_))
        ));
    }

    // Variable offset + size exceeding buf_len
    let mut bad = valid_base.clone();
    write_i32_le(
        &mut bad,
        DISK_SUB_HEADER_OFFSET + DISK_SUB_HEADER_SIZE + 4,
        2,
    );
    assert!(matches!(
        Ibt::from_bytes(bad),
        Err(Error::InvalidVarHeader { .. })
    ));

    // Integer overflow in count * byte_size
    let mut bad = valid_base;
    write_i32_le(
        &mut bad,
        DISK_SUB_HEADER_OFFSET + DISK_SUB_HEADER_SIZE + 8,
        i32::MAX,
    );
    assert!(matches!(
        Ibt::from_bytes(bad),
        Err(Error::InvalidVarHeader { .. })
    ));
}

#[test]
fn zero_record_count_ibt_is_valid_and_empty() {
    let bytes = SyntheticBuilder::new()
        .add_var(VarSpec::new(VarType::Int, 1, "Lap", "", ""))
        .session_info(b"---\nWeekendInfo:\n TrackName: empty\n\n".to_vec())
        .build_ibt(&[], 1);

    let ibt = Ibt::from_bytes(bytes).expect("empty ibt is valid");
    assert_eq!(ibt.record_count(), 0);
    assert_eq!(ibt.get(0, "Lap").expect("get 0"), None);
    assert_eq!(ibt.get_latest("Lap").expect("get_latest"), None);
    assert_eq!(ibt.get_all("Lap").expect("get_all"), Some(vec![]));
}

#[test]
fn yaml_cp1252_undefined_bytes_and_control_chars() {
    let mut yaml: Vec<u8> = Vec::new();
    yaml.extend_from_slice(b"---\nWeekendInfo:\n TrackName: Caf\xE9 M\xFCnchen \x80");
    // Undefined CP1252 bytes mapped to spaces + control chars stripped
    yaml.extend_from_slice(&[0x81, 0x8D, 0x8F, 0x90, 0x9D, 0x01, 0x07, 0x0B, 0x1F]);
    yaml.extend_from_slice(b"End\n EventDate: 2026-06-15\n Notes: ,leading,comma\n\n");
    yaml.extend_from_slice(b"DriverInfo:\n Drivers:\n - DriverSetupName: my\"setup:1\n   UserName: Alice \"A\" B\n   TeamName: Team: Alpha\n   AbbrevName: ,A.B\n   Initials: A\"B\n\n");

    let bytes = SyntheticBuilder::new()
        .add_var(VarSpec::new(VarType::Int, 1, "Tick", "", ""))
        .session_info(yaml)
        .build_ibt(&[1i32.to_le_bytes().to_vec()], 1);

    let ibt = Ibt::from_bytes(bytes).expect("valid ibt");
    assert!(!ibt.is_session_info_utf8().expect("utf8 check"));

    let weekend = ibt
        .session_info("WeekendInfo")
        .expect("parse WeekendInfo")
        .expect("present");
    let track = weekend
        .get("TrackName")
        .and_then(|v| v.as_str())
        .expect("TrackName string");
    assert!(track.contains("Caf\u{00E9} M\u{00FC}nchen \u{20AC}"));
    assert!(track.ends_with("End"));
    assert!(!track.contains('\x01'));
    assert!(!track.contains('\x07'));
    assert!(!track.contains('\x0b'));
    assert!(!track.contains('\x1f'));

    // Dates preserved as strings (CustomYamlSafeLoader parity)
    assert_eq!(
        weekend.get("EventDate").and_then(|v| v.as_str()),
        Some("2026-06-15")
    );
    // Leading comma preserved as string
    assert_eq!(
        weekend.get("Notes").and_then(|v| v.as_str()),
        Some(",leading,comma")
    );

    let driver_info = ibt
        .session_info("DriverInfo")
        .expect("parse DriverInfo")
        .expect("present");
    let first = driver_info
        .get("Drivers")
        .and_then(|v| v.get_index(0))
        .expect("first driver");
    assert_eq!(
        first.get("DriverSetupName").and_then(|v| v.as_str()),
        Some("my\"setup:1")
    );
    assert_eq!(
        first.get("UserName").and_then(|v| v.as_str()),
        Some("Alice \"A\" B")
    );
    assert_eq!(
        first.get("TeamName").and_then(|v| v.as_str()),
        Some("Team: Alpha")
    );
    assert_eq!(
        first.get("AbbrevName").and_then(|v| v.as_str()),
        Some(",A.B")
    );
    assert_eq!(first.get("Initials").and_then(|v| v.as_str()), Some("A\"B"));

    assert_eq!(ibt.session_info("EmptyOrMissing").expect("missing"), None);
}

#[test]
fn yaml_utf8_unescaped_quotes_backslashes_and_empty_section() {
    let yaml = "---\nWeekendInfo:\n Encoding: UTF8\n TrackDisplayName: \"Circuit \"Alpha\" \\ Test\"\n Notes: ,comma\n\nEmptySection:\n\n";
    let bytes = SyntheticBuilder::new()
        .add_var(VarSpec::new(VarType::Int, 1, "Tick", "", ""))
        .session_info(yaml.as_bytes().to_vec())
        .build_ibt(&[1i32.to_le_bytes().to_vec()], 1);

    let ibt = Ibt::from_bytes(bytes).expect("valid ibt");
    assert!(ibt.is_session_info_utf8().expect("is_utf8"));

    let weekend = ibt
        .session_info("WeekendInfo")
        .expect("WeekendInfo")
        .expect("present");
    assert_eq!(
        weekend.get("TrackDisplayName").and_then(|v| v.as_str()),
        Some("Circuit \"Alpha\" \\ Test")
    );
    assert_eq!(
        weekend.get("Notes").and_then(|v| v.as_str()),
        Some(",comma")
    );
    assert_eq!(
        ibt.session_info("EmptySection").expect("empty"),
        Some(YamlValue::Null)
    );
    assert_eq!(ibt.session_info("MissingSection").expect("missing"), None);
}

#[test]
fn irsdk_snapshot_lifecycle_workaround_caching_and_parse_to() {
    let yaml = b"---\nWeekendInfo:\n TrackName: monza\n\n";
    let builder = SyntheticBuilder::new()
        .status(StatusField::STATUS_CONNECTED.bits() as i32)
        .session_info_update(7)
        .add_var(VarSpec::new(VarType::Int, 1, "SessionNum", "Session", ""))
        .add_var(VarSpec::new(VarType::Float, 1, "Speed", "Speed", "m/s"))
        .session_info(yaml.to_vec());

    let mut row = Vec::new();
    row.extend_from_slice(&2i32.to_le_bytes());
    row.extend_from_slice(&55.5f32.to_le_bytes());
    let snap = builder.build_snapshot(&[(10, 9, row.clone())]);

    let src_guard = TempFileGuard::new("snapshot_src", "bin");
    let dump_guard = TempFileGuard::new("snapshot_dump", "bin");
    let parse_guard = TempFileGuard::new("snapshot_parse", "txt");
    fs::write(src_guard.path(), &snap).expect("write src");

    let mut sdk = IrSdk::new();
    assert!(!sdk.is_initialized());
    assert!(!sdk.is_connected());

    assert!(
        sdk.startup_from_file(src_guard.path(), Some(dump_guard.path()))
            .expect("startup_from_file")
    );
    assert_eq!(fs::read(dump_guard.path()).expect("read dump"), snap);
    assert!(sdk.is_initialized());
    assert!(sdk.is_connected());
    assert_eq!(sdk.session_info_update().expect("update"), Some(7));

    // Session info caching and update tracking
    let w1 = sdk
        .get_session_info("WeekendInfo")
        .expect("get_session_info")
        .expect("present");
    let w2 = sdk
        .get_session_info("WeekendInfo")
        .expect("cached get_session_info")
        .expect("present");
    assert_eq!(w1, w2);
    assert_eq!(sdk.get_session_info_update_by_key("WeekendInfo"), Some(7));

    sdk.parse_to(parse_guard.path()).expect("parse_to");
    let dumped = fs::read_to_string(parse_guard.path()).expect("read parse_to output");
    assert!(dumped.contains("TrackName: monza"));
    assert!(dumped.contains("SessionNum"));
    assert!(dumped.contains("Speed"));

    // Workaround state transition when status drops in snapshot mode WITH SessionNum present
    let disconnected_with_session = SyntheticBuilder::new()
        .status(0)
        .add_var(VarSpec::new(VarType::Int, 1, "SessionNum", "", ""))
        .session_info(yaml.to_vec())
        .build_snapshot(&[(10, 9, 0i32.to_le_bytes().to_vec())]);
    sdk.startup_from_bytes(disconnected_with_session)
        .expect("restart");
    assert!(sdk.is_connected());

    // Workaround state transition when status drops WITHOUT SessionNum present
    let disconnected_no_session = SyntheticBuilder::new()
        .status(0)
        .add_var(VarSpec::new(VarType::Int, 1, "OtherVar", "", ""))
        .session_info(yaml.to_vec())
        .build_snapshot(&[(10, 9, 0i32.to_le_bytes().to_vec())]);
    sdk.startup_from_bytes(disconnected_no_session)
        .expect("restart");
    assert!(!sdk.is_connected());

    sdk.shutdown();
    assert!(!sdk.is_initialized());
    assert!(!sdk.is_connected());
    assert_eq!(
        sdk.get_session_info("WeekendInfo").expect("after shutdown"),
        None
    );
}

#[test]
fn broadcast_pad_car_num_and_payload_packing() {
    assert_eq!(pad_car_num("0").expect("0"), 0);
    assert_eq!(pad_car_num("00").expect("00"), 2000);
    assert_eq!(pad_car_num("000").expect("000"), 3000);
    assert_eq!(pad_car_num("1").expect("1"), 1);
    assert_eq!(pad_car_num("01").expect("01"), 2001);
    assert_eq!(pad_car_num("007").expect("007"), 3007);
    assert_eq!(pad_car_num("012").expect("012"), 3012);
    assert_eq!(pad_car_num("123").expect("123"), 123);
    assert!(pad_car_num("").is_err());
    assert!(pad_car_num("abc").is_err());

    let p = BroadcastPayload::cam_switch_pos(5, 2, 3);
    assert_eq!(p.wparam, (BroadcastMsg::CamSwitchPos as u32) | (5u32 << 16));
    assert_eq!(p.lparam, 2u32 | (3u32 << 16));

    let p = BroadcastPayload::cam_switch_num("007", 1, 4).expect("cam_switch_num");
    assert_eq!(
        p.wparam,
        (BroadcastMsg::CamSwitchNum as u32) | (3007u32 << 16)
    );
    assert_eq!(p.lparam, 1u32 | (4u32 << 16));

    let p = BroadcastPayload::cam_set_state(CameraState::UI_HIDDEN);
    assert_eq!(
        p.wparam,
        (BroadcastMsg::CamSetState as u32) | (CameraState::UI_HIDDEN.bits() << 16)
    );
    assert_eq!(p.lparam, 0);

    let p = BroadcastPayload::ffb_command(FfbCommandMode::MaxForce, 1.5);
    assert_eq!(
        p.wparam,
        (BroadcastMsg::FfbCommand as u32) | ((FfbCommandMode::MaxForce as u32) << 16)
    );
    assert_eq!(p.lparam, ((1.5 * 65536.0) as i32) as u32);

    let p = BroadcastPayload::replay_set_play_position(RpyPosMode::Begin, 42);
    assert_eq!(
        p.wparam,
        (BroadcastMsg::ReplaySetPlayPosition as u32) | ((RpyPosMode::Begin as u32) << 16)
    );
    assert_eq!(p.lparam, 42);
}

#[test]
fn yaml_deep_nesting_and_aliases_return_err_without_overflow() {
    let deep_seq = format!("---\nDeep:\n {}x\n\n", "- ".repeat(2_000));
    assert!(matches!(
        parse_yaml_section(deep_seq.as_bytes(), "Deep"),
        Err(Error::YamlParse(_))
    ));

    let deep_flow = format!(
        "---\nDeep:\n {}x{}\n\n",
        "[".repeat(2_000),
        "]".repeat(2_000)
    );
    assert!(matches!(
        parse_yaml_section(deep_flow.as_bytes(), "Deep"),
        Err(Error::YamlParse(_))
    ));

    let alias_bomb = b"---\nBomb:\n a: &a [\"x\", \"x\"]\n b: &b [*a, *a]\n c: &c [*b, *b]\n\n";
    assert!(matches!(
        parse_yaml_section(alias_bomb, "Bomb"),
        Err(Error::YamlParse(_))
    ));
}

#[test]
fn ibt_zero_buf_len_with_huge_record_count_rejected() {
    let empty_base = SyntheticBuilder::new()
        .session_info(b"---\nWeekendInfo:\n TrackName: empty\n\n".to_vec())
        .build_ibt(&[], 1);

    for huge_count in [5_000_000i32, i32::MAX] {
        let mut bad = empty_base.clone();
        write_i32_le(&mut bad, 36, 0);
        write_i32_le(&mut bad, DISK_SUB_HEADER_OFFSET + 28, huge_count);
        assert!(matches!(
            Ibt::from_bytes(bad),
            Err(Error::InvalidHeader { .. })
        ));
    }

    let mut bad_var = SyntheticBuilder::new()
        .add_var(VarSpec::new(VarType::Int, 1, "X", "", ""))
        .session_info(b"---\nWeekendInfo:\n TrackName: empty\n\n".to_vec())
        .build_ibt(&[], 1);
    write_i32_le(&mut bad_var, 36, 0);
    write_i32_le(&mut bad_var, DISK_SUB_HEADER_OFFSET + 28, 0);
    assert!(matches!(
        Ibt::from_bytes(bad_var),
        Err(Error::InvalidVarHeader { .. })
    ));
}

#[test]
fn yaml11_implicit_scalars_and_duplicate_keys_match_pyyaml() {
    let yaml = concat!(
        "---\n",
        "Scalars:\n",
        " BoolOff: off\n",
        " BoolNo: No\n",
        " BoolOn: on\n",
        " BoolYes: yes\n",
        " OctalInt: 010\n",
        " Sexagesimal: 1:30\n",
        " UnderscoreInt: 1_000\n",
        " NullCap: Null\n",
        " SciStr: 1e5\n",
        " PlusDotStr: +.5\n",
        " HugeInt: 99999999999999999999\n",
        " DupKey: first\n",
        " DupKey: second\n",
        "\n",
    );

    let section = parse_yaml_section(yaml.as_bytes(), "Scalars")
        .expect("parse Scalars")
        .expect("Scalars present");

    assert_eq!(section.get("BoolOff"), Some(&YamlValue::Bool(false)));
    assert_eq!(section.get("BoolNo"), Some(&YamlValue::Bool(false)));
    assert_eq!(section.get("BoolOn"), Some(&YamlValue::Bool(true)));
    assert_eq!(section.get("BoolYes"), Some(&YamlValue::Bool(true)));
    assert_eq!(section.get("OctalInt"), Some(&YamlValue::Int(8)));
    assert_eq!(section.get("Sexagesimal"), Some(&YamlValue::Int(90)));
    assert_eq!(section.get("UnderscoreInt"), Some(&YamlValue::Int(1000)));
    assert_eq!(section.get("NullCap"), Some(&YamlValue::Null));
    assert_eq!(
        section.get("SciStr"),
        Some(&YamlValue::String("1e5".to_string()))
    );
    assert_eq!(
        section.get("PlusDotStr"),
        Some(&YamlValue::String("+.5".to_string()))
    );
    assert_eq!(
        section.get("HugeInt"),
        Some(&YamlValue::String("99999999999999999999".to_string()))
    );
    assert_eq!(
        section.get("DupKey"),
        Some(&YamlValue::String("second".to_string()))
    );
}

#[test]
fn parse_to_matches_python_repr_formatting() {
    let builder = SyntheticBuilder::new()
        .add_var(VarSpec::new(VarType::Char, 1, "CharVal", "char", ""))
        .add_var(VarSpec::new(VarType::Bool, 2, "BoolArr", "bools", ""))
        .add_var(VarSpec::new(VarType::Float, 1, "FloatPointOne", "f1", ""))
        .add_var(VarSpec::new(VarType::Float, 1, "FloatFour", "f4", ""))
        .add_var(VarSpec::new(VarType::Double, 1, "Dbl1e5", "d1", ""))
        .add_var(VarSpec::new(VarType::Double, 1, "DblNeg125e5", "d2", ""))
        .add_var(VarSpec::new(VarType::Double, 1, "Dbl1e4", "d3", ""))
        .add_var(VarSpec::new(VarType::Double, 1, "Dbl1e16", "d4", ""))
        .add_var(VarSpec::new(VarType::Double, 1, "DblNeg1e16", "d5", ""))
        .add_var(VarSpec::new(VarType::Double, 1, "DblMinSub", "d6", ""))
        .add_var(VarSpec::new(VarType::Float, 1, "Flt1e5", "f5", ""))
        .add_var(VarSpec::new(VarType::Float, 1, "FltTie", "f6", ""))
        .session_info(b"---\nWeekendInfo:\n TrackName: repr\n\n".to_vec());

    let mut row = Vec::new();
    row.push(b'A');
    row.extend_from_slice(&[1, 0]);
    row.extend_from_slice(&0.1f32.to_le_bytes());
    row.extend_from_slice(&4.0f32.to_le_bytes());
    row.extend_from_slice(&1e-5_f64.to_le_bytes());
    row.extend_from_slice(&(-1.25e-5_f64).to_le_bytes());
    row.extend_from_slice(&1e-4_f64.to_le_bytes());
    row.extend_from_slice(&1e16_f64.to_le_bytes());
    row.extend_from_slice(&(-1e16_f64).to_le_bytes());
    row.extend_from_slice(&5e-324_f64.to_le_bytes());
    row.extend_from_slice(&1e-5_f32.to_le_bytes());
    row.extend_from_slice(&590.6114_f32.to_le_bytes());

    let snap = builder.build_snapshot(&[(1, 0, row)]);
    let mut sdk = IrSdk::new();
    assert!(sdk.startup_from_bytes(snap).expect("startup"));

    let parse_guard = TempFileGuard::new("python_repr", "txt");
    sdk.parse_to(parse_guard.path()).expect("parse_to");
    let dumped = fs::read_to_string(parse_guard.path()).expect("read dumped file");

    assert!(dumped.contains("b'A'"), "missing b'A' in:\n{dumped}");
    assert!(
        dumped.contains("[True, False]"),
        "missing [True, False] in:\n{dumped}"
    );
    assert!(
        dumped.contains("0.10000000149011612"),
        "missing 0.10000000149011612 in:\n{dumped}"
    );
    assert!(dumped.contains("4.0"), "missing 4.0 in:\n{dumped}");
    assert!(dumped.contains("1e-05"), "missing 1e-05 in:\n{dumped}");
    assert!(
        dumped.contains("-1.25e-05"),
        "missing -1.25e-05 in:\n{dumped}"
    );
    assert!(dumped.contains("0.0001"), "missing 0.0001 in:\n{dumped}");
    assert!(dumped.contains("1e+16"), "missing 1e+16 in:\n{dumped}");
    assert!(dumped.contains("-1e+16"), "missing -1e+16 in:\n{dumped}");
    assert!(dumped.contains("5e-324"), "missing 5e-324 in:\n{dumped}");
    assert!(
        dumped.contains("9.999999747378752e-06"),
        "missing 9.999999747378752e-06 in:\n{dumped}"
    );
    assert!(
        dumped.contains("590.6113891601562"),
        "missing 590.6113891601562 in:\n{dumped}"
    );
}

#[test]
fn yaml_nested_mapping_keys_and_node_limit_return_err() {
    let deep_key = format!("---\nDeep:\n {}a{}: 1\n\n", "{".repeat(26), "}".repeat(26));
    assert!(matches!(
        parse_yaml_section(deep_key.as_bytes(), "Deep"),
        Err(Error::YamlParse(_))
    ));

    let explicit_keys = format!("---\nDeep:\n {}a: 1\n\n", "? ".repeat(61));
    assert!(matches!(
        parse_yaml_section(explicit_keys.as_bytes(), "Deep"),
        Err(Error::YamlParse(_))
    ));

    let mut huge_seq = String::from("---\nBig:\n");
    for _ in 0..100_001 {
        huge_seq.push_str("- 1\n");
    }
    huge_seq.push('\n');
    assert!(matches!(
        parse_yaml_section(huge_seq.as_bytes(), "Big"),
        Err(Error::YamlParse(_))
    ));
}

#[test]
fn irsdk_disappearing_section_returns_none() {
    let snap = SyntheticBuilder::new()
        .session_info_update(3)
        .add_var(VarSpec::new(VarType::Int, 1, "Tick", "", ""))
        .session_info(b"---\nWeekendInfo:\n TrackName: present\n\n".to_vec())
        .build_snapshot(&[(1, 0, 1i32.to_le_bytes().to_vec())]);

    let mut sdk = IrSdk::new();
    assert!(sdk.startup_from_bytes(snap).expect("startup"));
    assert_eq!(
        sdk.get_session_info("MissingSection")
            .expect("get_session_info"),
        None
    );
    assert_eq!(sdk.get_session_info_update_by_key("MissingSection"), None);
}
