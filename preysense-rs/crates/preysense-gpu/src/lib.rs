//! NVIDIA controls, raw NVAPI/NVPCF Bank 5 ABI, sleep-safe transport, NVML,
//! scoped Advanced Optimus DDS (NvCpl), GPU qualification, and passive D3 gating.

pub mod active_apps;
pub mod dds;
pub mod nvapi_thermal;
pub mod nvml;
pub mod nvpcf;
pub mod power_gate;
pub mod raw_rm;
