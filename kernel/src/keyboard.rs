//! USB HID boot keyboard reports with a US ASCII layout.

#[derive(Default)]
pub struct Keyboard {
    held: [u8; 6],
}

impl Keyboard {
    /// Emit new presses in report order, without repeating held keys.
    pub fn update(&mut self, report: [u8; 8], mut emit: impl FnMut(u8)) {
        const SHIFT: u8 = 0x02 | 0x20;
        let keys = &report[2..];
        // Rollover, POST failure and undefined error invalidate the whole array.
        if keys.iter().any(|key| (1..=3).contains(key)) {
            return;
        }
        if report[0] & !SHIFT == 0 {
            for (i, &key) in keys.iter().enumerate() {
                if self.held.contains(&key) || keys[..i].contains(&key) {
                    continue;
                }
                if let Some(byte) = ascii(key, report[0] & SHIFT != 0) {
                    emit(byte);
                }
            }
        }
        // Releasing a shortcut modifier alone must not type the held key.
        self.held.copy_from_slice(keys);
    }
}

fn ascii(key: u8, shift: bool) -> Option<u8> {
    let pair = match key {
        0x04..=0x1d => return Some((if shift { b'A' } else { b'a' }) + (key - 0x04)),
        0x1e..=0x27 => {
            let row = if shift { b"!@#$%^&*()" } else { b"1234567890" };
            return Some(row[usize::from(key - 0x1e)]);
        }
        0x28 => return Some(b'\n'),
        0x2a => return Some(8),
        0x2c => return Some(b' '),
        0x2d => b"-_",
        0x2e => b"=+",
        0x2f => b"[{",
        0x30 => b"]}",
        0x31 => b"\\|",
        0x33 => b";:",
        0x34 => b"'\"",
        0x35 => b"`~",
        0x36 => b",<",
        0x37 => b".>",
        0x38 => b"/?",
        _ => return None,
    };
    Some(pair[usize::from(shift)])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(keyboard: &mut Keyboard, report: [u8; 8], expected: &[u8]) {
        let mut bytes = [0; 6];
        let mut len = 0;
        keyboard.update(report, |byte| {
            bytes[len] = byte;
            len += 1;
        });
        assert_eq!(&bytes[..len], expected, "report {report:?}");
    }

    #[test]
    fn us_layout_covers_every_printable_byte() {
        let mut seen = [false; 95];
        for (modifier, digits, punctuation) in [
            (0, b"1234567890", b"-=[]\\;'`,./"),
            (2, b"!@#$%^&*()", b"_+{}|:\"~<>?"),
        ] {
            let letters = if modifier == 0 {
                b'a'..=b'z'
            } else {
                b'A'..=b'Z'
            };
            let keys = (4..=0x27).chain(0x2c..=0x31).chain(0x33..=0x38);
            let bytes = letters.chain(*digits).chain([b' ']).chain(*punctuation);
            for (key, byte) in keys.zip(bytes) {
                check(
                    &mut Keyboard::default(),
                    [modifier, 0, key, 0, 0, 0, 0, 0],
                    &[byte],
                );
                seen[usize::from(byte - b' ')] = true;
            }
        }
        assert!(seen.into_iter().all(|present| present));
    }

    #[test]
    fn held_reordered_duplicate_and_repressed_keys() {
        let mut k = Keyboard::default();
        check(&mut k, [0, 0, 5, 4, 5, 0, 0, 6], b"bac");
        check(&mut k, [0, 0, 5, 4, 5, 0, 0, 6], b"");
        check(&mut k, [0x20, 0, 6, 5, 7, 7, 0, 0], b"D");
        check(&mut k, [0x22, 0, 4, 7, 0, 0, 0, 0], b"A");
        check(&mut k, [0; 8], b"");
        check(&mut k, [0, 0, 4, 5, 6, 7, 8, 9], b"abcdef");
    }

    #[test]
    fn shortcuts_stay_silent_when_modifier_is_released() {
        for modifier in [1, 4, 8, 0x10, 0x40, 0x80] {
            let mut k = Keyboard::default();
            check(&mut k, [modifier | 2, 0, 4, 0x28, 0, 0, 0, 0], b"");
            check(&mut k, [0, 0, 4, 0x28, 5, 0, 0, 0], b"b");
        }
    }

    #[test]
    fn editing_keys_and_unsupported_usages() {
        let mut k = Keyboard::default();
        check(&mut k, [0, 4, 0x29, 0x2b, 0x32, 0x39, 0xff, 0x28], b"\n");
        check(&mut k, [2, 0, 0x2a, 0x3a, 0x50, 0, 0, 0], &[8]);
    }

    #[test]
    fn invalid_reports_preserve_last_valid_keys() {
        for error in 1..=3 {
            let mut k = Keyboard::default();
            check(&mut k, [0, 0, 4, 0, 0, 0, 0, 0], b"a");
            check(&mut k, [0, 0, 5, 0, 0, 0, 0, error], b"");
            check(
                &mut k,
                [0, 0, error, error, error, error, error, error],
                b"",
            );
            check(&mut k, [0, 0, 4, 5, 0, 0, 0, 0], b"b");
        }
    }
}
