# #50〜#56 完了条件と確認記録

[設計と再現手順](usb-mouse.md) の補足。引用はリンク先の各「完了条件」の本文（チェックボックスを除く）。GitHub のチェック状態は変更していない。Rust の相対パスは `kernel/src/`、試験出力は `target/evidence-50-56/` 基準。`input/` は `python3 tests/qemu_input.py --evidence target/evidence-50-56/input` で再生成できる。`checks.log` はローカルの一括実行ログで、GitHub Actions の結果ではない。

## 作業の基点と再照合

以下は作業開始時の `git status -sb`、`git rev-parse HEAD`、両 PR の `gh pr view` の出力を、実装後に転記したもの。開始時に別ファイルを保存していたわけではない。

| 対象 | 開始時の観測 | 実装後に再取得した結果 |
| --- | --- | --- |
| [#57](https://github.com/smirror/citros/pull/57) | OPEN、ベース `main`、head `d83236c0ffd19d0e8433b97777e356bf231333d1` | 状態・ベース・head 一致。#58 のベース SHA と同じ |
| [#58](https://github.com/smirror/citros/pull/58) | OPEN、ベース `issue-33-qemu-uefi`、head `f7448c6453b782644c9dfbfe3591910ad1a93f4b` | 状態・ベース・head 一致。ローカル HEAD および追跡先と同じ |
| 作業ツリー | `## issue-39-console-ci...origin/issue-39-console-ci` のみ。変更なし、HEAD は #58 の head と一致 | 同じブランチ・HEAD に今回の未コミット差分。ステージ済みの変更なし |

PR の再取得時刻、各 SHA と開始時の観測の区別は `target/evidence-50-56/baseline-review.json` に、元の Issue 本文と URL は `issues-50-56.json` に記録した。対象はこの検証版であり、将来の PR 更新やマージ結果は含まない。

## [#50](https://github.com/smirror/citros/issues/50) 例外

> x86_64 の GDT・IDT とハンドラの寿命、割り込み用スタックの方針を記録する。少なくともブレークポイント、無効命令、一般保護例外、ページフォルトを識別する。

`interrupts.rs` の `init`、`stub!`、`dispatch` でベクタ3・6・13・14を分離。常駐テーブルと64 KiB の BSP スタックについては設計メモを参照。`input/fault/fatal.regs` の GDTR・IDTR の基底が ELF 内、リミットがそれぞれ23・4095と確認した。

> 例外番号、命令位置、該当時のエラーコードとフォルトアドレスを、ヒープや UEFI に頼らず記録する。

`interrupts.rs` の `common` がエラーコードの有無を正規化し `dispatch` が COM1 へ直接記録。`input/fault/serial.log` に BP・UD の番号と RIP。エラーコードを伴う GP、PF の経路と PF の CR2 読み出しは実装確認であり、今回の例外注入対象ではない。

> QEMU の試験ビルドでブレークポイントからの復帰と、意図した致命的例外での診断・停止を別々に観測する。通常ビルドでは例外を発生させない。

`tests/qemu_input.py` の `variant` と `exceptions`。`input/fault/serial.log` の BP → `breakpoint resumed` → UD → `fatal stop` と `fault-opcodes.txt` の実命令を照合。`input/normal/serial.log` に例外なし。両 `launch.json` の ELF は別物。

> 通常起動と例外停止を別の結果として判定し、リセットを例外処理の成功と誤認しない。

`scripts/finish_boot.sh` は例外を拒否。`tests/qemu_input.py` は `-no-reboot`、QMP の running、ローダー出力1回、`normal/normal.regs` と `fault/fatal.regs` の停止および異なる終端メッセージを確認する。単なる QEMU 終了では合格しない。

## [#51](https://github.com/smirror/citros/issues/51) PCI

> 通常の起動経路に xHCI と USB マウスを有効にできる再現可能な QEMU 構成を追加する。従来の起動試験も残す。

`qemu_run.sh` の `QEMU_USB=mouse` で実際に入力した `launcher/serial.log`、`launcher/inputs.json` と、従来の `boot/boot-256.log`、`boot/boot-512.log` を確認した。

> PCI のバス・デバイス・機能番号、ベンダー/デバイス ID、クラスコードを列挙する。複数機能やブリッジで重複・無限探索しないことをホストテストする。

`pci.rs` の `enumerate` と `platform.rs` の `controller`。`input/empty/serial.log` に各機能を列挙。`checks.log` の `sparse_multifunction_and_bridge_cycle` で飛び番の機能と循環バスを検査。

> クラス `0c:03:30` から xHCI を選び、32/64 bit のメモリ BAR を区別して MMIO ベースを記録する。QEMU の `info pci` 相当と照合する。

`pci.rs` の `memory_bar`、`checks.log` の `decode_memory_not_io`、`tests/qemu_input.py` の `check_pci`。`input/empty/{pci.json,serial.log}` で `0:3.0`、`1b36:000d`、USB クラスと `0x800000000` が一致。プログラミングインターフェース `30` はゲストで確認。

> コントローラがない構成では、理由を記録してほかの起動処理を続ける。

`main.rs` の未検出経路。`input/normal/serial.log` に `no supported xhci; idle`、`boot/gop-256.png` にコンソール、`boot/registers-256.txt` に通常停止を確認。

## [#52](https://github.com/smirror/citros/issues/52) DMA

> 固定の専用領域、またはローダーでの事前確保を比較し、初期方式を決める。物理アドレスと CPU 側ポインタの関係、デバイスが使えるアドレス幅、解放条件を明記する。

`xhci.rs` の `Storage` と `reserve`。設計メモ「PCI・DMA・リングの寿命」に恒等写像、4 GiB 未満、デバイスが停止するまで再配布できない理由と固定領域の代償を記録。

> 指定アラインメントと越えてはいけない境界を守り、領域不足やサイズのあふれを検出する。ゼロ初期化と複数割り当ての非重複をホストテストする。

`dma.rs` の `Arena::allocate` と `align_up`。`checks.log` の `zero_aligned_non_overlapping_and_bounded` が境界を越える場合の繰り上げ、枯渇、あふれ、初期値と先行データの保持を検証。

> QEMU のログと予約範囲を照合し、スタック、最終マップ、画面、ほかの使用中データを破壊しないことを確認する。後の物理フレーム管理で二重に払い出さないよう予約方法を記す。

`input/irq/serial.log` で専用 BSS `[0x10b000,0x10f000)` は ELF 内で `handoff`（スタックとマップを含む）と `fb` の外。`check_pci` の範囲比較、`irq/*.regs`、画面照合で裏付け。将来も `BootInfo.kernel` 全体を予約する。

## [#53](https://github.com/smirror/citros/issues/53) xHCI

> PCI の MMIO ベースから能力情報を読み、制御権、停止・リセット・起動の順序を整理する。状態待ちにはタイムアウトを設け、失敗した段階を記録する。

`xhci.rs` の `Controller::start`、`Registers::wait`、`completion` は上限付きで段階名を返し `main.rs` が記録。`input/empty/serial.log` で起動完了。各タイムアウトの故障注入はしていない。

> DMA 領域にコマンドリング、イベントリングと必要な管理構造を構築する。デバイスに所有権を渡す順序とメモリの可視性を明記する。

`xhci.rs` の CRCR、DCBAA、ERST 設定と `ring.rs` の `publish`、`pop_event`。設計メモにコヒーレント DMA とフェンスの前提を記録。`input/irq/serial.log` に DCBAA とイベント回収結果。

> QEMU で No Op コマンドを発行し、対応する成功イベントをリングから回収する。リング末尾をまたぐ処理とサイクルビットをテストする。

`Controller::command`、`completion` がイベント種別・TRB アドレス・完了コードを照合。`input/empty/serial.log` の `noop=65 code=1` と `checks.log` の `link_and_event_cycles`。

> USB マウスの有無にかかわらずコントローラ単体の成功を判定できる。失敗時に起動が無期限に止まらない。

`xhci.rs` でマウス列挙前にコマンド試験を終える。`input/empty/serial.log` と `input/irq/serial.log` に同じ65件の成功。未接続は `no mouse; idle`、初期化失敗は有限回でエラーを返し、無期限の成功待ちをしない。

## [#54](https://github.com/smirror/citros/issues/54) HID

> 接続を検出してポートをリセットし、スロット、アドレス、標準制御転送を順に設定する。各失敗を区別できるようにする。

`xhci/mouse.rs` の `enumerate`、`Control::request` で段階別の診断。`input/irq/serial.log` でポート5、速度ID 3、HID 構成、受信開始を確認。

> ディスクリプタから対象インターフェースと Interrupt IN エンドポイントを見つける。短い記述子や未対応機器は範囲外参照をせずに拒否する。

`hid.rs` の `parse`、`checks.log` の `bounded_descriptor_walk`。実測は `input/poll/serial.log` の interface 0、endpoint 1、packet 4。

> Boot Protocol のレポートで符号付きの相対移動量とボタンの押下・解放を判定し、次の受信も継続する。ホストで負の移動と短いレポートをテストする。

`hid.rs` の `Report::decode` と `xhci/mouse.rs` の `Input::receive`、`submit`。`checks.log` の `signed_relative_movement` と `input/poll/reports.txt` の符号付き移動・押下・解放・続く往復。

> QEMU の入力イベントで左右・上下・クリックを送り、ゲストの受信記録と照合する。マウスなしでも待ち続けず診断できる。

`tests/qemu_input.py` の `exercise` が `input/poll/inputs.json` と `reports.txt` の18件を1件ずつ照合。`input/empty/{serial.log,empty.regs}` で未接続を確認。

## [#55](https://github.com/smirror/citros/issues/55) ポインタ

> 相対移動を画面座標に変換する。大きな負の移動でも符号を失わず、画面の四辺・四隅で範囲外を書かない。模擬バッファで行幅と表示幅が違う場合もテストする。

`pointer.rs` の `update` と `boot-info/src/framebuffer.rs` の `get`、`put`。`checks.log` の `restores_text_and_padding_at_all_four_corners` で幅17・行幅20、RGB/BGR、−128 を検査。

> 前の位置の文字・色を復元してから新しい位置に描画し、ボタン押下と解放が分かる表示にする。

当時は `pointer.rs` の `restore` → `draw`。第9章からは[変更矩形の再合成](layers.md)に移行し、上記の四隅の試験名も `restores_gradient_and_padding_at_all_four_corners` に変更した。`input/poll/initial.png` と `moved.png` で文字の復元、`pressed.png` と `released.png` で黄色と白を確認。

> QEMU に既知の移動列とクリックを送り、初期・移動後・押下・解放の画面と入力記録を照合する。ポインタの軌跡が残らないことを確認する。

`tests/qemu_input.py` の `snapshot` と `replace_box` が6地点での位置・色と移動後の背景画素を検査。`input/poll/` の6 PNG、`inputs.json`、`reports.txt` と `checks.log` の一致結果。

## [#56](https://github.com/smirror/citros/issues/56) 割り込み

> QEMU の対象コントローラで使用できる割り込み配送方式を確認し、APIC・ベクタ・確認応答を設定する。準備完了前に外部割り込みを有効化しない。

`platform.rs` の `route_msi`、`interrupts.rs` の `dispatch`、`xhci.rs` の `run`。`input/irq/serial.log` で IDT → HID → MSI（APIC 0、vector 64、cap 0x70）→ 受信の順を確認。

> ハンドラでは必要な通知と確認応答に限定し、確保・描画・長い待機を行わない。固定長 FIFO の満杯時の扱いと取りこぼしの検出方法を決める。

`dispatch` の USB 分岐は `notify` と EOI のみ。`notifications.rs` が結合数を記録。`checks.log` の `full_fifo_retains_wakeup_and_counts_merges` で満杯を検査。実測は `input/irq/serial.log` の seq 1〜18、merged 0。

> キューが空のときの待機移行で起床を取りこぼさないことをテストする。QEMU のアイドル時に停止し、入力時に復帰して再び停止することを確認する。

`interrupts.rs` の `wait_usb` は IF=0 で空判定。`input/irq/*.wait` で停止位置の `sti; hlt; cli` の隣接を実メモリから確認し、6地点の `*.regs` は IF=1、HLT=1。各割り込みに対応する入力処理と再待機を確認。全タイミングの網羅試験ではない。

> ポーリング版と同じ移動・クリック列で、最終座標とボタン状態の一致を確認する。#40 の起動直後の停止判定と入力待ちの判定を区別する。

`tests/qemu_memmap.py` の通常停止は IF=0、HLT=1、`tests/qemu_input.py` のポーリングは両方0、割り込み待機は両方1。`checks.log` の `poll == irq` に入力列・18報告・6画面のハッシュ一致。最終はいずれも `(290,147)`、ボタン0。
