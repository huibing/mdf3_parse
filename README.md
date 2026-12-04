# mdf3_parse

[![crates.io](https://img.shields.io/crates/v/mdf3_parse.svg)](https://crates.io/crates/mdf3_parse)
[![docs.rs](https://docs.rs/mdf3_parse/badge.svg)](https://docs.rs/mdf3_parse)
[![license](https://img.shields.io/crates/l/mdf3_parse.svg)](#许可)

Rust 实现的 **MDF 3.x**（ASAM MDF 3.00 / 3.10 / 3.20 / 3.30）测量文件读取库。

读取 API 与 MDF 4 读取器 [`mf4_parse`](https://github.com/huibing/mf4_rust) 保持一致：把
`Mf4Wrapper` 换成 `Mdf3Wrapper`，其余方法名、参数与返回类型都相同。

MDF 3 比 MDF 4 简单得多：没有压缩、没有 DL/DZ 数据块链、没有变长信号数据
（VLSD）、没有数组与结构体通道，一个数据组就是一段定长记录的连续字节。

## 目录

- [快速开始](#快速开始)
- [与 mf4_parse 的 API 对照](#与-mf4_parse-的-api-对照)
- [与 mf4_parse 的差异](#与-mf4_parse-的差异)
- [支持的格式内容](#支持的格式内容)
- [实现说明](#实现说明)
- [测试与 fixtures](#测试与-fixtures)
- [命令行工具](#命令行工具)
- [目录结构](#目录结构)

## 快速开始

```toml
[dependencies]
mdf3_parse = "0.1"
```

```rust
use mdf3_parse::{ChannelLink, DataValue, Mdf3Wrapper};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 也可以 Mdf3Wrapper::new(path, Some(&|p| println!("{p:.0}%"))) 报告进度
    let mdf = Mdf3Wrapper::open("tests/fixtures/basic_330.mdf")?;

    let info = mdf.get_mdf_info();
    println!("版本 {} / 起始时间 {}", info.version, info.date_time);

    for name in mdf.get_channel_names() {
        // 物理值（应用了 CC 转换）
        let values: Option<DataValue> = mdf.get_channel_data(&name);
        // 原始值（未应用转换）
        let raw: Option<DataValue> = mdf.get_channel_raw_data(&name);
        // 时间轴
        let time: Option<DataValue> = mdf.get_channel_master_data(&name);
        // 值转文本（TABX / RTABX 转换或字符串通道）
        let text: Option<Vec<String>> = mdf.get_channel_text_data(&name);

        if let Some(ChannelLink(cn, cg, dg)) = mdf.get_channel_link(&name) {
            println!(
                "{} [{}] {} 点，记录 {} 字节，单位 {:?}",
                name,
                cn.get_data_type_name(),
                cg.get_cycle_count(),
                dg.get_data_bytes(),
                cn.get_unit()
            );
        }
        println!("  {:?} / {:?} / {:?}", values, raw, text);
    }
    Ok(())
}
```

`DataValue` 是一个枚举（`UINT8`/`INT16`/`UINT32`/`REAL`/`SINGLE`/`STRINGS`/
`BYTEARRAY`/`MIXED` 等），可以直接转换成 `Vec<f64>`、`Vec<u16>`、`Vec<String>`
等常见类型：

```rust
let values: Vec<f64> = mdf.get_channel_data("temp").unwrap().try_into().unwrap();
let text: Vec<String> = mdf.get_channel_text_data("state").unwrap();
```

## 与 mf4_parse 的 API 对照

| 功能 | `mf4_parse` | `mdf3_parse` |
| --- | --- | --- |
| 打开文件 | `Mf4Wrapper::new(path, app)` | `Mdf3Wrapper::new(path, app)` / `open(path)` |
| 文件信息 | `mdf.mdfinfo` | `get_mdf_info()` / `get_mdf()` |
| 通道名列表 | `get_channel_names()` | 同名同签名 |
| 物理值 / 原始值 | `get_channel_data()` / `get_channel_raw_data()` | 同名同签名 |
| 时间轴 | `get_channel_master_data()` | 同名同签名 |
| 文本值 | `get_channel_text_data()` | 同名同签名 |
| 通道定位 | `get_channel_link()` | 同名同签名 |
| 通道组枚举 | `get_channel_group_refs()` | 同名同签名 |
| 按下标访问 | `get_channel_data_at(dg, cg, cn)` 等 | 同名同签名 |
| 主通道 | `get_master_channel_at()` / `get_master_data_at()` | 同名同签名 |
| 时间戳 | `get_time_stamp()` / `get_time_stamp_ns()` | 同名同签名 |
| 是否排序 | `is_sorted()` | 同名同签名 |
| 重名通道 | `check_duplicated()` | 同名同签名 |

底层模块也一一对应：

```
src/block.rs              块头解析、块描述表（HD/DG/CG/CN/CE/CC）
src/components/cn.rs      通道块        Channel
src/components/cg.rs      通道组块      ChannelGroup
src/components/dg.rs      数据组块+取数  DataGroup / ChannelLink
src/components/cc.rs      转换块        Conversion / CcType
src/components/ce.rs      来源信息块     SourceInfo
src/parser.rs             文件级 API    MdfInfo / Mdf / Mdf3Wrapper
src/data_serde.rs         数据容器       DataValue / StringOrReal
```

## 与 mf4_parse 的差异

MDF 3 没有 MDF 4 的那些特性，因此以下 API 被去掉或退化：

| 项目 | 说明 |
| --- | --- |
| VLSD / 数组 / 结构体 / 字符串到值转换 | MDF 3 不存在，`DataValue` 无 `FLOAT16`、`STRUCT` 变体 |
| `ChannelGroup::get_acq_name()` | MDF 3 的 CG 没有采集名，恒返回 `""` |
| `ChannelGroup::get_acq_source()` | 恒返回空 `SourceInfo`（来源信息在 CN 的 CE 块上） |
| `ChannelGroup::get_invalid_bytes()` | MDF 3 无无效字节概念，恒返回 `0` |
| `Conversion::get_cc_name()` | 返回 `&'static str` 而不是 `&String` |
| 构造函数 | `Channel::new` / `ChannelGroup::new` / `DataGroup::new` 多一个 `file_big_endian: bool` 参数（MDF 3 的字节序记录在 ID 块中，需要传下去） |
| 文件级入口 | `Mdf3Wrapper` 取代 `Mf4Wrapper`，另有 `get_mdf_info()` / `get_data_group_count()` 便利方法 |

## 支持的格式内容

**版本**：3.00 / 3.10 / 3.20 / 3.30，按块长度自动区分变体

| 块 | 3.00 / 3.10 | 3.20 | 3.30 |
| --- | --- | --- | --- |
| `HD` | 164 | 208 | 208 |
| `DG` | 24 | 28 | 28 |
| `CG` | 26 | 26 | 30 |
| `CN` | 218 | 218 | 218 / 222 / 228 |
| `CE` | 128（ECU 型 / Vector 型） | 同左 | 同左 |

**通道数据类型**：无符号 / 有符号 / 浮点 / 双精度（字节序取 ID 块），
`STRING`（latin-1）、`BYTEARRAY`，以及 Motorola / Intel 显式类型。

**通道转换**（CC）：

| 类型码 | 名称 | 说明 |
| --- | --- | --- |
| 0 | LINEAR | `phys = b + a*x`（文件中先存 `b` 再存 `a`） |
| 1 | TABI | 表插值，两端截断 |
| 2 | TAB | 表查找，取最近点 |
| 6 | POLY | `(P2 - P4*(x-P5-P6)) / (P3*(x-P5-P6) - P1)`，全零系数时退化为 `P4*x/P1` |
| 7 | EXPO | `exp(((x-P7)*P6 - P3)/P1)/P2` |
| 8 | LOGH | 同上取 `ln` |
| 9 | RAT | `(P1x²+P2x+P3)/(P4x²+P5x+P6)` |
| 10 | FORMULA | 代数表达式，`X1` 为输入值（`X` 亦可） |
| 11 | TABX | 值到文本，文本内联在块里 |
| 12 | RTABX | 区间到文本，文本在 `TX` 块中，带默认值 |
| 65535 | NONE | 恒等转换 |

**记录布局**：`dg_rec_id_len` 为 0/1/2/4/8。为 0 表示单个通道组的顺序记录；
不为 0 表示数据组里有多个通道组、记录带 id 前缀，读取时先扫描一遍建立
`record_id -> 记录偏移` 映射（与 mf4_parse 相同的做法）。

## 实现说明

- **Motorola 位序**：对 `*_MOTOROLA` 类型，`start_offset` 指向字段的
  **最高位**（与 DBC 的 Motorola 语义一致），字段向低位延伸。Intel 类型则
  从最低位开始计数。两种情况都会正确掩码与符号扩展。
- **时间戳**：3.20 及以上优先使用 `HD` 的 `abs_time`（Unix 纪元纳秒）；
  3.00 / 3.10 没有该字段，退化为解析 `dd:mm:yyyy` + `HH:MM:SS` 并按 **UTC**
  解释（MDF 3 不记录时区，这里选一个确定的行为并在测试中固定）。
- **虚拟主通道**：`cn_type == 1` 且 `bit_count == 0` 时，时间轴按
  `t[i] = i * sampling_rate` 生成，不做转换（与 asammdf 一致）。
- **通道注释**：短注释（<128 字节）由写入工具放在 `CN` 的 128 字节描述字段
  里，`Channel::get_comment()` 在没有 `TX` 块时回退到该字段。
- **字符串**：MDF 3 的字符串是 latin-1，按字节一一映射到 `char` 解码。
- **大文件**：小于 2 GiB 的文件整体读入内存，更大的文件用 `memmap2` 映射。
- **主通道缓存**：`Mdf3Wrapper` 用 `LruCache` 缓存每个通道组的时间轴。

## 测试与 fixtures

`tests/fixtures/` 里有 9 个 MDF 3 文件与 `golden.json`：

| 文件 | 版本 | 覆盖内容 |
| --- | --- | --- |
| `basic_330.mdf` | 3.30 | 线性转换、单位、注释、值到文本、多种类型混排 |
| `types_330.mdf` | 3.30 | 每种数据类型一个通道，含 `u64`/`i64`、字符串、字节数组、长通道名 |
| `conversions_330.mdf` | 3.30 | LIN / RAT / TAB / TABI / FORMULA |
| `header_300.mdf` | 3.00 | 164 字节 `HD`、无绝对时间 |
| `multidg_330.mdf` | 3.30 | 3 个数据组、不同采样点数 |
| `motorola_330.mdf` | 3.30 | Motorola / Intel 字节序混排 |
| `bitfields_330.mdf` | 3.30 | 非字节对齐通道（1/3/4/12 位）、有符号位域、BE 字段 |
| `unsorted_330.mdf` | 3.30 | 一个数据组两个通道组、记录 id、交错记录 |
| `conversions_extra_330.mdf` | 3.30 | POLY / EXPO / LOGH / TABI / FORMULA / TABX |

**基准数据来自 asammdf**（Python 参考实现）：前 6 个文件由 asammdf 写出，
后 3 个文件 asammdf 无法表达（位域、无序数据组、POLY/EXPO/LOGH 只支持读不
支持写），因此用 `mdf3_builder.py` 按字节拼装，但**期望值仍由 asammdf 读回
生成**，Rust 侧从不参与生成基准。

```bash
# 需要 Python 3 + asammdf + numpy
python tests/fixtures/generate_fixtures.py   # 重新生成 fixtures 与 golden.json

cargo test                                   # 单元测试 + 与 asammdf 的逐值比对
```

`tests/golden.rs` 里的 `every_fixture_matches_asammdf` 会遍历所有 fixture，
逐组比对循环数、主通道、通道顺序、单位、注释、物理值与原始值。

## 命令行工具

```bash
cargo run --bin mdf3_parse_cli -- tests/fixtures/basic_330.mdf
cargo run --bin mdf3_parse_cli -- --dump tests/fixtures/types_330.mdf
cargo run --bin mdf3_parse_cli -- --json tests/fixtures/basic_330.mdf
```

`--dump` 打印每个通道的时间轴与数值，`--json` 输出可直接喂给前端/脚本。

## 目录结构

```
Cargo.toml
src/
  lib.rs              对外导出
  main.rs             命令行工具
  parser.rs           ID/HD 块、MdfInfo、Mdf、Mdf3Wrapper
  block.rs            块头与块描述表
  data_serde.rs       DataValue 及类型转换
  components.rs       模块声明
  components/
    cc.rs             CC 转换块与全部转换公式
    ce.rs             CE 来源信息块
    cg.rs             CG 通道组块
    cn.rs             CN 通道块、位提取
    dg.rs             DG 数据组块、记录访问
tests/
  golden.rs           与 asammdf 基准逐值比对
  fixtures/
    generate_fixtures.py   生成脚本（asammdf + builder）
    mdf3_builder.py        最小 MDF 3.30 写入器（仅供 fixtures）
    golden.json            asammdf 读回的期望值
    *.mdf                  测试文件
```

## 许可

MIT