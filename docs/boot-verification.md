# CitrOS #36〜#38 起動確認

対象：`cb3eda4` を土台とする `issue-33-qemu-uefi` の作業ツリー。Apple Silicon Mac、QEMU 11.2.0（TCG）、`mikanos-build` の `f8516d5` の OVMF。実機は対象外。設計と寿命は [kernel-elf.md](kernel-elf.md)、通常の起動方法は [READMEjp.md](../READMEjp.md) を参照。

## 再現

`qemu-system-x86_64` と mtools が PATH にある状態でリポジトリのルートから実行する。今回の Mac の隔離環境では、先に `export PATH="$PWD/target/qemu-tools/bin:$PATH"` を実行した。`target/` 以下はローカルの生成物で、Git や `cargo clean` 後には残らない。

```sh
cargo +stable fmt --all -- --check
cargo +stable clippy --locked -p citros -p citros-boot --lib --tests -- -D warnings
cargo +stable clippy --locked -p citros --target x86_64-unknown-uefi --all-features -- -D warnings
cargo +stable clippy --locked -p citros-kernel --target x86_64-unknown-none --all-features -- -D warnings
cargo +stable test --locked -p citros -p citros-boot --lib
./build.sh
python3 tests/boot_artifacts.py
python3 tests/qemu_memmap.py --evidence target/boot-check
python3 tests/qemu_reject.py
```

## 今回の結果

以下の証跡名はページ内位置の検査を修正した後の `target/evidence-36-38/review/` からの相対パス。数値は今回の観測値で、将来のカーネルサイズやファームウェアでも同じ値になることを要求しない。

| 検査 | 結果 | 証跡 |
| --- | --- | --- |
| ホスト・両ターゲット | fmt、Clippy、9件の単体テスト、リリースビルド、PE32+ / ELF64 の検査に合格 | `checks.log` |
| ELF 配置 | 3個の `PT_LOAD`、予約範囲 `[0x100000,0x103000)`、`KernelMain` は実行セグメント内の `0x100000` | `elf.txt`、`boot-256.log` |
| ELF 異常系 | 欠落 `NOT_FOUND`、切断 `Truncated`、`p_filesz > p_memsz` は `FileLargerThanMemory`、`p_align=1` でページ内位置をずらした場合は `InvalidLayout`。全てローダーで拒否、配置・カーネル出力なし | `rejection.log` |
| QEMU の実画面 | 800×600 BGR、各帯の上・中央・下で RGB を確認 | `gop-256.png`、`gop-512.png` |
| 観察用マップ | 256/512 MiB とも50行、通常メモリは 56,531 / 122,067 ページ。差分は 256 MiB | `memmap-256.csv`、`memmap-512.csv` |
| 引き渡し | 両方で `exited` とカーネルの `bootinfo` は 800×600、最終マップ53件、記述子間隔48バイトで一致 | `boot-256.log`、`boot-512.log` |
| CPU | 出力後も `RIP=0x100114` で `HLT=1`。`RSP=0xe84df80` / `0x1e84df80` は各64 KiBの専用スタック内。観測中に復帰・リセットなし | `registers-256.txt`、`registers-512.txt`、`comparison.log` |

キー失効は `src/exit.rs` のホストテストに加え、隔離した試験ビルドで最初の `ExitBootServices` にだけ `key.wrapping_sub(1)` を渡した。OVMF が `INVALID_PARAMETER` を返し、同じ再試行処理で取得2回・終了呼び出し2回の後にカーネルへ到達した（`target/evidence-36-38/stale-qemu.log`）。この注入は通常ビルドに含まない。

途中の仮想 FAT の I/O エラーとファームウェア待機の時間切れは合格に含めない。異常系は通常起動と同じ mtools の一時 FAT と OVMF 変数のスナップショットに統一し、追加したケースを含む4件を再実行した。原本の SHA-256 は `target/evidence-36-38/verified/firmware.sha256` と実行後も一致した。

## 監査指摘後の確認

- `src/image/tests.rs` は第2セグメントだけをずらす。修正前には `p_align=0` で受理することを再現（`red.log`）。修正後、`0, 1, 2, 256` の全てで正常配置を受理し、ページ内位置が違えば配置前に `InvalidLayout` を返す（`green.log`、`checks.log`）。QEMU でも `p_align=1` で拒否を確認した。
- 以下は**導入時のログではなく事後照合**。`target/qemu-tools/` はこの作業コピー専用。Homebrew の `brew info --json=v2` にある `homebrew/core` の `arm64_golden_gate` 用 GHCR 配布元と、`brew fetch --force-bottle` のキャッシュ8個（QEMU、mtools、capstone、dtc、libslirp、libssh、snappy、vde）の SHA-256 を照合した。別の一時領域に再展開し、同じライブラリ参照先の書き換えとローカル署名を再現した結果、145ファイル・リンクがすべて一致した。署名自体ではなく元アーカイブの照合と再現結果を根拠とする（`bottles.log`）。
- `dependencies.log` は Cargo.lock 記載の公開クレート15個について crates.io インデックス、`.crate` の SHA-256、展開済みファイルを照合。今回追加した `elf` 0.8.0 は `https://index.crates.io/3/e/elf` でも確認。OVMF 2ファイルは gitlink が固定する `uchan-nos/mikanos-build` の Git オブジェクトともバイト一致。ビルドは `--locked`、再検証は `CARGO_NET_OFFLINE=true`。
- `rustup.log` は既存のユーザー別 rustup stable について、`static.rust-lang.org` の両ターゲット用 `rust-std` と `llvm-tools` を一時領域でマニフェストの SHA-256 と照合し、導入済みファイルとも比較した記録。検証用ダウンロードと再展開先は削除済み。
