# 最終メモリマップからカーネルヒープまで

対象は x86-64 の単一 BSP、QEMU TCG + OVMF。実機起動、Secure Boot、電源再投入の確認は [#46](https://github.com/smirror/citros/issues/46) で別に行う。ここではディスクへの書き込みもファームウェア設定変更も行わない。

## 再現手順

[README](../READMEjp.md) のツールと固定 OVMF を用意する。以下はリポジトリ直下で実行する。`CARGO_TARGET_DIR` は未設定、`out` はまだ存在しないディレクトリとする。最初のビルドには依存関係の取得または Cargo キャッシュが必要。QMP ソケット・一時 FAT・生のメモリダンプは破棄し、起動ペアと検証記録を残す。

```sh
set -e
mkdir -p target
out=target/memory-check
mkdir "$out"
cargo +stable fmt --all -- --check
cargo +stable test --locked --workspace
python3 tests/test_screen.py
cargo +stable clippy --locked -p citros --target x86_64-unknown-uefi --all-features -- -D warnings
cargo +stable clippy --locked -p citros-kernel --target x86_64-unknown-none --all-features -- -D warnings
./build.sh
python3 tests/boot_artifacts.py
python3 scripts/boot_bundle.py --output "$out/bundle"
CARGO_TARGET_DIR="$out/bundle" python3 -u tests/qemu_screen.py --evidence "$out/screen" > "$out/display.log" 2>&1
python3 scripts/boot_bundle.py --verify --output "$out/bundle"
python3 -u tests/qemu_memmap.py --evidence "$out/boot" > "$out/handoff.txt" 2>&1
python3 -u tests/qemu_reject.py --evidence "$out/boot" > "$out/rejection.txt" 2>&1
python3 -u tests/qemu_media.py --evidence "$out/boot" > "$out/media.txt" 2>&1
CARGO_TARGET_DIR="$out/bundle" python3 -u tests/qemu_input.py --evidence "$out/input" > "$out/input.log" 2>&1
python3 scripts/boot_bundle.py --verify --output "$out/bundle"
CARGO_TARGET_DIR="$out/bundle" python3 -u tests/qemu_windows.py --evidence "$out/windows" > "$out/windows.log" 2>&1
python3 scripts/boot_bundle.py --verify --output "$out/bundle"
CARGO_TARGET_DIR="$out/bundle" python3 -u tests/qemu_keyboard.py --evidence "$out/keyboard" > "$out/keyboard.log" 2>&1
python3 scripts/boot_bundle.py --verify --output "$out/bundle"
```

`boot_bundle.py` は依存関係を初回ビルドのキャッシュから読み、空の一時ターゲットに通常版をオフラインビルドする。出力は `bundle/esp/EFI/BOOT/BOOTX64.EFI` と `bundle/esp/kernel.elf`。隣の `bundle/manifest.json` に Git 基点、ビルド入力の識別子、ツールの版、ターゲット、Cargo フラグと両ファイルの SHA-256 がある。入力識別子は対象のソース、リンカスクリプト、マニフェスト、ロックファイル、`build.sh` のパス順に `パス + NUL + SHA-256(内容)の32バイト` を連結した SHA-256。未追跡のソースも含み、Git 差分そのものやローカル設定は配布しない。`--verify` は再ビルドせず、ファイル構成と記録済みハッシュを照合する。署名ではない。別ビルドの PE は同じソースでも時刻等で変わり得るので、比較途中で作り直さない。

`input/` の従来の18入力はそのまま実行する。別ゲストの `windows/{poll,irq}/` で[ウィンドウ操作と画面全体の復元](layers.md)も検査する。さらに `keyboard/{poll,irq}/` では[仮想USBキーボードとマウスによるNotesの編集](keyboard.md)を検査する。以下のページ数やアドレスは第8章時点の観測例で、カーネルのサイズ等により変化する。

## [#59](https://github.com/smirror/citros/issues/59) の判定

| 条件 | 実装と観測箇所 |
|---|---|
| 1. 画面から配置を判定 | `KernelMain` → `memory::start` → `Console::gop_line`。解像度、GOP の `format()` と `stride()`（px）、最終マップの件数と `descriptor_size`（bytes）を別々に表示。ヒープ検査後にだけ `Kernel ready` を追記する。 |
| 2. 描画の回帰 | `kernel/src/lib.rs` のテストは 480 px 幅・512 px ピッチの RGB/BGR と狭い画面の折り返し、スクロール、余白を検査。`qemu_capture.py` は色見本を上下中央で確認し、40×10 セルの各 12×20 ピクセルをフォントと照合して文字に戻す。 |
| 3. 同一ペアで比較 | `qemu_screen.py` は通常起動と `-serial none` の各ゲストで、最終マップから独立に組み立てた全10行と画面を照合する。実行可能セグメント内の停止を最大90秒待ち、UART なしではシリアルを一切読まない。通常版はさらにローダーの `GOP`・`exited` とカーネルの記録を照合する。#40 の通常テストも別に実施する。 |
| 4. 再照合 | `bundle/manifest.json` と `screen/{com1,none}/launch.json` のハッシュ、各 `screen.png`、`idle.regs`、`panel.json`（受け渡し情報、記述子、予約、区間、期待行と実際の行）、`screen/com1/serial.log` と `display.log` を確認する。観測例では候補が 56,292 → 56,297、予約が 10,172 → 10,167。UART の有無による内訳の差は許容し、各画面はそのゲストの値と一致する必要がある。 |

`memory_checks.read_handoff` は xHCI なしのゲスト用。`src/handoff.rs` の「BootInfo 1ページ、スタック16ページ、最終マップ」の配置を使い、停止時の RSP から最大16か所を調べる。自分自身を指す引き渡し領域、スタック位置・長さ、マップの容量・記述子間隔を検証する。固定の物理アドレス、もう一方の画面、CSV からは推定しない。配置を変えたら読取り側と合成データも同時に更新する。

`tests/test_screen.py` は実ゲストとは別の合成試験。総ページ数を維持した候補・予約の交換、区間列だけの誤り、件数・記述子間隔の誤り、不正な引き渡し情報を個別に拒否する。UART 構成ごとの正例と区間列の31文字境界も検査する。CI では `panel-tests.txt` と実ゲストの `screen/` を別々に残す。

## [#41](https://github.com/smirror/citros/issues/41) の判定

1. `src/handoff.rs` が最終マップの領域をゼロ初期化してから取得する。`kernel/src/frames.rs` は `BootInfo` の長さと実際の記述子間隔を使い、バージョン1の既知の先頭40バイトを読む。`memmap.csv` はそれより前の観察記録であり、確保判断に使わない。
2. 4 KiB の半開区間を分割・結合する。通常メモリ（type 7、runtime なし）に完全に入るページだけを候補にする。非候補記述と使用領域の予約は外側に丸め、重複は一度だけ数える。穴は予約が重なっても未記述のまま。`frames::tests` は順不同・穴・端数・重複・オーバーフロー、枯渇、誤った範囲や二重の解放を試す。形式不正や管理領域不足は空きと見なさない。
3. ヒープ初期化前の `Runs` は物理アドレス順に `C` 候補、`R` 予約、`U` 未記述を一区間一文字で表す。長さに比例しない。32区間以上は先頭31区間と `+` を表示し、総ページ数には全区間を含める。これは初期の候補集合であり、確保後の残量ではない。全区間の境界は `CITROS: run` で確認する。
4. `tests/memory_checks.py` は起動中の QMP から `BootInfo`、最終記述子と現用ページテーブルを読み、Rust 側と異なる境界走査で区分を再計算する。すべての区間と予約、実際の払い出し先を照合する。`boot/gop-{256,512}.json` はその検査結果、同名の PNG は画面記録。生のメモリダンプは一時領域から持ち出さない。

Mac 上の QEMU 11.2.0 での通常起動例（値は固定しない）。最終記述子は両方53件、正規化後27区間。4 GiB 付近の予約もあるため、RAM が増えると未記述部分が減る。候補と予約を合わせた記述済みページは 65,536 ページ増えた。

| RAM | C | R | U | CR3 切り替え前 → 後 |
|---|---:|---:|---:|---|
| 256 MiB | 56,292 | 10,172 | 982,112 | `0xfc01000` → `0x11b000` |
| 512 MiB | 121,828 | 10,172 | 916,576 | `0x1fc01000` → `0x11b000` |

## 所有権と方式の比較

- **物理フレーム**：MikanOS 第8章のビットマップ方式は、1フレームの使用状態を少量のメモリで調べられる。一方、上位の疎な物理アドレスを固定上限で囲う必要がある。ここでは初期区間表と払い出し記録を分け、連続する空きへの先頭適合を選んだ。`FRAMES` はカーネル BSS に置き、割り込み禁止中の BSP が一度だけ可変参照を取る。上限は区間2,048個、同時割り当て256件。開始位置とページ数が一致する生存中の範囲だけ解放できる。ページ番号だけでは古い所有者を識別できないため、動的な所有者が増える前に非 `Copy` の所有権ハンドルや世代番号、領域ごとのビットマップを検討する。
- **予約とページング**：低位1 MiB、ELF 全体（コード、GDT/IDT、ページ表、DMA、管理情報）、引き渡し領域全体（`BootInfo`、スタック、最終マップと余裕分）、画面、ローカル APIC、対応 xHCI の BAR を除外。ファームウェアの表の継続利用や低位一括の巨大ページよりも、必要範囲だけ 4 KiB で恒等マップする方が、穴を検出でき、高い位置の BAR も扱える。代償は表の作成と 48 ページの静的プール。通常 RAM と MMIO を区別し、後者は既定の PAT スロット3が UC という PC 前提。LA57 は拒否する。現状はカーネル専用・書込み可能で W^X は未実装。追加フレームは使用前に明示的なマッピングが必要。ユーザー空間や大容量 RAM を扱う段階で権限分割、巨大ページと動的な表の確保を再検討する。
- **ヒープ**：Xinu の `getmem` / `freemem` のような空きリストは空きブロックに管理情報を置いて隣接領域を結合できる。一方、リンクの破損と整列を扱う必要がある。今回はフレーム管理から確保した 64 ページを解放せず `Heap` に一度だけ渡す。16 バイト単位の使用ビットを別置きし、`GlobalAlloc` の `Layout` に従って整列する。メタデータは 2 KiB のビットマップとロック等。内部断片化と線形走査が代償。SMP や高頻度の小物確保を始める前にサイズクラスやスラブを比較する。初期化前、割り込み・例外ハンドラ、パニック経路はヒープ非依存。ロック保持中の再入は禁止する。

## 切り替え後の確認

- `boot/boot-*.log` の旧 CR3・ルート・現用 CR3 と `registers-*.txt` を照合。独自 GDT/IDT、RIP、RSP が予約範囲内であること、通常起動で 628 ページの恒等写像（全ヒープページを含む）を QMP で確認した。通常版は `Box` を保ったまま `Vec` を128要素まで伸ばし、値を照合して解放し、次の `Box` で同じ先頭が再利用できることを確認する。通常起動では枯渇させない。
- 枯渇試験は `heap-probe` 特性の専用 ELF に限る。`qemu_input.py` が一時ターゲットでビルドし、試験用 FAT にだけ配置する。`input/{normal,heap-probe}/launch.json` の ELF ハッシュは異なる。専用版は 256 KiB 全体を確保し、64ページそれぞれに異なる値を書き込む。満杯の状態で新規確保と伸長の両方が失敗しても値を維持し、全解放後に同じ先頭から全量を再確保できることを確認する。`input/heap-probe/serial.log` の `new=denied grow=denied preserved=64`、再取得先、`live=0` と `recovered.regs` の停止を照合。`try_reserve_exact` による失敗処理であり、失敗不能な API の OOM からの復帰ではない。
- `input/page-fault/` は専用の `page-probe` で上位の未マップアドレス `0xffff800000000000` を読み出す。#PF の CR2、vector 14、error 0、保存 RIP の命令 `48 8b 00`、停止後の IF=0、HLT=1 と単一起動を確認する。通常版には試験命令を組み込まない。`input/fault/` は別に #BP 復帰と #UD 停止を検査する。
- [USB 試験](usb-mouse.md)は比較ビルドの両方にポーリングと MSI の処理を残す。片側だけ最適化で処理を落とすと ELF の予約ページ数まで変わり、正しい画面同士が一致しなくなるため。`input/{poll,irq}` の各18入力・受信と6画面をバイト単位で比較する。ボタン描画、背後の文字と背景の復元、ベクタ64、各イベントの連番、割り込み待ちの `sti; hlt; cli` と IF=1 を検査する。物理 USB のパススルーは使わない。
