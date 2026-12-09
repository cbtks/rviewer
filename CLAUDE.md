# CLAUDE.md

rviewer は、Python 製のファイルビューア xviewer (cbtks/xviewer) を Rust と Slint で作り直したもの。ローカルのフォルダ、SSH 先、git リポジトリのファイルを閲覧する。Ubuntu (Wayland) と Windows 11 で動く。利用者向けの説明は `README.md`。設計の経緯と進捗は `docs/issue/1/PLANS.md`。

現在は土台の段階 (issue #1 の S3)。「crate の構成」のうち「予定」と書いたモジュールはまだ無い。S18 (ドキュメント) で、実装に合わせてこのファイルを直す。

## コマンド

- ビルド: `make build` (`cargo build --workspace`)。リリース用は `cargo build --release`。
- 実行: `make run` (`cargo run -p rviewer --`)。手動で試すときは `RVIEWER_DIR=$(mktemp -d) make run`。
- テストの全件: `make test` (`cargo test --workspace`)。画面は開かない。
- テストの部分実行: `cargo test -p rviewer-core <テスト名の一部>` (例: `cargo test -p rviewer-core osdep::`)。
- 静的確認: `make lint` (`cargo fmt --all --check` と `cargo clippy --workspace --all-targets -- -D warnings`)。コミットの前に通す。
- Windows 向けの確認 (Linux 上): `make check-windows`。`rustup target add x86_64-pc-windows-gnu` が要る。SSH のライブラリ (ring) を入れた後は、mingw のコンパイラ (Ubuntu は `gcc-mingw-w64-x86-64`) も要る。実行は実機でしか確かめられない。
- 導入と削除: `make install` / `make uninstall`。sudo は使わない。`PREFIX` の既定は `~/.local`。試すときは `PREFIX=$(mktemp -d)` を渡す。
- sudo の要るコマンドは使わない。
- 標準入力を待つコマンド (`cat` や対話シェル) を残さない。
- debug ビルドは `[profile.dev] debug = 0` にしてある。外すと target が 7 GB を超える。

## 実際のデータに触れない

- 設定の場所は `~/.config/rviewer` (Windows は `%APPDATA%\rviewer`)。テストでも手動の確認でも、実際のものに触れない。xviewer の `~/.config/xviewer` にも触れない。
- テストは `RVIEWER_DIR` (または `osdep::Env` の `with("RVIEWER_DIR", ...)`) を一時ディレクトリに向ける。`RVIEWER_DIR` があるとき、設定はその直下、キャッシュはその下の `cache`、データはその下の `data` になる (xviewer の `XVIEWER_DIR` と同じ)。実際の設定を読み書きするテストを書かない。
- 手動で試すときも `RVIEWER_DIR=$(mktemp -d) cargo run -p rviewer --` のように隔離する。
- SSH のテストは `~/.ssh` と本物の ssh-agent に触れない。`Env` の `home` を一時ディレクトリにし、`SSH_AUTH_SOCK` を持たせず、エージェントを使わない設定にする。接続先は rmemo から写す testkit (同じプロセスで動くループバックの SSH / SFTP サーバー。予定) だけ。手動で SSH を試すときも、利用者の了承が無ければ、一時ディレクトリを `HOME` にする。
- git のテストは、一時ディレクトリに作ったリポジトリを `file://` で使う。ネットワークに触れない。
- 環境変数: `RVIEWER_DIR` (設定の場所)、`RVIEWER_SSH` (SSH の実装の選択。予定。S10 で決める)。

## 流儀

- コミットメッセージは日本語。1 行目は要約で、末尾に `(#1)` のように issue 番号を付ける。2 行目は空行にして、3 行目以降に必要なら詳細を書く。例: `config.json の読み書きを追加 (#1)`
- PR の題は日本語の要約に `(#1)` を付ける。本文は `## 概要` / `## 変更内容` / `## テスト` の 3 節と、末尾の `Closes #<番号>` で作る。計画が `docs/issue/<番号>/PLANS.md` にあると書く。
- push と PR の作成の前には、利用者の承認を得る。
- 画面の文言、エラー メッセージ、コメント、ドキュメントは日本語。
- ロジックは GUI に依存しない `rviewer-core` に置き、画面なしでテストする。`rviewer` は、状態を Slint に映して、入力を `rviewer-core` に渡す層にする。
- OS ごとの値 (設定、キャッシュ、データの場所) は `rviewer-core::osdep` に集める。`Os` と `Env` を引数に取る形にして、どちらの OS の動きも Linux 上でテストする。
- 動きの OS 差は作らない。両方の OS で同じにする。
- Slint は `Cargo.toml` で `=1.19.1` に固定し、`i-slint-backend-testing` も同じ版にそろえる。Slint のライセンスは Royalty-free 2.0 で、「rviewer について」に `AboutSlint` を出して帰属を表示する (予定。S13)。上げるときは、`unstable-winit-030` の API と、Windows のメニューバー (femtovg との組み合わせ) を確かめる。
- ウィンドウの app_id は `io.github.cbtks.Rviewer`。`slint::set_xdg_app_id` で付け、`data/io.github.cbtks.Rviewer.desktop` の `StartupWMClass` と揃える。変えるときは両方を揃える。

## 守ること

xviewer の「守ること」を Rust に置き換えたもの。

- **`rviewer-core` は Slint に依存しない。** 画面なしで単体テストするため。Slint を使うのは `rviewer` だけ。
- **View のパスは「リソースのルートからの相対パス」で、`/` 区切り、ルートは `""`。** 受け取ったら正規化し、`..` は拒否する (予定: `backends::check_rel`)。
- **ssh / git / ファイル取得は UI スレッドで行わない。** 別スレッドに出し、結果は `slint::invoke_from_event_loop` で UI に戻す。UI のオブジェクトを別スレッドから触らない。表示を切り替えたら世代を進め、古い結果は捨てる。
- **利用者の操作が要る失敗 (パスワード、未知のホスト鍵) は、専用のエラーで返す。** UI が尋ねてから同じ処理をやり直す。それ以外の失敗は日本語のメッセージを持つエラーにする。
- **外部コマンドに端末で入力させない。** ssh は `BatchMode=yes`、git は `GIT_TERMINAL_PROMPT=0`。Windows ではコンソール窓を出さないよう `CREATE_NO_WINDOW` を付ける (予定: `proc` モジュール)。
- **ホスト鍵は rviewer 専用の `known_hosts` (設定ディレクトリ) にだけ書く。** `~/.ssh/known_hosts` は書き換えない。パスワードはメモリ上にだけ持ち、保存しない。
- git は作業ツリーを作らない。キャッシュに `--bare --filter=blob:none` の clone を置く。git は `git` コマンドを `std::process::Command` で呼ぶ。
- **Markdown の HTML で実行してよい script は、rviewer が head に置く nonce 付きのもの (mermaid.js と初期化) だけ。** CSP の `script-src` は nonce で絞る。body の後に script を置かない。CSP と `<meta` / `<base` の置き換えを外すのは設定が `raw` のときだけ。
- リモートのファイルはキャッシュに元の名前で取り寄せてから開く。閲覧用で、書き戻しはしない。
- 色は `appearance` の配色の表から引き、直接書かない (予定)。

## crate の構成

ワークスペースは 2 つの crate。

### `crates/rviewer-core` (GUI に依存しない。Slint を使わない)

| モジュール | 内容 | 状態 |
|---|---|---|
| `osdep` | OS ごとの違い (設定 `config_dir`、キャッシュ `cache_dir`、データ `data_dir` の場所、`~/.ssh`、URL を開く)。`Os` / `Env` | あり (rmemo から写した) |
| `proc` | 外部コマンドの実行 (端末で入力させない、タイムアウト、Windows の窓を出さない) | 予定 (S4) |
| `config` | `config.json` の読み書き | 予定 (S4) |
| `appearance` | 外観 (system / light / dark) の判定と配色 | 予定 (S5) |
| `backends` | View (Local、ssh コマンド、SFTP)、パスの検査 | 予定 (S6, S10) |
| `gitrepo` | git のキャッシュと GitView | 予定 (S7) |
| `opener` | テキストの判定、memo、関連付けアプリで開く | 予定 (S8) |
| `preview` | Markdown から HTML を作る (comrak) | 予定 (S9) |
| `sshconfig`, `remote` | `~/.ssh/config` の解析、SSH / SFTP、testkit | 予定 (S10) |
| `model` | UI の状態機械 | 予定 (S11) |

### `crates/rviewer` (Slint の UI と実行ファイル)

| ファイル | 内容 |
|---|---|
| `build.rs` | `ui/app.slint` のコンパイル |
| `ui/app.slint` | メイン ウィンドウ (今は空) |
| `src/main.rs` | 起動。`windows_subsystem = "windows"`、app_id の設定 |
| `assets/icons/` | アイコン (`rviewer-*.png`、`rviewer.svg`。xviewer から写した。ウィンドウへの設定は S14) |

UI のモジュール (メイン ウィンドウ、ダイアログ、外観、`winos` など) は S12 以降で足す。

## `third_party/crossfont`

crossfont 0.9.0 (Apache-2.0) をコピーして、`[patch.crates-io]` で差し替えている。理由: Wayland (GNOME) では winit が sctk-adwaita で窓の枠を自分で描くが、`ab_glyph` は無い文字を別のフォントで補わないので、日本語の窓の見出しが化ける。feature `wayland-csd-adwaita-crossfont` (Linux だけ) で crossfont を使いたいが、sctk-adwaita 0.10 が求める crossfont 0.8 は `fontconfig-sys` 5 に依存し、Slint の fontique は `fontconfig-sys` 6 に依存する。両方が `links = "fontconfig"` を持つので同時には使えない。winit が crossfont 0.9 に対応したら、`third_party/` と `[patch.crates-io]` を外す。

## rmemo からコピーしたコード

rmemo (`/home/chiba/git/rmemo`) からコピーしたコードは、共有せず rviewer で持つ。コピー元のコミットは `161e005241cbf22e742b22aa837f6badd936e476700eb8b8b45ae914ec2fcf07`。コピーしたファイルの先頭のコメントにも、コピー元のパスとコミットを書く。rmemo 側を直したときは、必要なら取り込む。

| rviewer | コピー元 (rmemo) | 変えた点 |
|---|---|---|
| `third_party/crossfont/` | `third_party/crossfont/` | なし (ディレクトリごと) |
| `Cargo.toml` の `[patch.crates-io]` | `Cargo.toml` | `[profile.dev] debug = 0` を足した |
| `Makefile` | `Makefile` | 名前の置き換え。`build` / `check-windows` とアイコンの導入を足した |
| `crates/rviewer-core/src/osdep.rs` | `crates/memo-core/src/osdep.rs` | フォントと改行を削った。`RVIEWER_DIR`、`~/.config/rviewer` にし、`data_dir` を `config_dir` に改名した。`cache_dir` と新しい `data_dir` を足した (xviewer と同じ 3 つの場所)。`runtime_dir` を削った。`Env::get` を公開した |
| `crates/rviewer/src/main.rs`、`build.rs`、`Cargo.toml` | `crates/rmemo/` の同名のファイル | 窓を出すだけに削った |

以降のステップで写すもの (予定): `preview` (S9)、`sshconfig` / `remote` / testkit (S10)。写したら、この表に足す。
