//! Channel group (`CG`) block support for MDF 3.

pub mod channelgroup {
    use crate::block::{block_desc_at, DynError};
    use crate::components::ce::sourceinfo::SourceInfo;
    use crate::components::cn::channel::Channel;
    use crate::parser::{get_child_links, get_clean_text};
    use std::io::Cursor;

    /// A channel group: one record layout plus its sample count.
    ///
    /// MDF 3 has no acquisition name, no path separator and no flags on the
    /// channel group, so only the comment and the record geometry are exposed.
    #[derive(Debug, Clone)]
    pub struct ChannelGroup {
        comments: String,
        record_id: u64,
        cycle_count: u64,
        data_bytes: u32,
        channels: Vec<Channel>,
        master: Option<Channel>,
    }

    impl ChannelGroup {
        /// Parses the `CG` block at `offset` and all channels linked to it.
        pub fn new(
            buf: &mut Cursor<&[u8]>,
            offset: u64,
            file_big_endian: bool,
        ) -> Result<Self, DynError> {
            let desc = block_desc_at(buf, offset)?;
            let info = desc.try_parse_buf(buf, offset)?;
            let comment_addr = info.get_link_offset_normal("cg_tx_comment").unwrap_or(0);
            let comments = if comment_addr != 0 {
                get_clean_text(buf, comment_addr).unwrap_or_default()
            } else {
                String::new()
            };
            let record_id: u64 = info
                .get_data_value_first::<u16>("cg_record_id")
                .unwrap_or(1) as u64;
            let cycle_count: u64 =
                info.get_data_value_first::<u32>("cg_cycle_nr").unwrap_or(0) as u64;
            let data_bytes: u32 = info
                .get_data_value_first::<u16>("cg_data_bytes")
                .unwrap_or(0) as u32;

            let mut channels: Vec<Channel> = Vec::new();
            let mut master: Option<Channel> = None;
            let first_cn = info.get_link_offset_normal("cg_cn_first").unwrap_or(0);
            if first_cn != 0 {
                for link in get_child_links(buf, first_cn, "CN")? {
                    match Channel::new(buf, link, file_big_endian) {
                        Ok(cn) => {
                            if cn.is_master() && master.is_none() {
                                master = Some(cn);
                            } else {
                                channels.push(cn);
                            }
                        }
                        Err(e) => {
                            eprintln!("Error reading channel at 0x{:X}: {}", link, e);
                        }
                    }
                }
            }

            Ok(Self {
                comments,
                record_id,
                cycle_count,
                data_bytes,
                channels,
                master,
            })
        }

        /// Channel group comment; MDF 3 has no acquisition name.
        pub fn get_comment(&self) -> &str {
            &self.comments
        }

        /// MDF 3 stores no acquisition name on the channel group.
        ///
        /// Provided for API parity with the MDF 4 reader; always empty.
        pub fn get_acq_name(&self) -> &str {
            ""
        }

        pub fn get_record_id(&self) -> u64 {
            self.record_id
        }

        pub fn get_cycle_count(&self) -> u64 {
            self.cycle_count
        }

        /// Size of one record in bytes, without the record id.
        pub fn get_data_bytes(&self) -> u32 {
            self.data_bytes
        }

        /// MDF 3 has no invalid byte count; always `0`.
        pub fn get_invalid_bytes(&self) -> u32 {
            0
        }

        pub fn get_sample_total_bytes(&self) -> u32 {
            self.data_bytes
        }

        /// Value channels of this group, in file order. The master channel is
        /// not part of this list; use [`Self::get_master`].
        pub fn get_channels(&self) -> &Vec<Channel> {
            &self.channels
        }

        pub fn get_channel_names(&self) -> Vec<String> {
            self.channels
                .iter()
                .map(|c| c.get_name().to_owned())
                .collect()
        }

        pub fn get_master(&self) -> Option<&Channel> {
            self.master.as_ref()
        }

        pub fn nth_cn(&self, n: usize) -> Option<&Channel> {
            self.channels.get(n)
        }

        /// Source information of the group.
        ///
        /// MDF 3 attaches sources to channels, not to channel groups, so this
        /// always returns an empty source.
        pub fn get_acq_source(&self) -> SourceInfo {
            SourceInfo::default()
        }
    }

    #[cfg(test)]
    mod cg_tests {
        use super::*;

        #[test]
        fn test_empty_group_api() {
            let cg = ChannelGroup {
                comments: "cg comment".into(),
                record_id: 3,
                cycle_count: 10,
                data_bytes: 16,
                channels: Vec::new(),
                master: None,
            };
            assert_eq!(cg.get_comment(), "cg comment");
            assert_eq!(cg.get_acq_name(), "");
            assert_eq!(cg.get_record_id(), 3);
            assert_eq!(cg.get_cycle_count(), 10);
            assert_eq!(cg.get_data_bytes(), 16);
            assert_eq!(cg.get_invalid_bytes(), 0);
            assert_eq!(cg.get_sample_total_bytes(), 16);
            assert!(cg.get_master().is_none());
            assert!(cg.get_channel_names().is_empty());
            assert!(cg.get_acq_source().is_empty());
        }
    }
}
