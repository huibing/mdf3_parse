"""Minimal MDF 3.x writer used only to build test fixtures.

asammdf is the reference implementation for this repository and generates most
of the fixtures, but it cannot express three things this reader supports:

* channels that are not byte aligned (sub-byte bit fields),
* data groups with several channel groups and record ids (unsorted files),
* the POLY / EXPO / LOGH conversions, which asammdf can read but not write.

Those fixtures are assembled byte by byte here and are then verified by reading
them back with asammdf (see ``generate_fixtures.py``), so the golden values
still come from asammdf and not from this module.

The layout follows ASAM MDF 3.3. All block structures are little endian; the
``byte_order`` argument only affects how the *data* of channels whose type does
not fix an endianness is interpreted.
"""

from __future__ import annotations

import struct
from dataclasses import dataclass, field

# --- data type codes -------------------------------------------------------
UNSIGNED = 0
SIGNED = 1
FLOAT = 2
DOUBLE = 3
STRING = 7
BYTEARRAY = 8
UNSIGNED_MOTOROLA = 9
SIGNED_MOTOROLA = 10
FLOAT_MOTOROLA = 11
DOUBLE_MOTOROLA = 12
UNSIGNED_INTEL = 13
SIGNED_INTEL = 14
FLOAT_INTEL = 15
DOUBLE_INTEL = 16

# --- conversion type codes -------------------------------------------------
CC_NONE = 0xFFFF
CC_LINEAR = 0
CC_TABI = 1
CC_TAB = 2
CC_POLY = 6
CC_EXPO = 7
CC_LOGH = 8
CC_RAT = 9
CC_FORMULA = 10
CC_TABX = 11
CC_RTABX = 12


def _text(value: str, size: int) -> bytes:
    raw = value.encode("latin-1")
    if len(raw) > size:
        raise ValueError(f"text {value!r} does not fit into {size} bytes")
    return raw.ljust(size, b"\0")


@dataclass
class Conversion:
    """A channel conversion block."""

    kind: str
    unit: str = ""
    # linear
    a: float = 1.0
    b: float = 0.0
    # rat / poly / expo / logh
    params: list[float] = field(default_factory=list)
    # tab / tabi: list of (raw, phys)
    table: list[tuple[float, float]] = field(default_factory=list)
    # formula
    formula: str = ""
    # tabx: list of (raw, text); rtabx: list of (lower, upper, text)
    texts: list[tuple] = field(default_factory=list)
    default_text: str = ""

    def payload(self) -> tuple[int, int, bytes]:
        """Returns (conversion_type, ref_param_nr, parameter bytes)."""
        if self.kind == "linear":
            return CC_LINEAR, 2, struct.pack("<2d", self.b, self.a)
        if self.kind in ("poly", "rat"):
            code = CC_POLY if self.kind == "poly" else CC_RAT
            if len(self.params) != 6:
                raise ValueError(f"{self.kind} needs 6 parameters")
            return code, 6, struct.pack("<6d", *self.params)
        if self.kind in ("expo", "logh"):
            code = CC_EXPO if self.kind == "expo" else CC_LOGH
            if len(self.params) != 7:
                raise ValueError(f"{self.kind} needs 7 parameters")
            return code, 7, struct.pack("<7d", *self.params)
        if self.kind in ("tab", "tabi"):
            code = CC_TAB if self.kind == "tab" else CC_TABI
            body = b"".join(struct.pack("<2d", raw, phys) for raw, phys in self.table)
            return code, len(self.table), body
        if self.kind == "formula":
            raw = self.formula.encode("latin-1") + b"\0"
            return CC_FORMULA, len(raw), raw
        if self.kind == "tabx":
            body = b"".join(
                struct.pack("<d", raw) + _text(text, 32) for raw, text in self.texts
            )
            return CC_TABX, len(self.texts), body
        if self.kind == "none":
            return CC_NONE, 0, b""
        raise ValueError(f"unknown conversion kind {self.kind!r}")


@dataclass
class Channel:
    name: str
    data_type: int
    bit_count: int
    start_offset: int = 0
    channel_type: int = 0
    unit: str = ""
    comment: str = ""
    conversion: Conversion | None = None
    sampling_rate: float = 0.0
    source: str = ""

    @property
    def end_bit(self) -> int:
        return self.start_offset + self.bit_count


