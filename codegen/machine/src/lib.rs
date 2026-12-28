//! From the final form of a function to machine code: selection, registers, encoding.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub mod arm64;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub mod arm64_compile;
pub mod compile;
pub mod x64;
#[cfg(feature = "check")]
mod decode;
#[cfg(feature = "check")]
pub mod follow;
