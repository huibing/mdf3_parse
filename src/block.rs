//! Generic block header / descriptor machinery for MDF 3 files.
//!
//! Every MDF 3 block starts with a 2 byte identifier (`HD`, `DG`, `CG`, `CN`,
//! `CC`, `CE`, `TX`, `TR`, `PR`, `SR`) followed by a 16 bit block length. The
//! block layout is then a list of 32 bit *links* (addresses of other blocks,
//! `0` meaning "not present") followed by the block's own data fields.
//!
//! Unlike MDF 4 there is no block length of 8 bytes, no link count and no
//! 8 byte addresses, which is why this module carries its own descriptor table
//! instead of reusing the MDF 4 one.

use crate::data_serde::{latin1_to_string, trim_field, trim_nul, DataValue};
use byteorder::{ByteOrder, LittleEndian};
use indexmap::IndexMap;
use std::convert::TryInto;
use std::io::{Cursor, Read, Seek, SeekFrom};

pub type DynError = Box<dyn std::error::Error>;

/// The 4 byte header shared by all MDF 3 blocks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockHeader {
    /// Two character block identifier, e.g. `"DG"`.
    pub id: String,
    /// Total block size in bytes, including the 4 header bytes.
    pub block_len: u16,
    /// Absolute file offset the block was read from.
    pub address: u64,
}

impl BlockHeader {
    /// Number of payload bytes following the 4 header bytes.
    pub fn body_len(&self) -> usize {
        (self.block_len as usize).saturating_sub(4)
    }
}

/// Reads the `id` + `block_len` header of the block at `offset`.
pub fn read_header(buf: &mut Cursor<&[u8]>, offset: u64) -> Result<BlockHeader, DynError> {
    if offset == 0 {
        return Err("Invalid block offset 0".into());
    }
    buf.seek(SeekFrom::Start(offset))?;
    let mut head = [0u8; 4];
    buf.read_exact(&mut head)?;
    Ok(BlockHeader {
        id: latin1_to_string(&head[0..2]),
        block_len: LittleEndian::read_u16(&head[2..4]),
        address: offset,
    })
}

/// Reads the payload (everything after the 4 header bytes) of a block.
pub fn read_block_body(buf: &mut Cursor<&[u8]>, header: &BlockHeader) -> Result<Vec<u8>, DynError> {
    let mut body = vec![0u8; header.body_len()];
    buf.read_exact(&mut body)?;
    Ok(body)
}

/// Type of a data field inside a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldType {
    UINT16,
    UINT32,
    UINT64,
    INT16,
    REAL,
    /// Fixed size latin-1 text field of the given byte length.
    CHAR(usize),
    /// Opaque byte field of the given byte length.
    BYTES(usize),
}

impl FieldType {
    /// Number of bytes the field occupies in the block.
    pub fn size(&self) -> usize {
        match self {
            FieldType::UINT16 | FieldType::INT16 => 2,
            FieldType::UINT32 => 4,
            FieldType::UINT64 | FieldType::REAL => 8,
            FieldType::CHAR(n) | FieldType::BYTES(n) => *n,
        }
    }
}

/// Static description of one MDF 3 block variant.
///
/// A block type can have several variants that are told apart by the block
/// length (for example `HD` is 164 bytes before MDF 3.20 and 208 bytes from
/// MDF 3.20 on). Each variant gets its own descriptor.
#[derive(Debug)]
pub struct BlockDesc {
    /// Two character block identifier, without the `##` MDF 4 prefix.
    pub id: &'static str,
    /// Ordered names of the link fields. Each link is a little-endian `u32`.
    pub links: &'static [&'static str],
    /// Ordered data fields following the links.
    pub fields: &'static [(&'static str, FieldType)],
}

impl BlockDesc {
    pub fn check_id(&self, id: &[u8]) -> bool {
        self.id.as_bytes() == id
    }

    /// Size of the block described by this descriptor.
    pub fn block_len(&self) -> usize {
        4 + 4 * self.links.len() + self.fields.iter().map(|(_, f)| f.size()).sum::<usize>()
    }

