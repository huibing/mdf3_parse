//! Channel conversion (`CC`) block support for MDF 3.
//!
//! MDF 3 knows eleven conversion types. Unlike MDF 4 there are no named
//! conversions, no inverse references and no text-to-value conversions, but
//! there are exponential/logarithmic and polynomial conversions that MDF 4
//! dropped.

pub mod conversion {
    use crate::block::{read_block_body, read_header, DynError, CC_COMMON_BODY_SIZE};
    use crate::data_serde::{latin1_to_string, trim_field, DataValue, StringOrReal};
    use crate::parser::get_clean_text;
    use byteorder::{ByteOrder, LittleEndian};
    use evalexpr::*;
    use std::io::Cursor;

    /// Conversion type codes as defined by the MDF 3 standard.
    pub const CONVERSION_TYPE_LINEAR: u16 = 0;
    pub const CONVERSION_TYPE_TABI: u16 = 1;
    pub const CONVERSION_TYPE_TAB: u16 = 2;
    pub const CONVERSION_TYPE_POLY: u16 = 6;
    pub const CONVERSION_TYPE_EXPO: u16 = 7;
    pub const CONVERSION_TYPE_LOGH: u16 = 8;
    pub const CONVERSION_TYPE_RAT: u16 = 9;
    pub const CONVERSION_TYPE_FORMULA: u16 = 10;
    pub const CONVERSION_TYPE_TABX: u16 = 11;
    pub const CONVERSION_TYPE_RTABX: u16 = 12;
    pub const CONVERSION_TYPE_NONE: u16 = 0xFFFF;

    /// Normalize MDF 3 algebraic expressions for evalexpr.
    ///
    /// MDF uses C-style math functions (`sin`, `cos`, …) while evalexpr
    /// requires the `math::` prefix.
    fn normalize_algebraic_expr(expr: &str) -> String {
        let math_funcs = [
            "sin", "cos", "tan", "asin", "acos", "atan", "sinh", "cosh", "tanh", "exp", "ln",
            "log2", "log10", "sqrt", "abs", "ceil", "floor", "round",
        ];
        let mut result = expr.to_string();
        for func in &math_funcs {
            // Replace func( with math::func( only when not already prefixed with math::
            let pattern = format!("{}(", func);
            let replacement = format!("math::{}(", func);
            let already_prefixed = format!("math::{}", func);
            result = result.replace(&already_prefixed, func);
            result = result.replace(&pattern, &replacement);
        }
        result
    }

    /// One entry of a value-to-text or range-to-text table.
    #[derive(Debug, Clone)]
    pub enum TextOrScale {
        Text(String),
        Scale(Conversion),
    }

    /// The resolved conversion of a channel.
    #[derive(Debug, Clone)]
    pub struct Conversion {
        unit: String,
        cc_type: CcType,
    }

    /// All conversion kinds MDF 3 can express.
    #[derive(Debug, Clone)]
    pub enum CcType {
        /// Type 65535: the raw value is the physical value.
        OneToOne,
        /// Type 0: `phys = b + a * raw`.
        Linear((f64, f64)),
        /// Type 1: tabular with interpolation.
        TableInt((Vec<f64>, Vec<f64>)),
        /// Type 2: tabular without interpolation (nearest point).
        Table((Vec<f64>, Vec<f64>)),
        /// Type 6: polynomial conversion, `P1..P6`.
        Poly([f64; 6]),
        /// Type 9: rational conversion, `P1..P6`.
        Rational([f64; 6]),
        /// Type 7: exponential conversion, `P1..P7`.
        Exponential([f64; 7]),
        /// Type 8: logarithmic conversion, `P1..P7`.
        Logarithmic([f64; 7]),
        /// Type 10: algebraic expression using `X1` as the input.
        Algebraic(String),
        /// Type 11: value-to-text table with inline texts.
        Value2Text((Vec<f64>, Vec<TextOrScale>)),
        /// Type 12: range-to-text table; the last text is the default.
        ValueRange2Text((Vec<f64>, Vec<TextOrScale>)),
        /// A conversion this reader cannot interpret.
        NotImplemented,
    }

