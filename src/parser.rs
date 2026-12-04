//! File level parsing: identification block, header block and the public
//! reading API (`Mdf3Wrapper`).

use crate::block::{block_desc_at, read_header, DynError};
use crate::components::cg::channelgroup::ChannelGroup;
use crate::components::cn::channel::Channel;
use crate::components::dg::datagroup::{ChannelLink, DataGroup};
use crate::data_serde::DataValue;
use byteorder::{ByteOrder as _, LittleEndian};
use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime};
use lru::LruCache;
use memmap2::Mmap;
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::num::NonZeroUsize;
use std::path::PathBuf;

/// Byte order of the measurement data.
///
/// MDF 3 stores the byte order in the identification block; it applies to the
/// channels whose data type does not fix an endianness (types 0 to 3). The
/// block structures themselves are always little-endian.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ByteOrder {
    /// `0` in the file: little endian (Intel).
    Intel,
    /// `1` in the file: big endian (Motorola).
    Motorola,
}

impl ByteOrder {
    pub fn is_big_endian(&self) -> bool {
        matches!(self, ByteOrder::Motorola)
    }
}

/// Size of the identification block that starts every MDF file.
pub const ID_BLOCK_SIZE: usize = 64;
/// Offset of the header block; MDF 3 always places it right after the ID block.
pub const HD_BLOCK_OFFSET: u64 = 64;
/// Largest file that is loaded into memory; bigger files are memory mapped.
pub const MEMORY_FILE_LIMIT: u64 = 2 * 1024 * 1024 * 1024;

/// Returns the block type (`"HD"`, `"DG"`, …) stored at `offset`.
pub fn peek_block_type(buf: &mut Cursor<&[u8]>, offset: u64) -> Result<String, DynError> {
    Ok(read_header(buf, offset)?.id)
}

/// Reads a `TX` block and returns its text with the trailing NUL removed.
pub fn get_clean_text(buf: &mut Cursor<&[u8]>, offset: u64) -> Result<String, DynError> {
    if offset == 0 {
        return Ok(String::new());
    }
    let header = read_header(buf, offset)?;
    if header.id != "TX" {
        return Err(format!(
            "expected \"TX\" block at 0x{:X} but found \"{}\"",
            offset, header.id
        )
        .into());
    }
    let mut body = vec![0u8; header.body_len()];
    buf.read_exact(&mut body)?;
    Ok(crate::data_serde::trim_nul(&crate::data_serde::latin1_to_string(&body)).to_string())
}

/// Collects the offsets of a linked block chain (`DG`, `CG` or `CN`).
///
/// The first link of every one of those blocks points at the next block of the
/// same type, so a single walk covers all three chain kinds.
pub fn get_child_links(
    buf: &mut Cursor<&[u8]>,
    first_offset: u64,
    block_type: &str,
) -> Result<Vec<u64>, DynError> {
    let mut links: Vec<u64> = Vec::new();
    if first_offset == 0 {
        return Ok(links);
    }
    let desc = crate::block::get_block_desc_by_name(block_type)
        .ok_or_else(|| format!("unknown block type \"{}\" for link traversal", block_type))?;
    let next_field = *desc
        .links
        .first()
        .ok_or("block descriptor has no next link")?;
    let mut seen: std::collections::HashSet<u64> = std::collections::HashSet::new();
    let mut cur = first_offset;
    while cur != 0 {
        if !seen.insert(cur) {
            return Err(format!("cyclic {} block chain at 0x{:X}", block_type, cur).into());
        }
        links.push(cur);
        let d = block_desc_at(buf, cur)?;
        let info = d.try_parse_buf(buf, cur)?;
        cur = info.get_link_offset_normal(next_field).unwrap_or(0);
    }
    Ok(links)
}

/// File identification (`ID`) block, the first 64 bytes of every MDF file.
#[derive(Debug, Clone)]
pub struct IdBlock {
    pub file_identification: String,
    pub version_str: String,
    pub program_identification: String,
    pub byte_order: ByteOrder,
    pub float_format: u16,
    pub mdf_version: u16,
    pub code_page: u16,
    pub unfinalized_standard_flags: u16,
    pub unfinalized_custom_flags: u16,
}

