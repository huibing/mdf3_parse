/*
Component modules of the MDF 3 reader.

The layout mirrors the `mf4_parse` crate so that the two readers stay easy to
compare:

* `cn` - channel block
* `cg` - channel group block
* `dg` - data group block and record access
* `cc` - channel conversion block
* `ce` - channel extension (source information) block
*/

pub mod cc;
pub mod ce;
pub mod cg;
pub mod cn;
pub mod dg;