    impl CcType {
        /// True when the conversion produces numbers instead of text.
        pub fn is_num(&self) -> bool {
            matches!(
                self,
                CcType::OneToOne
                    | CcType::Linear(_)
                    | CcType::TableInt(_)
                    | CcType::Table(_)
                    | CcType::Poly(_)
                    | CcType::Rational(_)
                    | CcType::Exponential(_)
                    | CcType::Logarithmic(_)
                    | CcType::Algebraic(_)
            )
        }
    }

    impl Default for Conversion {
        fn default() -> Self {
            Self {
                unit: String::new(),
                cc_type: CcType::OneToOne,
            }
        }
    }

    impl Conversion {
        /// Parses the `CC` block at `offset`.
        ///
        /// An offset of `0` means "no conversion block" and yields the identity
        /// conversion, which is how MDF encodes channels without a conversion.
        pub fn new(buf: &mut Cursor<&[u8]>, offset: u64) -> Result<Self, DynError> {
            if offset == 0 {
                return Ok(Self::default());
            }
            let header = read_header(buf, offset)?;
            if header.id != "CC" {
                return Err(format!(
                    "expected \"CC\" block at 0x{:X} but found \"{}\"",
                    offset, header.id
                )
                .into());
            }
            let body = read_block_body(buf, &header)?;
            if body.len() < 42 {
                return Err(format!("truncated CC block at 0x{:X}", offset).into());
            }
            // Body layout: range flag (2), minimum (8), maximum (8), unit (20),
            // conversion type (2), parameter count (2), then the parameters.
            let unit = trim_field(&latin1_to_string(&body[18..38])).to_string();
            let cc_type_raw = LittleEndian::read_u16(&body[38..40]);
            let ref_param_nr = LittleEndian::read_u16(&body[40..42]) as usize;
            let params = &body[CC_COMMON_BODY_SIZE..];

            let cc_type = match cc_type_raw {
                CONVERSION_TYPE_NONE => CcType::OneToOne,
                CONVERSION_TYPE_LINEAR => {
                    if params.len() < 16 {
                        return Err("truncated linear conversion".into());
                    }
                    // The block stores the offset first, then the factor.
                    let b = LittleEndian::read_f64(&params[0..8]);
                    let a = LittleEndian::read_f64(&params[8..16]);
                    CcType::Linear((b, a))
                }
                CONVERSION_TYPE_TABI | CONVERSION_TYPE_TAB => {
                    let mut raw = Vec::with_capacity(ref_param_nr);
                    let mut phys = Vec::with_capacity(ref_param_nr);
                    let mut pos = 0usize;
                    for _ in 0..ref_param_nr {
                        if pos + 16 > params.len() {
                            break;
                        }
                        raw.push(LittleEndian::read_f64(&params[pos..pos + 8]));
                        phys.push(LittleEndian::read_f64(&params[pos + 8..pos + 16]));
                        pos += 16;
                    }
                    if cc_type_raw == CONVERSION_TYPE_TABI {
                        CcType::TableInt((raw, phys))
                    } else {
                        CcType::Table((raw, phys))
                    }
                }
                CONVERSION_TYPE_POLY => CcType::Poly(read_params6(params, "POLY")?),
                CONVERSION_TYPE_RAT => CcType::Rational(read_params6(params, "RAT")?),
                CONVERSION_TYPE_EXPO => CcType::Exponential(read_params7(params, "EXPO")?),
                CONVERSION_TYPE_LOGH => CcType::Logarithmic(read_params7(params, "LOGH")?),
                CONVERSION_TYPE_FORMULA => {
                    // `ref_param_nr` is the length of the formula string,
                    // including the terminating NUL.
                    let len = ref_param_nr.min(params.len());
                    let formula = latin1_to_string(&params[..len])
                        .trim_end_matches('\0')
                        .to_string();
                    CcType::Algebraic(normalize_algebraic_expr(&formula))
                }
                CONVERSION_TYPE_TABX => {
                    let mut values = Vec::with_capacity(ref_param_nr);
                    let mut texts = Vec::with_capacity(ref_param_nr);
                    let mut pos = 0usize;
                    for _ in 0..ref_param_nr {
                        if pos + 40 > params.len() {
                            break;
                        }
                        values.push(LittleEndian::read_f64(&params[pos..pos + 8]));
                        let raw_text = latin1_to_string(&params[pos + 8..pos + 40]);
                        let text = trim_field(&raw_text);
                        texts.push(TextOrScale::Text(text.to_string()));
                        pos += 40;
                    }
                    CcType::Value2Text((values, texts))
                }
                CONVERSION_TYPE_RTABX => {
                    // Layout: default_lower, default_upper, default_addr then
                    // (ref_param_nr - 1) entries of lower, upper, text_addr.
                    if params.len() < 20 {
                        return Err("truncated range-to-text conversion".into());
                    }
                    let default_addr = LittleEndian::read_u32(&params[16..20]);
                    let mut values = Vec::new();
                    let mut texts = Vec::new();
                    let mut pos = 20usize;
                    for _ in 1..ref_param_nr {
                        if pos + 20 > params.len() {
                            break;
                        }
                        values.push(LittleEndian::read_f64(&params[pos..pos + 8]));
                        values.push(LittleEndian::read_f64(&params[pos + 8..pos + 16]));
                        let text_addr = LittleEndian::read_u32(&params[pos + 16..pos + 20]);
                        texts.push(TextOrScale::Text(read_optional_text(buf, text_addr)?));
                        pos += 20;
                    }
                    texts.push(TextOrScale::Text(read_optional_text(buf, default_addr)?));
                    CcType::ValueRange2Text((values, texts))
                }
                other => {
                    return Err(
                        format!("unsupported conversion type {} at 0x{:X}", other, offset).into(),
                    )
                }
            };

            Ok(Conversion { unit, cc_type })
        }

