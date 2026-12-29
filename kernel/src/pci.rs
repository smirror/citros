//! PCI configuration-space decoding, independent of the host bridge interface.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Address {
    pub bus: u8,
    pub slot: u8,
    pub function: u8,
}

impl Address {
    pub fn selector(self, offset: u8) -> u32 {
        0x8000_0000
            | (self.bus as u32) << 16
            | (self.slot as u32) << 11
            | (self.function as u32) << 8
            | (offset & 0xfc) as u32
    }
}

#[derive(Clone, Copy)]
pub struct Device {
    pub address: Address,
    pub vendor: u16,
    pub id: u16,
    pub class: u32,
}

pub fn memory_bar(low: u32, high: u32) -> Option<u64> {
    let base = (low & !15) as u64;
    let base = match low & 7 {
        0 => base,
        4 => base | (high as u64) << 32,
        _ => return None,
    };
    (base != 0).then_some(base)
}

/// Traverse the single root bus and its bridges without recursion. Each bus
/// can be queued once even for cyclic or duplicate secondary bus numbers.
pub fn enumerate(read: impl Fn(Address, u8) -> u32, mut visit: impl FnMut(Device)) {
    let mut queue = [0u8; 256];
    let mut seen = [false; 256];
    seen[0] = true;
    let (mut head, mut tail) = (0, 1);
    while head < tail {
        let bus = queue[head];
        head += 1;
        for slot in 0..32 {
            for function in 0..8 {
                let address = Address {
                    bus,
                    slot,
                    function,
                };
                let ids = read(address, 0);
                if ids as u16 == 0xffff {
                    if function == 0 {
                        break;
                    }
                    continue;
                }
                let class = read(address, 8) >> 8;
                visit(Device {
                    address,
                    class,
                    vendor: ids as u16,
                    id: (ids >> 16) as u16,
                });
                if class >> 8 == 0x0604 {
                    let next = (read(address, 0x18) >> 8) as u8;
                    if !seen[next as usize] {
                        seen[next as usize] = true;
                        queue[tail] = next;
                        tail += 1;
                    }
                }
                if function == 0 && read(address, 0x0c) & (1 << 23) == 0 {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_multifunction_and_bridge_cycle() {
        let mut found = [0; 3];
        let mut count = 0;
        enumerate(
            |a, offset| match (a.bus, a.slot, a.function, offset) {
                (0, 1, 0 | 5, 0) | (2, 3, 0, 0) => 0x000d_1b36,
                (0, 1, 0, 12) => 1 << 23,
                (0, 1, 5, 8) => 0x0c03_3000,
                (_, _, _, 8) => 0x0604_0000,
                (0, _, _, 0x18) => 2 << 8,
                (_, _, _, 0) => u32::MAX,
                _ => 0,
            },
            |dev| {
                found[count] = dev.class;
                count += 1;
            },
        );
        assert_eq!(found, [0x060400, 0x0c0330, 0x060400]);
    }

    #[test]
    fn decode_memory_not_io() {
        assert_eq!(memory_bar(0xf008, 1), Some(0xf000));
        assert_eq!(memory_bar(0x1004, 2), Some(0x2_0000_1000));
        for low in [0, 1, 0x1002, u32::MAX] {
            assert_eq!(memory_bar(low, 0), None);
        }
    }
}
