"""Generate synthetic binary .ibt, multi-buffer IRSDK, YAML, and broadcast JSONL cases."""

from __future__ import annotations

import json
import struct
from pathlib import Path

VAR_TYPE_SIZES = {0: 1, 1: 1, 2: 4, 3: 4, 4: 4, 5: 8}
VAR_TYPE_FMT = {0: "c", 1: "?", 2: "i", 3: "I", 4: "f", 5: "d"}


def _pack_fixed_latin1(text: str, width: int) -> bytes:
    raw = text.encode("latin-1")[:width]
    return raw.ljust(width, b"\x00")


def build_var_header(
    var_type: int,
    offset: int,
    count: int,
    count_as_time: bool,
    name: str,
    desc: str = "",
    unit: str = "",
) -> bytes:
    buf = bytearray(144)
    struct.pack_into("<iii?", buf, 0, var_type, offset, count, count_as_time)
    buf[16:48] = _pack_fixed_latin1(name, 32)
    buf[48:112] = _pack_fixed_latin1(desc, 64)
    buf[112:144] = _pack_fixed_latin1(unit, 32)
    return bytes(buf)


def build_synthetic_ibt(
    var_defs: list[tuple[int, int, bool, str, str, str]],
    rows: list[list],
    session_info: bytes,
    *,
    version: int = 2,
    status: int = 1,
    tick_rate: int = 60,
    session_info_update: int = 1,
    tick_count: int = 100,
    start_date: int = 1700000000,
    start_time: float = 10.5,
    end_time: float = 25.5,
    lap_count: int = 3,
) -> bytes:
    # Compute variable offsets
    offset = 0
    vhs = bytearray()
    offsets = []
    for var_type, count, count_as_time, name, desc, unit in var_defs:
        offsets.append(offset)
        vhs.extend(build_var_header(var_type, offset, count, count_as_time, name, desc, unit))
        offset += count * VAR_TYPE_SIZES[var_type]
    buf_len = offset

    var_header_offset = 144
    session_info_offset = var_header_offset + len(vhs)
    data_offset = session_info_offset + len(session_info)

    hdr = bytearray(112)
    struct.pack_into(
        "<iiiiiiiiiiiB",
        hdr,
        0,
        version,
        status,
        tick_rate,
        session_info_update,
        len(session_info),
        session_info_offset,
        len(var_defs),
        var_header_offset,
        1,  # num_buf
        buf_len,
        tick_count,
        0,
    )
    struct.pack_into("<iiii", hdr, 48, tick_count, data_offset, tick_count, 0)

    dsh = struct.pack("<Qddii", start_date, start_time, end_time, lap_count, len(rows))

    sample_bytes = bytearray()
    for row in rows:
        row_buf = bytearray(buf_len)
        for idx, (var_type, count, _, _, _, _) in enumerate(var_defs):
            fmt = "<" + VAR_TYPE_FMT[var_type] * count
            vals = row[idx] if count > 1 else [row[idx]]
            struct.pack_into(fmt, row_buf, offsets[idx], *vals)
        sample_bytes.extend(row_buf)

    return bytes(hdr) + dsh + bytes(vhs) + session_info + bytes(sample_bytes)


def build_multi_buf_snapshot(
    var_defs: list[tuple[int, int, bool, str, str, str]],
    buffers: list[tuple[int, int, list]],
    session_info: bytes,
    *,
    version: int = 2,
    status: int = 1,
    session_info_update: int = 7,
) -> bytes:
    offset = 0
    vhs = bytearray()
    offsets = []
    for var_type, count, count_as_time, name, desc, unit in var_defs:
        offsets.append(offset)
        vhs.extend(build_var_header(var_type, offset, count, count_as_time, name, desc, unit))
        offset += count * VAR_TYPE_SIZES[var_type]
    buf_len = offset

    var_header_offset = 112
    session_info_offset = var_header_offset + len(vhs)
    data_start = session_info_offset + len(session_info)

    hdr = bytearray(112)
    max_tick = max((t for t, _, _ in buffers), default=0)
    struct.pack_into(
        "<iiiiiiiiiiiB",
        hdr,
        0,
        version,
        status,
        60,
        session_info_update,
        len(session_info),
        session_info_offset,
        len(var_defs),
        var_header_offset,
        len(buffers),
        buf_len,
        max_tick,
        0,
    )

    sample_bytes = bytearray()
    for i, (tick_count, tick_begin, row) in enumerate(buffers):
        buf_offset = data_start + i * buf_len
        struct.pack_into("<iiii", hdr, 48 + i * 16, tick_count, buf_offset, tick_begin, 0)
        row_buf = bytearray(buf_len)
        for idx, (var_type, count, _, _, _, _) in enumerate(var_defs):
            fmt = "<" + VAR_TYPE_FMT[var_type] * count
            vals = row[idx] if count > 1 else [row[idx]]
            struct.pack_into(fmt, row_buf, offsets[idx], *vals)
        sample_bytes.extend(row_buf)

    return bytes(hdr) + bytes(vhs) + session_info + bytes(sample_bytes)


