//! `mdf3_parse_cli`
//!
//! Command line front end of the MDF 3 reader.
//!
//! Usage:
//!   mdf3_parse_cli <file.mdf>          - print file, group and channel info
//!   mdf3_parse_cli --dump <file.mdf>   - also print the samples of every channel
//!   mdf3_parse_cli --json <file.mdf>   - print the samples as JSON

use mdf3_parse::{ChannelLink, DataValue, Mdf3Wrapper};
use std::env;
use std::path::PathBuf;

fn display_channel_info(channel_name: &str, mdf: &Mdf3Wrapper) {
    if let Some(ChannelLink(cn, cg, _)) = mdf.get_channel_link(channel_name) {
        println!("channel info: \n{}", cn);
        println!("channel group comment: {:?}", cg.get_comment());
        println!("channel group cycles: {}", cg.get_cycle_count());
        println!("channel group record bytes: {}", cg.get_data_bytes());
        println!("channel group source: {}", cn.get_source());
        if let Some((min, max)) = cn.get_raw_range() {
            println!("raw range: {} .. {}", min, max);
        }
        if cn.is_virtual() {
            println!(
                "virtual master channel, interval {} s",
                cn.get_sampling_rate()
            );
        }
    } else {
        println!("no channel info found for {}", channel_name);
    }
}

fn json_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn data_to_json(data: &DataValue) -> String {
    match data {
        DataValue::CHAR(s) => format!("\"{}\"", json_escape(s)),
        DataValue::STRINGS(v) => {
            let items: Vec<String> = v
                .iter()
                .map(|s| format!("\"{}\"", json_escape(s)))
                .collect();
            format!("[{}]", items.join(","))
        }
        DataValue::MIXED(v) => {
            let items: Vec<String> = v
                .iter()
                .map(|sor| match sor {
                    mdf3_parse::StringOrReal::String(s) => format!("\"{}\"", json_escape(s)),
                    mdf3_parse::StringOrReal::Real(f) => format!("{}", f),
                })
                .collect();
            format!("[{}]", items.join(","))
        }
        DataValue::BYTEARRAY(v) => {
            let items: Vec<String> = v
                .iter()
                .map(|b| {
                    let hex: Vec<String> = b.iter().map(|x| format!("{:02x}", x)).collect();
                    format!("\"{}\"", hex.join(""))
                })
                .collect();
            format!("[{}]", items.join(","))
        }
        DataValue::SINGLE(v) => format!(
            "[{}]",
            v.iter()
                .map(|x| x.to_string())
                .collect::<Vec<_>>()
                .join(",")
        ),
        other => {
            let nums: Vec<f64> = other.clone().try_into().unwrap_or_default();
            format!(
                "[{}]",
                nums.iter()
                    .map(|x| x.to_string())
                    .collect::<Vec<_>>()
                    .join(",")
            )
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();
    let mut dump = false;
    let mut json = false;
    let mut path: Option<PathBuf> = None;

    for arg in args.iter().skip(1) {
        match arg.as_str() {
            "--dump" => dump = true,
            "--json" => {
                dump = true;
                json = true;
            }
            "--help" | "-h" => {
                println!("usage: mdf3_parse_cli [--dump] [--json] <file.mdf>");
                return Ok(());
            }
            other => path = Some(PathBuf::from(other)),
        }
    }

    let Some(path) = path else {
        eprintln!("usage: mdf3_parse_cli [--dump] [--json] <file.mdf>");
        std::process::exit(2);
    };

    let mdf = Mdf3Wrapper::open(&path)?;
    let info = mdf.get_mdf_info();

    println!("File: {}", path.display());
    println!("Version: {} (code {})", info.version, info.version_num);
    println!("Program: {}", info.program_id);
    println!("Byte order: {:?}", info.byte_order);
    println!("Start time: {} ({} ns)", info.date_time, info.time_stamp);
    println!("Author: {}", info.author);
    println!("Department: {}", info.department);
    println!("Project: {}", info.project);
    println!("Subject: {}", info.subject);
    println!("Comment: {}", info.comment);
    println!("Data groups: {}", mdf.get_data_group_count());
    println!("Sorted: {}", mdf.is_sorted());
    if let Some(dups) = mdf.check_duplicated() {
        println!("Duplicated channel names: {:?}", dups);
    }

    for (dg_index, cg_index, cg) in mdf.get_channel_group_refs() {
        println!(
            "\nData group {} / channel group {}: {} cycles of {} bytes, comment {:?}",
            dg_index,
            cg_index,
            cg.get_cycle_count(),
            cg.get_data_bytes(),
            cg.get_comment()
        );
        if let Some(master) = cg.get_master() {
            println!("  master: {}", master.get_name());
        }
        for name in cg.get_channel_names() {
            println!("  channel: {}", name);
        }
    }

    let names = mdf.get_channel_names();
    println!("\nTotal channels: {}", names.len());

    if dump {
        for name in names.iter() {
            let master = mdf.get_channel_master_data(name);
            let data = mdf.get_channel_data(name);
            let text = mdf.get_channel_text_data(name);
            if json {
                println!(
                    "\"{}\": {{\"time\": {}, \"values\": {}}},",
                    json_escape(name),
                    master
                        .as_ref()
                        .map(data_to_json)
                        .unwrap_or_else(|| "[]".into()),
                    data.as_ref()
                        .map(data_to_json)
                        .unwrap_or_else(|| "[]".into())
                );
            } else {
                println!("\n{}", name);
                if let Some(master) = master {
                    println!("  time   : {}", master);
                }
                match (text, data) {
                    (Some(text), _) => println!("  values : {:?}", text),
                    (None, Some(data)) => println!("  values : {}", data),
                    (None, None) => println!("  values : <unreadable>"),
                }
            }
        }
    } else if let Some(first) = names.first() {
        display_channel_info(first, &mdf);
    }

    Ok(())
}
