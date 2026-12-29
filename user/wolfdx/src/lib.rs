//! WolfDX (ADR-0522): Direct3D 11's pipeline in software, inside the process of
//! the program that draws. Shaders are read as Microsoft's compiler writes them
//! (DXBC, models 4 and 5), checked whole, and then run on many vertices or pixels
//! at once. No machine is needed, so all of it is tested on the host.
#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod blocks;
pub mod draw;
pub mod format;
pub mod math;
pub mod resource;
pub mod run;
pub mod shader;
pub mod texture;

#[cfg(test)]
mod tests;
