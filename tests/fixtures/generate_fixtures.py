"""Generates the MDF 3.x fixtures and the golden data used by the Rust tests.

Most fixtures are written by asammdf, which is the reference implementation for
this repository.  Three cases asammdf cannot express (bit level channel
layouts, unsorted data groups and the POLY/EXPO/LOGH conversions) are written
by ``mdf3_builder.py``; asammdf still reads every fixture back to produce the
golden values, so the expected data never comes from the Rust reader.

Run from the repository root::

    python tests/fixtures/generate_fixtures.py

Requires ``asammdf`` and ``numpy``.
"""

from __future__ import annotations

import json
import struct
import sys
from pathlib import Path

import numpy as np
from asammdf import MDF, Signal
from asammdf.blocks import v4_constants as v4c
from asammdf.blocks.v4_blocks import ChannelConversion as CC4

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import mdf3_builder as B  # noqa: E402

FIXTURES = HERE


# ---------------------------------------------------------------------------
# helpers around asammdf
# ---------------------------------------------------------------------------


def v4(**kwargs) -> CC4:
    base = dict(conversion_type=v4c.CONVERSION_TYPE_NON, unit="", ref_param_nr=0, val_param_nr=0)
    base.update(kwargs)
    return CC4(**base)


def save_v3(signals, name: str, version: str = "3.30", comment: str = "") -> Path:
    mdf = MDF(version=version)
    mdf.append(signals, comment=comment)
    path = FIXTURES / name
    mdf.save(path, overwrite=True)
    mdf.close()
    return path


def kind_of(samples: np.ndarray) -> str:
    if samples.ndim > 1:
        return "bytes"
    if samples.dtype.kind == "S":
        return "text"
    if samples.dtype.kind in "iub":
        return "int"
    return "float"


def to_json(samples: np.ndarray):
    if samples.ndim > 1:
        return [row.tobytes().hex() for row in samples]
    if samples.dtype.kind == "S":
        return [value.decode("latin-1").rstrip("\0") for value in samples]
    if samples.dtype.kind in "iub":
        return [int(value) for value in samples]
    return [float(value) for value in samples]


def golden_for(path: Path) -> dict:
    mdf = MDF(path)
    entry = {
        "file": path.name,
        "version": mdf.version,
        "groups": [],
    }
    if mdf.version >= "3.20":
        entry["start_time_ns"] = int(mdf.header.start_time.timestamp() * 1e9)
    entry["author"] = mdf.header.author
    # The header comment is not compared: asammdf rewrites it on read (it
    # appends a <common_properties> element and a history entry), so the text
    # in the file and the text asammdf reports are never equal.

    for gi, gp in enumerate(mdf.groups):
        master_index = mdf.masters_db.get(gi)
        master_name = gp.channels[master_index].name if master_index is not None else None
        master = mdf.get_master(gi)
        group = {
            "index": gi,
            "cycles": int(gp.channel_group.cycles_nr),
            "comment": gp.channel_group.comment or "",
            "master_name": master_name,
            "master": [float(v) for v in master],
            "channels": [],
        }
        for ci, ch in enumerate(gp.channels):
            if ci == master_index:
                continue
            signal = mdf.get(ch.name)
            phys = signal.samples
            raw = mdf.get(ch.name, raw=True).samples
            group["channels"].append(
                {
                    "name": ch.name,
                    "unit": (signal.unit or "").strip(),
                    "comment": (signal.comment or "").strip(),
                    "kind": kind_of(phys),
                    "samples": to_json(phys),
                    "raw": to_json(raw),
                }
            )
        entry["groups"].append(group)
    mdf.close()
    return entry


# ---------------------------------------------------------------------------
# fixtures written by asammdf
# ---------------------------------------------------------------------------


