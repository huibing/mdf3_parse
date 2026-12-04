//! Source information (`CE`, "channel extension") block support for MDF 3.
//!
//! MDF 4 uses a separate `SI` block with a name, a path, a type and a bus
//! type. MDF 3 packs the same information into a 128 byte `CE` block whose
//! layout depends on the extension type: `2` describes an ECU, `19` describes
//! a message on a CAN bus.

pub mod sourceinfo {
    use crate::block::{read_block_body, read_header, DynError};
    use crate::data_serde::{latin1_to_string, trim_field};
    use byteorder::{ByteOrder, LittleEndian};
    use std::fmt::Display;
    use std::io::Cursor;

    /// MDF 3 extension type of an ECU source.
    pub const SOURCE_TYPE_ECU: u16 = 2;
    /// MDF 3 extension type of a Vector CAN source.
    pub const SOURCE_TYPE_VECTOR: u16 = 19;

    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub enum SiType {
        #[default]
        OTHER,
        ECU,
        BUS,
        IO,
        TOOL,
        USER,
    }

    impl Display for SiType {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Self::OTHER => write!(f, "Other"),
                Self::ECU => write!(f, "ECU"),
                Self::BUS => write!(f, "Bus"),
                Self::IO => write!(f, "IO"),
                Self::TOOL => write!(f, "Tool"),
                Self::USER => write!(f, "User"),
            }
        }
    }

    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub enum SiBusType {
        #[default]
        NONE,
        OTHER,
        CAN,
        LIN,
        MOST,
        FLEXRAY,
        KLINE,
        ETHERNET,
        USB,
    }

    impl Display for SiBusType {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Self::NONE => write!(f, "None"),
                Self::OTHER => write!(f, "Other"),
                Self::CAN => write!(f, "CAN"),
                Self::LIN => write!(f, "LIN"),
                Self::MOST => write!(f, "MOST"),
                Self::FLEXRAY => write!(f, "Flexray"),
                Self::KLINE => write!(f, "Kline"),
                Self::ETHERNET => write!(f, "Ethernet"),
                Self::USB => write!(f, "USB"),
            }
        }
    }

    /// Where the samples of a channel come from.
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct SourceInfo {
        name: String,
        path: String,
        comment: String,
        si_type: SiType,
        bus_type: SiBusType,
        simulated: bool,
        can_id: u32,
        can_channel: u32,
    }

    impl SourceInfo {
        /// Parses the `CE` block at `offset`; `0` yields an empty source.
        pub fn new(buf: &mut Cursor<&[u8]>, offset: u64) -> Result<SourceInfo, DynError> {
            if offset == 0 {
                return Ok(Self::default()); // a source is optional
            }
            let header = read_header(buf, offset)?;
            if header.id != "CE" {
                return Err(format!(
                    "expected \"CE\" block at 0x{:X} but found \"{}\"",
                    offset, header.id
                )
                .into());
            }
            let body = read_block_body(buf, &header)?;
            if body.len() < 2 {
                return Err(format!("truncated CE block at 0x{:X}", offset).into());
            }
            let kind = LittleEndian::read_u16(&body[0..2]);
            let mut info = SourceInfo::default();
            match kind {
                SOURCE_TYPE_ECU => {
                    if body.len() < 6 {
                        return Err("truncated ECU source".into());
                    }
                    let module_nr = LittleEndian::read_u16(&body[2..4]);
                    let module_address = LittleEndian::read_u32(&body[4..8]);
                    info.name = trim_field(&latin1_to_string(&body[8..88])).to_string();
                    info.path = trim_field(&latin1_to_string(&body[88..120])).to_string();
                    info.comment =
                        format!("Module number={} @ address={}", module_nr, module_address);
                    info.si_type = SiType::ECU;
                }
                SOURCE_TYPE_VECTOR => {
                    if body.len() < 10 {
                        return Err("truncated Vector source".into());
                    }
                    let can_id = LittleEndian::read_u32(&body[2..6]);
                    let can_channel = LittleEndian::read_u32(&body[6..10]);
                    info.name = trim_field(&latin1_to_string(&body[10..46])).to_string();
                    info.path = trim_field(&latin1_to_string(&body[46..82])).to_string();
                    info.can_id = can_id;
                    info.can_channel = can_channel;
                    info.comment = format!("Message ID={:#x} on CAN bus {}", can_id, can_channel);
                    info.si_type = SiType::BUS;
                    info.bus_type = SiBusType::CAN;
                }
                other => {
                    return Err(
                        format!("unsupported CE source type {} at 0x{:X}", other, offset).into(),
                    )
                }
            }
            Ok(info)
        }

        pub fn get_name(&self) -> &str {
            &self.name
        }

        pub fn get_path(&self) -> &str {
            &self.path
        }

        pub fn get_comment(&self) -> &str {
            &self.comment
        }

        pub fn get_si_type(&self) -> &SiType {
            &self.si_type
        }

        pub fn get_bus_type(&self) -> &SiBusType {
            &self.bus_type
        }

        /// MDF 3 has no "simulated" flag in its source block.
        pub fn is_simulated(&self) -> bool {
            self.simulated
        }

        /// CAN identifier of a Vector bus source, `0` otherwise.
        pub fn get_can_id(&self) -> u32 {
            self.can_id
        }

        /// CAN channel index of a Vector bus source, `0` otherwise.
        pub fn get_can_channel(&self) -> u32 {
            self.can_channel
        }

        /// True when the channel has no source block at all.
        pub fn is_empty(&self) -> bool {
            self.name.is_empty() && self.path.is_empty() && self.si_type == SiType::OTHER
        }
    }

    impl Display for SourceInfo {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(
                f,
                "{}.{}.{}",
                self.get_name(),
                self.get_si_type(),
                self.get_bus_type()
            )
        }
    }

    #[cfg(test)]
    mod source_tests {
        use super::*;

        #[test]
        fn test_default_source() {
            let mut buf = Cursor::new(&[][..]);
            let si = SourceInfo::new(&mut buf, 0).unwrap();
            assert!(si.is_empty());
            assert_eq!(si.get_si_type(), &SiType::OTHER);
            assert_eq!(si.to_string(), ".Other.None");
        }
    }
}
