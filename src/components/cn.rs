//! Channel (`CN`) block support for MDF 3.

pub mod channel {
    use crate::block::{cn_desc_for, read_header, DynError};
    use crate::components::cc::conversion::{CcType, Conversion};
    use crate::components::ce::sourceinfo::SourceInfo;
    use crate::components::cg::channelgroup::ChannelGroup;
    use crate::components::dg::datagroup::DataGroup;
    use crate::data_serde::{latin1_to_string, trim_nul, DataValue, StringOrReal};
    use crate::parser::get_clean_text;
    use byteorder::{BigEndian, ByteOrder, LittleEndian};
    use std::fmt::Display;
    use std::io::Cursor;

    /// Physical quantity a channel is sampled against.
    ///
    /// MDF 3 only distinguishes master channels from value channels, so this is
    /// either `Time` (for a master channel) or `None`.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum SyncType {
        None,
        Time,
        Angle,
        Distance,
        Index,
    }

    /// MDF 3 channel type code: a normal value channel.
    pub const CHANNEL_TYPE_VALUE: u16 = 0;
    /// MDF 3 channel type code: the master (time) channel of a channel group.
    pub const CHANNEL_TYPE_MASTER: u16 = 1;

    /// MDF 3 channel data type codes.
    pub mod data_type {
        pub const UNSIGNED: u16 = 0;
        pub const SIGNED: u16 = 1;
        pub const FLOAT: u16 = 2;
        pub const DOUBLE: u16 = 3;
        pub const STRING: u16 = 7;
        pub const BYTEARRAY: u16 = 8;
        pub const UNSIGNED_MOTOROLA: u16 = 9;
        pub const SIGNED_MOTOROLA: u16 = 10;
        pub const FLOAT_MOTOROLA: u16 = 11;
        pub const DOUBLE_MOTOROLA: u16 = 12;
        pub const UNSIGNED_INTEL: u16 = 13;
        pub const SIGNED_INTEL: u16 = 14;
        pub const FLOAT_INTEL: u16 = 15;
        pub const DOUBLE_INTEL: u16 = 16;
    }

    /// One channel of a channel group.
    ///
    /// A channel is a bit field inside a record: `byte_offset` and `bit_offset`
    /// locate its first bit, `bit_count` gives its width. The conversion block
    /// turns raw values into physical values and carries the unit.
    #[derive(Debug, Clone)]
    pub struct Channel {
        name: String,
        short_name: String,
        display_name: String,
        description: String,
        source: SourceInfo,
        conversion: Conversion,
        unit: String,
        comment: String,
        cn_type: u16,
        data_type: u16,
        bit_offset: u8,
        byte_offset: u32,
        bit_count: u32,
        bytes_num: u32,
        master: bool,
        big_endian: bool,
        sampling_rate: f64,
        raw_min: f64,
        raw_max: f64,
        range_valid: bool,
    }

    impl Channel {
        /// Parses the `CN` block at `offset`.
        ///
        /// `file_big_endian` is the byte order declared by the file
        /// identification block and only applies to channels whose data type
        /// does not fix the byte order itself (types 0 to 3).
        pub fn new(
            buf: &mut Cursor<&[u8]>,
            offset: u64,
            file_big_endian: bool,
        ) -> Result<Self, DynError> {
            let header = read_header(buf, offset)?;
            if header.id != "CN" {
                return Err(format!(
                    "expected \"CN\" block at 0x{:X} but found \"{}\"",
                    offset, header.id
                )
                .into());
            }
            let desc = cn_desc_for(header.block_len).ok_or_else(|| {
                format!(
                    "unsupported CN block length {} at 0x{:X}",
                    header.block_len, offset
                )
            })?;
            let info = desc.try_parse_buf(buf, offset)?;

            let short_name = info.get_text_value("cn_short_name").unwrap_or_default();
            // The long and display name addresses are plain fields at the end
            // of the block, not links: they were appended to the block in
            // MDF 3.30 without changing the link list.
            let long_name_addr = info
                .get_data_value_first::<u32>("cn_tx_long_name")
                .unwrap_or(0);
            let name = if long_name_addr != 0 {
                get_clean_text(buf, long_name_addr as u64).unwrap_or(short_name.clone())
            } else {
                short_name.clone()
            };
            let display_name_addr = info
                .get_data_value_first::<u32>("cn_tx_display_name")
                .unwrap_or(0);
            let display_name = if display_name_addr != 0 {
                get_clean_text(buf, display_name_addr as u64).unwrap_or_default()
            } else {
                String::new()
            };

            let source = SourceInfo::new(
                buf,
                info.get_link_offset_normal("cn_ce_source").unwrap_or(0),
            )?;
            let conversion = Conversion::new(
                buf,
                info.get_link_offset_normal("cn_cc_conversion").unwrap_or(0),
            )?;
            let unit = conversion.get_unit().to_string();

            let description = info.get_text_value("cn_desc").unwrap_or_default();
            let comment_addr = info.get_link_offset_normal("cn_tx_comment").unwrap_or(0);
            let comment = if comment_addr != 0 {
                get_clean_text(buf, comment_addr).unwrap_or_default()
            } else {
                description.clone()
            };

            let cn_type: u16 = info.get_data_value_first::<u16>("cn_type").unwrap_or(0);
            let data_type: u16 = info
                .get_data_value_first::<u16>("cn_data_type")
                .unwrap_or(0);
            let bit_count: u32 = info
                .get_data_value_first::<u16>("cn_bit_count")
                .unwrap_or(0) as u32;
            let start_offset: u32 = info
                .get_data_value_first::<u16>("cn_start_offset")
                .unwrap_or(0) as u32
                + 8 * info
                    .get_data_value_first::<u16>("cn_additional_byte_offset")
                    .unwrap_or(0) as u32;
            let byte_offset = start_offset / 8;
            let bit_offset = (start_offset % 8) as u8;
            let sampling_rate: f64 = info.get_data_value_first("cn_sampling_rate").unwrap_or(0.0);
            let raw_min: f64 = info.get_data_value_first("cn_min").unwrap_or(0.0);
            let raw_max: f64 = info.get_data_value_first("cn_max").unwrap_or(0.0);
            let range_flag: u16 = info
                .get_data_value_first::<u16>("cn_range_flag")
                .unwrap_or(0);
            let range_valid = range_flag & 0x0001 != 0;

            let bytes_num = bit_count.div_ceil(8);
            let master = cn_type == CHANNEL_TYPE_MASTER;
            let big_endian = Self::resolve_big_endian(data_type, file_big_endian);

            Ok(Self {
                name,
                short_name,
                display_name,
                description,
                source,
                conversion,
                unit,
                comment,
                cn_type,
                data_type,
                bit_offset,
                byte_offset,
                bit_count,
                bytes_num,
                master,
                big_endian,
                sampling_rate,
                raw_min,
                raw_max,
                range_valid,
            })
        }

        fn resolve_big_endian(data_type: u16, file_big_endian: bool) -> bool {
            use data_type::*;
            match data_type {
                UNSIGNED_MOTOROLA | SIGNED_MOTOROLA | FLOAT_MOTOROLA | DOUBLE_MOTOROLA => true,
                UNSIGNED_INTEL | SIGNED_INTEL | FLOAT_INTEL | DOUBLE_INTEL => false,
                _ => file_big_endian,
            }
        }

        pub fn get_name(&self) -> &str {
            &self.name
        }

        /// The 32 byte short name as stored in the channel block.
        pub fn get_short_name(&self) -> &str {
            &self.short_name
        }

        /// The display name, or an empty string when the channel has none.
        pub fn get_display_name(&self) -> &str {
            &self.display_name
        }

        /// The 128 byte description field of the channel block.
        pub fn get_description(&self) -> &str {
            &self.description
        }

        /// Channel comment; falls back to the description field, which is where
        /// many tools (including asammdf) store short comments.
        pub fn get_comment(&self) -> &str {
            &self.comment
        }

        pub fn get_unit(&self) -> &str {
            &self.unit
        }

        pub fn get_sync_type(&self) -> &SyncType {
            if self.master {
                &SyncType::Time
            } else {
                &SyncType::None
            }
        }

        pub fn get_cn_type(&self) -> u16 {
            self.cn_type
        }

        pub fn is_master(&self) -> bool {
            self.master
        }

        pub fn get_data_type(&self) -> u16 {
            self.data_type
        }

        /// Human readable data type name, e.g. `"UNSIGNED_INTEL"`.
        pub fn get_data_type_name(&self) -> &'static str {
            use data_type::*;
            match self.data_type {
                UNSIGNED => "UNSIGNED",
                SIGNED => "SIGNED",
                FLOAT => "FLOAT",
                DOUBLE => "DOUBLE",
                STRING => "STRING",
                BYTEARRAY => "BYTEARRAY",
                UNSIGNED_MOTOROLA => "UNSIGNED_MOTOROLA",
                SIGNED_MOTOROLA => "SIGNED_MOTOROLA",
                FLOAT_MOTOROLA => "FLOAT_MOTOROLA",
                DOUBLE_MOTOROLA => "DOUBLE_MOTOROLA",
                UNSIGNED_INTEL => "UNSIGNED_INTEL",
                SIGNED_INTEL => "SIGNED_INTEL",
                FLOAT_INTEL => "FLOAT_INTEL",
                DOUBLE_INTEL => "DOUBLE_INTEL",
                _ => "UNKNOWN",
            }
        }

        /// True when the channel samples are decoded with a big endian layout.
        pub fn is_big_endian(&self) -> bool {
            self.big_endian
        }

        pub fn get_source(&self) -> &SourceInfo {
            &self.source
        }

        pub fn get_conversion(&self) -> &Conversion {
            &self.conversion
        }

        pub fn get_bit_size(&self) -> u32 {
            self.bit_count
        }

        pub fn get_byte_offset(&self) -> u32 {
            self.byte_offset
        }

        pub fn get_bit_offset(&self) -> u8 {
            self.bit_offset
        }

        /// Number of bytes occupied by the bit field, rounded up.
        pub fn get_bytes_num(&self) -> u32 {
            self.bytes_num
        }

        /// Number of bytes that must be read from the record to decode the field.
        pub fn get_field_bytes(&self) -> u32 {
            (self.bit_offset as u32 + self.bit_count).div_ceil(8)
        }

        /// Sampling interval in seconds of a virtual master channel.
        ///
        /// A virtual master channel stores no samples: its time stamps are
        /// `index * sampling_rate`. The value is `0` for real channels.
        pub fn get_sampling_rate(&self) -> f64 {
            self.sampling_rate
        }

        /// True for a master channel that carries no samples (`bit_count == 0`).
        pub fn is_virtual(&self) -> bool {
            self.master && self.bit_count == 0
        }

        /// Raw value range as recorded by the writer, if flagged as valid.
        pub fn get_raw_range(&self) -> Option<(f64, f64)> {
            if self.range_valid {
                Some((self.raw_min, self.raw_max))
            } else {
                None
            }
        }

        /// Decodes the raw samples of this channel without applying its
        /// conversion block.
        pub fn get_data_raw(
            &self,
            file: &mut Cursor<&[u8]>,
            dg: &DataGroup,
            cg: &ChannelGroup,
        ) -> Result<DataValue, DynError> {
            if self.is_virtual() {
                return Ok(self.virtual_samples(cg.get_cycle_count()));
            }
            match self.data_type {
                data_type::STRING => {
                    let mut out = Vec::with_capacity(cg.get_cycle_count() as usize);
                    for i in 0..cg.get_cycle_count() {
                        let bytes = dg.get_cn_bytes(cg.get_record_id(), i, file, self)?;
                        let text = latin1_to_string(&bytes);
                        out.push(trim_nul(&text).to_string());
                    }
                    Ok(DataValue::STRINGS(out))
                }
                data_type::BYTEARRAY => {
                    let mut out = Vec::with_capacity(cg.get_cycle_count() as usize);
                    for i in 0..cg.get_cycle_count() {
                        out.push(dg.get_cn_bytes(cg.get_record_id(), i, file, self)?);
                    }
                    Ok(DataValue::BYTEARRAY(out))
                }
                _ => self.get_numeric_raw(file, dg, cg),
            }
        }

        fn virtual_samples(&self, count: u64) -> DataValue {
            let rate = if self.sampling_rate != 0.0 {
                self.sampling_rate
            } else {
                1.0
            };
            DataValue::REAL((0..count).map(|i| i as f64 * rate).collect())
        }

        fn get_numeric_raw(
            &self,
            file: &mut Cursor<&[u8]>,
            dg: &DataGroup,
            cg: &ChannelGroup,
        ) -> Result<DataValue, DynError> {
            if self.get_field_bytes() > 8 {
                return Err(format!(
                    "channel \"{}\" needs {} bytes per sample, at most 8 are supported",
                    self.name,
                    self.get_field_bytes()
                )
                .into());
            }
            let count = cg.get_cycle_count() as usize;
            let signed = self.is_signed();
            let float = self.is_float();
            if float && self.bit_offset != 0 {
                return Err(format!(
                    "channel \"{}\" is a float with bit offset {}, which MDF does not allow",
                    self.name, self.bit_offset
                )
                .into());
            }
            let mut records: Vec<Vec<u8>> = Vec::with_capacity(count);
            for i in 0..cg.get_cycle_count() {
                records.push(dg.get_cn_bytes(cg.get_record_id(), i, file, self)?);
            }

            if float {
                if self.bit_count == 32 {
                    let mut out = Vec::with_capacity(count);
                    for rec in records.iter() {
                        out.push(if self.big_endian {
                            BigEndian::read_f32(rec)
                        } else {
                            LittleEndian::read_f32(rec)
                        });
                    }
                    return Ok(DataValue::SINGLE(out));
                }
                let mut out = Vec::with_capacity(count);
                for rec in records.iter() {
                    out.push(if self.big_endian {
                        BigEndian::read_f64(rec)
                    } else {
                        LittleEndian::read_f64(rec)
                    });
                }
                return Ok(DataValue::REAL(out));
            }

            let mut raw: Vec<u64> = Vec::with_capacity(count);
            for rec in records.iter() {
                raw.push(self.extract_bits(rec)?);
            }
            let mask = self.mask();
            if signed {
                let sign_bits = self.bit_count;
                match self.bit_count {
                    0..=8 => Ok(DataValue::INT8(
                        raw.into_iter()
                            .map(|v| sign_extend(v & mask, sign_bits) as i8)
                            .collect(),
                    )),
                    9..=16 => Ok(DataValue::INT16(
                        raw.into_iter()
                            .map(|v| sign_extend(v & mask, sign_bits) as i16)
                            .collect(),
                    )),
                    17..=32 => Ok(DataValue::INT32(
                        raw.into_iter()
                            .map(|v| sign_extend(v & mask, sign_bits) as i32)
                            .collect(),
                    )),
                    _ => Ok(DataValue::INT64(
                        raw.into_iter()
                            .map(|v| sign_extend(v & mask, sign_bits))
                            .collect(),
                    )),
                }
            } else {
                match self.bit_count {
                    0..=8 => Ok(DataValue::UINT8(
                        raw.into_iter().map(|v| (v & mask) as u8).collect(),
                    )),
                    9..=16 => Ok(DataValue::UINT16(
                        raw.into_iter().map(|v| (v & mask) as u16).collect(),
                    )),
                    17..=32 => Ok(DataValue::UINT32(
                        raw.into_iter().map(|v| (v & mask) as u32).collect(),
                    )),
                    _ => Ok(DataValue::UINT64(
                        raw.into_iter().map(|v| v & mask).collect(),
                    )),
                }
            }
        }

        /// Extracts the bit field of one sample from its record bytes.
        ///
        /// The bytes are interpreted as one integer in the channel's byte
        /// order, then the field is shifted and masked into place. For
        /// big endian (Motorola) channels the field starts at the most
        /// significant bit of the first byte, which is why the shift also
        /// accounts for the trailing bits.
        fn extract_bits(&self, rec: &[u8]) -> Result<u64, DynError> {
            if rec.len() * 8 < self.bit_offset as usize + self.bit_count as usize {
                return Err(format!(
                    "channel \"{}\" needs {} bits but only {} are available",
                    self.name,
                    self.bit_offset as usize + self.bit_count as usize,
                    rec.len() * 8
                )
                .into());
            }
            let value = if self.big_endian {
                match rec.len() {
                    1 => rec[0] as u64,
                    2 => BigEndian::read_u16(rec) as u64,
                    3 => ((rec[0] as u64) << 16) | ((rec[1] as u64) << 8) | rec[2] as u64,
                    4 => BigEndian::read_u32(rec) as u64,
                    5..=8 => {
                        let mut acc = 0u64;
                        for b in rec.iter() {
                            acc = (acc << 8) | *b as u64;
                        }
                        acc
                    }
                    _ => return Err("unsupported field width".into()),
                }
            } else {
                match rec.len() {
                    1 => rec[0] as u64,
                    2 => LittleEndian::read_u16(rec) as u64,
                    3 => (rec[0] as u64) | ((rec[1] as u64) << 8) | ((rec[2] as u64) << 16),
                    4 => LittleEndian::read_u32(rec) as u64,
                    5..=8 => {
                        let mut acc = 0u64;
                        for (i, b) in rec.iter().enumerate() {
                            acc |= (*b as u64) << (8 * i);
                        }
                        acc
                    }
                    _ => return Err("unsupported field width".into()),
                }
            };
            let shift = if self.big_endian {
                (rec.len() as u32 * 8)
                    .checked_sub(self.bit_offset as u32 + self.bit_count)
                    .ok_or("invalid bit layout")?
            } else {
                self.bit_offset as u32
            };
            Ok((value >> shift) & self.mask())
        }

        fn mask(&self) -> u64 {
            if self.bit_count >= 64 {
                u64::MAX
            } else {
                (1u64 << self.bit_count) - 1
            }
        }

        fn is_signed(&self) -> bool {
            use data_type::*;
            matches!(self.data_type, SIGNED | SIGNED_MOTOROLA | SIGNED_INTEL)
        }

        fn is_float(&self) -> bool {
            use data_type::*;
            matches!(
                self.data_type,
                FLOAT | DOUBLE | FLOAT_MOTOROLA | DOUBLE_MOTOROLA | FLOAT_INTEL | DOUBLE_INTEL
            )
        }

        /// Decodes the samples and applies the channel conversion.
        ///
        /// Numeric channels always come back as [`DataValue::REAL`]; channels
        /// with a value-to-text or range-to-text conversion come back as
        /// [`DataValue::MIXED`]; string and byte array channels are returned
        /// as is.
        pub fn get_data(
            &self,
            file: &mut Cursor<&[u8]>,
            dg: &DataGroup,
            cg: &ChannelGroup,
        ) -> Result<DataValue, DynError> {
            if self.is_virtual() {
                return Ok(self.virtual_samples(cg.get_cycle_count()));
            }
            let data_raw = self.get_data_raw(file, dg, cg)?;
            if data_raw.is_num() {
                let float_data: Vec<f64> = data_raw.try_into()?;
                if self.conversion.get_cc_type().is_num() {
                    let mut out = Vec::with_capacity(float_data.len());
                    for v in float_data {
                        out.push(self.conversion.convert_num_value(v));
                    }
                    Ok(DataValue::REAL(out))
                } else {
                    let mut out: Vec<StringOrReal> = Vec::with_capacity(float_data.len());
                    for v in float_data {
                        out.push(self.conversion.convert_to_mix(file, v)?);
                    }
                    Ok(DataValue::MIXED(out))
                }
            } else {
                Ok(data_raw)
            }
        }

        /// True when the channel's conversion yields text instead of numbers.
        pub fn is_text_conversion(&self) -> bool {
            matches!(
                self.conversion.get_cc_type(),
                CcType::Value2Text(_) | CcType::ValueRange2Text(_)
            )
        }
    }

    fn sign_extend(value: u64, bits: u32) -> i64 {
        if bits == 0 {
            0
        } else if bits >= 64 {
            value as i64
        } else {
            let shift = 64 - bits;
            ((value << shift) as i64) >> shift
        }
    }

    impl Display for Channel {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "Channel: {}", self.name)?;
            write!(f, "\n-----------Source: {}", self.source)?;
            write!(f, "\n-----------ChannelType: {}", self.cn_type)?;
            write!(f, "\n-----------SyncType: {:?}", self.sync_type())?;
            write!(
                f,
                "\n-----------Conversion: {}: {:?}",
                self.conversion.get_cc_name(),
                self.conversion.get_cc_type()
            )?;
            write!(f, "\n-----------Unit: {}", self.unit)?;
            write!(f, "\n-----------DataType: {}", self.data_type)?;
            write!(f, "\n-----------BitSize: {}", self.get_bit_size())?;
            write!(f, "\n-----------ByteOffset: {}", self.byte_offset)?;
            write!(f, "\n-----------BitOffset: {}", self.bit_offset)?;
            write!(f, "\nEND Channel ")
        }
    }

    impl Channel {
        fn sync_type(&self) -> SyncType {
            if self.master {
                SyncType::Time
            } else {
                SyncType::None
            }
        }
    }

    #[cfg(test)]
    mod channel_tests {
        use super::*;

        fn channel(data_type: u16, bit_count: u32, bit_offset: u8, big_endian: bool) -> Channel {
            Channel {
                name: "test".into(),
                short_name: "test".into(),
                display_name: String::new(),
                description: String::new(),
                source: SourceInfo::default(),
                conversion: Conversion::default(),
                unit: String::new(),
                comment: String::new(),
                cn_type: 0,
                data_type,
                bit_offset,
                byte_offset: 0,
                bit_count,
                bytes_num: bit_count.div_ceil(8),
                master: false,
                big_endian,
                sampling_rate: 0.0,
                raw_min: 0.0,
                raw_max: 0.0,
                range_valid: false,
            }
        }

        #[test]
        fn test_virtual_master_samples() {
            // A master channel without stored samples is generated from the
            // sampling rate.
            let mut ch = channel(data_type::UNSIGNED_INTEL, 0, 0, false);
            ch.cn_type = CHANNEL_TYPE_MASTER;
            ch.master = true;
            ch.sampling_rate = 0.5;
            assert!(ch.is_virtual());
            assert_eq!(
                ch.virtual_samples(4),
                DataValue::REAL(vec![0.0, 0.5, 1.0, 1.5])
            );
            // a missing sampling rate falls back to one sample per second
            ch.sampling_rate = 0.0;
            assert_eq!(ch.virtual_samples(3), DataValue::REAL(vec![0.0, 1.0, 2.0]));
        }

        #[test]
        fn test_little_endian_aligned() {
            let ch = channel(data_type::UNSIGNED_INTEL, 16, 0, false);
            assert_eq!(ch.extract_bits(&[0x34, 0x12]).unwrap(), 0x1234);
            let ch = channel(data_type::UNSIGNED_INTEL, 32, 0, false);
            assert_eq!(ch.extract_bits(&[1, 0, 0, 0]).unwrap(), 1);
        }

        #[test]
        fn test_little_endian_bit_offset() {
            // 4 bit field starting at bit 4 of a single byte
            let ch = channel(data_type::UNSIGNED_INTEL, 4, 4, false);
            assert_eq!(ch.extract_bits(&[0xF0]).unwrap(), 0x0F);
            assert_eq!(ch.extract_bits(&[0x50]).unwrap(), 0x05);
        }

        #[test]
        fn test_big_endian_aligned() {
            let ch = channel(data_type::UNSIGNED_MOTOROLA, 16, 0, true);
            assert_eq!(ch.extract_bits(&[0x12, 0x34]).unwrap(), 0x1234);
        }

        #[test]
        fn test_big_endian_sub_byte() {
            // Motorola fields start at the most significant bit
            let ch = channel(data_type::UNSIGNED_MOTOROLA, 4, 0, true);
            assert_eq!(ch.extract_bits(&[0xA5]).unwrap(), 0xA);
            // field starting at bit 4 spans into the next byte
            let ch = channel(data_type::UNSIGNED_MOTOROLA, 8, 4, true);
            assert_eq!(ch.extract_bits(&[0xAB, 0xCD]).unwrap(), 0xBC);
        }

        #[test]
        fn test_sign_extension() {
            assert_eq!(sign_extend(0b1111, 4), -1);
            assert_eq!(sign_extend(0b0111, 4), 7);
            assert_eq!(sign_extend(0xFF, 8), -1);
            assert_eq!(sign_extend(u64::MAX, 64), -1);
        }

        #[test]
        fn test_data_type_names() {
            assert_eq!(
                channel(data_type::FLOAT_MOTOROLA, 32, 0, true).get_data_type_name(),
                "FLOAT_MOTOROLA"
            );
            assert_eq!(
                channel(data_type::STRING, 64, 0, false).get_data_type_name(),
                "STRING"
            );
        }
    }
}