impl IdBlock {
    pub fn new(buf: &mut Cursor<&[u8]>) -> Result<Self, DynError> {
        buf.seek(SeekFrom::Start(0))?;
        let mut head = [0u8; ID_BLOCK_SIZE];
        buf.read_exact(&mut head)?;
        let file_identification =
            crate::data_serde::trim_field(&crate::data_serde::latin1_to_string(&head[0..8]))
                .to_string();
        if file_identification != "MDF" {
            return Err(format!(
                "not an MDF file: expected \"MDF\" identifier, found \"{}\"",
                file_identification
            )
            .into());
        }
        let version_str =
            crate::data_serde::trim_field(&crate::data_serde::latin1_to_string(&head[8..16]))
                .to_string();
        let program_identification =
            crate::data_serde::trim_field(&crate::data_serde::latin1_to_string(&head[16..24]))
                .to_string();
        let byte_order = match LittleEndian::read_u16(&head[24..26]) {
            0 => ByteOrder::Intel,
            1 => ByteOrder::Motorola,
            other => return Err(format!("unsupported byte order code {}", other).into()),
        };
        let float_format = LittleEndian::read_u16(&head[26..28]);
        if float_format != 0 {
            return Err(format!(
                "unsupported floating point format {} (only IEEE 754 is defined)",
                float_format
            )
            .into());
        }
        Ok(Self {
            file_identification,
            version_str,
            program_identification,
            byte_order,
            float_format,
            mdf_version: LittleEndian::read_u16(&head[28..30]),
            code_page: LittleEndian::read_u16(&head[30..32]),
            unfinalized_standard_flags: LittleEndian::read_u16(&head[60..62]),
            unfinalized_custom_flags: LittleEndian::read_u16(&head[62..64]),
        })
    }
}

/// File level metadata taken from the identification and header blocks.
#[derive(Debug, Clone)]
pub struct MdfInfo {
    pub version: String,
    pub version_num: u16,
    pub program_id: String,
    pub byte_order: ByteOrder,
    pub code_page: u16,
    /// Start time in nanoseconds since the Unix epoch.
    pub time_stamp: u64,
    /// Start time formatted as `YYYY-MM-DD HH:MM:SS.nnnnnnnnn`.
    pub date_time: String,
    pub first_dg_offset: u64,
    pub dg_count: u16,
    pub author: String,
    pub department: String,
    pub project: String,
    pub subject: String,
    pub comment: String,
    pub timer_id: String,
    /// Time zone offset of the start time in minutes, `0` before MDF 3.20.
    pub tz_offset_min: i16,
    /// True when the writer did not finish the file.
    pub unfinalized: bool,
}

