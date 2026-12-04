//! Compares the reader against `tests/fixtures/golden.json`.
//!
//! The golden data is produced by asammdf (see
//! `tests/fixtures/generate_fixtures.py`), which is the reference
//! implementation for this crate: every fixture is written by asammdf or, for
//! the three cases asammdf cannot express, by `mdf3_builder.py` and read back
//! by asammdf.

use mdf3_parse::{DataValue, Mdf3Wrapper};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
}

fn golden() -> Value {
    let path = fixtures_dir().join("golden.json");
    let text = fs::read_to_string(&path).unwrap_or_else(|err| {
        panic!(
            "cannot read {}: {}. Run tests/fixtures/generate_fixtures.py first",
            path.display(),
            err
        )
    });
    serde_json::from_str(&text).expect("golden.json is not valid JSON")
}

/// Converts a [`DataValue`] to the numbers of a golden `samples` array.
fn as_numbers(data: &DataValue) -> Vec<f64> {
    data.clone().try_into().unwrap_or_default()
}

fn hex_of(row: &[u8]) -> String {
    let mut out = String::with_capacity(row.len() * 2);
    for byte in row {
        out.push_str(&format!("{:02x}", byte));
    }
    out
}

fn close(a: f64, b: f64) -> bool {
    if a == b {
        return true;
    }
    if a.is_nan() && b.is_nan() {
        return true;
    }
    let diff = (a - b).abs();
    let scale = a.abs().max(b.abs()).max(1.0);
    diff / scale < 1e-12
}

