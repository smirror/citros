//! Narrow USB HID boot support; no report descriptor interpreter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Mouse,
    Keyboard,
}

impl Kind {
    fn minimum_packet(self) -> u16 {
        match self {
            Self::Mouse => 3,
            Self::Keyboard => 8,
        }
    }

    pub fn valid_report(self, packet: u32, residual: u32) -> bool {
        let Some(used) = packet.checked_sub(residual) else {
            return false;
        };
        match self {
            Self::Mouse => used >= 3,
            Self::Keyboard => used == 8,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Device {
    pub kind: Kind,
    pub configuration: u8,
    pub interface: u8,
    pub endpoint: u8,
    pub packet: u16,
    pub interval: u8,
}

pub fn configuration_length(bytes: &[u8]) -> Option<usize> {
    if bytes.len() < 9 || bytes[0..2] != [9, 2] || bytes[5] == 0 {
        return None;
    }
    let total = u16::from_le_bytes([bytes[2], bytes[3]]) as usize;
    (total >= 9).then_some(total)
}

pub fn parse(bytes: &[u8]) -> Option<Device> {
    let mut descriptors = bytes.get(9..configuration_length(bytes)?)?;
    let mut interface = None;
    while !descriptors.is_empty() {
        let len = descriptors[0] as usize;
        let d = descriptors.get(..len)?;
        match *d.get(1)? {
            4 => {
                if len < 9 {
                    return None;
                }
                interface = match (d[3], &d[5..8]) {
                    (0, [3, 1, 1]) => Some((d[2], Kind::Keyboard)),
                    (0, [3, 1, 2]) => Some((d[2], Kind::Mouse)),
                    _ => None,
                };
            }
            5 if interface.is_some() => {
                if len < 7 {
                    return None;
                }
                if d[2] & 0xf0 != 0x80 || d[2] & 15 == 0 || d[3] & 3 != 3 {
                    descriptors = &descriptors[len..];
                    continue;
                }
                let packet = u16::from_le_bytes([d[4], d[5]]);
                let (interface, kind) = interface?;
                if !(kind.minimum_packet()..=64).contains(&packet) || d[6] == 0 {
                    return None;
                }
                return Some(Device {
                    kind,
                    configuration: bytes[5],
                    interface,
                    endpoint: d[2] & 15,
                    packet,
                    interval: d[6],
                });
            }
            _ => (),
        }
        descriptors = &descriptors[len..];
    }
    None
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Report {
    pub buttons: u8,
    pub dx: i8,
    pub dy: i8,
}

impl Report {
    pub fn decode(packet: &[u8]) -> Option<Self> {
        let &[buttons, x, y, ..] = packet else {
            return None;
        };
        Some(Self {
            buttons: buttons & 7,
            dx: x as i8,
            dy: y as i8,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_descriptor_walk() {
        let mut cfg = [
            9, 2, 25, 0, 1, 1, 0, 128, 10, 9, 4, 2, 0, 1, 3, 1, 2, 0, 7, 5, 0x81, 3, 4, 0, 8,
        ];
        assert_eq!(
            parse(&cfg),
            Some(Device {
                kind: Kind::Mouse,
                configuration: 1,
                interface: 2,
                endpoint: 1,
                packet: 4,
                interval: 8
            })
        );
        for n in 0..cfg.len() {
            assert!(parse(&cfg[..n]).is_none());
        }
        for (index, bad) in [
            (9, 0),
            (9, 1),
            (9, 8),
            (16, 1),
            (18, 4),
            (18, 255),
            (20, 1),
            (21, 2),
            (22, 2),
            (24, 0),
        ] {
            let old = cfg[index];
            cfg[index] = bad;
            assert!(parse(&cfg).is_none());
            cfg[index] = old;
        }
    }
    #[test]
    fn boot_keyboard_interrupt_in() {
        let mut cfg = [
            9, 2, 32, 0, 1, 2, 0, 128, 10, 9, 4, 3, 0, 2, 3, 1, 1, 0, 7, 5, 1, 3, 1, 0, 8, 7, 5,
            0x82, 3, 8, 0, 10,
        ];
        assert_eq!(
            parse(&cfg),
            Some(Device {
                kind: Kind::Keyboard,
                configuration: 2,
                interface: 3,
                endpoint: 2,
                packet: 8,
                interval: 10,
            })
        );
        for (index, bad) in [(12, 1), (15, 0), (16, 3), (27, 0x80), (29, 7), (29, 65)] {
            let old = cfg[index];
            cfg[index] = bad;
            assert!(parse(&cfg).is_none());
            cfg[index] = old;
        }
    }

    #[test]
    fn boot_report_lengths() {
        assert!(Kind::Mouse.valid_report(4, 1));
        assert!(!Kind::Mouse.valid_report(4, 2));
        assert!(Kind::Keyboard.valid_report(8, 0));
        assert!(Kind::Keyboard.valid_report(64, 56));
        assert!(!Kind::Keyboard.valid_report(8, 1));
        assert!(!Kind::Keyboard.valid_report(16, 0));
        assert!(!Kind::Keyboard.valid_report(8, 9));
    }

    #[test]
    fn signed_relative_movement() {
        assert_eq!(Report::decode(&[0, 1]), None);
        assert_eq!(
            Report::decode(&[0xf9, 0x80, 0xff, 7]),
            Some(Report {
                buttons: 1,
                dx: -128,
                dy: -1
            })
        );
    }
}
