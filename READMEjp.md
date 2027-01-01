# CitrOS

[English](README.md) · [ロードマップ](https://github.com/smirror/citros/issues/32)

CitrOS は [MikanOS](https://github.com/uchan-nos/mikanos) を参考に Rust で開発している教育用 OS です。最終目標は実機で Monkey 製のアプリを動かすことです。現在は QEMU で x86_64 向け UEFI ローダーが `kernel.elf` をメモリに配置し、Boot Services 終了後に独立した Rust カーネルを起動します。

## QEMU で起動する

Git、Bash、ホスト用の C 開発環境、[rustup](https://rustup.rs/)、Python 3（検査用、標準ライブラリのみ）、`qemu-system-x86_64`、mtools を用意します。QEMU と mtools は Homebrew なら `brew install qemu mtools`、Ubuntu なら `sudo apt install qemu-system-x86 mtools` で導入できます。Apple Silicon でも動くように、CPU は QEMU のソフトウェアエミュレーション（TCG）で動かします。

```sh
git clone https://github.com/smirror/citros.git
cd citros
git submodule update --init -- mikanos-build
rustup toolchain install stable --profile minimal --component rustfmt,clippy
rustup target add --toolchain stable x86_64-unknown-uefi x86_64-unknown-none
./qemu_run.sh
```

スクリプトがローダーとカーネルをビルドし、ウィンドウなしで QEMU を起動します。ターミナルのシリアル出力（COM1）で **`CITROS: bootinfo` に続く `no supported xhci; idle` まで** 確認したら、**Ctrl+C** で QEMU を終了します。以下は 256 MiB での抜粋です。件数やアドレスはビルドや起動環境によって変わります。

```text
CITROS: loader
CITROS: memmap entries=50 descriptor_size=48
CITROS: ELF [0x100000,0x14b000) entry=0x100000
CITROS: GOP 800x600 stride=800 Bgr
CITROS: exited 800x600 entries=53 stride=48 stack=[0xe83f000,0xe84f000)
CITROS: kernel
CITROS: bootinfo 800x600 entries=53 stride=48 map=0xe84f000
```

[ローダー](src/main.rs)は保存先が新規で書き込める場合だけ CSV を保存し、ELF を配置して GOP の画面に赤・緑・青を描きます。`exited` は `ExitBootServices` 成功後の記録です。上の抜粋の最後の2行は[カーネル](kernel/src/main.rs)自身が出力し、その後 IDT 初期化と PCI 列挙を行います。既定では xHCI がないため `hlt` で停止します。QEMU 終了後、スクリプトが CSV の行数を最初の `memmap` と照合し、`target/memmap.csv` を更新します。`CARGO_TARGET_DIR` を指定した場合はその直下に出力します。

既存の `memmap.csv`、読み取り専用、容量不足などでは `CITROS: CSV skipped:` が出ます。カーネルは起動し、ホストの前回の出力は更新しません。`CITROS: bootinfo` は引き渡し成功の目印で、その後のドライバの起動や描画は別に確認します。

### メモリ管理と COM1 なしの起動

カーネルは最終マップを分類し、使用領域を予約します。独自のページテーブルに切り替え、256 KiB の Rust ヒープを検査してから `Kernel ready` を描きます。画面の `GOP` の行幅はピクセル数、`Descriptor` はマップ記述子のバイト数です。

リポジトリ直下で `./build.sh` を実行して依存関係を取得します。オフラインビルド用に リポジトリと同じファイルシステムの `target/` 内に、シンボリックリンクを経由せず**まだ存在しない**ディレクトリを指定し、画面の記録はその外に置きます。

```sh
./build.sh
python3 scripts/boot_bundle.py --output target/boot-pair
CARGO_TARGET_DIR=target/boot-pair python3 tests/qemu_screen.py --evidence target/panels
python3 scripts/boot_bundle.py --verify --output target/boot-pair
```

同一の EFI・ELF を QEMU の COM1 ありと `-serial none` で起動します。各ゲストの `BootInfo` と最終マップを QMP で読み、独立に求めた期待値と画面の全10行を照合します。UART の有無で予約が変わり得るため、2画面の完全一致は求めません。実機の検証は含みません。[設計、検証方法と制約](docs/memory-and-boot.md)を参照してください。

### 描画基盤とレイヤー

診断コンソールの下に Notes と Palette が重なって表示されます。`QEMU_USB=mouse QEMU_WINDOW=1 ./qemu_run.sh` で起動し、奥の窓の見えている部分を左クリックすると前面に出ます。タイトルバーを左ボタンでつかんで移動し、離すと止まります。画面全体をコピーせず、変更された矩形だけを描き直します。[描画方式と検証手順](docs/layers.md)を参照してください。

### Notes への文字入力

ウィンドウ対応の QEMU で `QEMU_USB=keyboard QEMU_WINDOW=1 ./qemu_run.sh` を実行し、Notes をクリックすると、US 配列で16文字×3行の入力と Enter・Backspace による編集ができます。USB 報告をシリアルに出すため、試験用の文字だけを入力してください。画面なしでも `./build.sh` の後に `python3 tests/qemu_keyboard.py` で[キーボードとマウスの試験](docs/keyboard.md)を実行できます。

### 仮想 USB マウスと例外の検査

`QEMU_USB=xhci ./qemu_run.sh` はコントローラのみ、`QEMU_USB=mouse ./qemu_run.sh` は USB マウスも接続します。ウィンドウ対応の QEMU なら `QEMU_WINDOW=1` を追加できます。自動試験はウィンドウ不要です。

```bash
./build.sh
python3 tests/qemu_input.py --evidence target/input-check
```

通常の ESP とは別に `heap-probe`（枯渇と再確保）、`fault-probe`（#BP・#UD）、`page-probe`（#PF）、`poll`（ポーリング）をビルドします。`poll/` と通常版の `irq/` で18入力・18報告・6画面をバイト単位で比較し、CPU の待機状態は方式ごとに検査します。[例外・PCI・DMA・xHCI・割り込みの設計と判定方法](docs/usb-mouse.md)。

### 画面・メモリマップ・失敗時の挙動を確認する

`QEMU_MEMORY=512M ./qemu_run.sh` で既定の 256 MiB からメモリを増やせます。以下はリポジトリ直下で実行します。Python 3 の標準ライブラリだけを使用します。

```sh
# 2つのメモリ量で通常起動。画面・ログ・レジスタ・CSV を保存
python3 tests/qemu_memmap.py --evidence target/boot-check
# 一時ディスクでカーネルの欠落・切り詰め・サイズ矛盾・ページ内位置の不一致を検査
./build.sh
python3 tests/qemu_reject.py --evidence target/boot-check

# 同じ FAT での再起動、読み取り専用、容量不足
python3 tests/qemu_media.py --evidence target/boot-check
```

`target/boot-check/gop-256.png` にローダーの色見本とカーネルが描いた `Hello, CitrOS!`、解像度、最終マップの件数・間隔、`Kernel ready` が残ります。[設計・CI での判定方法](docs/console-and-boot.md)も参照してください。`boot-256.log` の `exited` と `bootinfo` が同じ解像度・最終記述子数・記述子間隔を示すこと、RIP がカーネル内で停止し RSP が専用スタック内にあることもテストします。

CSV の列は UEFI のメモリ種別番号、物理開始アドレス、4 KiB 単位のページ数、属性ビットです。種別 7 が通常メモリ（`EfiConventionalMemory`）です。これは観察用の記録です。メモリ確保やファイル操作でマップが変わるため、`ExitBootServices` の直前には取得し直します。[MikanOS との違いと採用理由](docs/memory-map.md)も参照してください。

### 起動に使うもの

- [build.sh](build.sh) は2つの `no_std` 実行ファイルと共有の [citros-boot](boot-info/src/lib.rs) をビルドします。`uefi` クレートを使うのは[ローダー](src/main.rs)だけです。[カーネル](kernel/src/main.rs)の入口は System V AMD64 ABI の `KernelMain` です。
- [qemu_run.sh](qemu_run.sh) は mtools で一時的な FAT イメージ（ESP）を作り、`/EFI/BOOT/BOOTX64.EFI` に PE32+ ローダーを、`/kernel.elf` に静的リンクした ELF64 カーネルを配置します。起動に管理者権限、マウント、ループデバイスは不要です。
- UEFI ファームウェア（OVMF）は、リポジトリで版を固定した `mikanos-build` サブモジュールから読み込みます。不足している場合は `git submodule update --init mikanos-build` を実行してください。手元の `OVMF_CODE.fd` と `OVMF_VARS.fd` のペアを使う場合は `OVMF_DIR=/path/to/firmware ./qemu_run.sh` と指定します。コードは読み取り専用で、変数への書き込みは終了時に破棄します。CSV の取り出し後に一時イメージを削除します。

## QEMU を使わずにビルド・検査する

```sh
cargo +stable fmt --all -- --check
cargo +stable test --locked --workspace
python3 tests/test_screen.py
cargo +stable clippy --locked -p citros --target x86_64-unknown-uefi --all-features -- -D warnings
cargo +stable clippy --locked -p citros-kernel --target x86_64-unknown-none --all-features -- -D warnings
./build.sh
python3 tests/boot_artifacts.py
```

出力先は `target/esp/`（`CARGO_TARGET_DIR` 指定時はその直下の `esp/`）です。`boot_artifacts.py` は EFI アプリの形式と、カーネルの入口 `0x100000` が実行可能な `PT_LOAD` の命令を指すことを確認します。アドレスの決め方は[リンカスクリプト](kernel/kernel.ld)と[設計メモ](docs/kernel-elf.md)を参照してください。ビルドだけでは UEFI からの起動は確認できません。

## 貢献

実装や設計の議論を歓迎します。メモリ管理、画面描画、ドライバ、タスク、ファイルシステムなどの開発予定は[ロードマップ](https://github.com/smirror/citros/issues/32)を参照してください。

## ライセンス

[LICENSE](LICENSE) を参照してください。