        /// Physical unit of the channel, as stored in the conversion block.
        pub fn get_unit(&self) -> &str {
            &self.unit
        }

        /// Symbolic name of the conversion type, e.g. `"LINEAR"`.
        pub fn get_cc_name(&self) -> &'static str {
            match &self.cc_type {
                CcType::OneToOne => "NONE",
                CcType::Linear(_) => "LINEAR",
                CcType::TableInt(_) => "TABI",
                CcType::Table(_) => "TAB",
                CcType::Poly(_) => "POLY",
                CcType::Rational(_) => "RAT",
                CcType::Exponential(_) => "EXPO",
                CcType::Logarithmic(_) => "LOGH",
                CcType::Algebraic(_) => "FORMULA",
                CcType::Value2Text(_) => "TABX",
                CcType::ValueRange2Text(_) => "RTABX",
                CcType::NotImplemented => "NOT_IMPLEMENTED",
            }
        }

        pub fn get_cc_type(&self) -> &CcType {
            &self.cc_type
        }

        /// Applies a numeric conversion to a single raw value.
        ///
        /// # Panics
        ///
        /// Panics when the conversion produces text; guard the call with
        /// [`CcType::is_num`] like the reader itself does.
        pub fn convert_num_value<T, U>(&self, int: T) -> U
        where
            T: Into<f64>,
            U: From<f64>,
        {
            let inp: f64 = int.into();
            let out = match &self.cc_type {
                CcType::OneToOne => inp,
                CcType::Linear(v) => v.0 + v.1 * inp,
                CcType::Rational(v) => {
                    let numerator = v[0] * inp * inp + v[1] * inp + v[2];
                    let denominator = v[3] * inp * inp + v[4] * inp + v[5];
                    numerator / denominator
                }
                CcType::Poly(v) => {
                    if v[1] == 0.0 && v[2] == 0.0 && v[4] == 0.0 && v[5] == 0.0 {
                        if v[0] == 0.0 {
                            f64::NAN
                        } else {
                            v[3] * inp / v[0]
                        }
                    } else {
                        let x = inp - v[4] - v[5];
                        (v[1] - (v[3] * x)) / (v[2] * x - v[0])
                    }
                }
                CcType::Exponential(v) => convert_expo_logh(v, inp, true),
                CcType::Logarithmic(v) => convert_expo_logh(v, inp, false),
                CcType::TableInt((index, value)) => {
                    if index.is_empty() {
                        inp
                    } else if inp <= index[0] {
                        value[0]
                    } else if inp >= index[index.len() - 1] {
                        value[value.len() - 1]
                    } else {
                        let mut right_ind = 0;
                        while right_ind < index.len() && inp >= index[right_ind] {
                            right_ind += 1;
                        }
                        let left_val = value[right_ind - 1];
                        let right_val = value[right_ind];
                        let left_ind_val = index[right_ind - 1];
                        let right_ind_val = index[right_ind];
                        let ratio = (right_val - left_val) / (right_ind_val - left_ind_val);
                        left_val + ratio * (inp - left_ind_val)
                    }
                }
                CcType::Table((index, value)) => {
                    if index.is_empty() {
                        inp
                    } else if inp <= index[0] {
                        value[0]
                    } else if inp >= index[index.len() - 1] {
                        value[value.len() - 1]
                    } else {
                        // nearest raw value, as defined for TAB conversions
                        let mut right_ind = 0;
                        while right_ind < index.len() && inp >= index[right_ind] {
                            right_ind += 1;
                        }
                        let left = index[right_ind - 1];
                        let right = index[right_ind];
                        if (inp - left).abs() <= (right - inp).abs() {
                            value[right_ind - 1]
                        } else {
                            value[right_ind]
                        }
                    }
                }
                CcType::Algebraic(text) => {
                    let context = context_map! {"X" => inp, "X1" => inp}.unwrap();
                    eval_float_with_context(text, &context).unwrap_or(f64::NAN)
                }
                _ => panic!(
                    "conversion {} does not produce numeric values",
                    self.get_cc_name()
                ),
            };
            U::from(out)
        }

