# UEFI ローダーからカーネルへ（#35〜#38）

## 2つの実行形式

`./build.sh` は同じ Cargo ワークスペースでターゲットと依存関係の異なる2つの実行ファイルを作る。[PR #18](https://github.com/smirror/citros/pull/18) の `KernelMain` と停止ループはカーネルへ移し、同一バイナリの `efi_main` から直接呼ぶ構成は採らない。

| パッケージ | ターゲット / 形式 | ESP 上のパス | 入口 |
| --- | --- | --- | --- |
| `citros` | `x86_64-unknown-uefi` / PE32+ | `/EFI/BOOT/BOOTX64.EFI` | `efi_main`（UEFI ABI） |
| `citros-kernel` | `x86_64-unknown-none` / ELF64 `ET_EXEC` | `/kernel.elf` | `KernelMain`（System V AMD64 ABI） |

[`citros-boot`](../boot-info/src/lib.rs) は両方が使う `no_std` ライブラリ。UEFI の型・アロケータ・プロトコルをカーネル側へ持ち込まない。共有構造体は `#[repr(C)]`、画素形式は `#[repr(u32)]`、アドレスと長さは x86_64 のポインタ幅。ローダーとカーネルは同一リビジョンのペアを使用する。異なる版の相互運用は保証しない。

## ELF の配置と固定アドレスを選ぶ理由

[『ゼロからのOS自作入門』第3章の初期実装](https://github.com/uchan-nos/mikanos/blob/osbook_day03b/MikanLoaderPkg/Main.c) はファイル全体を 1 MiB に読み、ELF ヘッダのエントリを使う。CitrOS でも再配置処理が不要な固定アドレス方式を選ぶが、[リンカスクリプト](../kernel/kernel.ld) で 1 MiB に置くのは **ファイル先頭ではなく `.text` の先頭**。

`readelf -hlW target/esp/kernel.elf`（macOS では `llvm-readelf` も可）の例：

```text
Entry point 0x100000
Type       Offset    VirtAddr  PhysAddr  FileSiz  MemSiz  Flg
LOAD       0x001000  0x100000  0x100000  0x000a09 0x000a09 R E
LOAD       0x002000  0x101000  0x101000  0x00014a 0x00014a R
LOAD       0x003000  0x102000  0x102000  0x000030 0x000030 RW
GNU_RELRO  0x003000  0x102000  0x102000  0x000030 0x000030 R
```

ファイル全体を `0x100000` にコピーすると CPU が命令ではなく ELF ヘッダを読む。[解析処理](../src/image.rs)は `elf` クレートでヘッダを読み、全 `PT_LOAD` のファイル範囲、サイズ、オーバーフロー、アラインメント、昇順・非重複、物理＝仮想アドレス、実行可能な命令上の入口を検査する。`p_align` が 0 や 1 でも、4 KiB ページ内の `p_offset` と `p_vaddr` の位置は一致させる。セグメント固有の整列指定と、ページ単位の配置条件は別に検査する。対象は自前の静的 ELF。動的リンクや任意のアプリには対応しない。形式の検査は署名検証ではない。

[配置処理](../src/loader.rs)は検査後に `AllocateAddress` で全体を一括確保する。上の例では `[0x100000, 0x103000)` の3ページ。全体をゼロにしてからファイル部分だけコピーし、BSS と隙間をゼロに保つ。`GNU_RELRO` は別のロード対象ではなく既存領域の保護指定。ページ単位の読み取り専用化は独自ページテーブル導入時の課題。指定ページを確保できない場合は上書きせず停止する。実機で競合する場合は配置先変更か再配置対応を再検討する。

## 描画と所有権

ローダーが [GOP](../src/graphics.rs) の現在のモードを取得して赤・緑・青の帯を描く。GOP の操作自体は終了前だけに限定し、[描画型](../boot-info/src/framebuffer.rs)にはベース、バイト長、幅、高さ、行幅、画素形式を残す。画素位置は `(y * stride + x) * 4`。画面幅と行幅が異なる機種でも行境界を維持する。RGB/BGR のみサポートし、Bitmask と BltOnly は直接書き込む前に拒否する。カーネルは引き継いだ画面にまだ文字を描かない。

## 最終マップと ABI

1. 観察用の `memmap.csv` の新規保存を試みる（[省略条件](console-and-boot.md)）。その後 ELF を配置し、GOP を扱う。ファイル、プロトコル、確保済みの一時バッファを解放する。CSV 時点のマップキーは使用しない。
2. [引き渡し処理](../src/handoff.rs)が `LOADER_DATA` の連続ページを確保する。先頭1ページが `BootInfo`、次の16ページ（64 KiB）が下向きのスタック、残りが最終メモリマップ（事前計測をページに丸めて1ページ追加）。マップの先頭はスタック上端と同じで、領域は重ならない。
3. UEFI バインディングの `GetMemoryMap` → `ExitBootServices` を、間に出力・確保・解放を挟まず呼ぶ。[キー失効](../src/exit.rs)時は `INVALID_PARAMETER` に限り、同じバッファの全容量でマップとキーを取り直して1回再試行する。再失敗や容量不足では COM1 にエラーを出して停止し、不完全な終了状態からファームウェアに戻らない。
4. 成功後は割り込みを無効化し、UEFI の出力、アロケータ、解放処理を使わない。COM1 の出力は割り当てなし。`BootInfo` の各領域は `[base, base + byte_len)`。`memory_map` は先頭、実バイト長、記述子間隔、版を保持し、件数は `byte_len / descriptor_size`。CSV と最終マップの件数は同じとは限らない。
5. RSP を専用スタックの16バイト境界に合わせ、RDI に `BootInfo` のアドレスを置き、ELF の入口を `call` する。戻りアドレスを積むので入口では `RSP % 16 == 8`。`KernelMain(&'static mut BootInfo) -> !` は COM1 に解像度と最終件数を表示し、例外と PCI を初期化する。仮想 USB マウスがあれば[割り込み待機](usb-mouse.md)、なければ割り込み禁止のまま `hlt` で停止する。戻った場合は `ud2` で異常とし、UEFI には復帰しない。

`BootInfo`、マップ、スタック、カーネル本体はカーネルの所有に移り、現在は起動中ずっと保持する。物理ページ管理導入時も `kernel`、`handoff` 全体、フレームバッファ、ファームウェアの予約領域を再配布しない。アドレスは当面恒等マッピング。独自のページテーブルに切り替える際はこれらと稼働中のページテーブルを保護する。

## 検証の読み方

[起動テスト](../tests/qemu_memmap.py)は通常の `./qemu_run.sh` に QMP ソケットを追加する。`-no-reboot` で再起動を終了として検出し、カーネル出力1秒後にもゲストが稼働し、RIP が実行セグメント内で `HLT=1`、RSP が専用スタック内にあることを確認する。QMP の `screendump` は実際の仮想画面。ホストの模擬バッファ試験とは別に、3行で各帯の画素を照合する。

[異常系テスト](../tests/qemu_reject.py)は一時 FAT ボリュームを使う。欠落、切り詰め、`p_filesz > p_memsz`、ページ内位置の不一致で別の診断が出て、配置・カーネル到達のログが出ないことを確認する。[検証手順と実測結果](boot-verification.md)に証跡をまとめた。
