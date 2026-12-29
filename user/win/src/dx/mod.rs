//! D3D11 and DXGI (ADR-0522): the objects of Direct3D as programs know them,
//! drawing with `wolfos_wolfdx` in this process. There is no Direct3D below
//! WolfOS and none in it: what comes of it goes to the program's window, as
//! everything else it draws.

mod chain;
mod context;
mod device;
mod object;

pub use chain::{create_device, create_device_and_chain, create_factory, create_factory_2, no_debugging};
