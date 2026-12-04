//! Reader for MDF 3.x (ASAM MDF version 3.00 to 3.30) measurement data files.
//!
//! MDF 3 is considerably simpler than MDF 4: there is no compression, no data
//! lists and no variable length signal data. A file is a chain of data groups,
//! each holding one contiguous block of fixed size records, and the channel
//! groups of a data group describe the record layout.
//!
//! # Example
//!
//! ```no_run
//! use mdf3_parse::Mdf3Wrapper;
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let mdf = Mdf3Wrapper::open("tests/fixtures/basic_330.mdf")?;
//! println!("version: {}", mdf.get_mdf_info().version);
//! for name in mdf.get_channel_names() {
//!     let data = mdf.get_channel_data(&name);
//!     println!("{}: {:?}", name, data.map(|d| d.len()));
//! }
//! # Ok(())
//! # }
//! ```
//!
//! The reading API mirrors the `mf4_parse` crate: `Mdf3Wrapper` plays the role
//! of `Mf4Wrapper` and exposes the same methods, so porting code between the
//! two readers only changes the type name.

pub mod block;
pub mod components;
pub mod data_serde;
pub mod parser;

pub use crate::block::DynError;
pub use crate::components::cc::conversion::{CcType, Conversion, TextOrScale};
pub use crate::components::ce::sourceinfo::{SiBusType, SiType, SourceInfo};
pub use crate::components::cg::channelgroup::ChannelGroup;
pub use crate::components::cn::channel::{Channel, SyncType};
pub use crate::components::dg::datagroup::{ChannelLink, DataGroup, RecIDSize};
pub use crate::data_serde::{DataValue, StringOrReal};
pub use crate::parser::{ByteOrder, Mdf, Mdf3Wrapper, MdfInfo};

/// Parses an MDF 3 file and returns the names of all value channels.
pub fn get_mdf3_channels(mdf_path: &str) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let mdf = Mdf3Wrapper::open(mdf_path)?;
    Ok(mdf.get_channel_names())
}

#[cfg(test)]
mod lib_tests {
    use super::*;
    use std::path::PathBuf;

    fn fixture(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join(name)
    }

    #[test]
    fn test_open_basic_fixture() {
        let mdf = Mdf3Wrapper::open(fixture("basic_330.mdf")).unwrap();
        assert_eq!(mdf.get_mdf_info().version, "3.30");
        assert!(mdf.get_channel_names().contains(&"temp".to_string()));
    }

    #[test]
    fn test_get_channels_helper() {
        let names = get_mdf3_channels(fixture("basic_330.mdf").to_str().unwrap()).unwrap();
        assert!(!names.is_empty());
    }
}
