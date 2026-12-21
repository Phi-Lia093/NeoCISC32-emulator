//! Host-facing output and MMIO control-page handling.

use crate::error::{AccessKind, BusError};
use crate::memory::HOST_PAGE_BASE;

pub const HOST_ID_VALUE: u32 = 0x3233_434E;
pub const HOST_STATUS_TX_READY: u32 = 1;

/// Side-effect sink for guest console output. The library itself never writes
/// to stdout; the CLI adapter and tests supply this destination.
pub trait HostConsole {
    fn write_byte(&mut self, byte: u8);
}

impl HostConsole for Vec<u8> {
    fn write_byte(&mut self, byte: u8) {
        self.push(byte);
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct HostDevice {
    pub pending_exit: Option<u8>,
    pub pending_break: bool,
}

impl HostDevice {
    fn invalid(&self, address: u32, width: u8, access: AccessKind) -> BusError {
        BusError {
            access,
            address,
            size: width,
        }
    }

    pub(crate) fn read<H: HostConsole>(
        &mut self,
        _host: &mut H,
        address: u32,
        width: u8,
    ) -> Result<u32, BusError> {
        let offset = address.wrapping_sub(HOST_PAGE_BASE);
        match (offset, width) {
            (0x00, 4) => Ok(HOST_ID_VALUE),
            (0x04, 4) => Ok(HOST_STATUS_TX_READY),
            _ => Err(self.invalid(address, width, AccessKind::Read)),
        }
    }

    pub(crate) fn write<H: HostConsole>(
        &mut self,
        host: &mut H,
        address: u32,
        width: u8,
        value: u32,
    ) -> Result<(), BusError> {
        let offset = address.wrapping_sub(HOST_PAGE_BASE);
        match (offset, width) {
            (0x08, 1 | 4) => {
                host.write_byte(value as u8);
                Ok(())
            }
            (0x0C, 4) => {
                self.pending_exit = Some(value as u8);
                Ok(())
            }
            (0x10, 4) => {
                self.pending_break = true;
                Ok(())
            }
            _ => Err(self.invalid(address, width, AccessKind::Write)),
        }
    }
}
