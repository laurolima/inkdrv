//! inkcore: all of inkdrv's logic, free of kernel and OS dependencies.
#![cfg_attr(not(any(test, feature = "std")), no_std)]

pub mod abi;
pub mod engine;
pub mod geom;
pub mod gray;
pub mod gray_data;
pub mod luts;
pub mod mask;
pub mod seq;
pub mod tiles;
pub mod wb;
pub mod wfm;

/// Bumped whenever the kernel/user ABI changes.
pub const ABI_VERSION: u32 = 5;