def fixture_basic() -> Path:
    """A small 3.30 file: linear conversion, units, comments, value-to-text."""
    t = np.array([0.0, 0.1, 0.2, 0.3, 0.4], dtype=np.float64)
    state = v4(
        conversion_type=v4c.CONVERSION_TYPE_TABX,
        # v4 stores "number of entries + 1" in ref_param_nr
        ref_param_nr=3,
        val_param_nr=2,
        unit="",
        val_0=0,
        val_1=1,
        text_0=b"off",
        text_1=b"on",
    )
    state.referenced_blocks["default_addr"] = b"invalid"

    signals = [
        Signal(
            samples=np.array([20.0, 20.5, 21.0, 21.5, 22.0], dtype=np.float64),
            timestamps=t,
            name="temp",
            unit="degC",
            comment="coolant temperature",
        ),
        Signal(
            samples=np.array([1013.0, 1013.5, 1014.0, 1014.5, 1015.0], dtype=np.float32),
            timestamps=t,
            name="pressure",
            unit="hPa",
        ),
        Signal(
            samples=np.array([0, 1, 2, 3, 4], dtype=np.uint16),
            timestamps=t,
            name="counter",
        ),
        Signal(
            samples=np.array([0, 1, 2, 1, 0], dtype=np.uint8),
            timestamps=t,
            name="state",
            conversion=state,
        ),
        Signal(
            samples=np.array([0.0, 0.5, 1.0, 1.5, 2.0], dtype=np.float64),
            timestamps=t,
            name="scaled",
            unit="V",
            conversion=v4(
                conversion_type=v4c.CONVERSION_TYPE_LIN,
                a=2.5,
                b=-1.0,
                ref_param_nr=2,
                val_param_nr=2,
            ),
        ),
    ]
    return save_v3(signals, "basic_330.mdf", "3.30", comment="basic fixture")


def fixture_types() -> Path:
    """Every MDF 3 data type, including strings, byte arrays and long names."""
    t = np.arange(4, dtype=np.float64) * 0.25
    long_name = "engine_speed_filtered_and_averaged_over_10_cycles"
    signals = [
        Signal(samples=np.array([0, 255, 1, 128], dtype=np.uint8), timestamps=t, name="u8"),
        Signal(samples=np.array([-128, 127, -1, 0], dtype=np.int8), timestamps=t, name="i8"),
        Signal(samples=np.array([0, 1, 65535, 4242], dtype=np.uint16), timestamps=t, name="u16"),
        Signal(samples=np.array([-32768, 32767, -1, 0], dtype=np.int16), timestamps=t, name="i16"),
        Signal(
            samples=np.array([0, 1, 4294967295, 70000], dtype=np.uint32), timestamps=t, name="u32"
        ),
        Signal(samples=np.array([-2147483648, 2147483647, -1, 0], dtype=np.int32), timestamps=t, name="i32"),
        Signal(
            samples=np.array([0, 1, 1 << 40, (1 << 53)], dtype=np.uint64), timestamps=t, name="u64"
        ),
        Signal(samples=np.array([0, -1, 1 << 40, -(1 << 40)], dtype=np.int64), timestamps=t, name="i64"),
        Signal(samples=np.array([1.5, -2.25, 0.0, 1e10], dtype=np.float32), timestamps=t, name="f32"),
        Signal(samples=np.array([1.5, -2.25, 0.0, 1e100], dtype=np.float64), timestamps=t, name="f64"),
        Signal(
            samples=np.array([b"abc", b"", b"text", b"de"], dtype="S4"), timestamps=t, name="str"
        ),
        Signal(
            samples=np.array(
                [[1, 2, 3], [4, 5, 6], [7, 8, 9], [10, 11, 12]], dtype=np.uint8
            ),
            timestamps=t,
            name="bytes",
        ),
        Signal(samples=np.array([1, 2, 3, 4], dtype=np.uint8), timestamps=t, name=long_name),
    ]
    return save_v3(signals, "types_330.mdf", "3.30", comment="one channel per data type")


