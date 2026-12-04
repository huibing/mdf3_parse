//! Value containers and text helpers shared by every component.
//!
//! The `DataValue` enum and its conversion traits deliberately mirror the ones
//! used by the sibling `mf4_parse` crate so that code written against the MDF 4
//! reader keeps compiling against this MDF 3 reader.

use std::fmt::{self, Display};

/// Decodes an ISO-8859-1 (latin-1) byte string into a `String`.
///
/// MDF 3 stores every text field as latin-1, so bytes above `0x7F` must be
/// mapped one-to-one onto the matching Unicode code point instead of being
/// treated as UTF-8 (which would fail and drop the text).
pub fn latin1_to_string(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| b as char).collect()
}

/// Removes the trailing NUL padding that MDF uses to terminate fixed length
/// text fields and TX block payloads.
pub fn trim_nul(s: &str) -> &str {
    s.trim_end_matches('\0')
}

/// Removes the trailing NUL/whitespace padding of a fixed size text field.
pub fn trim_field(s: &str) -> &str {
    s.trim_end_matches(['\0', ' ', '\r', '\n', '\t'])
}

/// A single sample of a value-to-text conversion result.
///
/// `String` is used when a raw value could be mapped onto a text table entry,
/// `Real` is used when the conversion is numeric for that particular sample.
#[derive(Debug, PartialEq, Clone)]
pub enum StringOrReal {
    // for Value2Text and ValueRange2Text conversions only
    String(String),
    Real(f64),
}

impl StringOrReal {
    pub fn into_string(self) -> Result<String, &'static str> {
        match self {
            StringOrReal::String(s) => Ok(s),
            StringOrReal::Real(_) => Err("Can not convert real to string"),
        }
    }
}

/// A column of channel samples, or the payload of a metadata field.
///
/// MDF 3 has no 16 bit floats, no nested structures and no variable length
/// signal data, so the variant list is a strict subset of the MDF 4 one.
#[derive(Debug, PartialEq, Clone)]
pub enum DataValue {
    CHAR(String),
    STRINGS(Vec<String>),
    BYTE(Vec<u8>),
    UINT64(Vec<u64>),
    UINT8(Vec<u8>),
    INT8(Vec<i8>),
    INT16(Vec<i16>),
    UINT16(Vec<u16>),
    INT32(Vec<i32>),
    UINT32(Vec<u32>),
    INT64(Vec<i64>),
    REAL(Vec<f64>),
    SINGLE(Vec<f32>),
    BYTEARRAY(Vec<Vec<u8>>),
    MIXED(Vec<StringOrReal>),
}

impl DataValue {
    pub fn is_num(&self) -> bool {
        !matches!(
            self,
            &DataValue::CHAR(_)
                | &DataValue::STRINGS(_)
                | &DataValue::BYTEARRAY(_)
                | &DataValue::MIXED(_)
        )
    }

    pub fn is_strings(&self) -> bool {
        matches!(self, &DataValue::STRINGS(_))
    }

    /// Returns the number of elements in the data
    pub fn len(&self) -> usize {
        match self {
            DataValue::CHAR(_) => 1,
            DataValue::STRINGS(v) => v.len(),
            DataValue::BYTE(v) => v.len(),
            DataValue::UINT64(v) => v.len(),
            DataValue::UINT8(v) => v.len(),
            DataValue::INT8(v) => v.len(),
            DataValue::INT16(v) => v.len(),
            DataValue::UINT16(v) => v.len(),
            DataValue::INT32(v) => v.len(),
            DataValue::UINT32(v) => v.len(),
            DataValue::INT64(v) => v.len(),
            DataValue::REAL(v) => v.len(),
            DataValue::SINGLE(v) => v.len(),
            DataValue::BYTEARRAY(v) => v.len(),
            DataValue::MIXED(v) => v.len(),
        }
    }

    /// Returns true if the data is empty
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns true if the data represents textual values.
    ///
    /// `MIXED` arises from value-to-text (CC type 11) or range-to-text
    /// (CC type 12) conversions, where each element may be either a resolved
    /// text label or a raw numeric fallback.
    pub fn is_text(&self) -> bool {
        matches!(
            self,
            DataValue::CHAR(_) | DataValue::STRINGS(_) | DataValue::MIXED(_)
        )
    }