impl MdfInfo {
    pub fn new(file: &mut Cursor<&[u8]>) -> Result<Self, DynError> {
        let id = IdBlock::new(file)?;
        if id.mdf_version < 300 {
            return Err(format!(
                "MDF version {} is not supported: this reader handles MDF 3.00 to 3.30 \
                 (use mf4_parse for MDF 4 files)",
                id.version_str
            )
            .into());
        }
        if id.mdf_version > 330 {
            return Err(format!(
                "MDF version {} is not supported: this reader handles MDF 3.00 to 3.30 \
                 (use mf4_parse for MDF 4 files)",
                id.version_str
            )
            .into());
        }

        let desc = block_desc_at(file, HD_BLOCK_OFFSET)?;
        if desc.id != "HD" {
            return Err("header block not found at offset 64".into());
        }
        let info = desc.try_parse_buf(file, HD_BLOCK_OFFSET)?;

        let date = info.get_text_value("hd_date").unwrap_or_default();
        let time = info.get_text_value("hd_time").unwrap_or_default();
        let author = info.get_text_value("hd_author").unwrap_or_default();
        let department = info.get_text_value("hd_department").unwrap_or_default();
        let project = info.get_text_value("hd_project").unwrap_or_default();
        let subject = info.get_text_value("hd_subject").unwrap_or_default();
        let timer_id = info.get_text_value("hd_timer_id").unwrap_or_default();
        let tz_offset_min: i16 = info
            .get_data_value_first::<i16>("hd_tz_offset")
            .unwrap_or(0);
        let abs_time: u64 = info.get_data_value_first::<u64>("hd_abs_time").unwrap_or(0);
        let comment_addr = info.get_link_offset_normal("hd_tx_comment").unwrap_or(0);
        let comment = if comment_addr != 0 {
            get_clean_text(file, comment_addr).unwrap_or_default()
        } else {
            String::new()
        };

        let time_stamp = if abs_time != 0 {
            abs_time
        } else {
            parse_local_date_time(&date, &time).unwrap_or(0)
        };

        let offset = FixedOffset::east_opt(tz_offset_min as i32 * 60)
            .unwrap_or_else(|| FixedOffset::east_opt(0).unwrap());
        let date_time = match i64::try_from(time_stamp) {
            Ok(ns) => {
                let dt = DateTime::from_timestamp_nanos(ns).with_timezone(&offset);
                dt.format("%Y-%m-%d %H:%M:%S%.9f").to_string()
            }
            Err(_) => format!("{} {}", date, time),
        };

        Ok(Self {
            version: id.version_str,
            version_num: id.mdf_version,
            program_id: id.program_identification,
            byte_order: id.byte_order,
            code_page: id.code_page,
            time_stamp,
            date_time,
            first_dg_offset: info.get_link_offset_normal("hd_dg_first").unwrap_or(0),
            dg_count: info.get_data_value_first::<u16>("hd_dg_nr").unwrap_or(0),
            author,
            department,
            project,
            subject,
            comment,
            timer_id,
            tz_offset_min,
            unfinalized: id.unfinalized_standard_flags != 0 || id.unfinalized_custom_flags != 0,
        })
    }
}

/// Parses the `dd:mm:yyyy` / `HH:MM:SS` pair stored by MDF 3 before 3.20.
///
/// MDF 3 does not record a time zone in those versions, so the value is
/// interpreted as UTC to keep the result deterministic.
fn parse_local_date_time(date: &str, time: &str) -> Option<u64> {
    let date = NaiveDate::parse_from_str(date.trim(), "%d:%m:%Y").ok()?;
    let time = NaiveTime::parse_from_str(time.trim(), "%H:%M:%S").ok()?;
    let dt = NaiveDateTime::new(date, time);
    u64::try_from(dt.and_utc().timestamp_nanos_opt()?).ok()
}

/// A fully parsed MDF 3 file.
pub struct Mdf {
    pub mdfinfo: MdfInfo,
    pub data: Vec<DataGroup>,
}