    pub fn get_link_fields(&self) -> &'static [&'static str] {
        self.links
    }

    pub fn get_data_fields(&self) -> impl Iterator<Item = &'static str> {
        self.fields.iter().map(|(name, _)| *name)
    }

    /// Parses the block located at `offset`.
    ///
    /// Links are resolved into a name -> address map so that callers can use
    /// `get_link_offset_normal` instead of magic indices.
    pub fn try_parse_buf(
        &self,
        buf: &mut Cursor<&[u8]>,
        offset: u64,
    ) -> Result<BlockInfo, DynError> {
        let header = read_header(buf, offset)?;
        if !self.check_id(header.id.as_bytes()) {
            return Err(format!(
                "expected block \"{}\" at 0x{:X} but found \"{}\"",
                self.id, offset, header.id
            )
            .into());
        }
        let body = read_block_body(buf, &header)?;
        if body.len() < self.block_len() - 4 {
            return Err(format!(
                "block \"{}\" at 0x{:X} is truncated: {} bytes, expected {}",
                self.id,
                offset,
                body.len(),
                self.block_len() - 4
            )
            .into());
        }

        let mut pos = 0usize;
        let mut links: Vec<u32> = Vec::with_capacity(self.links.len());
        for _ in 0..self.links.len() {
            links.push(LittleEndian::read_u32(&body[pos..pos + 4]));
            pos += 4;
        }

        let mut data: IndexMap<String, DataValue> = IndexMap::new();
        for (name, field) in self.fields.iter() {
            let value = parse_field(&body[pos..], field)?;
            pos += field.size();
            data.insert((*name).to_string(), value);
        }

        let mut link_map: IndexMap<String, u32> = IndexMap::new();
        for (name, addr) in self.links.iter().zip(links.iter()) {
            link_map.insert((*name).to_string(), *addr);
        }

        Ok(BlockInfo {
            id: header.id,
            address: header.address,
            block_len: header.block_len,
            links,
            data,
            link_map,
        })
    }
}

fn parse_field(bytes: &[u8], field: &FieldType) -> Result<DataValue, DynError> {
    Ok(match field {
        FieldType::UINT16 => DataValue::UINT16(vec![LittleEndian::read_u16(bytes)]),
        FieldType::UINT32 => DataValue::UINT32(vec![LittleEndian::read_u32(bytes)]),
        FieldType::UINT64 => DataValue::UINT64(vec![LittleEndian::read_u64(bytes)]),
        FieldType::INT16 => DataValue::INT16(vec![LittleEndian::read_i16(bytes)]),
        FieldType::REAL => DataValue::REAL(vec![LittleEndian::read_f64(bytes)]),
        FieldType::CHAR(n) => {
            DataValue::CHAR(trim_field(&latin1_to_string(&bytes[..*n])).to_string())
        }
        FieldType::BYTES(n) => DataValue::BYTE(bytes[..*n].to_vec()),
    })
}

/// A parsed MDF 3 block: its links, its data fields and their names.
#[derive(Debug)]
pub struct BlockInfo {
    pub id: String,
    pub address: u64,
    pub block_len: u16,
    pub links: Vec<u32>,
    pub data: IndexMap<String, DataValue>,
    link_map: IndexMap<String, u32>,
}

impl BlockInfo {
    /// Returns the address stored in the named link, or `0` when the link is
    /// absent. MDF uses `0` as the "not present" address.
    pub fn get_link_offset_normal(&self, link_name: &str) -> Option<u64> {
        self.link_map.get(link_name).map(|v| *v as u64)
    }

    pub fn get_data_value(&self, data_name: &str) -> Option<&DataValue> {
        self.data.get(data_name)
    }

    pub fn retrieve_data_value(&mut self, data_name: &str) -> Option<DataValue> {
        self.data.swap_remove(data_name)
    }

    pub fn get_data_value_copy(&self, data_name: &str) -> Option<DataValue> {
        Some(self.data.get(data_name)?.clone())
    }