    /// Converts textual data to a `Vec<String>`, consuming `self`.
    ///
    /// - `CHAR(s)` -> `Some(vec![s])`
    /// - `STRINGS(v)` -> `Some(v)`
    /// - `MIXED(v)` -> `Some(…)`, where each `StringOrReal::String(s)` becomes
    ///   `s` and each `StringOrReal::Real(f)` is formatted as its decimal
    ///   representation.
    /// - All other variants -> `None`.
    pub fn into_text(self) -> Option<Vec<String>> {
        match self {
            DataValue::CHAR(s) => Some(vec![s]),
            DataValue::STRINGS(v) => Some(v),
            DataValue::MIXED(v) => Some(
                v.into_iter()
                    .map(|sor| match sor {
                        StringOrReal::String(s) => s,
                        StringOrReal::Real(f) => format!("{}", f),
                    })
                    .collect(),
            ),
            _ => None,
        }
    }
}

macro_rules! fmt_vec_branch {
    ($f:expr, $name:expr, $v:expr) => {{
        write!($f, "{} ", $name)?;
        fmt_vec($f, $v)
    }};
}

fn fmt_vec<T: fmt::Display>(f: &mut fmt::Formatter<'_>, v: &[T]) -> fmt::Result {
    let n = v.len();
    if n == 0 {
        return write!(f, "[]");
    }
    if n <= 11 {
        write!(f, "[")?;
        for (i, item) in v.iter().enumerate() {
            if i > 0 {
                write!(f, ", ")?;
            }
            write!(f, "{}", item)?;
        }
        write!(f, "]")
    } else {
        write!(f, "[")?;
        for (i, item) in v.iter().enumerate().take(10) {
            if i > 0 {
                write!(f, ", ")?;
            }
            write!(f, "{}", item)?;
        }
        write!(f, ", ..., {}", v[n - 1])?;
        write!(f, "] (len={})", n)
    }
}

impl Display for DataValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DataValue::CHAR(s) => write!(f, "CHAR({})", s),
            DataValue::STRINGS(v) => fmt_vec_branch!(f, "STRINGS", v),
            DataValue::BYTE(v) => fmt_vec_branch!(f, "BYTE", v),
            DataValue::UINT64(v) => fmt_vec_branch!(f, "UINT64", v),
            DataValue::UINT8(v) => fmt_vec_branch!(f, "UINT8", v),
            DataValue::INT8(v) => fmt_vec_branch!(f, "INT8", v),
            DataValue::INT16(v) => fmt_vec_branch!(f, "INT16", v),
            DataValue::UINT16(v) => fmt_vec_branch!(f, "UINT16", v),
            DataValue::INT32(v) => fmt_vec_branch!(f, "INT32", v),
            DataValue::UINT32(v) => fmt_vec_branch!(f, "UINT32", v),
            DataValue::INT64(v) => fmt_vec_branch!(f, "INT64", v),
            DataValue::REAL(v) => fmt_vec_branch!(f, "REAL", v),
            DataValue::SINGLE(v) => fmt_vec_branch!(f, "SINGLE", v),
            DataValue::BYTEARRAY(vv) => write!(f, "BYTEARRAY(len={})", vv.len()),
            DataValue::MIXED(v) => write!(f, "MIXED(len={})", v.len()),
        }
    }
}

impl TryFrom<DataValue> for String {
    type Error = &'static str;
    fn try_from(value: DataValue) -> Result<Self, Self::Error> {
        match value {
            DataValue::CHAR(s) => Ok(s),
            _ => Err("DataValue is not a CHAR"),
        }
    }
}

impl TryFrom<DataValue> for Vec<u8> {
    type Error = &'static str;
    fn try_from(value: DataValue) -> Result<Self, Self::Error> {
        match value {
            DataValue::BYTE(s) => Ok(s),
            DataValue::UINT8(s) => Ok(s),
            DataValue::CHAR(s) => Ok(s.into_bytes()),
            _ => Err("DataValue is not a uint8 or byte"),
        }
    }
}

impl TryFrom<DataValue> for Vec<u64> {
    type Error = &'static str;
    fn try_from(value: DataValue) -> Result<Self, Self::Error> {
        match value {
            DataValue::UINT64(s) => Ok(s),
            _ => Err("DataValue is not a uint64"),
        }
    }
}

impl TryFrom<DataValue> for Vec<i16> {
    type Error = &'static str;
    fn try_from(value: DataValue) -> Result<Self, Self::Error> {
        match value {
            DataValue::INT16(s) => Ok(s),
            _ => Err("DataValue is not a int16"),
        }
    }
}

impl TryFrom<DataValue> for Vec<u16> {
    type Error = &'static str;
    fn try_from(value: DataValue) -> Result<Self, Self::Error> {
        match value {
            DataValue::UINT16(s) => Ok(s),
            _ => Err("DataValue is not a uint16"),
        }
    }
}

impl TryFrom<DataValue> for Vec<i32> {
    type Error = &'static str;
    fn try_from(value: DataValue) -> Result<Self, Self::Error> {
        match value {
            DataValue::INT32(s) => Ok(s),
            _ => Err("DataValue is not a int32"),
        }
    }
}