def generate_cases(out_path: Path) -> int:
    cases: list[dict] = []

    # 1. pad_car_num cases
    for s in ["0", "00", "000", "1", "7", "01", "007", "012", "099", "0100", "42", "999", "", "abc", "-5"]:
        cases.append({"fn": "pad_car_num_py", "args": [s]})

    # 2. pack_broadcast cases
    for args in [
        [0, 0, 1, 0],
        [0, 5, 2, 3],
        [1, 3007, 1, 2],
        [2, 4, 0, 0],
        [3, -2, 1, 0],
        [4, 1, 123456, 0],
        [5, 9, 0, 0],
        [6, 0, 0, 0],
        [7, 1, 12, 0],
        [8, 0, 15, 0],
        [9, 2, 45, 0],
        [10, 1, 0, 0],
        [11, 0, 655360, 0],
        [12, 2, 98765, 0],
        [13, 3, 0, 0],
        [99, 0, 0, 0],
    ]:
        cases.append({"fn": "pack_broadcast", "args": args})

    # 3. YAML session info fixtures (CP1252, UTF-8, control chars, quotes, commas, empty sections)
    cp1252_yaml = (
        b"---\n"
        b"WeekendInfo:\n"
        b" TrackName: spa_gp\n"
        b" TrackDisplayName: Circuit de Spa-Francorchamps \x80 \xe9 \xfc\n"
        b" BadBytes: alpha\x81\x8d\x8f\x90\x9dbeta\x01\x07\x0b\x1f\n"
        b" EventDate: 2026-06-15\n"
        b" Notes: ,leading,comma,note\n"
        b"\n"
        b"DriverInfo:\n"
        b" DriverCarIdx: 0\n"
        b" DriverSetupName: my \"fast\" setup\\v2.sto\n"
        b" Drivers:\n"
        b" - CarIdx: 0\n"
        b"   UserName: Jos\xe9 \"Turbo\" M\xfcller\n"
        b"   TeamName: Team ,Alpha\\Beta\n"
        b"   AbbrevName: J.M.\n"
        b"   Initials: JM\n"
        b"\n"
        b"EmptySection:\n"
        b"\n"
        b"...\n"
    )
    utf8_yaml = (
        "---\n"
        "WeekendInfo:\n"
        " Encoding: UTF8\n"
        " TrackDisplayName: \"Circuit \"Alpha\" \\ Test\"\n"
        " EventDate: 2026-12-26\n"
        " TrackCity: Nürburgring\n"
        " Notes: ,comma,first\n"
        "\n"
        "DriverInfo:\n"
        " DriverCarIdx: 1\n"
        " DriverSetupName: race \"wet\" \\setup.sto\n"
        " Drivers:\n"
        " - CarIdx: 1\n"
        "   UserName: \"Alex Driver\"\n"
        "   CarNumber: \"007\"\n"
        "\n"
        "SplitTimeInfo:\n"
        " Sectors:\n"
        " - SectorNum: 0\n"
        "   SectorStartPct: 0.0\n"
        " - SectorNum: 1\n"
        "   SectorStartPct: 0.333\n"
        "\n"
        "...\n"
    ).encode("utf-8")

    yaml11_scalars = (
        b"---\n"
        b"ScalarTests:\n"
        b" BoolOff: off\n"
        b" BoolNo: No\n"
        b" BoolOn: on\n"
        b" BoolYes: yes\n"
        b" OctalInt: 010\n"
        b" Sexagesimal: 1:30\n"
        b" UnderscoreInt: 1_000\n"
        b" NullCap: Null\n"
        b" SciStr: 1e5\n"
        b" PlusDotStr: +.5\n"
        b" NormalFloat: 1.5e+2\n"
        b" DupKey: first\n"
        b" DupKey: second\n"
        b"\n"
        b"...\n"
    )

    for raw_yaml in [cp1252_yaml, utf8_yaml, b"", b"---\nWeekendInfo:\n Encoding: UTF8\n\n"]:
        cases.append({"fn": "is_session_info_utf8_hex", "args": [raw_yaml.hex()]})

    for key in ["WeekendInfo", "DriverInfo", "EmptySection", "MissingSection"]:
        cases.append({"fn": "parse_yaml_section_hex", "args": [cp1252_yaml.hex(), key]})
    for key in ["WeekendInfo", "DriverInfo", "SplitTimeInfo", "MissingSection"]:
        cases.append({"fn": "parse_yaml_section_hex", "args": [utf8_yaml.hex(), key]})
    cases.append({"fn": "parse_yaml_section_hex", "args": [yaml11_scalars.hex(), "ScalarTests"]})
    cases.append({"fn": "parse_yaml_section_hex", "args": ["not-valid-hex", "WeekendInfo"]})

    # 4. Full scalar + array IBT covering all 6 var types
    all_vars = [
        (0, 1, False, "CharScalar", "Single char", ""),
        (0, 3, False, "CharArr", "Char array", ""),
        (1, 1, False, "IsOnTrack", "On track flag", ""),
        (1, 3, False, "CarIdxOnPitRoad", "Pit road flags", ""),
        (2, 1, False, "SessionNum", "Current session", ""),
        (2, 3, False, "CarIdxGear", "Gears", ""),
        (3, 1, False, "SessionFlags", "Flags bitfield", "irsdk_Flags"),
        (3, 2, False, "CarIdxSessionFlags", "Per-car flags", "irsdk_Flags"),
        (4, 1, False, "Speed", "Vehicle speed", "m/s"),
        (4, 3, True, "CarIdxEstTime", "Estimated time", "s"),
        (5, 1, False, "SessionTime", "Session time", "s"),
        (5, 2, False, "DoubleArr", "Double values", "deg\xb0C"),
    ]
    row0 = [
        b"A",
        [b"X", b"Y", b"Z"],
        True,
        [True, False, True],
        1,
        [-1, 0, 4],
        0x0000_0005,
        [0x0001_0000, 0x8000_0000],
        42.5,
        [1.25, 2.5, 3.75],
        123.456789,
        [-0.5, 99.125],
    ]
    row1 = [
        b"B",
        [b"1", b"2", b"3"],
        False,
        [False, True, False],
        2,
        [1, 2, 6],
        0x0000_4008,
        [0x0010_0000, 0x2000_0000],
        55.25,
        [4.0, 5.5, 6.25],
        124.5,
        [10.25, -20.5],
    ]
    ibt_full = build_synthetic_ibt(all_vars, [row0, row1], cp1252_yaml)
    ibt_empty = build_synthetic_ibt(all_vars, [], utf8_yaml, tick_count=5)

    all_var_names = [v[3] for v in all_vars] + ["UnknownVar"]
    cases.append({"fn": "parse_header_hex", "args": [ibt_full.hex()]})
    cases.append({"fn": "parse_disk_sub_header_hex", "args": [ibt_full.hex()]})
    cases.append({"fn": "read_ibt_hex", "args": [ibt_full.hex(), all_var_names, 0]})
    cases.append({"fn": "read_ibt_hex", "args": [ibt_full.hex(), all_var_names, 1]})
    cases.append({"fn": "read_ibt_hex", "args": [ibt_full.hex(), all_var_names, 2]})
    cases.append({"fn": "read_ibt_hex", "args": [ibt_full.hex(), all_var_names, -1]})
    cases.append({"fn": "read_ibt_hex", "args": [ibt_empty.hex(), all_var_names, 0]})

    # 5. Multi-buffer IRSDK snapshots (3 buffers with out-of-order ticks)
    snap_3buf = build_multi_buf_snapshot(
        all_vars,
        [
            (200, 200, row0),
            (202, 202, row1),
            (201, 201, row0),
        ],
        utf8_yaml,
        status=1,
        session_info_update=11,
    )
    snap_disconnected = build_multi_buf_snapshot(
        all_vars,
        [(10, 10, row0)],
        cp1252_yaml,
        status=0,
        session_info_update=2,
    )
    cases.append({"fn": "parse_header_hex", "args": [snap_3buf.hex()]})
    cases.append(
        {
            "fn": "read_irsdk_snapshot_hex",
            "args": [snap_3buf.hex(), False, all_var_names, ["WeekendInfo", "DriverInfo", "SplitTimeInfo"]],
        }
    )
    cases.append(
        {
            "fn": "read_irsdk_snapshot_hex",
            "args": [snap_3buf.hex(), True, all_var_names, ["WeekendInfo", "DriverInfo", "Missing"]],
        }
    )
    cases.append(
        {
            "fn": "read_irsdk_snapshot_hex",
            "args": [snap_disconnected.hex(), False, ["SessionNum", "Speed"], ["WeekendInfo"]],
        }
    )
    snap_cp1252_clean = build_multi_buf_snapshot(
        all_vars,
        [(10, 10, row0)],
        b"---\nWeekendInfo:\n TrackDisplayName: Circuit de Spa \x80 \xe9 \xfc\n\n...\n",
        status=1,
        session_info_update=2,
    )
    cases.append({"fn": "parse_to_hex", "args": [snap_3buf.hex()]})
    cases.append({"fn": "parse_to_hex", "args": [snap_cp1252_clean.hex()]})

    sci_vars = [
        (5, 1, False, "Dbl1e5", "", ""),
        (5, 1, False, "DblNeg125e5", "", ""),
        (5, 1, False, "Dbl1e4", "", ""),
        (5, 1, False, "Dbl1e16", "", ""),
        (5, 1, False, "DblNeg1e16", "", ""),
        (5, 1, False, "DblNear16", "", ""),
        (5, 1, False, "DblMinSub", "", ""),
        (5, 1, False, "DblPosZero", "", ""),
        (5, 1, False, "DblNegZero", "", ""),
        (4, 1, False, "Flt1e5", "", ""),
        (4, 1, False, "FltTie", "", ""),
    ]
    sci_row = [
        1e-5,
        -1.25e-5,
        1e-4,
        1e16,
        -1e16,
        9999999999999998.0,
        5e-324,
        0.0,
        -0.0,
        1e-5,
        590.6114,
    ]
    snap_sci = build_multi_buf_snapshot(
        sci_vars,
        [(1, 0, sci_row)],
        b"---\nWeekendInfo:\n TrackName: sci\n\n...\n",
        status=1,
        session_info_update=1,
    )
    cases.append({"fn": "parse_to_hex", "args": [snap_sci.hex()]})

    # 6. Corrupt / truncated inputs (zero panics, graceful error parity)
    trunc_hdr = ibt_full[:32]
    trunc_dsh = ibt_full[:120]
    bad_num_buf = bytearray(ibt_full)
    struct.pack_into("<i", bad_num_buf, 32, 99)
    bad_var_off = bytearray(ibt_full)
    struct.pack_into("<i", bad_var_off, 28, len(ibt_full) + 500)
    bad_buf_off = bytearray(ibt_full)
    struct.pack_into("<i", bad_buf_off, 52, len(ibt_full) + 100)
    bad_var_type = bytearray(ibt_full)
    struct.pack_into("<i", bad_var_type, 144, 42)
    zero_buf_len_many_records = bytearray(ibt_full)
    struct.pack_into("<i", zero_buf_len_many_records, 36, 0)
    struct.pack_into("<i", zero_buf_len_many_records, 112 + 28, 5_000_000)
    trunc_samples = ibt_full[:-8]

    for bad in [
        trunc_hdr,
        trunc_dsh,
        bytes(bad_num_buf),
        bytes(bad_var_off),
        bytes(bad_buf_off),
        bytes(bad_var_type),
        bytes(zero_buf_len_many_records),
        trunc_samples,
    ]:
        cases.append({"fn": "parse_header_hex", "args": [bad.hex()]})
        cases.append({"fn": "parse_disk_sub_header_hex", "args": [bad.hex()]})
        cases.append({"fn": "read_ibt_hex", "args": [bad.hex(), ["Speed"], 0]})
        cases.append({"fn": "read_irsdk_snapshot_hex", "args": [bad.hex(), False, ["Speed"], ["WeekendInfo"]]})
        cases.append({"fn": "parse_to_hex", "args": [bad.hex()]})

    out_path.parent.mkdir(parents=True, exist_ok=True)
    with out_path.open("w", encoding="utf-8") as f:
        for case in cases:
            f.write(json.dumps(case, ensure_ascii=False) + "\n")
    return len(cases)


if __name__ == "__main__":
    count = generate_cases(Path(__file__).resolve().parent / "cases.jsonl")
    print(f"Generated {count} differential test cases.")