/// Compares one channel against its golden entry, returning a description of
/// every mismatch.
fn compare_channel(
    mdf: &Mdf3Wrapper,
    dg_index: usize,
    cg_index: usize,
    cn_index: usize,
    expected: &Value,
    problems: &mut Vec<String>,
) {
    let name = expected["name"].as_str().unwrap();
    let label = format!("{}/{}", expected["file_label"], name);
    let Some(channel) = mdf.get_channel_link_at(dg_index, cg_index, cn_index) else {
        problems.push(format!("{}: channel not found", label));
        return;
    };
    let (cn, _, _) = (channel.0, channel.1, channel.2);

    let unit = expected["unit"].as_str().unwrap();
    if cn.get_unit() != unit {
        problems.push(format!(
            "{}: unit {:?} != expected {:?}",
            label,
            cn.get_unit(),
            unit
        ));
    }

    let comment = expected["comment"].as_str().unwrap();
    if !comment.is_empty() && cn.get_comment() != comment {
        problems.push(format!(
            "{}: comment {:?} != expected {:?}",
            label,
            cn.get_comment(),
            comment
        ));
    }

    let kind = expected["kind"].as_str().unwrap();

    // physical samples
    let phys = mdf.get_channel_data_at(dg_index, cg_index, cn_index);
    match kind {
        "text" => {
            let got = phys.as_ref().and_then(|d| d.clone().into_text());
            let want: Vec<String> = expected["samples"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect();
            if got.as_deref() != Some(want.as_slice()) {
                problems.push(format!("{}: text {:?} != expected {:?}", label, got, want));
            }
        }
        "bytes" => {
            let got: Option<Vec<String>> = match phys.as_ref() {
                Some(DataValue::BYTEARRAY(rows)) => Some(rows.iter().map(|r| hex_of(r)).collect()),
                _ => None,
            };
            let want: Vec<String> = expected["samples"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect();
            if got.as_deref() != Some(want.as_slice()) {
                problems.push(format!("{}: bytes {:?} != expected {:?}", label, got, want));
            }
        }
        _ => {
            let got = phys.as_ref().map(as_numbers).unwrap_or_default();
            let want: Vec<f64> = expected["samples"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_f64().unwrap())
                .collect();
            if got.len() != want.len() || got.iter().zip(want.iter()).any(|(a, b)| !close(*a, *b)) {
                problems.push(format!(
                    "{}: samples {:?} != expected {:?}",
                    label, got, want
                ));
            }
        }
    }

    // raw samples
    let raw = mdf.get_channel_raw_data_at(dg_index, cg_index, cn_index);
    match kind {
        "text"
            if expected["raw"]
                .as_array()
                .unwrap()
                .first()
                .is_some_and(|v| v.is_string()) =>
        {
            // string channels have no separate raw representation
        }
        "bytes" => {
            let got: Option<Vec<String>> = match raw.as_ref() {
                Some(DataValue::BYTEARRAY(rows)) => Some(rows.iter().map(|r| hex_of(r)).collect()),
                _ => None,
            };
            let want: Vec<String> = expected["raw"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect();
            if got.as_deref() != Some(want.as_slice()) {
                problems.push(format!(
                    "{}: raw bytes {:?} != expected {:?}",
                    label, got, want
                ));
            }
        }
        _ => {
            let got = raw.as_ref().map(as_numbers).unwrap_or_default();
            let want: Vec<f64> = expected["raw"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_f64().unwrap())
                .collect();
            if got.len() != want.len() || got.iter().zip(want.iter()).any(|(a, b)| !close(*a, *b)) {
                problems.push(format!("{}: raw {:?} != expected {:?}", label, got, want));
            }
        }
    }
}

#[test]
fn every_fixture_matches_asammdf() {
    let golden = golden();
    let files = golden["files"].as_array().unwrap();
    assert!(!files.is_empty(), "golden.json contains no files");

    let mut problems: Vec<String> = Vec::new();
    let mut checked_channels = 0usize;

    for file in files {
        let name = file["file"].as_str().unwrap();
        let path = fixtures_dir().join(name);
        let mdf = match Mdf3Wrapper::open(&path) {
            Ok(mdf) => mdf,
            Err(err) => {
                problems.push(format!("{}: cannot open: {}", name, err));
                continue;
            }
        };

        let version = file["version"].as_str().unwrap();
        if mdf.get_mdf_info().version != version {
            problems.push(format!(
                "{}: version {:?} != expected {:?}",
                name,
                mdf.get_mdf_info().version,
                version
            ));
        }

        if let Some(ns) = file.get("start_time_ns").and_then(|v| v.as_u64()) {
            if mdf.get_time_stamp_ns() != ns {
                problems.push(format!(
                    "{}: start time {} != expected {}",
                    name,
                    mdf.get_time_stamp_ns(),
                    ns
                ));
            }
        }

        let expected_author = file["author"].as_str().unwrap();
        if !expected_author.is_empty() && mdf.get_mdf_info().author != expected_author {
            problems.push(format!(
                "{}: author {:?} != expected {:?}",
                name,
                mdf.get_mdf_info().author,
                expected_author
            ));
        }

        // asammdf reports one group per channel group, in file order, so the
        // flattened (data group, channel group) list lines up with the golden
        // groups.
        let groups = file["groups"].as_array().unwrap();
        let flat = mdf.get_channel_group_refs();
        if flat.len() != groups.len() {
            problems.push(format!(
                "{}: {} channel groups but asammdf reports {}",
                name,
                flat.len(),
                groups.len()
            ));
            continue;
        }

        for ((dg_index, cg_index, cg), group) in flat.iter().zip(groups.iter()) {
            let label = format!("{}/group{}", name, group["index"].as_u64().unwrap());

            let cycles = group["cycles"].as_u64().unwrap();
            if cg.get_cycle_count() != cycles {
                problems.push(format!(
                    "{}: cycles {} != expected {}",
                    label,
                    cg.get_cycle_count(),
                    cycles
                ));
            }

            let comment = group["comment"].as_str().unwrap();
            if !comment.is_empty() && cg.get_comment() != comment {
                problems.push(format!(
                    "{}: comment {:?} != expected {:?}",
                    label,
                    cg.get_comment(),
                    comment
                ));
            }

            // master channel
            let master_name = group["master_name"].as_str().unwrap();
            match cg.get_master() {
                Some(master) if master.get_name() == master_name => {}
                Some(master) => problems.push(format!(
                    "{}: master {:?} != expected {:?}",
                    label,
                    master.get_name(),
                    master_name
                )),
                None => problems.push(format!("{}: no master channel", label)),
            }
            let master = mdf.get_master_data_at(*dg_index, *cg_index);
            let got = master.as_ref().map(as_numbers).unwrap_or_default();
            let want: Vec<f64> = group["master"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_f64().unwrap())
                .collect();
            if got.len() != want.len() || got.iter().zip(want.iter()).any(|(a, b)| !close(*a, *b)) {
                problems.push(format!(
                    "{}: master {:?} != expected {:?}",
                    label, got, want
                ));
            }

            // value channels, in file order
            let channels = group["channels"].as_array().unwrap();
            let names: Vec<&str> = cg.get_channels().iter().map(|c| c.get_name()).collect();
            let expected_names: Vec<&str> = channels
                .iter()
                .map(|c| c["name"].as_str().unwrap())
                .collect();
            if names != expected_names {
                problems.push(format!(
                    "{}: channel names {:?} != expected {:?}",
                    label, names, expected_names
                ));
                continue;
            }
            for (cn_index, expected) in channels.iter().enumerate() {
                let mut expected = expected.clone();
                expected["file_label"] = Value::String(label.clone());
                compare_channel(
                    &mdf,
                    *dg_index,
                    *cg_index,
                    cn_index,
                    &expected,
                    &mut problems,
                );
                checked_channels += 1;
            }
        }
    }

    if !problems.is_empty() {
        panic!(
            "{} mismatch(es) against asammdf golden data:\n{}",
            problems.len(),
            problems.join("\n")
        );
    }
    assert!(
        checked_channels >= 40,
        "only {} channels were compared, the golden file looks incomplete",
        checked_channels
    );
}

#[test]
fn missing_files_report_an_error() {
    let result = Mdf3Wrapper::open(fixtures_dir().join("does_not_exist.mdf"));
    assert!(result.is_err(), "opening a missing file must fail");
    assert!(!result.unwrap_err().to_string().is_empty());
}

#[test]
fn wrapper_lookups_by_name_work() {
    let mdf = Mdf3Wrapper::open(fixtures_dir().join("basic_330.mdf")).unwrap();
    let names = mdf.get_channel_names();
    assert_eq!(
        names,
        vec!["temp", "pressure", "counter", "state", "scaled"]
            .into_iter()
            .map(String::from)
            .collect::<Vec<_>>()
    );

    // physical values go through the linear conversion
    let scaled = mdf.get_channel_data("scaled").unwrap();
    assert_eq!(as_numbers(&scaled), vec![-1.0, 0.25, 1.5, 2.75, 4.0]);
    // raw values do not
    let raw = mdf.get_channel_raw_data("scaled").unwrap();
    assert_eq!(as_numbers(&raw), vec![0.0, 0.5, 1.0, 1.5, 2.0]);

    // value-to-text conversion
    let text = mdf.get_channel_text_data("state").unwrap();
    assert_eq!(text, vec!["off", "on", "invalid", "on", "off"]);
    // numeric channels have no text representation
    assert!(mdf.get_channel_text_data("temp").is_none());

    // master data is cached per channel group
    let master = mdf.get_channel_master_data("temp").unwrap();
    assert_eq!(as_numbers(&master), vec![0.0, 0.1, 0.2, 0.3, 0.4]);
    let again = mdf.get_channel_master_data("counter").unwrap();
    assert_eq!(as_numbers(&again), as_numbers(&master));

    // units and ranges
    let link = mdf.get_channel_link("temp").unwrap();
    assert_eq!(link.0.get_unit(), "degC");
    assert_eq!(link.0.get_data_type_name(), "DOUBLE");

    assert!(mdf.get_channel_data("does_not_exist").is_none());
    assert!(mdf.get_channel_link("does_not_exist").is_none());
    assert!(mdf.check_duplicated().is_none());
    assert!(mdf.is_sorted());
}

#[test]
fn header_300_uses_the_short_header_block() {
    let mdf = Mdf3Wrapper::open(fixtures_dir().join("header_300.mdf")).unwrap();
    let info = mdf.get_mdf_info();
    assert_eq!(info.version, "3.00");
    assert_eq!(info.version_num, 300);
    // MDF 3.00 has no absolute time and no time zone; the date and time fields
    // are used instead and interpreted as UTC.
    assert_eq!(info.tz_offset_min, 0);
    assert_eq!(info.time_stamp, 315_532_800_000_000_000);
    assert_eq!(info.date_time, "1980-01-01 00:00:00.000000000");
    // The header block is 164 bytes, 44 less than from MDF 3.20 on.
    let mut buf = std::fs::read(fixtures_dir().join("header_300.mdf")).unwrap();
    let mut cursor = std::io::Cursor::new(buf.as_slice());
    let header = mdf3_parse::block::read_header(&mut cursor, 64).unwrap();
    assert_eq!(header.block_len, 164);
    assert_eq!(header.body_len(), 160);
    buf.clear();
}

#[test]
fn unsorted_file_is_detected() {
    let mdf = Mdf3Wrapper::open(fixtures_dir().join("unsorted_330.mdf")).unwrap();
    assert!(!mdf.is_sorted());
    let refs = mdf.get_channel_group_refs();
    assert_eq!(refs.len(), 2);
    assert_eq!(refs[0].0, 0);
    assert_eq!(refs[0].1, 0);
    assert_eq!(refs[1].0, 0);
    assert_eq!(refs[1].1, 1);

    // both groups hold a channel called "time", so the name based lookup keeps
    // the last one while the index based lookup can address both.
    assert_eq!(
        as_numbers(&mdf.get_channel_data("a_u16").unwrap()),
        vec![10.0, 20.0, 30.0]
    );
    assert_eq!(
        as_numbers(&mdf.get_channel_data("b_f32").unwrap()),
        vec![1.5, 2.5]
    );
    // indices address the value channels, the master is separate
    assert_eq!(
        as_numbers(&mdf.get_channel_data_at(0, 0, 0).unwrap()),
        vec![10.0, 20.0, 30.0]
    );
    assert_eq!(
        as_numbers(&mdf.get_channel_data_at(0, 1, 0).unwrap()),
        vec![1.5, 2.5]
    );
    assert_eq!(mdf.get_master_channel_at(0, 0).unwrap().get_name(), "time");
    assert_eq!(
        as_numbers(&mdf.get_master_data_at(0, 0).unwrap()),
        vec![0.0, 1.0, 2.0]
    );
    assert_eq!(
        as_numbers(&mdf.get_master_data_at(0, 1).unwrap()),
        vec![0.0, 1.0]
    );
}

#[test]
fn bit_fields_are_extracted_from_the_record() {
    let mdf = Mdf3Wrapper::open(fixtures_dir().join("bitfields_330.mdf")).unwrap();
    let cases: [(&str, Vec<f64>); 7] = [
        ("flag_a", vec![1.0, 0.0, 1.0, 0.0]),
        ("flag_b", vec![5.0, 2.0, 7.0, 1.0]),
        ("nibble", vec![10.0, 5.0, 15.0, 0.0]),
        ("u12", vec![291.0, 4095.0, 0.0, 2748.0]),
        ("i4", vec![-1.0, 7.0, -8.0, 0.0]),
        ("be_u8", vec![17.0, 34.0, 51.0, 0.0]),
        ("be_u16", vec![4660.0, 65535.0, 1.0, 32768.0]),
    ];
    for (name, want) in cases {
        let got = as_numbers(&mdf.get_channel_data(name).unwrap());
        assert_eq!(got, want, "channel {}", name);
    }
}

#[test]
fn every_data_type_round_trips() {
    let mdf = Mdf3Wrapper::open(fixtures_dir().join("types_330.mdf")).unwrap();
    assert_eq!(
        as_numbers(&mdf.get_channel_data("u8").unwrap()),
        vec![0.0, 255.0, 1.0, 128.0]
    );
    assert_eq!(
        as_numbers(&mdf.get_channel_data("i8").unwrap()),
        vec![-128.0, 127.0, -1.0, 0.0]
    );
    assert_eq!(
        as_numbers(&mdf.get_channel_data("u16").unwrap()),
        vec![0.0, 1.0, 65535.0, 4242.0]
    );
    assert_eq!(
        as_numbers(&mdf.get_channel_data("i16").unwrap()),
        vec![-32768.0, 32767.0, -1.0, 0.0]
    );
    assert_eq!(
        as_numbers(&mdf.get_channel_data("u32").unwrap()),
        vec![0.0, 1.0, 4294967295.0, 70000.0]
    );
    assert_eq!(
        as_numbers(&mdf.get_channel_data("i32").unwrap()),
        vec![-2147483648.0, 2147483647.0, -1.0, 0.0]
    );
    // u64 / i64 keep full precision for values that fit a double
    assert_eq!(
        as_numbers(&mdf.get_channel_data("u64").unwrap()),
        vec![0.0, 1.0, 1099511627776.0, 9007199254740992.0]
    );
    assert_eq!(
        as_numbers(&mdf.get_channel_data("i64").unwrap()),
        vec![0.0, -1.0, 1099511627776.0, -1099511627776.0]
    );
    assert_eq!(
        as_numbers(&mdf.get_channel_data("f32").unwrap()),
        vec![1.5, -2.25, 0.0, 10000000000.0]
    );
    assert_eq!(
        as_numbers(&mdf.get_channel_data("f64").unwrap()),
        vec![1.5, -2.25, 0.0, 1e100]
    );

    // latin-1 strings
    assert_eq!(
        mdf.get_channel_text_data("str").unwrap(),
        vec!["abc", "", "text", "de"]
    );

    // byte arrays
    match mdf.get_channel_data("bytes").unwrap() {
        DataValue::BYTEARRAY(rows) => {
            assert_eq!(rows.len(), 4);
            assert_eq!(rows[0], vec![1, 2, 3]);
            assert_eq!(rows[3], vec![10, 11, 12]);
        }
        other => panic!("expected a byte array, got {:?}", other),
    }

    // long channel names are read from the long name text block
    assert!(mdf
        .get_channel_names()
        .contains(&"engine_speed_filtered_and_averaged_over_10_cycles".to_string()));
}

#[test]
fn big_endian_channels_are_decoded() {
    let mdf = Mdf3Wrapper::open(fixtures_dir().join("motorola_330.mdf")).unwrap();
    assert_eq!(
        as_numbers(&mdf.get_channel_data("be_u16").unwrap()),
        vec![1.0, 2.0, 3.0, 4.0]
    );
    assert_eq!(
        as_numbers(&mdf.get_channel_data("be_i16").unwrap()),
        vec![-1.0, -2.0, 3.0, 4.0]
    );
    assert_eq!(
        as_numbers(&mdf.get_channel_data("be_u32").unwrap()),
        vec![1.0, 2.0, 3.0, 4.0]
    );
    assert_eq!(
        as_numbers(&mdf.get_channel_data("be_f32").unwrap()),
        vec![1.5, 2.5, 3.5, 4.5]
    );
    assert_eq!(
        as_numbers(&mdf.get_channel_data("be_f64").unwrap()),
        vec![1.5, 2.5, 3.5, 4.5]
    );
    assert_eq!(
        as_numbers(&mdf.get_channel_data("le_u16").unwrap()),
        vec![1.0, 2.0, 3.0, 4.0]
    );
    for name in ["be_u16", "be_i16", "be_u32", "be_f32", "be_f64"] {
        assert!(
            mdf.get_channel_link(name).unwrap().0.is_big_endian(),
            "{} should be big endian",
            name
        );
    }
    assert!(!mdf.get_channel_link("le_u16").unwrap().0.is_big_endian());
}

#[test]
fn multiple_data_groups_are_all_parsed() {
    let mdf = Mdf3Wrapper::open(fixtures_dir().join("multidg_330.mdf")).unwrap();
    assert_eq!(mdf.get_data_group_count(), 3);
    let refs = mdf.get_channel_group_refs();
    assert_eq!(refs.len(), 3);
    assert_eq!(refs[0].2.get_cycle_count(), 3);
    assert_eq!(refs[1].2.get_cycle_count(), 2);
    assert_eq!(refs[2].2.get_cycle_count(), 1);
    assert_eq!(refs[0].2.get_comment(), "group for fast");
    assert_eq!(
        as_numbers(&mdf.get_channel_data("fast").unwrap()),
        vec![0.0, 0.1, 0.2]
    );
    assert_eq!(
        as_numbers(&mdf.get_channel_data("slow").unwrap()),
        vec![0.0, 1.0]
    );
    assert_eq!(
        as_numbers(&mdf.get_channel_data("single").unwrap()),
        vec![7.0]
    );
}

#[test]
fn extra_conversions_match_asammdf() {
    let mdf = Mdf3Wrapper::open(fixtures_dir().join("conversions_extra_330.mdf")).unwrap();
    let poly = as_numbers(&mdf.get_channel_data("poly").unwrap());
    assert_eq!(poly, vec![2.0, 4.0, 6.0, 8.0]);
    let rat = as_numbers(&mdf.get_channel_data("rat").unwrap());
    let want = vec![3.0, 11.0 / 3.0, 4.5, 5.4];
    assert_eq!(rat, want);
    let expo = as_numbers(&mdf.get_channel_data("expo").unwrap());
    assert_eq!(
        expo,
        vec![1.0f64.exp(), 2.0f64.exp(), 3.0f64.exp(), 4.0f64.exp()]
    );
    let logh = as_numbers(&mdf.get_channel_data("logh").unwrap());
    assert_eq!(
        logh,
        vec![1.0f64.ln(), 2.0f64.ln(), 3.0f64.ln(), 4.0f64.ln()]
    );
    let formula = as_numbers(&mdf.get_channel_data("formula").unwrap());
    assert_eq!(formula, vec![2.5, 4.5, 6.5, 8.5]);
    assert_eq!(
        mdf.get_channel_text_data("text").unwrap(),
        vec!["one", "two", "three", ""]
    );
    assert_eq!(mdf.get_channel_link("tabi").unwrap().0.get_unit(), "km/h");
}