def fixture_conversions() -> Path:
    """Conversions asammdf can write: linear, rational, tabular, algebraic."""
    t = np.arange(4, dtype=np.float64)
    raw = np.array([0, 1, 2, 3], dtype=np.uint16)
    tab = v4(
        conversion_type=v4c.CONVERSION_TYPE_TAB,
        ref_param_nr=6,
        val_param_nr=6,
        raw_0=0.0,
        raw_1=1.0,
        raw_2=2.0,
        phys_0=0.0,
        phys_1=10.0,
        phys_2=100.0,
    )
    tabi = v4(
        conversion_type=v4c.CONVERSION_TYPE_TABI,
        ref_param_nr=6,
        val_param_nr=6,
        raw_0=0.0,
        raw_1=2.0,
        raw_2=4.0,
        phys_0=0.0,
        phys_1=20.0,
        phys_2=40.0,
    )
    rat = v4(
        conversion_type=v4c.CONVERSION_TYPE_RAT,
        P1=1.0,
        P2=2.0,
        P3=3.0,
        P4=0.0,
        P5=1.0,
        P6=1.0,
        ref_param_nr=6,
        val_param_nr=6,
    )
    # asammdf rewrites "X" into "X1" when converting to MDF 3
    alg = v4(conversion_type=v4c.CONVERSION_TYPE_ALG, formula="X*3+1")
    lin = v4(
        conversion_type=v4c.CONVERSION_TYPE_LIN,
        a=0.5,
        b=10.0,
        ref_param_nr=2,
        val_param_nr=2,
    )
    signals = [
        Signal(samples=raw, timestamps=t, name="lin", unit="V", conversion=lin),
        Signal(samples=raw, timestamps=t, name="rat", conversion=rat),
        Signal(samples=raw, timestamps=t, name="tab", conversion=tab),
        Signal(samples=raw, timestamps=t, name="tabi", conversion=tabi),
        Signal(samples=raw, timestamps=t, name="alg", conversion=alg),
    ]
    return save_v3(signals, "conversions_330.mdf", "3.30", comment="channel conversions")


def fixture_header_300() -> Path:
    """An MDF 3.00 file: 164 byte header block and no absolute start time."""
    t = np.array([0.0, 1.0, 2.0], dtype=np.float64)
    signals = [
        Signal(samples=np.array([1.0, 2.0, 3.0], dtype=np.float64), timestamps=t, name="value", unit="m"),
        Signal(samples=np.array([1, 2, 3], dtype=np.uint8), timestamps=t, name="flag"),
    ]
    return save_v3(signals, "header_300.mdf", "3.00", comment="mdf 3.00 fixture")


def fixture_multidg() -> Path:
    """Three data groups with different cycle counts."""
    signals = [
        Signal(
            samples=np.array([0.0, 0.1, 0.2], dtype=np.float64),
            timestamps=np.array([0.0, 0.1, 0.2], dtype=np.float64),
            name="fast",
            unit="m/s",
        ),
        Signal(
            samples=np.array([0.0, 1.0], dtype=np.float64),
            timestamps=np.array([0.0, 1.0], dtype=np.float64),
            name="slow",
            unit="m/s",
        ),
        Signal(
            samples=np.array([7], dtype=np.uint16),
            timestamps=np.array([0.0], dtype=np.float64),
            name="single",
        ),
    ]
    mdf = MDF(version="3.30")
    for sig in signals:
        mdf.append([sig], comment=f"group for {sig.name}")
    path = FIXTURES / "multidg_330.mdf"
    mdf.save(path, overwrite=True)
    mdf.close()
    return path


def fixture_motorola() -> Path:
    """Big endian (Motorola) channels next to little endian ones."""
    t = np.array([0.0, 1.0, 2.0, 3.0], dtype=np.float64)
    signals = [
        Signal(samples=np.array([1, 2, 3, 4], dtype=">u2"), timestamps=t, name="be_u16", unit="V"),
        Signal(samples=np.array([-1, -2, 3, 4], dtype=">i2"), timestamps=t, name="be_i16"),
        Signal(samples=np.array([1, 2, 3, 4], dtype=">u4"), timestamps=t, name="be_u32"),
        Signal(samples=np.array([1.5, 2.5, 3.5, 4.5], dtype=">f4"), timestamps=t, name="be_f32"),
        Signal(samples=np.array([1.5, 2.5, 3.5, 4.5], dtype=">f8"), timestamps=t, name="be_f64"),
        Signal(samples=np.array([1, 2, 3, 4], dtype="<u2"), timestamps=t, name="le_u16"),
    ]
    return save_v3(signals, "motorola_330.mdf", "3.30", comment="big endian channels")


# ---------------------------------------------------------------------------
# fixtures written by mdf3_builder
# ---------------------------------------------------------------------------