impl Mdf {
    /// Parses every data group of the file.
    ///
    /// `app` is an optional progress callback receiving a percentage from 0 to
    /// 100.
    pub fn new<T: Fn(f64) + 'static>(
        file: &mut Cursor<&[u8]>,
        app: Option<&T>,
    ) -> Result<Self, DynError> {
        let mdfinfo = MdfInfo::new(file)?;
        let dg_links = get_child_links(file, mdfinfo.first_dg_offset, "DG")?;
        let total = dg_links.len().max(1);
        let mut data: Vec<DataGroup> = Vec::with_capacity(dg_links.len());
        let big_endian = mdfinfo.byte_order.is_big_endian();
        for (i, offset) in dg_links.iter().enumerate() {
            data.push(DataGroup::new(file, *offset, big_endian)?);
            if let Some(app) = app {
                app(((i + 1) as f64) * 100.0 / (total as f64));
            }
        }
        Ok(Self { mdfinfo, data })
    }

    /// Channel name -> link map over the whole file. Duplicated names keep the
    /// last occurrence, exactly like the MDF 4 reader.
    pub fn generate_channel_map(&self) -> HashMap<String, ChannelLink<'_>> {
        let mut map = HashMap::new();
        for dg in self.data.iter() {
            for cg in dg.get_channel_groups().iter() {
                for cn in cg.get_channels().iter() {
                    map.insert(cn.get_name().to_string(), ChannelLink(cn, cg, dg));
                }
            }
        }
        map
    }

    pub fn get_all_channel_names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for dg in self.data.iter() {
            for cg in dg.get_channel_groups().iter() {
                names.extend(cg.get_channel_names());
            }
        }
        names
    }

    /// Returns the channel names that appear more than once in the file.
    pub fn check_duplicate_channel(&self) -> Option<Vec<String>> {
        let mut seen: HashMap<String, usize> = HashMap::new();
        for name in self.get_all_channel_names() {
            *seen.entry(name).or_insert(0) += 1;
        }
        let dup: Vec<String> = seen
            .into_iter()
            .filter(|(_, count)| *count > 1)
            .map(|(name, _)| name)
            .collect();
        if dup.is_empty() {
            None
        } else {
            Some(dup)
        }
    }

    pub fn get_all_channel_groups(&self) -> Vec<&ChannelGroup> {
        let mut out = Vec::new();
        for dg in self.data.iter() {
            for cg in dg.get_channel_groups().iter() {
                out.push(cg);
            }
        }
        out
    }

    pub fn get_time_stamp(&self) -> String {
        self.mdfinfo.date_time.clone()
    }

    pub fn get_time_stamp_ns(&self) -> u64 {
        self.mdfinfo.time_stamp
    }

    pub fn nth_dg(&self, index: usize) -> Option<&DataGroup> {
        self.data.get(index)
    }

    /// True when every data group stores its records in a single channel group.
    pub fn is_sorted(&self) -> bool {
        self.data.iter().all(|dg| dg.is_sorted())
    }
}

/// File contents, either loaded into memory or memory mapped.
pub enum FileData {
    Mmap(Mmap),
    Buffer(Vec<u8>),
}

impl FileData {
    /// Read-only view of the underlying bytes.
    pub fn as_bytes(&self) -> &[u8] {
        match self {
            FileData::Mmap(m) => m,
            FileData::Buffer(b) => b.as_slice(),
        }
    }
}

/// Opens `path` and loads it into memory, or memory maps it when it is large.
pub fn load_file(path: PathBuf) -> Result<FileData, DynError> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    if len > MEMORY_FILE_LIMIT {
        // Safety: the mapping is read only and the file is not modified while
        // the map is alive.
        let mmap = unsafe { Mmap::map(&file)? };
        Ok(FileData::Mmap(mmap))
    } else {
        let mut buffer = Vec::with_capacity(len as usize);
        file.read_to_end(&mut buffer)?;
        Ok(FileData::Buffer(buffer))
    }
}

/// Convenience wrapper around a parsed MDF 3 file.
///
/// The API mirrors `mf4_parse::Mf4Wrapper` so that switching between MDF 3 and
/// MDF 4 files only changes the type name.
pub struct Mdf3Wrapper {
    mdf: Mdf,
    buf: FileData,
    /// channel name -> (data group index, channel group index, channel index)
    channel_cache: HashMap<String, (usize, usize, usize)>,
    /// (data group index, channel group index) -> time stamps
    master_cache: RefCell<LruCache<(usize, usize), DataValue>>,
}

impl Mdf3Wrapper {
    /// Parses the file at `file`, optionally reporting progress to `app`.
    pub fn new<T>(file: PathBuf, app: Option<&T>) -> Result<Self, DynError>
    where
        T: Fn(f64) + 'static,
    {
        let buf = load_file(file)?;
        let mut cursor = Cursor::new(buf.as_bytes());
        let mdf = Mdf::new(&mut cursor, app)?;
        let mut channel_cache: HashMap<String, (usize, usize, usize)> = HashMap::new();
        for (dg_index, dg) in mdf.data.iter().enumerate() {
            for (cg_index, cg) in dg.get_channel_groups().iter().enumerate() {
                for (cn_index, cn) in cg.get_channels().iter().enumerate() {
                    channel_cache.insert(cn.get_name().to_owned(), (dg_index, cg_index, cn_index));
                }
            }
        }
        Ok(Self {
            mdf,
            buf,
            channel_cache,
            master_cache: RefCell::new(LruCache::new(NonZeroUsize::new(5).unwrap())),
        })
    }