    /// Returns the first element of a data field, converted to `T`.
    pub fn get_data_value_first<T>(&self, data_name: &str) -> Option<T>
    where
        Vec<T>: TryFrom<DataValue, Error = &'static str>,
        T: Clone,
    {
        let data_vec: Vec<T> = self.get_data_value_copy(data_name)?.try_into().ok()?;
        data_vec.first().cloned()
    }

    /// Returns a data field that holds a single string.
    pub fn get_text_value(&self, data_name: &str) -> Option<String> {
        match self.data.get(data_name)? {
            DataValue::CHAR(s) => Some(trim_nul(s).to_string()),
            _ => None,
        }
    }

    pub fn get_id(&self) -> &str {
        &self.id
    }
}

/* ------------------------------------------------------------------------- */
/* Descriptor table                                                          */
/* ------------------------------------------------------------------------- */

pub const HD_LINKS: &[&str] = &["hd_dg_first", "hd_tx_comment", "hd_pr_program"];
pub const HD_FIELDS: &[(&str, FieldType)] = &[
    ("hd_dg_nr", FieldType::UINT16),
    ("hd_date", FieldType::CHAR(10)),
    ("hd_time", FieldType::CHAR(8)),
    ("hd_author", FieldType::CHAR(32)),
    ("hd_department", FieldType::CHAR(32)),
    ("hd_project", FieldType::CHAR(32)),
    ("hd_subject", FieldType::CHAR(32)),
];

/// MDF 3.20 and later extend the header block by 44 bytes.
pub const HD_320_FIELDS: &[(&str, FieldType)] = &[
    ("hd_dg_nr", FieldType::UINT16),
    ("hd_date", FieldType::CHAR(10)),
    ("hd_time", FieldType::CHAR(8)),
    ("hd_author", FieldType::CHAR(32)),
    ("hd_department", FieldType::CHAR(32)),
    ("hd_project", FieldType::CHAR(32)),
    ("hd_subject", FieldType::CHAR(32)),
    ("hd_abs_time", FieldType::UINT64),
    ("hd_tz_offset", FieldType::INT16),
    ("hd_time_quality", FieldType::UINT16),
    ("hd_timer_id", FieldType::CHAR(32)),
];

pub const DG_LINKS: &[&str] = &["dg_dg_next", "dg_cg_first", "dg_tr_trigger", "dg_data"];
pub const DG_FIELDS: &[(&str, FieldType)] = &[
    ("dg_cg_nr", FieldType::UINT16),
    ("dg_rec_id_len", FieldType::UINT16),
];

/// MDF 3.20 and later append 4 reserved bytes to the data group block.
pub const DG_320_FIELDS: &[(&str, FieldType)] = &[
    ("dg_cg_nr", FieldType::UINT16),
    ("dg_rec_id_len", FieldType::UINT16),
    ("dg_reserved", FieldType::BYTES(4)),
];

pub const CG_LINKS: &[&str] = &["cg_cg_next", "cg_cn_first", "cg_tx_comment"];
pub const CG_FIELDS: &[(&str, FieldType)] = &[
    ("cg_record_id", FieldType::UINT16),
    ("cg_cn_nr", FieldType::UINT16),
    ("cg_data_bytes", FieldType::UINT16),
    ("cg_cycle_nr", FieldType::UINT32),
];

/// MDF 3.30 appends the address of the sample reduction chain.
pub const CG_330_FIELDS: &[(&str, FieldType)] = &[
    ("cg_record_id", FieldType::UINT16),
    ("cg_cn_nr", FieldType::UINT16),
    ("cg_data_bytes", FieldType::UINT16),
    ("cg_cycle_nr", FieldType::UINT32),
    ("cg_sr_first", FieldType::UINT32),
];