impl TryFrom<DataValue> for Vec<u32> {
    type Error = &'static str;
    fn try_from(value: DataValue) -> Result<Self, Self::Error> {
        match value {
            DataValue::UINT32(s) => Ok(s),
            _ => Err("DataValue is not a uint32"),
        }
    }
}

impl TryFrom<DataValue> for Vec<i64> {
    type Error = &'static str;
    fn try_from(value: DataValue) -> Result<Self, Self::Error> {
        match value {
            DataValue::INT64(s) => Ok(s),
            _ => Err("DataValue is not a int64"),
        }
    }
}

// special cases for f64; need a convenient way to convert any num to f64
impl TryFrom<DataValue> for Vec<f64> {
    type Error = &'static str;
    fn try_from(value: DataValue) -> Result<Self, Self::Error> {
        match value {
            DataValue::REAL(s) => Ok(s),
            DataValue::SINGLE(s) => Ok(s.into_iter().map(|f| f as f64).collect()),
            DataValue::INT16(s) => Ok(s.into_iter().map(|f| f as f64).collect()),
            DataValue::UINT16(s) => Ok(s.into_iter().map(|f| f as f64).collect()),
            DataValue::INT32(s) => Ok(s.into_iter().map(|f| f as f64).collect()),
            DataValue::UINT32(s) => Ok(s.into_iter().map(|f| f as f64).collect()),
            DataValue::INT64(s) => Ok(s.into_iter().map(|f| f as f64).collect()),
            DataValue::UINT64(s) => Ok(s.into_iter().map(|f| f as f64).collect()),
            DataValue::INT8(s) => Ok(s.into_iter().map(|f| f as f64).collect()),
            DataValue::UINT8(s) => Ok(s.into_iter().map(|f| f as f64).collect()),
            DataValue::BYTE(s) => Ok(s.into_iter().map(|f| f as f64).collect()),
            _ => Err("DataValue is not a float64"),
        }
    }
}

impl TryFrom<DataValue> for Vec<f32> {
    type Error = &'static str;
    fn try_from(value: DataValue) -> Result<Self, Self::Error> {
        match value {
            DataValue::SINGLE(s) => Ok(s),
            DataValue::REAL(s) => Ok(s.iter().map(|f| *f as f32).collect()),
            DataValue::UINT32(s) => Ok(s.into_iter().map(|f| f as f32).collect()),
            DataValue::UINT64(s) => Ok(s.into_iter().map(|f| f as f32).collect()),
            _ => Err("DataValue is not a float32"),
        }
    }
}

impl TryFrom<DataValue> for Vec<String> {
    type Error = &'static str;
    fn try_from(value: DataValue) -> Result<Self, Self::Error> {
        match value {
            DataValue::STRINGS(s) => Ok(s),
            _ => Err("DataValue is not a STRINGS"),
        }
    }
}

impl TryFrom<DataValue> for Vec<Vec<u8>> {
    type Error = &'static str;
    fn try_from(value: DataValue) -> Result<Self, Self::Error> {
        match value {
            DataValue::BYTEARRAY(s) => Ok(s),
            _ => Err("DataValue is not a BYTEARRAY"),
        }
    }
}

#[cfg(test)]
mod serde_tests {
    use super::*;

    #[test]
    fn test_latin1_decoding() {
        // 0xB0 is the degree sign in ISO-8859-1 and must survive as U+00B0.
        assert_eq!(latin1_to_string(&[b'2', b'5', 0xB0]), "25°");
        assert_eq!(latin1_to_string(&[0xE9, 0xE8]), "éè");
    }

    #[test]
    fn test_trim_helpers() {
        assert_eq!(trim_nul("abc\0\0"), "abc");
        assert_eq!(trim_field("abc  \0"), "abc");
        assert_eq!(trim_field("a b"), "a b");
    }

    #[test]
    fn test_into_text() {
        let mixed = DataValue::MIXED(vec![
            StringOrReal::String("on".to_string()),
            StringOrReal::Real(1.5),
        ]);
        assert!(mixed.is_text());
        assert_eq!(
            mixed.into_text().unwrap(),
            vec!["on".to_string(), "1.5".to_string()]
        );
    }

    #[test]
    fn test_numeric_conversions() {
        let v = DataValue::UINT8(vec![1, 2, 255]);
        let f: Vec<f64> = v.clone().try_into().unwrap();
        assert_eq!(f, vec![1.0, 2.0, 255.0]);
        assert!(v.is_num());
        assert!(DataValue::STRINGS(vec!["a".into()]).is_strings());
    }
}