    /// Opens a file without a progress callback.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, DynError> {
        Self::new::<fn(f64)>(path.into(), None)
    }

    pub fn get_mdf_info(&self) -> &MdfInfo {
        &self.mdf.mdfinfo
    }

    pub fn get_mdf(&self) -> &Mdf {
        &self.mdf
    }

    pub fn get_channel_names(&self) -> Vec<String> {
        self.mdf.get_all_channel_names()
    }

    /// Returns the channel, its group and its data group for `channel_name`.
    pub fn get_channel_link(&self, channel_name: &str) -> Option<ChannelLink<'_>> {
        let (dg_index, cg_index, cn_index) = self.channel_cache.get(channel_name)?;
        self.get_channel_link_at(*dg_index, *cg_index, *cn_index)
    }

    pub fn get_channel_link_at(
        &self,
        dg_index: usize,
        cg_index: usize,
        cn_index: usize,
    ) -> Option<ChannelLink<'_>> {
        let dg = self.mdf.nth_dg(dg_index)?;
        let cg = dg.nth_cg(cg_index)?;
        let cn = cg.nth_cn(cn_index)?;
        Some(ChannelLink(cn, cg, dg))
    }

    /// Physical samples of a channel, with its conversion applied.
    pub fn get_channel_data(&self, channel_name: &str) -> Option<DataValue> {
        let ChannelLink(cn, cg, dg) = self.get_channel_link(channel_name)?;
        let mut buf = Cursor::new(self.buf.as_bytes());
        cn.get_data(&mut buf, dg, cg).ok()
    }

    /// Raw samples of a channel, before its conversion is applied.
    pub fn get_channel_raw_data(&self, channel_name: &str) -> Option<DataValue> {
        let ChannelLink(cn, cg, dg) = self.get_channel_link(channel_name)?;
        let mut buf = Cursor::new(self.buf.as_bytes());
        cn.get_data_raw(&mut buf, dg, cg).ok()
    }

    /// Textual samples of a channel.
    ///
    /// Works for string channels, for value-to-text and for range-to-text
    /// conversions. Numeric channels return `None`.
    pub fn get_channel_text_data(&self, channel_name: &str) -> Option<Vec<String>> {
        self.get_channel_data(channel_name)?.into_text()
    }

    /// Time stamps of a channel's samples, cached per channel group.
    pub fn get_channel_master_data(&self, channel_name: &str) -> Option<DataValue> {
        let (dg_index, cg_index, _) = self.channel_cache.get(channel_name)?;
        self.get_master_data_at(*dg_index, *cg_index)
    }

    /// Enumerates every channel group as `(data group index, channel group
    /// index, &ChannelGroup)`.
    ///
    /// Channel names may repeat inside a file (several groups can each have a
    /// `speed` channel), so name based lookups overwrite each other; use these
    /// indices when a stable address is needed.
    pub fn get_channel_group_refs(&self) -> Vec<(usize, usize, &ChannelGroup)> {
        let mut out = Vec::new();
        for (dg_index, dg) in self.mdf.data.iter().enumerate() {
            for (cg_index, cg) in dg.get_channel_groups().iter().enumerate() {
                out.push((dg_index, cg_index, cg));
            }
        }
        out
    }

    /// The master (time) channel of a channel group.
    pub fn get_master_channel_at(&self, dg_index: usize, cg_index: usize) -> Option<&Channel> {
        self.mdf.nth_dg(dg_index)?.nth_cg(cg_index)?.get_master()
    }

    /// Time stamps of a channel group, cached across calls.
    pub fn get_master_data_at(&self, dg_index: usize, cg_index: usize) -> Option<DataValue> {
        let mut master_cache = self.master_cache.borrow_mut();
        if let Some(data) = master_cache.get(&(dg_index, cg_index)) {
            return Some(data.clone());
        }
        let dg = self.mdf.nth_dg(dg_index)?;
        let cg = dg.nth_cg(cg_index)?;
        let master = cg.get_master()?;
        let mut buf = Cursor::new(self.buf.as_bytes());
        let data = master.get_data(&mut buf, dg, cg).ok()?;
        master_cache.put((dg_index, cg_index), data.clone());
        Some(data)
    }

    /// Physical samples of a channel addressed by indices.
    pub fn get_channel_data_at(
        &self,
        dg_index: usize,
        cg_index: usize,
        cn_index: usize,
    ) -> Option<DataValue> {
        let ChannelLink(cn, cg, dg) = self.get_channel_link_at(dg_index, cg_index, cn_index)?;
        let mut buf = Cursor::new(self.buf.as_bytes());
        cn.get_data(&mut buf, dg, cg).ok()
    }

    /// Raw samples of a channel addressed by indices.
    pub fn get_channel_raw_data_at(
        &self,
        dg_index: usize,
        cg_index: usize,
        cn_index: usize,
    ) -> Option<DataValue> {
        let ChannelLink(cn, cg, dg) = self.get_channel_link_at(dg_index, cg_index, cn_index)?;
        let mut buf = Cursor::new(self.buf.as_bytes());
        cn.get_data_raw(&mut buf, dg, cg).ok()
    }

    pub fn get_all_channel_groups(&self) -> Vec<&ChannelGroup> {
        self.mdf.get_all_channel_groups()
    }

    pub fn get_time_stamp(&self) -> String {
        self.mdf.get_time_stamp()
    }

    pub fn get_time_stamp_ns(&self) -> u64 {
        self.mdf.get_time_stamp_ns()
    }

    /// True when every data group stores its records in a single channel group.
    pub fn is_sorted(&self) -> bool {
        self.mdf.is_sorted()
    }

    /// Returns the channel names that appear more than once.
    pub fn check_duplicated(&self) -> Option<Vec<String>> {
        self.mdf.check_duplicate_channel()
    }

    /// Number of data groups in the file.
    pub fn get_data_group_count(&self) -> usize {
        self.mdf.data.len()
    }
}

