//! Narrow USB HID boot mouse support; no report descriptor interpreter.
#[derive(Debug, PartialEq, Eq)]
pub struct Mouse {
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

pub fn parse(bytes: &[u8]) -> Option<Mouse> {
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
                interface = (d[3] == 0 && d[5..8] == [3, 1, 2]).then_some(d[2]);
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
                if !(3..=64).contains(&packet) || d[6] == 0 {
                    return None;
                }
                return Some(Mouse {
                    configuration: bytes[5],
                    interface: interface?,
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
            Some(Mouse {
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