pub const CN_LINKS: &[&str] = &[
    "cn_cn_next",
    "cn_cc_conversion",
    "cn_ce_source",
    "cn_cd_depend",
    "cn_tx_comment",
];
pub const CN_FIELDS: &[(&str, FieldType)] = &[
    ("cn_type", FieldType::UINT16),
    ("cn_short_name", FieldType::CHAR(32)),
    ("cn_desc", FieldType::CHAR(128)),
    ("cn_start_offset", FieldType::UINT16),
    ("cn_bit_count", FieldType::UINT16),
    ("cn_data_type", FieldType::UINT16),
    ("cn_range_flag", FieldType::UINT16),
    ("cn_min", FieldType::REAL),
    ("cn_max", FieldType::REAL),
    ("cn_sampling_rate", FieldType::REAL),
];
/// MDF 3.30 CN blocks append the address of the long name text block.
pub const CN_LONG_FIELDS: &[(&str, FieldType)] = &[
    ("cn_type", FieldType::UINT16),
    ("cn_short_name", FieldType::CHAR(32)),
    ("cn_desc", FieldType::CHAR(128)),
    ("cn_start_offset", FieldType::UINT16),
    ("cn_bit_count", FieldType::UINT16),
    ("cn_data_type", FieldType::UINT16),
    ("cn_range_flag", FieldType::UINT16),
    ("cn_min", FieldType::REAL),
    ("cn_max", FieldType::REAL),
    ("cn_sampling_rate", FieldType::REAL),
    ("cn_tx_long_name", FieldType::UINT32),
];
/// MDF 3.30 CN blocks also carry the display name address and the additional
/// byte offset used by channels that start beyond 64 KiB.
pub const CN_DISPLAY_FIELDS: &[(&str, FieldType)] = &[
    ("cn_type", FieldType::UINT16),
    ("cn_short_name", FieldType::CHAR(32)),
    ("cn_desc", FieldType::CHAR(128)),
    ("cn_start_offset", FieldType::UINT16),
    ("cn_bit_count", FieldType::UINT16),
    ("cn_data_type", FieldType::UINT16),
    ("cn_range_flag", FieldType::UINT16),
    ("cn_min", FieldType::REAL),
    ("cn_max", FieldType::REAL),
    ("cn_sampling_rate", FieldType::REAL),
    ("cn_tx_long_name", FieldType::UINT32),
    ("cn_tx_display_name", FieldType::UINT32),
    ("cn_additional_byte_offset", FieldType::UINT16),
];

pub const CE_ECU_FIELDS: &[(&str, FieldType)] = &[
    ("ce_type", FieldType::UINT16),
    ("ce_module_nr", FieldType::UINT16),
    ("ce_module_address", FieldType::UINT32),
    ("ce_description", FieldType::CHAR(80)),
    ("ce_ecu_id", FieldType::CHAR(32)),
    ("ce_reserved", FieldType::BYTES(4)),
];
pub const CE_VECTOR_FIELDS: &[(&str, FieldType)] = &[
    ("ce_type", FieldType::UINT16),
    ("ce_can_id", FieldType::UINT32),
    ("ce_can_ch_index", FieldType::UINT32),
    ("ce_message_name", FieldType::CHAR(36)),
    ("ce_sender_name", FieldType::CHAR(36)),
    ("ce_reserved", FieldType::BYTES(42)),
];
/// Common prefix of a channel conversion block; the parameter list that follows
/// depends on `cc_conversion_type` and is parsed in `components::cc`.
pub const CC_FIELDS: &[(&str, FieldType)] = &[
    ("cc_range_flag", FieldType::UINT16),
    ("cc_min_phy", FieldType::REAL),
    ("cc_max_phy", FieldType::REAL),
    ("cc_unit", FieldType::CHAR(20)),
    ("cc_conversion_type", FieldType::UINT16),
    ("cc_ref_param_nr", FieldType::UINT16),
];

/// Size of the fixed part of a CC block (header + common fields).
pub const CC_COMMON_SIZE: usize = 4 + 42;
/// Number of payload bytes taken by the CC common fields (after the header).
pub const CC_COMMON_BODY_SIZE: usize = 42;

