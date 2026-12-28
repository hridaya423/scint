//! From the final form of a function to machine code: selection, registers, encoding.
pub mod compile;
pub mod x64;
#[cfg(feature = "check")]
mod decode;
#[cfg(feature = "check")]
pub mod follow;