        /// Applies a value-to-text or range-to-text conversion to one raw value.
        pub fn convert_to_mix<T>(
            &self,
            _buf: &mut Cursor<&[u8]>,
            int: T,
        ) -> Result<StringOrReal, DynError>
        where
            T: Into<f64>,
        {
            let inp: f64 = int.into();
            match &self.cc_type {
                CcType::ValueRange2Text((value, ref_text)) => {
                    // `value` holds lower/upper pairs, the last text is the default.
                    let mut idx = 0usize;
                    while idx + 1 < value.len() {
                        if inp >= value[idx] && inp <= value[idx + 1] {
                            if let Some(item) = ref_text.get(idx / 2) {
                                return Self::to_mix(item, inp);
                            }
                        }
                        idx += 2;
                    }
                    match ref_text.last() {
                        Some(default) => Self::to_mix(default, inp),
                        None => Ok(StringOrReal::String(String::new())),
                    }
                }
                CcType::Value2Text((value, ref_text)) => {
                    for (raw, item) in value.iter().zip(ref_text.iter()) {
                        if *raw == inp {
                            return Self::to_mix(item, inp);
                        }
                    }
                    // MDF 3 TABX conversions have no default entry: unmatched
                    // values map onto an empty text, like the asammdf reader.
                    Ok(StringOrReal::String(String::new()))
                }
                _ => Err(format!(
                    "conversion {} does not produce text values",
                    self.get_cc_name()
                )
                .into()),
            }
        }