static HD: BlockDesc = BlockDesc {
    id: "HD",
    links: HD_LINKS,
    fields: HD_FIELDS,
};
static HD_320: BlockDesc = BlockDesc {
    id: "HD",
    links: HD_LINKS,
    fields: HD_320_FIELDS,
};
static DG: BlockDesc = BlockDesc {
    id: "DG",
    links: DG_LINKS,
    fields: DG_FIELDS,
};
static DG_320: BlockDesc = BlockDesc {
    id: "DG",
    links: DG_LINKS,
    fields: DG_320_FIELDS,
};
static CG: BlockDesc = BlockDesc {
    id: "CG",
    links: CG_LINKS,
    fields: CG_FIELDS,
};
static CG_330: BlockDesc = BlockDesc {
    id: "CG",
    links: CG_LINKS,
    fields: CG_330_FIELDS,
};
static CN: BlockDesc = BlockDesc {
    id: "CN",
    links: CN_LINKS,
    fields: CN_FIELDS,
};
static CN_LONG: BlockDesc = BlockDesc {
    id: "CN",
    links: CN_LINKS,
    fields: CN_LONG_FIELDS,
};
static CN_DISPLAY: BlockDesc = BlockDesc {
    id: "CN",
    links: CN_LINKS,
    fields: CN_DISPLAY_FIELDS,
};
static CE_ECU: BlockDesc = BlockDesc {
    id: "CE",
    links: &[],
    fields: CE_ECU_FIELDS,
};
static CE_VECTOR: BlockDesc = BlockDesc {
    id: "CE",
    links: &[],
    fields: CE_VECTOR_FIELDS,
};
static CC: BlockDesc = BlockDesc {
    id: "CC",
    links: &[],
    fields: CC_FIELDS,
};

/// Size of a channel block without the optional trailing fields.
pub const CN_BLOCK_SIZE: u16 = 218;
/// Size of a channel block with a long name address.
pub const CN_LONGNAME_BLOCK_SIZE: u16 = 222;
/// Size of a channel block with long name, display name and byte offset.
pub const CN_DISPLAYNAME_BLOCK_SIZE: u16 = 228;
/// Size of a data group block before MDF 3.20.
pub const DG_BLOCK_SIZE: u16 = 24;
/// Size of a data group block from MDF 3.20 on.
pub const DG_POST_320_BLOCK_SIZE: u16 = 28;
/// Size of a channel group block before MDF 3.30.
pub const CG_BLOCK_SIZE: u16 = 26;
/// Size of a channel group block from MDF 3.30 on.
pub const CG_POST_330_BLOCK_SIZE: u16 = 30;
/// Size of a header block before MDF 3.20.
pub const HD_BLOCK_SIZE: u16 = 164;
/// Size of a header block from MDF 3.20 on.
pub const HD_POST_320_BLOCK_SIZE: u16 = 208;
/// Size of a channel extension (source information) block.
pub const CE_BLOCK_SIZE: u16 = 128;

/// Returns the descriptor matching a `CN` block of the given length.
pub fn cn_desc_for(block_len: u16) -> Option<&'static BlockDesc> {
    match block_len {
        CN_BLOCK_SIZE => Some(&CN),
        CN_LONGNAME_BLOCK_SIZE => Some(&CN_LONG),
        CN_DISPLAYNAME_BLOCK_SIZE => Some(&CN_DISPLAY),
        _ => None,
    }
}