def fixture_bitfields() -> Path:
    """Sub-byte and non byte aligned channels, which asammdf cannot write."""
    builder = B.Mdf3Builder(version="3.30")
    dg = builder.add_data_group(record_id_len=0)
    cg = dg.add_channel_group(record_id=1, comment="bit fields")

    time_ch = B.Channel(
        name="time", data_type=B.FLOAT, bit_count=64, start_offset=0, channel_type=1
    )
    channels = [
        B.Channel(name="flag_a", data_type=B.UNSIGNED_INTEL, bit_count=1, start_offset=64),
        B.Channel(name="flag_b", data_type=B.UNSIGNED_INTEL, bit_count=3, start_offset=65),
        B.Channel(name="nibble", data_type=B.UNSIGNED_INTEL, bit_count=4, start_offset=68),
        B.Channel(name="u12", data_type=B.UNSIGNED_INTEL, bit_count=12, start_offset=72),
        B.Channel(name="i4", data_type=B.SIGNED_INTEL, bit_count=4, start_offset=84),
        B.Channel(name="be_u8", data_type=B.UNSIGNED_MOTOROLA, bit_count=8, start_offset=88),
        B.Channel(
            name="be_u16",
            data_type=B.UNSIGNED_MOTOROLA,
            bit_count=16,
            start_offset=96,
        ),
    ]
    cg.channels = [time_ch] + channels
    record_bytes = cg.record_bytes

    rows = [
        # time, flag_a, flag_b, nibble, u12, i4, be_u8, be_u16
        (0.0, 1, 0b101, 0xA, 0x123, -1, 0x11, 0x1234),
        (0.5, 0, 0b010, 0x5, 0xFFF, 7, 0x22, 0xFFFF),
        (1.0, 1, 0b111, 0xF, 0x000, -8, 0x33, 0x0001),
        (1.5, 0, 0b001, 0x0, 0xABC, 0, 0x00, 0x8000),
    ]
    data = bytearray()
    for time, flag_a, flag_b, nibble, u12, i4, be_u8, be_u16 in rows:
        record = bytearray(record_bytes)
        B.pack_float(record, 0, time)
        B.pack_le(record, 64, 1, flag_a)
        B.pack_le(record, 65, 3, flag_b)
        B.pack_le(record, 68, 4, nibble)
        B.pack_le(record, 72, 12, u12)
        B.pack_le(record, 84, 4, i4 & 0xF)
        B.pack_be(record, 88, 8, be_u8)
        B.pack_be(record, 96, 16, be_u16)
        data += record
    cg.cycles = len(rows)
    dg.data = bytes(data)
    path = FIXTURES / "bitfields_330.mdf"
    builder.write(path)
    return path


def fixture_unsorted() -> Path:
    """One data group with two channel groups and record ids."""
    builder = B.Mdf3Builder(version="3.30")
    dg = builder.add_data_group(record_id_len=1)

    cg_a = B.ChannelGroup(record_id=1, comment="group A")
    cg_a.channels = [
        B.Channel(name="time", data_type=B.FLOAT, bit_count=64, start_offset=0, channel_type=1),
        B.Channel(name="a_u16", data_type=B.UNSIGNED_INTEL, bit_count=16, start_offset=64),
    ]
    cg_b = B.ChannelGroup(record_id=2, comment="group B")
    cg_b.channels = [
        B.Channel(name="time", data_type=B.FLOAT, bit_count=64, start_offset=0, channel_type=1),
        B.Channel(name="b_f32", data_type=B.FLOAT, bit_count=32, start_offset=64),
    ]
    dg.channel_groups = [cg_a, cg_b]

    rows_a = [(0.0, 10), (1.0, 20), (2.0, 30)]
    rows_b = [(0.0, 1.5), (1.0, 2.5)]

    data = bytearray()
    order = ["a", "b", "a", "b", "a"]
    ia = ib = 0
    for which in order:
        if which == "a":
            time, value = rows_a[ia]
            ia += 1
            record = bytearray(cg_a.record_bytes)
            B.pack_float(record, 0, time)
            B.pack_le(record, 64, 16, value)
            data += bytes([1]) + record
        else:
            time, value = rows_b[ib]
            ib += 1
            record = bytearray(cg_b.record_bytes)
            B.pack_float(record, 0, time)
            B.pack_float(record, 64, value, size=4)
            data += bytes([2]) + record

    cg_a.cycles = len(rows_a)
    cg_b.cycles = len(rows_b)
    dg.data = bytes(data)
    path = FIXTURES / "unsorted_330.mdf"
    builder.write(path)
    return path