        fn to_mix<T>(conv: &TextOrScale, inp: T) -> Result<StringOrReal, DynError>
        where
            T: Into<f64>,
        {
            match conv {
                TextOrScale::Text(text) => Ok(StringOrReal::String(text.clone())),
                TextOrScale::Scale(conv) => {
                    if conv.cc_type.is_num() {
                        let num: f64 = conv.convert_num_value(inp);
                        Ok(StringOrReal::Real(num))
                    } else {
                        Err("nested text conversion is not supported".into())
                    }
                }
            }
        }
    }

    fn read_params6(params: &[u8], kind: &str) -> Result<[f64; 6], DynError> {
        if params.len() < 48 {
            return Err(format!("truncated {} conversion", kind).into());
        }
        let mut out = [0f64; 6];
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = LittleEndian::read_f64(&params[i * 8..i * 8 + 8]);
        }
        Ok(out)
    }

    fn read_params7(params: &[u8], kind: &str) -> Result<[f64; 7], DynError> {
        if params.len() < 56 {
            return Err(format!("truncated {} conversion", kind).into());
        }
        let mut out = [0f64; 7];
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = LittleEndian::read_f64(&params[i * 8..i * 8 + 8]);
        }
        Ok(out)
    }

    /// Shared evaluation of the exponential and logarithmic conversion types.
    fn convert_expo_logh(p: &[f64; 7], x: f64, exponential: bool) -> f64 {
        let f = if exponential { f64::exp } else { f64::ln };
        if p[3] == 0.0 {
            f(((x - p[6]) * p[5] - p[2]) / p[0]) / p[1]
        } else if p[0] == 0.0 {
            f((p[2] / (x - p[6]) - p[5]) / p[3]) / p[4]
        } else {
            f64::NAN
        }
    }

    fn read_optional_text(buf: &mut Cursor<&[u8]>, addr: u32) -> Result<String, DynError> {
        if addr == 0 {
            Ok(String::new())
        } else {
            get_clean_text(buf, addr as u64)
        }
    }

    /// Helper used by tests and by callers that build a conversion by hand.
    pub fn make_linear(unit: &str, a: f64, b: f64) -> Conversion {
        Conversion {
            unit: unit.to_string(),
            cc_type: CcType::Linear((b, a)),
        }
    }

    /// Converts a raw column with a numeric conversion, returning physical values.
    pub fn convert_column(conv: &Conversion, raw: &[f64]) -> Vec<f64> {
        raw.iter().map(|v| conv.convert_num_value(*v)).collect()
    }

    /// Converts a raw column with a text conversion.
    pub fn convert_column_mix(
        conv: &Conversion,
        buf: &mut Cursor<&[u8]>,
        raw: &[f64],
    ) -> Result<DataValue, DynError> {
        let mut out = Vec::with_capacity(raw.len());
        for v in raw {
            out.push(conv.convert_to_mix(buf, *v)?);
        }
        Ok(DataValue::MIXED(out))
    }

    #[cfg(test)]
    mod conversion_tests {
        use super::*;

        fn linear(a: f64, b: f64) -> Conversion {
            make_linear("", a, b)
        }

        #[test]
        fn test_linear() {
            let c = linear(2.0, 3.0);
            assert_eq!(c.get_cc_name(), "LINEAR");
            assert!(c.get_cc_type().is_num());
            assert_eq!(c.convert_num_value::<f64, f64>(10.0), 23.0);
        }

        #[test]
        fn test_rational() {
            let c = Conversion {
                unit: String::new(),
                cc_type: CcType::Rational([1.0, 0.0, 0.0, 0.0, 0.0, 1.0]),
            };
            // (1*x^2 + 0*x + 0) / (0*x^2 + 0*x + 1)
            assert_eq!(c.convert_num_value::<f64, f64>(3.0), 9.0);
        }

        #[test]
        fn test_poly_short_and_long() {
            let short = Conversion {
                unit: String::new(),
                cc_type: CcType::Poly([2.0, 0.0, 0.0, 4.0, 0.0, 0.0]),
            };
            // P4 * X / P1
            assert_eq!(short.convert_num_value::<f64, f64>(3.0), 6.0);

            let long = Conversion {
                unit: String::new(),
                cc_type: CcType::Poly([1.0, 2.0, 3.0, 4.0, 5.0, 6.0]),
            };
            let x = 2.0;
            let expected = (2.0 - (4.0 * (x - 5.0 - 6.0))) / (3.0 * (x - 5.0 - 6.0) - 1.0);
            assert!((long.convert_num_value::<f64, f64>(x) - expected).abs() < 1e-12);
        }

        #[test]
        fn test_expo_logh() {
            let expo = Conversion {
                unit: String::new(),
                cc_type: CcType::Exponential([1.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]),
            };
            // exp(((x - P7) * P6 - P3) / P1) / P2 with P3 = 0, P6 = 1, P7 = 0
            let v: f64 = expo.convert_num_value(2.0);
            assert!((v - 2.0f64.exp()).abs() < 1e-12);

            let logh = Conversion {
                unit: String::new(),
                cc_type: CcType::Logarithmic([1.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]),
            };
            let v: f64 = logh.convert_num_value(2.0);
            assert!((v - 2.0f64.ln()).abs() < 1e-12);
        }

        #[test]
        fn test_tab_interpolation() {
            let tabi = Conversion {
                unit: String::new(),
                cc_type: CcType::TableInt((vec![0.0, 10.0], vec![0.0, 100.0])),
            };
            assert_eq!(tabi.convert_num_value::<f64, f64>(5.0), 50.0);

            let tab = Conversion {
                unit: String::new(),
                cc_type: CcType::Table((vec![0.0, 10.0], vec![0.0, 100.0])),
            };
            assert_eq!(tab.convert_num_value::<f64, f64>(4.0), 0.0);
            assert_eq!(tab.convert_num_value::<f64, f64>(6.0), 100.0);
        }

        #[test]
        fn test_algebraic() {
            let c = Conversion {
                unit: String::new(),
                cc_type: CcType::Algebraic(normalize_algebraic_expr("X1*2+1")),
            };
            assert_eq!(c.convert_num_value::<f64, f64>(4.0), 9.0);
        }

        #[test]
        fn test_value2text() {
            let c = Conversion {
                unit: String::new(),
                cc_type: CcType::Value2Text((
                    vec![0.0, 1.0],
                    vec![
                        TextOrScale::Text("off".into()),
                        TextOrScale::Text("on".into()),
                    ],
                )),
            };
            assert!(!c.get_cc_type().is_num());
            let mut buf = Cursor::new(&[][..]);
            assert_eq!(
                c.convert_to_mix(&mut buf, 1.0)
                    .unwrap()
                    .into_string()
                    .unwrap(),
                "on"
            );
            assert_eq!(
                c.convert_to_mix(&mut buf, 7.0)
                    .unwrap()
                    .into_string()
                    .unwrap(),
                ""
            );
        }

        #[test]
        fn test_range2text() {
            let c = Conversion {
                unit: String::new(),
                cc_type: CcType::ValueRange2Text((
                    vec![0.0, 1.0, 2.0, 3.0],
                    vec![
                        TextOrScale::Text("low".into()),
                        TextOrScale::Text("high".into()),
                        TextOrScale::Text("default".into()),
                    ],
                )),
            };
            let mut buf = Cursor::new(&[][..]);
            assert_eq!(
                c.convert_to_mix(&mut buf, 0.5)
                    .unwrap()
                    .into_string()
                    .unwrap(),
                "low"
            );
            assert_eq!(
                c.convert_to_mix(&mut buf, 2.5)
                    .unwrap()
                    .into_string()
                    .unwrap(),
                "high"
            );
            assert_eq!(
                c.convert_to_mix(&mut buf, 9.0)
                    .unwrap()
                    .into_string()
                    .unwrap(),
                "default"
            );
        }
    }
}
