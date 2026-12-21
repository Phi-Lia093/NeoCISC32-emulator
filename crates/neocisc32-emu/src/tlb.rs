//! Translation cache used by the two-level MMU.

use std::collections::BTreeMap;

pub const PAGE_SIZE: u32 = 0x1000;
pub const LARGE_PAGE_SIZE: u32 = 0x40_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TlbEntry {
    pub va_base: u32,
    pub size: u32,
    pub physical_base: u32,
    pub readable: bool,
    pub writable: bool,
    pub executable: bool,
    pub user: bool,
    pub leaf_address: u32,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Tlb {
    entries: BTreeMap<(u32, u32), TlbEntry>,
}

impl Tlb {
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn invalidate_va(&mut self, address: u32) {
        self.entries.retain(|(va_base, size), _| {
            let end = va_base.wrapping_add(*size);
            !(address >= *va_base && (address < end || end == 0))
        });
    }

    pub fn insert(&mut self, entry: TlbEntry) {
        self.entries.insert((entry.va_base, entry.size), entry);
    }

    pub fn lookup(&self, address: u32) -> Option<TlbEntry> {
        self.entries.iter().rev().find_map(|(_, entry)| {
            let end = entry.va_base.wrapping_add(entry.size);
            let covers = address >= entry.va_base && (address < end || end == 0);
            covers.then_some(*entry)
        })
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }
}