@dataclass
class ChannelGroup:
    record_id: int = 1
    comment: str = ""
    channels: list[Channel] = field(default_factory=list)
    data: bytes = b""
    cycles: int = 0

    @property
    def record_bytes(self) -> int:
        end = max((cn.end_bit for cn in self.channels), default=0)
        return (end + 7) // 8


@dataclass
class DataGroup:
    record_id_len: int = 0
    channel_groups: list[ChannelGroup] = field(default_factory=list)
    data: bytes = b""

    def add_channel_group(self, record_id: int = 1, comment: str = "") -> ChannelGroup:
        cg = ChannelGroup(record_id=record_id, comment=comment)
        self.channel_groups.append(cg)
        return cg


class Mdf3Builder:
    """Builds one MDF 3 file."""

    def __init__(self, version: str = "3.30", byte_order: int = 0, program: str = "pybuild"):
        if int(version.replace(".", "")) < 330:
            # Older versions use shorter CG/CN blocks; asammdf covers those.
            raise ValueError("the builder only emits MDF 3.30 blocks")
        self.version = version
        self.version_num = int(version.replace(".", ""))
        self.byte_order = byte_order
        self.program = program
        self.data_groups: list[DataGroup] = []
        self.author = "mdf3_parse fixtures"
        self.department = ""
        self.project = "mdf3_parse"
        self.subject = "fixture"
        self.comment = ""
        self.timer_id = ""

    # -- construction helpers ---------------------------------------------
    def add_data_group(self, record_id_len: int = 0) -> DataGroup:
        dg = DataGroup(record_id_len=record_id_len)
        self.data_groups.append(dg)
        return dg

    @property
    def _has_320_header(self) -> bool:
        return self.version_num >= 320

    @property
    def _has_330_cg(self) -> bool:
        return self.version_num >= 330

    # -- layout ------------------------------------------------------------
    def _assign_addresses(self) -> None:
        """Walks the blocks in emission order and assigns absolute addresses."""
        self._addr = 64
        self._tx_cache: dict[str, int] = {}

        self._hd_addr = 64
        self._addr += 208 if self._has_320_header else 164

        if self.comment:
            self._tx(self.comment)

        for dg in self.data_groups:
            dg._addr = self._addr
            self._addr += 28 if self._has_320_header else 24
            for cg in dg.channel_groups:
                cg._addr = self._addr
                self._addr += 30 if self._has_330_cg else 26
            for cg in dg.channel_groups:
                for cn in cg.channels:
                    cn._addr = self._addr
                    self._addr += 228  # CN with long name and display name
                    if cn.conversion is not None and cn.conversion.kind != "none":
                        cn._cc_addr = self._addr
                        self._addr += 46 + len(cn.conversion.payload()[2])
                    else:
                        cn._cc_addr = 0
                    if cn.source:
                        cn._ce_addr = self._addr
                        self._addr += 128
                    else:
                        cn._ce_addr = 0
                    if cn.comment:
                        cn._comment_addr = self._tx(cn.comment)
                    else:
                        cn._comment_addr = 0
                    if len(cn.name) > 31:
                        cn._long_name_addr = self._tx(cn.name)
                    else:
                        cn._long_name_addr = 0
            dg._data_addr = self._addr
            self._addr += len(dg.data)
        self._file_len = self._addr

    def _tx(self, text: str) -> int:
        if text in self._tx_cache:
            return self._tx_cache[text]
        addr = self._addr
        self._tx_cache[text] = addr
        self._addr += 4 + len(text.encode("latin-1")) + 1
        return addr

    # -- emission ----------------------------------------------------------
    def to_bytes(self) -> bytes:
        self._assign_addresses()
        buf = bytearray(self._file_len)

        # identification block
        buf[0:8] = b"MDF     "
        buf[8:16] = _text(self.version, 8)
        buf[16:24] = _text(self.program, 8)
        struct.pack_into("<H", buf, 24, self.byte_order)
        struct.pack_into("<H", buf, 26, 0)
        struct.pack_into("<H", buf, 28, self.version_num)
        struct.pack_into("<H", buf, 30, 0)

        # header block
        hd_len = 208 if self._has_320_header else 164
        struct.pack_into("<2sH", buf, self._hd_addr, b"HD", hd_len)
        struct.pack_into(
            "<I", buf, self._hd_addr + 4, self.data_groups[0]._addr if self.data_groups else 0
        )
        struct.pack_into("<I", buf, self._hd_addr + 8, self._tx_cache.get(self.comment, 0))
        struct.pack_into("<I", buf, self._hd_addr + 12, 0)
        struct.pack_into("<H", buf, self._hd_addr + 16, len(self.data_groups))
        buf[self._hd_addr + 18 : self._hd_addr + 28] = _text("01:02:2020", 10)
        buf[self._hd_addr + 28 : self._hd_addr + 36] = _text("03:04:05", 8)
        buf[self._hd_addr + 36 : self._hd_addr + 68] = _text(self.author, 32)
        buf[self._hd_addr + 68 : self._hd_addr + 100] = _text(self.department, 32)
        buf[self._hd_addr + 100 : self._hd_addr + 132] = _text(self.project, 32)
        buf[self._hd_addr + 132 : self._hd_addr + 164] = _text(self.subject, 32)
        if self._has_320_header:
            struct.pack_into("<Q", buf, self._hd_addr + 164, 1_580_526_245_000_000_000)
            struct.pack_into("<h", buf, self._hd_addr + 172, 0)
            struct.pack_into("<H", buf, self._hd_addr + 174, 0)
            buf[self._hd_addr + 176 : self._hd_addr + 208] = _text(self.timer_id, 32)

        for dg_index, dg in enumerate(self.data_groups):
            dg_len = 28 if self._has_320_header else 24
            struct.pack_into("<2sH", buf, dg._addr, b"DG", dg_len)
            next_dg = (
                self.data_groups[dg_index + 1]._addr
                if dg_index + 1 < len(self.data_groups)
                else 0
            )
            struct.pack_into("<I", buf, dg._addr + 4, next_dg)
            struct.pack_into(
                "<I", buf, dg._addr + 8, dg.channel_groups[0]._addr if dg.channel_groups else 0
            )
            struct.pack_into("<I", buf, dg._addr + 12, 0)
            struct.pack_into("<I", buf, dg._addr + 16, dg._data_addr)
            struct.pack_into("<H", buf, dg._addr + 20, len(dg.channel_groups))
            struct.pack_into("<H", buf, dg._addr + 22, dg.record_id_len)

            for cg_index, cg in enumerate(dg.channel_groups):
                cg_len = 30 if self._has_330_cg else 26
                struct.pack_into("<2sH", buf, cg._addr, b"CG", cg_len)
                next_cg = (
                    dg.channel_groups[cg_index + 1]._addr
                    if cg_index + 1 < len(dg.channel_groups)
                    else 0
                )
                struct.pack_into("<I", buf, cg._addr + 4, next_cg)
                struct.pack_into(
                    "<I", buf, cg._addr + 8, cg.channels[0]._addr if cg.channels else 0
                )
                struct.pack_into("<I", buf, cg._addr + 12, self._tx_cache.get(cg.comment, 0))
                struct.pack_into("<H", buf, cg._addr + 16, cg.record_id)
                struct.pack_into("<H", buf, cg._addr + 18, len(cg.channels))
                struct.pack_into("<H", buf, cg._addr + 20, cg.record_bytes)
                struct.pack_into("<I", buf, cg._addr + 22, cg.cycles)
                if self._has_330_cg:
                    struct.pack_into("<I", buf, cg._addr + 26, 0)

                for cn_index, cn in enumerate(cg.channels):
                    next_cn = (
                        cg.channels[cn_index + 1]._addr
                        if cn_index + 1 < len(cg.channels)
                        else 0
                    )
                    struct.pack_into("<2sH", buf, cn._addr, b"CN", 228)
                    struct.pack_into("<I", buf, cn._addr + 4, next_cn)
                    struct.pack_into("<I", buf, cn._addr + 8, cn._cc_addr)
                    struct.pack_into("<I", buf, cn._addr + 12, cn._ce_addr)
                    struct.pack_into("<I", buf, cn._addr + 16, 0)
                    struct.pack_into("<I", buf, cn._addr + 20, cn._comment_addr)
                    struct.pack_into("<H", buf, cn._addr + 24, cn.channel_type)
                    buf[cn._addr + 26 : cn._addr + 58] = _text(cn.name, 32)
                    buf[cn._addr + 58 : cn._addr + 186] = _text(cn.comment, 128)
                    struct.pack_into("<H", buf, cn._addr + 186, cn.start_offset)
                    struct.pack_into("<H", buf, cn._addr + 188, cn.bit_count)
                    struct.pack_into("<H", buf, cn._addr + 190, cn.data_type)
                    struct.pack_into("<H", buf, cn._addr + 192, 0)
                    struct.pack_into("<d", buf, cn._addr + 194, 0.0)
                    struct.pack_into("<d", buf, cn._addr + 202, 0.0)
                    struct.pack_into("<d", buf, cn._addr + 210, cn.sampling_rate)
                    struct.pack_into("<I", buf, cn._addr + 218, cn._long_name_addr)
                    struct.pack_into("<I", buf, cn._addr + 222, 0)
                    struct.pack_into("<H", buf, cn._addr + 226, 0)

                    if cn._cc_addr:
                        cc_type, ref_nr, payload = cn.conversion.payload()
                        struct.pack_into("<2sH", buf, cn._cc_addr, b"CC", 46 + len(payload))
                        struct.pack_into("<H", buf, cn._cc_addr + 4, 0)
                        struct.pack_into("<d", buf, cn._cc_addr + 6, 0.0)
                        struct.pack_into("<d", buf, cn._cc_addr + 14, 0.0)
                        buf[cn._cc_addr + 22 : cn._cc_addr + 42] = _text(cn.conversion.unit, 20)
                        struct.pack_into("<H", buf, cn._cc_addr + 42, cc_type)
                        struct.pack_into("<H", buf, cn._cc_addr + 44, ref_nr)
                        buf[cn._cc_addr + 46 : cn._cc_addr + 46 + len(payload)] = payload

                    if cn._ce_addr:
                        struct.pack_into("<2sH", buf, cn._ce_addr, b"CE", 128)
                        struct.pack_into("<H", buf, cn._ce_addr + 4, 2)  # ECU
                        struct.pack_into("<H", buf, cn._ce_addr + 6, 1)
                        struct.pack_into("<I", buf, cn._ce_addr + 8, 0x1234)
                        buf[cn._ce_addr + 12 : cn._ce_addr + 92] = _text(cn.source, 80)
                        buf[cn._ce_addr + 92 : cn._ce_addr + 124] = _text("ECU1", 32)

            buf[dg._data_addr : dg._data_addr + len(dg.data)] = dg.data

        for text, addr in self._tx_cache.items():
            raw = text.encode("latin-1")
            struct.pack_into("<2sH", buf, addr, b"TX", 4 + len(raw) + 1)
            buf[addr + 4 : addr + 4 + len(raw)] = raw
            buf[addr + 4 + len(raw)] = 0

        return bytes(buf)

    def write(self, path) -> None:
        with open(path, "wb") as handle:
            handle.write(self.to_bytes())


# ---------------------------------------------------------------------------
# bit packing helpers used to build the record bytes of the fixtures
# ---------------------------------------------------------------------------


def pack_le(record: bytearray, start_bit: int, bit_count: int, value: int) -> None:
    """Writes an Intel (little endian) bit field, LSB first."""
    value &= (1 << bit_count) - 1
    for i in range(bit_count):
        if (value >> i) & 1:
            pos = start_bit + i
            record[pos // 8] |= 1 << (pos % 8)


def pack_be(record: bytearray, start_bit: int, bit_count: int, value: int) -> None:
    """Writes a Motorola (big endian) bit field, MSB first."""
    value &= (1 << bit_count) - 1
    for i in range(bit_count):
        if (value >> (bit_count - 1 - i)) & 1:
            pos = start_bit + i
            record[pos // 8] |= 1 << (7 - pos % 8)


def pack_float(record: bytearray, start_bit: int, value: float, size: int = 8, big: bool = False) -> None:
    """Writes an IEEE float/double field."""
    fmt = (">" if big else "<") + ("f" if size == 4 else "d")
    record[start_bit // 8 : start_bit // 8 + size] = struct.pack(fmt, value)