def fixture_extra_conversions() -> Path:
    """POLY, EXPO, LOGH and TABX conversions, which asammdf cannot write."""
    builder = B.Mdf3Builder(version="3.30")
    dg = builder.add_data_group(record_id_len=0)
    cg = dg.add_channel_group(record_id=1, comment="extra conversions")

    raw_values = [1, 2, 3, 4]
    channels = [
        B.Channel(name="time", data_type=B.FLOAT, bit_count=64, start_offset=0, channel_type=1),
        B.Channel(
            name="poly",
            data_type=B.UNSIGNED_INTEL,
            bit_count=8,
            start_offset=64,
            conversion=B.Conversion("poly", unit="V", params=[2.0, 0.0, 0.0, 4.0, 0.0, 0.0]),
        ),
        B.Channel(
            name="poly_long",
            data_type=B.UNSIGNED_INTEL,
            bit_count=8,
            start_offset=72,
            conversion=B.Conversion(
                "poly", params=[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]
            ),
        ),
        B.Channel(
            name="rat",
            data_type=B.UNSIGNED_INTEL,
            bit_count=8,
            start_offset=80,
            conversion=B.Conversion("rat", params=[1.0, 2.0, 3.0, 0.0, 1.0, 1.0]),
        ),
        B.Channel(
            name="expo",
            data_type=B.UNSIGNED_INTEL,
            bit_count=8,
            start_offset=88,
            conversion=B.Conversion(
                "expo", params=[1.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]
            ),
        ),
        B.Channel(
            name="logh",
            data_type=B.UNSIGNED_INTEL,
            bit_count=8,
            start_offset=96,
            conversion=B.Conversion(
                "logh", params=[1.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]
            ),
        ),
        B.Channel(
            name="tabi",
            data_type=B.UNSIGNED_INTEL,
            bit_count=8,
            start_offset=104,
            conversion=B.Conversion(
                "tabi", unit="km/h", table=[(0.0, 0.0), (5.0, 50.0)]
            ),
        ),
        B.Channel(
            name="formula",
            data_type=B.UNSIGNED_INTEL,
            bit_count=8,
            start_offset=112,
            conversion=B.Conversion("formula", formula="X1*2+0.5"),
        ),
        B.Channel(
            name="text",
            data_type=B.UNSIGNED_INTEL,
            bit_count=8,
            start_offset=120,
            conversion=B.Conversion(
                "tabx", texts=[(1.0, "one"), (2.0, "two"), (3.0, "three")]
            ),
        ),
    ]
    cg.channels = channels
    record_bytes = cg.record_bytes
    data = bytearray()
    for value in raw_values:
        record = bytearray(record_bytes)
        B.pack_float(record, 0, float(value))
        for offset in (64, 72, 80, 88, 96, 104, 112, 120):
            B.pack_le(record, offset, 8, value)
        data += record
    cg.cycles = len(raw_values)
    dg.data = bytes(data)
    path = FIXTURES / "conversions_extra_330.mdf"
    builder.write(path)
    return path


# ---------------------------------------------------------------------------


def main() -> None:
    builders = [
        fixture_basic,
        fixture_types,
        fixture_conversions,
        fixture_header_300,
        fixture_multidg,
        fixture_motorola,
        fixture_bitfields,
        fixture_unsorted,
        fixture_extra_conversions,
    ]
    files = []
    for build in builders:
        path = build()
        print(f"wrote {path.name} ({path.stat().st_size} bytes)")
        files.append(path)

    golden = {"generator": f"asammdf {__import__('asammdf').__version__}", "files": []}
    for path in files:
        golden["files"].append(golden_for(path))

    out = FIXTURES / "golden.json"
    with open(out, "w", encoding="utf-8") as handle:
        json.dump(golden, handle, indent=1, ensure_ascii=False)
    print(f"wrote {out.name} ({out.stat().st_size} bytes)")


if __name__ == "__main__":
    main()