impl std::fmt::Debug for Mdf3Wrapper {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mdf3Wrapper")
            .field("version", &self.mdf.mdfinfo.version)
            .field("data_groups", &self.mdf.data.len())
            .field("channels", &self.channel_cache.len())
            .finish()
    }
}

#[cfg(test)]
mod parser_tests {
    use super::*;

    #[test]
    fn test_parse_date_time() {
        // 01:02:2020 03:04:05 UTC
        let ns = parse_local_date_time("01:02:2020", "03:04:05").unwrap();
        assert_eq!(ns, 1_580_526_245_000_000_000);
    }

    #[test]
    fn test_rejects_mdf4() {
        // A 4.x identification block is rejected before the header is read.
        let mut head = vec![0u8; 64];
        head[0..8].copy_from_slice(b"MDF     ");
        head[8..16].copy_from_slice(b"4.10    ");
        LittleEndian::write_u16(&mut head[28..30], 410);
        let mut buf = Cursor::new(head.as_slice());
        let err = MdfInfo::new(&mut buf).unwrap_err().to_string();
        assert!(err.contains("not supported"), "unexpected error: {}", err);
        assert!(err.contains("4.10"), "unexpected error: {}", err);
    }

    #[test]
    fn test_id_block_fields() {
        let mut head = vec![0u8; 64];
        head[0..8].copy_from_slice(b"MDF     ");
        head[8..16].copy_from_slice(b"3.30    ");
        head[16..24].copy_from_slice(b"amdf8.8.");
        LittleEndian::write_u16(&mut head[24..26], 0);
        LittleEndian::write_u16(&mut head[28..30], 330);
        let mut buf = Cursor::new(head.as_slice());
        let id = IdBlock::new(&mut buf).unwrap();
        assert_eq!(id.file_identification, "MDF");
        assert_eq!(id.version_str, "3.30");
        assert_eq!(id.program_identification, "amdf8.8.");
        assert_eq!(id.mdf_version, 330);
        assert!(!id.byte_order.is_big_endian());
    }

    #[test]
    fn test_rejects_non_mdf() {
        let head = vec![0u8; 64];
        let mut buf = Cursor::new(head.as_slice());
        assert!(IdBlock::new(&mut buf).is_err());
    }
}
