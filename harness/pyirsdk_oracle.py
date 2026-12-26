"""Pure-function oracle wrapping upstream kutu/pyirsdk for rust-anything differential testing."""

from __future__ import annotations

import json
import os
import re
import struct
import sys
import tempfile
from pathlib import Path

_UPSTREAM_DIR = Path(__file__).resolve().parent.parent / "upstream" / "pyirsdk"
if str(_UPSTREAM_DIR) not in sys.path:
    sys.path.insert(0, str(_UPSTREAM_DIR))

import irsdk  # noqa: E402
import yaml  # noqa: E402


def _normalize_var_value(value):
    if isinstance(value, bytes):
        return value[0] if len(value) == 1 else list(value)
    if isinstance(value, list):
        return [_normalize_var_value(v) for v in value]
    return value


def _normalize_yaml_value(value):
    if value is None or isinstance(value, (bool, int, float, str)):
        return value
    if isinstance(value, list):
        return [_normalize_yaml_value(v) for v in value]
    if isinstance(value, dict):
        return {str(k): _normalize_yaml_value(v) for k, v in value.items()}
    return str(value)


def _dump_json(obj) -> str:
    return json.dumps(obj, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def pad_car_num_py(car_num: str) -> int:
    if not car_num or not car_num.isascii() or not car_num.isdigit():
        raise ValueError(f"invalid car number: {car_num!r}")
    return int(irsdk.IRSDK()._pad_car_num(car_num))


def pack_broadcast(broadcast_type: int, var1: int, var2: int, var3: int) -> list[int]:
    if not (0 <= broadcast_type <= 13):
        raise ValueError(f"invalid broadcast_type: {broadcast_type}")
    captured: list[tuple[int, int]] = []

    class _FakeUser32:
        def RegisterWindowMessageW(self, _name):
            return 0xC123

        def SendNotifyMessageW(self, _hwnd, _msg_id, wparam, lparam):
            captured.append((wparam & 0xFFFFFFFF, lparam & 0xFFFFFFFF))
            return 1

    orig_windll = getattr(irsdk.ctypes, "windll", None)
    fake_windll = type("_FakeWinDLL", (), {"user32": _FakeUser32()})()
    try:
        irsdk.ctypes.windll = fake_windll
        ir = irsdk.IRSDK()
        # Mask to 16-bit for var1/var3 and 32-bit for var2 when invoking upstream _broadcast_msg
        # so arbitrary-precision Python ints match Win32 WPARAM/LPARAM widths.
        ir._broadcast_msg(broadcast_type, var1 & 0xFFFF, var2 & 0xFFFFFFFF, var3 & 0xFFFF)
    finally:
        if orig_windll is not None:
            irsdk.ctypes.windll = orig_windll
    wparam, lparam = captured[0]
    return [wparam, lparam]


def is_session_info_utf8_hex(data_hex: str) -> bool:
    raw = bytes.fromhex(data_hex)
    hdr_bytes = bytearray(112)
    struct.pack_into(
        "<iiiiiiiiiiiB",
        hdr_bytes,
        0,
        2,
        1,
        60,
        1,
        len(raw),
        112,
        0,
        112,
        1,
        0,
        1,
        0,
    )
    struct.pack_into("<iiii", hdr_bytes, 48, 1, 112 + len(raw), 1, 0)
    full = bytes(hdr_bytes) + raw
    tmp_path = None
    ir = irsdk.IRSDK()
    try:
        with tempfile.NamedTemporaryFile(delete=False, suffix=".bin") as f:
            f.write(full)
            tmp_path = f.name
        ir.startup(test_file=tmp_path)
        return bool(ir.is_session_info_utf8)
    finally:
        ir.shutdown()
        if tmp_path and os.path.exists(tmp_path):
            os.unlink(tmp_path)


def parse_header_hex(data_hex: str) -> str:
    try:
        raw = bytes.fromhex(data_hex)
    except ValueError:
        return _dump_json({"ok": False})

    try:
        hdr = irsdk.Header(raw)
        if (
            hdr.num_buf < 0
            or hdr.num_buf > 4
            or hdr.num_vars < 0
            or hdr.buf_len < 0
            or hdr.session_info_len < 0
            or hdr.session_info_offset < 0
            or hdr.var_header_offset < 0
        ):
            return _dump_json({"ok": False})

        var_buf = []
        for vb in hdr.var_buf:
            var_buf.append(
                {
                    "buf_len": vb._buf_len,
                    "buf_offset": vb._buf_offset,
                    "tick_count": vb.tick_count,
                    "tick_count_begin": vb.tick_count_begin,
                }
            )

        sorted_indices = sorted(
            range(len(hdr.var_buf)),
            key=lambda i: hdr.var_buf[i].tick_count,
            reverse=True,
        )
        latest_idx = sorted_indices[0] if sorted_indices else None
        unfrozen_idx = (
            sorted_indices[max(0, min(len(sorted_indices) - 1, 1))]
            if sorted_indices
            else None
        )

        return _dump_json(
            {
                "ok": True,
                "version": hdr.version,
                "status": hdr.status,
                "tick_rate": hdr.tick_rate,
                "session_info_update": hdr.session_info_update,
                "session_info_len": hdr.session_info_len,
                "session_info_offset": hdr.session_info_offset,
                "num_vars": hdr.num_vars,
                "var_header_offset": hdr.var_header_offset,
                "num_buf": hdr.num_buf,
                "buf_len": hdr.buf_len,
                "cur_buf_tick_count": hdr.cur_buf_tick_count,
                "cur_buf": hdr.cur_buf,
                "is_initialized": hdr.version >= 1 and len(hdr.var_buf) > 0,
                "latest_idx": latest_idx,
                "unfrozen_idx": unfrozen_idx,
                "var_buf": var_buf,
            }
        )
    except (struct.error, ValueError, IndexError):
        return _dump_json({"ok": False})


def parse_disk_sub_header_hex(data_hex: str) -> str:
    try:
        raw = bytes.fromhex(data_hex)
    except ValueError:
        return _dump_json({"ok": False})

    try:
        dsh = irsdk.DiskSubHeader(raw, 112)
        return _dump_json(
            {
                "ok": True,
                "session_start_date": dsh.session_start_date,
                "session_start_time": dsh.session_start_time,
                "session_end_time": dsh.session_end_time,
                "session_lap_count": dsh.session_lap_count,
                "session_record_count": dsh.session_record_count,
            }
        )
    except (struct.error, ValueError):
        return _dump_json({"ok": False})


def read_ibt_hex(data_hex: str, keys: list[str], sample_index: int) -> str:
    try:
        raw = bytes.fromhex(data_hex)
    except ValueError:
        return _dump_json({"ok": False})

    if len(raw) < 144:
        return _dump_json({"ok": False})

    tmp_path = None
    ibt = irsdk.IBT()
    try:
        with tempfile.NamedTemporaryFile(delete=False, suffix=".ibt") as f:
            f.write(raw)
            tmp_path = f.name

        ibt.open(tmp_path)
        hdr = ibt._header
        dsh = ibt._disk_header
        if (
            hdr.num_buf <= 0
            or hdr.num_buf > 4
            or hdr.num_vars < 0
            or hdr.buf_len < 0
            or hdr.session_info_len < 0
            or hdr.session_info_offset < 0
            or hdr.var_header_offset < 0
            or dsh.session_record_count < 0
            or (dsh.session_record_count > 0 and hdr.buf_len == 0)
            or hdr.var_buf[0].buf_offset < 0
            or hdr.var_buf[0].buf_offset > len(raw)
            or hdr.var_buf[0].buf_offset + dsh.session_record_count * hdr.buf_len > len(raw)
        ):
            return _dump_json({"ok": False})
        if hdr.session_info_len > 0 and (
            hdr.session_info_offset + hdr.session_info_len > len(raw)
        ):
            return _dump_json({"ok": False})

        vhs = []
        for vh in ibt._var_headers:
            if vh.type < 0 or vh.type >= len(irsdk.VAR_TYPE_MAP) or vh.offset < 0 or vh.count < 0:
                return _dump_json({"ok": False})
            elem_size = struct.calcsize(irsdk.VAR_TYPE_MAP[vh.type])
            if vh.offset + vh.count * elem_size > hdr.buf_len:
                return _dump_json({"ok": False})
            vhs.append(
                {
                    "type": vh.type,
                    "offset": vh.offset,
                    "count": vh.count,
                    "count_as_time": vh.count_as_time,
                    "name": vh.name,
                    "desc": vh.desc,
                    "unit": vh.unit,
                }
            )

        samples = {}
        latest = {}
        columns = {}
        rec_count = dsh.session_record_count
        for k in keys:
            if 0 <= sample_index < rec_count:
                samples[k] = _normalize_var_value(ibt.get(sample_index, k))
            else:
                samples[k] = None
            if rec_count > 0:
                latest[k] = _normalize_var_value(ibt[k])
            else:
                latest[k] = None
            col = ibt.get_all(k)
            columns[k] = None if col is None else [_normalize_var_value(v) for v in col]

        return _dump_json(
            {
                "ok": True,
                "record_count": rec_count,
                "tick": ibt.var_header_buffer_tick,
                "var_headers_names": ibt.var_headers_names,
                "var_headers": vhs,
                "samples": samples,
                "latest": latest,
                "columns": columns,
            }
        )
    except (struct.error, ValueError, IndexError, OSError):
        return _dump_json({"ok": False})
    finally:
        ibt.close()
        if tmp_path and os.path.exists(tmp_path):
            os.unlink(tmp_path)


def read_irsdk_snapshot_hex(
    data_hex: str, freeze: bool, var_keys: list[str], yaml_keys: list[str]
) -> str:
    try:
        raw = bytes.fromhex(data_hex)
    except ValueError:
        return _dump_json({"ok": False})

    if len(raw) < 48:
        return _dump_json({"ok": False})

    tmp_path = None
    ir = irsdk.IRSDK()
    try:
        with tempfile.NamedTemporaryFile(delete=False, suffix=".bin") as f:
            f.write(raw)
            tmp_path = f.name

        ok_start = ir.startup(test_file=tmp_path)
        hdr = ir._header
        if (
            hdr.num_buf < 0
            or hdr.num_buf > 4
            or hdr.num_vars < 0
            or hdr.buf_len < 0
            or hdr.session_info_len < 0
            or hdr.session_info_offset < 0
            or hdr.var_header_offset < 0
        ):
            return _dump_json({"ok": False})

        if ok_start:
            # Validate all var headers eagerly to match Rust's safe startup validation
            # (upstream IRSDK defers var_type/offset validation until each var is read).
            for vh in ir._var_headers:
                if (
                    vh.type < 0
                    or vh.type >= len(irsdk.VAR_TYPE_MAP)
                    or vh.offset < 0
                    or vh.count < 0
                ):
                    return _dump_json({"ok": False})
            if freeze:
                ir.freeze_var_buffer_latest()

        vars_out = {}
        yaml_out = {}
        yaml_updates = {}
        if ok_start:
            for k in var_keys:
                vars_out[k] = _normalize_var_value(ir[k]) if k in ir._var_headers_dict else None
            for k in yaml_keys:
                yaml_out[k] = _normalize_yaml_value(ir[k])
                try:
                    yaml_updates[k] = ir.get_session_info_update_by_key(k)
                except KeyError:
                    # Intentional fix documented in README: upstream irsdk.py creates
                    # session_info_dict[k] without an 'update' key when a section is missing.
                    yaml_updates[k] = None

        return _dump_json(
            {
                "ok": True,
                "is_initialized": bool(ir.is_initialized),
                "is_connected": bool(ir.is_connected) if ok_start else False,
                "is_session_info_utf8": bool(ir.is_session_info_utf8) if ok_start else False,
                "session_info_update": ir.session_info_update,
                "var_headers_names": ir.var_headers_names if ok_start else [],
                "vars": vars_out,
                "yaml": yaml_out,
                "yaml_updates": yaml_updates,
            }
        )
    except (struct.error, ValueError, IndexError, OSError, yaml.YAMLError):
        return _dump_json({"ok": False})
    finally:
        ir.shutdown()
        if tmp_path and os.path.exists(tmp_path):
            os.unlink(tmp_path)


def parse_yaml_section_hex(session_info_hex: str, key: str) -> str:
    try:
        raw = bytes.fromhex(session_info_hex)
    except ValueError:
        return _dump_json({"ok": False})

    # Construct a minimal in-memory IRSDK buffer carrying `raw` as its session_info
    # so we invoke upstream IRSDK._parse_yaml verbatim.
    hdr_bytes = bytearray(112)
    session_offset = 112
    struct.pack_into(
        "<iiiiiiiiiiiB",
        hdr_bytes,
        0,
        2,  # version
        1,  # status
        60,  # tick_rate
        1,  # session_info_update
        len(raw),  # session_info_len
        session_offset,  # session_info_offset
        0,  # num_vars
        112,  # var_header_offset
        1,  # num_buf
        0,  # buf_len
        1,  # cur_buf_tick_count
        0,  # cur_buf
    )
    struct.pack_into("<iiii", hdr_bytes, 48, 1, session_offset + len(raw), 1, 0)
    full = bytes(hdr_bytes) + raw

    tmp_path = None
    ir = irsdk.IRSDK()
    try:
        with tempfile.NamedTemporaryFile(delete=False, suffix=".bin") as f:
            f.write(full)
            tmp_path = f.name

        ir.startup(test_file=tmp_path)
        try:
            val = ir[key]
        except re.error:
            # Intentional fix documented in README: upstream irsdk.py interpolates `key`
            # into re.compile without re.escape; literal byte search treats it as missing.
            val = None
        return _dump_json({"ok": True, "value": _normalize_yaml_value(val)})
    except (struct.error, ValueError, IndexError, OSError, yaml.YAMLError):
        return _dump_json({"ok": False})
    finally:
        ir.shutdown()
        if tmp_path and os.path.exists(tmp_path):
            os.unlink(tmp_path)


def parse_to_hex(data_hex: str) -> str:
    try:
        raw = bytes.fromhex(data_hex)
    except ValueError:
        return _dump_json({"ok": False})

    if len(raw) < 48:
        return _dump_json({"ok": False})

    tmp_in = None
    tmp_out = None
    ir = irsdk.IRSDK()
    try:
        with tempfile.NamedTemporaryFile(delete=False, suffix=".bin") as f:
            f.write(raw)
            tmp_in = f.name
        with tempfile.NamedTemporaryFile(delete=False, suffix=".txt") as f:
            tmp_out = f.name

        ok_start = ir.startup(test_file=tmp_in)
        hdr = ir._header
        if (
            hdr.num_buf < 0
            or hdr.num_buf > 4
            or hdr.num_vars < 0
            or hdr.buf_len < 0
            or hdr.session_info_len < 0
            or hdr.session_info_offset < 0
            or hdr.var_header_offset < 0
        ):
            return _dump_json({"ok": False})
        if ok_start:
            if hdr.session_info_len > 0 and (
                hdr.session_info_offset + hdr.session_info_len > len(raw)
            ):
                return _dump_json({"ok": False})
            for vh in ir._var_headers:
                if (
                    vh.type < 0
                    or vh.type >= len(irsdk.VAR_TYPE_MAP)
                    or vh.offset < 0
                    or vh.count < 0
                ):
                    return _dump_json({"ok": False})
            try:
                ir.parse_to(tmp_out)
                text = Path(tmp_out).read_text(encoding="utf-8")
            except UnicodeDecodeError:
                # Intentional difference documented in README: Rust's parse_to decodes
                # undefined CP1252 / invalid UTF-8 bytes lossily with U+FFFD instead of
                # failing with UnicodeDecodeError.
                raw_si = ir._shared_mem[
                    hdr.session_info_offset : hdr.session_info_offset + hdr.session_info_len
                ].rstrip(b"\x00")
                encoding = "utf-8" if ir.is_session_info_utf8 else "cp1252"
                text = raw_si.decode(encoding, errors="replace") + "\n".join(
                    "{:32}{}".format(k, ir[k])
                    for k in sorted(ir._var_headers_dict.keys(), key=str.lower)
                )
            return _dump_json({"ok": True, "text": text})
        return _dump_json({"ok": True, "text": ""})
    except (struct.error, ValueError, IndexError, OSError):
        return _dump_json({"ok": False})
    finally:
        ir.shutdown()
        if tmp_in and os.path.exists(tmp_in):
            os.unlink(tmp_in)
        if tmp_out and os.path.exists(tmp_out):
            os.unlink(tmp_out)
