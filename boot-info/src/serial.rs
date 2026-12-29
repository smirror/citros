use core::fmt::{self, Write};

struct Com1;

impl Write for Com1 {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        write(text.as_bytes());
        Ok(())
    }
}

/// No heap allocation or firmware calls, including after ExitBootServices.
pub fn print(args: fmt::Arguments<'_>) {
    let _ = Com1.write_fmt(args);
}

// QEMU + OVMF の COM1 を使う。UART のない実機でも起動を止めない。
pub fn write(bytes: &[u8]) {
    use core::arch::asm;

    const COM1: u16 = 0x3f8;
    const TX_EMPTY: u8 = 1 << 5;
    for &byte in bytes {
        let mut retries = 10_000;
        loop {
            let status: u8;
            // SAFETY: ローダーとカーネルはともに CPL 0 で COM1 のライン状態を読む。
            unsafe {
                asm!(
                    "in al, dx", in("dx") COM1 + 5, out("al") status,
                    options(nomem, nostack, preserves_flags)
                );
            }
            if status == 0xff || retries == 0 {
                return; // 未接続またはタイムアウト
            }
            if status & TX_EMPTY != 0 {
                break;
            }
            retries -= 1;
        }
        // SAFETY: OVMF が初期化した COM1 の送信レジスタが空のときだけ書く。
        unsafe {
            asm!(
                "out dx, al", in("dx") COM1, in("al") byte,
                options(nomem, nostack, preserves_flags)
            );
        }
    }
}
