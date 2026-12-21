//! Sparse physical RAM. Host MMIO is dispatched by the bus layer in `Emulator`.

use std::collections::BTreeMap;

use crate::error::{AccessKind, BusError};

pub const PAGE_SIZE: usize = 4096;
pub const HOST_PAGE_BASE: u32 = 0xFFFF_F000;
pub const MAX_MEMORY_SIZE: u32 = HOST_PAGE_BASE;

#[derive(Debug, Clone)]
pub struct Memory {
    size: u32,
    pages: BTreeMap<u32, Box<[u8; PAGE_SIZE]>>,
}

impl Memory {
    pub fn new(size: u32) -> Self {
        Self {
            size,
            pages: BTreeMap::new(),
        }
    }

    pub const fn size(&self) -> u32 {
        self.size
    }

    fn range_error(&self, address: u32, length: usize, access: AccessKind) -> BusError {
        BusError {
            access,
            address,
            size: length.min(u8::MAX as usize) as u8,
        }
    }

    fn validate_range(
        &self,
        address: u32,
        length: usize,
        access: AccessKind,
    ) -> Result<(), BusError> {
        let end = address as u64 + length as u64;
        if end > self.size as u64 {
            Err(self.range_error(address, length, access))
        } else {
            Ok(())
        }
    }

    /// Read a byte range from RAM; unallocated pages and bytes read as zero.
    pub fn read(
        &self,
        address: u32,
        length: usize,
        access: AccessKind,
    ) -> Result<Vec<u8>, BusError> {
        self.validate_range(address, length, access)?;
        let mut output = vec![0u8; length];
        let mut offset = 0usize;
        while offset < length {
            let current = address.wrapping_add(offset as u32);
            let page_index = current / PAGE_SIZE as u32;
            let page_offset = (current as usize) % PAGE_SIZE;
            let chunk = (PAGE_SIZE - page_offset).min(length - offset);
            if let Some(page) = self.pages.get(&page_index) {
                output[offset..offset + chunk]
                    .copy_from_slice(&page[page_offset..page_offset + chunk]);
            }
            offset += chunk;
        }
        Ok(output)
    }

    pub fn read_u8(&self, address: u32, access: AccessKind) -> Result<u8, BusError> {
        Ok(self.read(address, 1, access)?[0])
    }

    pub fn read_u32(&self, address: u32, access: AccessKind) -> Result<u32, BusError> {
        let bytes = self.read(address, 4, access)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    /// Write bytes into RAM, allocating zero pages as needed.
    pub fn write(&mut self, address: u32, data: &[u8], access: AccessKind) -> Result<(), BusError> {
        self.validate_range(address, data.len(), access)?;
        let mut offset = 0usize;
        while offset < data.len() {
            let current = address.wrapping_add(offset as u32);
            let page_index = current / PAGE_SIZE as u32;
            let page_offset = (current as usize) % PAGE_SIZE;
            let chunk = (PAGE_SIZE - page_offset).min(data.len() - offset);
            let page = self
                .pages
                .entry(page_index)
                .or_insert_with(|| Box::new([0u8; PAGE_SIZE]));
            page[page_offset..page_offset + chunk].copy_from_slice(&data[offset..offset + chunk]);
            offset += chunk;
        }
        Ok(())
    }

    pub fn write_u8(&mut self, address: u32, value: u8) -> Result<(), BusError> {
        self.write(address, &[value], AccessKind::Write)
    }

    pub fn write_u32(&mut self, address: u32, value: u32) -> Result<(), BusError> {
        self.write(address, &value.to_le_bytes(), AccessKind::Write)
    }

    /// Load a flat image, rejecting ranges outside RAM and overflow.
    pub fn load_image(&mut self, address: u32, data: &[u8]) -> Result<(), BusError> {
        self.write(address, data, AccessKind::Write)
    }

    pub fn allocated_page_count(&self) -> usize {
        self.pages.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_reads_return_zero_and_writes_allocate() {
        let mut memory = Memory::new(64 * 1024);
        assert_eq!(memory.read_u32(0x1234, AccessKind::Read).unwrap(), 0);
        assert_eq!(memory.allocated_page_count(), 0);
        memory.write_u32(0x1234, 0xDEAD_BEEF).unwrap();
        assert_eq!(
            memory.read_u32(0x1234, AccessKind::Read).unwrap(),
            0xDEAD_BEEF
        );
        assert_eq!(memory.allocated_page_count(), 1);
        assert_eq!(memory.read_u32(0x1238, AccessKind::Read).unwrap(), 0);
    }

    #[test]
    fn writes_disjoint_pages_and_bytes() {
        let mut memory = Memory::new(3 * PAGE_SIZE as u32);
        memory.write(0x0FFF, &[1, 2, 3], AccessKind::Write).unwrap();
        assert_eq!(memory.read_u32(0x0FFF, AccessKind::Read).unwrap(), 0x030201);
        assert_eq!(memory.read_u8(0x1002, AccessKind::Read).unwrap(), 0);
        memory.write_u8(0x0FFF, 0xAA).unwrap();
        assert_eq!(memory.read_u32(0x0FFF, AccessKind::Read).unwrap(), 0x0302AA);
    }

    #[test]
    fn access_beyond_capacity_has_no_partial_write() {
        let mut memory = Memory::new(PAGE_SIZE as u32);
        let error = memory
            .write(0x0FFE, &[1, 2, 3, 4], AccessKind::Write)
            .unwrap_err();
        assert_eq!(error.address, 0x0FFE);
        assert_eq!(memory.allocated_page_count(), 0);
        assert_eq!(memory.read_u32(0, AccessKind::Read).unwrap(), 0);
        assert!(memory.read(0xFFFF_FFFF, 2, AccessKind::Read).is_err());
    }
}
