//! Byte-for-byte reuse of the signed `PreySenseDriver.sys`, exact IOCTL ABI,
//! SCM ownership/lifecycle, ITE IT5570 XRAM access, MSR/PROCHOT, PCI MCHBAR
//! (86 IDs), Acer ERAM/ERM4/EUBC, PECI mailbox, and Intel EPO DTT codec.

pub mod driver_abi;
pub mod epo;
pub mod eram;
pub mod mchbar;
pub mod msr;
pub mod peci;
pub mod scm;
