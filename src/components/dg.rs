//! Data group (`DG`) block support and the raw record access layer.

pub mod datagroup {
    use crate::block::{block_desc_at, DynError};
    use crate::components::cg::channelgroup::ChannelGroup;
    use crate::components::cn::channel::Channel;
    use crate::data_serde::DataValue;
    use crate::parser::get_child_links;
    use std::collections::HashMap;
    use std::fmt::Display;
    use std::io::{Cursor, Read, Seek, SeekFrom};

    /// Width of the record id that prefixes each record of an unsorted group.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum RecIDSize {
        NORECID,
        UINT8,
        UINT16,
        UINT32,
        UINT64,
    }

    impl RecIDSize {
        pub fn byte_len(&self) -> u64 {
            match self {
                RecIDSize::NORECID => 0,
                RecIDSize::UINT8 => 1,
                RecIDSize::UINT16 => 2,
                RecIDSize::UINT32 => 4,
                RecIDSize::UINT64 => 8,
            }
        }

        pub fn from_len(len: u16) -> Option<Self> {
            match len {
                0 => Some(RecIDSize::NORECID),
                1 => Some(RecIDSize::UINT8),
                2 => Some(RecIDSize::UINT16),
                4 => Some(RecIDSize::UINT32),
                8 => Some(RecIDSize::UINT64),
                _ => None,
            }
        }
    }

    /// A channel together with the group it belongs to.
    pub struct ChannelLink<'a>(pub &'a Channel, pub &'a ChannelGroup, pub &'a DataGroup);

    impl ChannelLink<'_> {
        pub fn get_channel(&self) -> &Channel {
            self.0
        }

        pub fn get_channel_group(&self) -> &ChannelGroup {
            self.1
        }

        pub fn get_data_group(&self) -> &DataGroup {
            self.2
        }

        /// Time stamps of this channel's samples.
        pub fn get_master_channel_data(
            &self,
            file: &mut Cursor<&[u8]>,
        ) -> Result<DataValue, DynError> {
            if self.get_channel().is_master() {
                // not possible if the channel link is built from the public API
                Err("Master channel cannot have master data.".into())
            } else {
                let cg: &ChannelGroup = self.get_channel_group();
                let dg: &DataGroup = self.get_data_group();
                let master_cn: &Channel = cg
                    .get_master()
                    .ok_or::<DynError>("Cannot find master channel".into())?;
                master_cn.get_data(file, dg, cg)
            }
        }
    }

    /// One data group: the container of one or more channel groups sharing a
    /// single contiguous data block.
    ///
    /// Unlike MDF 4 there are no data lists, no zip blocks and no variable
    /// length signal data, so the record layout is fully described by the
    /// channel groups.
    pub struct DataGroup {
        rec_id_size: RecIDSize,
        data_offset: u64,
        data_len: u64,
        file_len: u64,
        channel_groups: Vec<ChannelGroup>,
        sorted: bool,
        rec_id_map: HashMap<u64, u32>,
        offsets_map: HashMap<u64, Vec<u64>>,
    }

    impl DataGroup {
        /// Parses the `DG` block at `offset` without validating the cycle counts.
        pub fn new_unchecked(
            buf: &mut Cursor<&[u8]>,
            offset: u64,
            file_big_endian: bool,
        ) -> Result<Self, DynError> {
            let desc = block_desc_at(buf, offset)?;
            let info = desc.try_parse_buf(buf, offset)?;
            let rec_id_len: u16 = info
                .get_data_value_first::<u16>("dg_rec_id_len")
                .unwrap_or(0);
            let rec_id_size = RecIDSize::from_len(rec_id_len).ok_or_else(|| {
                format!(
                    "invalid record id length {} in DG at 0x{:X}",
                    rec_id_len, offset
                )
            })?;
            let data_offset = info.get_link_offset_normal("dg_data").unwrap_or(0);

            let mut channel_groups: Vec<ChannelGroup> = Vec::new();
            let first_cg = info.get_link_offset_normal("dg_cg_first").unwrap_or(0);
            if first_cg != 0 {
                for link in get_child_links(buf, first_cg, "CG")? {
                    channel_groups.push(ChannelGroup::new(buf, link, file_big_endian)?);
                }
            }

            let file_len = buf.get_ref().len() as u64;
            let sorted = rec_id_size == RecIDSize::NORECID;
            let mut dg = Self {
                rec_id_size,
                data_offset,
                data_len: 0,
                file_len,
                channel_groups,
                sorted,
                rec_id_map: HashMap::new(),
                offsets_map: HashMap::new(),
            };
            dg.compute_layout(buf)?;
            Ok(dg)
        }

        /// Parses the `DG` block and validates the record counts.
        pub fn new(
            buf: &mut Cursor<&[u8]>,
            offset: u64,
            file_big_endian: bool,
        ) -> Result<Self, DynError> {
            let dg = Self::new_unchecked(buf, offset, file_big_endian)?;
            dg.check()?;
            Ok(dg)
        }

        /// Computes the data block size and, for unsorted groups, the offset of
        /// every record.
        fn compute_layout(&mut self, buf: &mut Cursor<&[u8]>) -> Result<(), DynError> {
            let rec_id_bytes = self.rec_id_size.byte_len();
            if self.sorted {
                if self.channel_groups.len() > 1 {
                    return Err("data group has several channel groups but no record ids".into());
                }
                if let Some(cg) = self.channel_groups.first() {
                    let record_bytes = cg.get_data_bytes() as u64;
                    self.rec_id_map
                        .insert(cg.get_record_id(), cg.get_data_bytes());
                    self.data_len = cg.get_cycle_count() * record_bytes;
                }
            } else {
                let mut total = 0u64;
                for cg in self.channel_groups.iter() {
                    total += cg.get_cycle_count() * (rec_id_bytes + cg.get_data_bytes() as u64);
                    self.rec_id_map
                        .insert(cg.get_record_id(), cg.get_data_bytes());
                }
                self.data_len = total;
                self.build_offsets(buf)?;
            }
            Ok(())
        }

        /// Walks the data block once and records where every record starts.
        fn build_offsets(&mut self, buf: &mut Cursor<&[u8]>) -> Result<(), DynError> {
            let rec_id_bytes = self.rec_id_size.byte_len() as usize;
            if rec_id_bytes == 0 || self.data_offset == 0 {
                return Ok(());
            }
            let available = self.file_len.saturating_sub(self.data_offset);
            let limit = self.data_len.min(available);
            let mut cur = 0u64;
            let mut id_buf = [0u8; 8];
            while cur + rec_id_bytes as u64 <= limit {
                buf.seek(SeekFrom::Start(self.data_offset + cur))?;
                buf.read_exact(&mut id_buf[..rec_id_bytes])?;
                let rec_id = match self.rec_id_size {
                    RecIDSize::UINT8 => id_buf[0] as u64,
                    RecIDSize::UINT16 => u16::from_le_bytes([id_buf[0], id_buf[1]]) as u64,
                    RecIDSize::UINT32 => {
                        u32::from_le_bytes([id_buf[0], id_buf[1], id_buf[2], id_buf[3]]) as u64
                    }
                    RecIDSize::UINT64 => u64::from_le_bytes(id_buf),
                    RecIDSize::NORECID => break,
                };
                let record_bytes = match self.rec_id_map.get(&rec_id) {
                    Some(size) => *size as u64,
                    None => {
                        return Err(format!(
                            "record id {} at data offset {} does not match any channel group",
                            rec_id, cur
                        )
                        .into())
                    }
                };
                let data_at = cur + rec_id_bytes as u64;
                self.offsets_map.entry(rec_id).or_default().push(data_at);
                cur = data_at + record_bytes;
            }
            Ok(())
        }

        /// Validates that the cycle counts declared by the channel groups match
        /// the amount of data actually present.
        pub fn check(&self) -> Result<(), DynError> {
            if self.sorted {
                if self.data_offset != 0 && self.data_offset + self.data_len > self.file_len {
                    return Err(format!(
                        "data group data block (0x{:X} + {} bytes) exceeds the file size {}",
                        self.data_offset, self.data_len, self.file_len
                    )
                    .into());
                }
            } else {
                for cg in self.channel_groups.iter() {
                    let found = self
                        .offsets_map
                        .get(&cg.get_record_id())
                        .map(|v| v.len())
                        .unwrap_or(0);
                    if found != cg.get_cycle_count() as usize {
                        return Err(format!(
                            "channel group {} declares {} cycles but {} records were found",
                            cg.get_record_id(),
                            cg.get_cycle_count(),
                            found
                        )
                        .into());
                    }
                }
            }
            Ok(())
        }

        pub fn is_sorted(&self) -> bool {
            self.sorted
        }

        pub fn get_rec_id_size(&self) -> RecIDSize {
            self.rec_id_size
        }

        pub fn get_channel_groups(&self) -> &Vec<ChannelGroup> {
            &self.channel_groups
        }

        pub fn nth_cg(&self, n: usize) -> Option<&ChannelGroup> {
            self.channel_groups.get(n)
        }

        /// Absolute file offset of the data block.
        pub fn get_data_offset(&self) -> u64 {
            self.data_offset
        }

        /// Size of the data block in bytes.
        pub fn get_data_len(&self) -> u64 {
            self.data_len
        }

        /// Builds a channel name -> link map for this data group.
        pub fn create_map(&self) -> HashMap<String, ChannelLink<'_>> {
            let mut map = HashMap::new();
            for cg in self.channel_groups.iter() {
                for cn in cg.get_channels().iter() {
                    map.insert(cn.get_name().to_string(), ChannelLink(cn, cg, self));
                }
            }
            map
        }

        /// Offset of record `index` of the given channel group, relative to the
        /// start of the data block.
        pub fn record_offset(&self, rec_id: u64, index: u64) -> Result<u64, DynError> {
            if self.sorted {
                let record_bytes = self
                    .rec_id_map
                    .get(&rec_id)
                    .copied()
                    .ok_or::<DynError>("unknown channel group record id".into())?
                    as u64;
                Ok(index * record_bytes)
            } else {
                self.offsets_map
                    .get(&rec_id)
                    .and_then(|v| v.get(index as usize))
                    .copied()
                    .ok_or_else(|| {
                        format!(
                            "record {} of channel group {} is out of range",
                            index, rec_id
                        )
                        .into()
                    })
            }
        }

        /// Reads the bytes of one channel sample.
        ///
        /// Only the bytes needed by the bit field are read, which keeps the
        /// per sample cost independent of the record width.
        pub fn get_cn_bytes(
            &self,
            rec_id: u64,
            index: u64,
            file: &mut Cursor<&[u8]>,
            cn: &Channel,
        ) -> Result<Vec<u8>, DynError> {
            let rel = self.record_offset(rec_id, index)?;
            let abs = self.data_offset + rel + cn.get_byte_offset() as u64;
            let len = cn.get_field_bytes() as usize;
            let end = abs + len as u64;
            if end > self.file_len {
                return Err(format!(
                    "channel \"{}\" sample {} at 0x{:X} is outside the file",
                    cn.get_name(),
                    index,
                    abs
                )
                .into());
            }
            file.seek(SeekFrom::Start(abs))?;
            let mut out = vec![0u8; len];
            file.read_exact(&mut out)?;
            Ok(out)
        }

        /// Reads a complete record (record id excluded).
        pub fn get_record(
            &self,
            rec_id: u64,
            index: u64,
            file: &mut Cursor<&[u8]>,
        ) -> Result<Vec<u8>, DynError> {
            let rel = self.record_offset(rec_id, index)?;
            let size = self
                .rec_id_map
                .get(&rec_id)
                .copied()
                .ok_or::<DynError>("unknown channel group record id".into())?
                as usize;
            let abs = self.data_offset + rel;
            file.seek(SeekFrom::Start(abs))?;
            let mut out = vec![0u8; size];
            file.read_exact(&mut out)?;
            Ok(out)
        }
    }

    impl Display for DataGroup {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(
                f,
                "DataGroup Info:\nData offset at: 0x{:X}",
                self.data_offset
            )?;
            write!(f, "\nRecIDSize: {:?}", self.rec_id_size)?;
            write!(f, "\nDataBytes: {}", self.data_len)?;
            write!(f, "\nSorted: {}", self.sorted)?;
            write!(f, "\nChannelGroup number={}:", self.channel_groups.len())?;
            for (ind, cg) in self.channel_groups.iter().enumerate() {
                write!(f, "\n\nChannelGroup [{}]", ind)?;
                write!(f, "\n----Comment: {}", cg.get_comment())?;
                write!(f, "\n----Cycles: {}", cg.get_cycle_count())?;
                write!(f, "\n----RecordBytes: {}", cg.get_data_bytes())?;
                for (i, channel) in cg.get_channels().iter().enumerate() {
                    write!(f, "\n----Channel [{}]:", i)?;
                    write!(f, "\n-----------{}", channel)?;
                }
            }
            write!(f, "\nEND DataGroup Info")
        }
    }

    #[cfg(test)]
    mod dg_tests {
        use super::*;

        #[test]
        fn test_rec_id_size() {
            assert_eq!(RecIDSize::from_len(0), Some(RecIDSize::NORECID));
            assert_eq!(RecIDSize::from_len(1), Some(RecIDSize::UINT8));
            assert_eq!(RecIDSize::from_len(2), Some(RecIDSize::UINT16));
            assert_eq!(RecIDSize::from_len(4), Some(RecIDSize::UINT32));
            assert_eq!(RecIDSize::from_len(8), Some(RecIDSize::UINT64));
            assert_eq!(RecIDSize::from_len(3), None);
            assert_eq!(RecIDSize::UINT16.byte_len(), 2);
            assert_eq!(RecIDSize::NORECID.byte_len(), 0);
        }
    }
}