/// Returns the descriptor matching the block located at `offset`.
///
/// Block types that share an identifier but differ by block length or by a
/// leading type field are disambiguated here.
pub fn block_desc_at(buf: &mut Cursor<&[u8]>, offset: u64) -> Result<&'static BlockDesc, DynError> {
    let header = read_header(buf, offset)?;
    let desc = match header.id.as_str() {
        "HD" => {
            if header.block_len >= HD_POST_320_BLOCK_SIZE {
                &HD_320
            } else {
                &HD
            }
        }
        "DG" => {
            if header.block_len >= DG_POST_320_BLOCK_SIZE {
                &DG_320
            } else {
                &DG
            }
        }
        "CG" => {
            if header.block_len >= CG_POST_330_BLOCK_SIZE {
                &CG_330
            } else {
                &CG
            }
        }
        "CN" => cn_desc_for(header.block_len).ok_or_else(|| {
            format!(
                "unsupported CN block length {} at 0x{:X}",
                header.block_len, offset
            )
        })?,
        "CE" => {
            buf.seek(SeekFrom::Start(offset + 4))?;
            let mut kind = [0u8; 2];
            buf.read_exact(&mut kind)?;
            match LittleEndian::read_u16(&kind) {
                2 => &CE_ECU,
                19 => &CE_VECTOR,
                other => {
                    return Err(
                        format!("unsupported CE source type {} at 0x{:X}", other, offset).into(),
                    )
                }
            }
        }
        "CC" => &CC,
        other => return Err(format!("unsupported block type \"{}\"", other).into()),
    };
    Ok(desc)
}

/// Returns the descriptor of a block variant by its symbolic name.
///
/// The names match the block types of the MDF 3 standard: `HD`, `DG`, `CG`,
/// `CN`, `CE`, `CC`.
pub fn get_block_desc_by_name(name: &str) -> Option<&'static BlockDesc> {
    match name.to_uppercase().as_str() {
        "HD" => Some(&HD_320),
        "DG" => Some(&DG_320),
        "CG" => Some(&CG_330),
        "CN" => Some(&CN_DISPLAY),
        "CE" => Some(&CE_ECU),
        "CC" => Some(&CC),
        _ => None,
    }
}

#[cfg(test)]
mod block_tests {
    use super::*;

    #[test]
    fn test_descriptor_sizes() {
        assert_eq!(HD.block_len(), HD_BLOCK_SIZE as usize);
        assert_eq!(HD_320.block_len(), HD_POST_320_BLOCK_SIZE as usize);
        assert_eq!(DG.block_len(), DG_BLOCK_SIZE as usize);
        assert_eq!(DG_320.block_len(), DG_POST_320_BLOCK_SIZE as usize);
        assert_eq!(CG.block_len(), CG_BLOCK_SIZE as usize);
        assert_eq!(CG_330.block_len(), CG_POST_330_BLOCK_SIZE as usize);
        assert_eq!(CN.block_len(), CN_BLOCK_SIZE as usize);
        assert_eq!(CN_LONG.block_len(), CN_LONGNAME_BLOCK_SIZE as usize);
        assert_eq!(CN_DISPLAY.block_len(), CN_DISPLAYNAME_BLOCK_SIZE as usize);
        assert_eq!(CE_ECU.block_len(), CE_BLOCK_SIZE as usize);
        assert_eq!(CE_VECTOR.block_len(), CE_BLOCK_SIZE as usize);
        assert_eq!(CC.block_len(), CC_COMMON_SIZE);
    }

    #[test]
    fn test_cn_desc_lookup() {
        // All three CN variants share the same five links; MDF 3.30 only
        // appends data fields.
        assert_eq!(cn_desc_for(218).unwrap().fields.len(), 10);
        assert_eq!(cn_desc_for(222).unwrap().links.len(), 5);
        assert_eq!(cn_desc_for(222).unwrap().fields.len(), 11);
        assert_eq!(cn_desc_for(228).unwrap().links.len(), 5);
        assert_eq!(cn_desc_for(228).unwrap().fields.len(), 13);
        assert!(cn_desc_for(999).is_none());
    }

    #[test]
    fn test_parse_field() {
        let body = [0x34u8, 0x12, 0, 0, 0, 0, 0, 0];
        assert_eq!(
            parse_field(&body, &FieldType::UINT16).unwrap(),
            DataValue::UINT16(vec![0x1234])
        );
        let text = b"abc\0\0\0";
        assert_eq!(
            parse_field(text, &FieldType::CHAR(6)).unwrap(),
            DataValue::CHAR("abc".to_string())
        );
    }
}
