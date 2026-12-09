# issue #1: xviewer を Rust で再実装する

- 状態: 実行中 <!-- レビュー待ち | 承認済み (YYYY-MM-DD) | 実行中 | 完了 (YYYY-MM-DD) | 中止 -->
- issue: https://github.com/cbtks/rviewer/issues/1
- ブランチ: `feature/issue1-rust-rewrite`
- 作成: 2026-12-10

## 背景と目的

cbtks/xviewer は Python + tkinter で書いたファイルビューアです。ローカル ディレクトリ、リモート ディレクトリ (SSH)、git リポジトリ (GitHub / GitLab、https / ssh) を一覧で管理し、中身をツリーで見ます。これと同等の機能を持つ rviewer を、次の条件で作り直します。

- 実装言語は Rust にする。
- UI は Slint にする。
- 動作環境は Ubuntu と Windows 11。

完了条件:

- 「スコープ / 対象」に挙げた xviewer の機能が、rviewer で Ubuntu と Windows 11 の両方で動く。
- xviewer の tkinter に依存しないテスト (config / appearance / backends / gitrepo / sshconn / opener) と同じ内容のテストが、Rust の `cargo test` で通る。GUI の状態遷移 (test_gui.py の内容) は、UI から切り離したモデル層のテストで確かめる。
- `cargo clippy` が警告なしで通り、Windows 向けのクロス ビルド (`x86_64-pc-windows-gnu`) が通る。
- README.md と CLAUDE.md が、rviewer の実装と一致している。

## 現状の調査結果

### rviewer (このリポジトリ)

- 中身は `README.md` (`# rviewer` / `git/folder explorer`)、`LICENSE` (MIT、cbtks)、Rust 用の `.gitignore` だけ。コミットは `3df9088 Initial commit` の 1 件。CLAUDE.md、CI、ブランチの慣習はまだ無い。
- 開発環境
  - rustc / cargo 1.100.1。
  - ターゲットは `x86_64-unknown-linux-gnu` と `x86_64-pc-windows-gnu` が入っている。`x86_64-w64-mingw32-gcc` もある。
  - `git` と `ssh` のコマンドがある。`libfontconfig1-dev` と `libssl-dev` が入っている。`libxkbcommon-dev` と `libwayland-dev` は入っていないので、Slint の既定のバックエンドでビルドが通るかを S3 で確かめる。
- crates.io の版 (2026-12-10 時点): slint 1.19.1 (rust-version 1.95)、russh 0.66.1、ssh2 0.9.7、pulldown-cmark 0.13.6。

### xviewer (移植元、`/home/chiba/git/xviewer`、private)

約 4,900 行です。内訳は本体が `xviewer/*.py` の約 2,700 行、テストが `tests/*.py` の約 2,100 行 (約 170 件) です。構成とモジュールの責務は xviewer の `CLAUDE.md` に書いてあります。

| モジュール | 責務 | 行数 |
|---|---|---|
| `app.py` | メイン ウィンドウ (リソース一覧、ファイル ツリー、非同期実行、状態保存、外観) | 1001 |
| `dialogs.py` | リソースの追加・編集ダイアログ | 154 |
| `config.py` | config.json の読み書き、設定 / キャッシュ / データの場所 | 210 |
| `appearance.py` | 外観 (system / light / dark) の判定と配色 (16 キー) | 110 |
| `backends.py` | View (list_dir / fetch / local_dir)、LocalView、SSHView (ssh コマンド)、GitView、check_rel | 222 |
| `sshconn.py` | paramiko の SFTP、接続の使い回し、ホスト鍵、パスワード | 283 |
| `gitrepo.py` | URL の判定、ls-remote、bare clone、ls-tree / cat-file | 184 |
| `opener.py` | テキスト判定、Markdown → HTML (行番号、Mermaid、CSP)、memo、関連付けアプリ | 503 |
| `proc.py` | 外部コマンドの実行、BackendError、Interaction | 45 |

機能の棚卸しの要点です。根拠の行番号は xviewer の `main` (`01f696e`) のものです。

- 画面 (`app.py:201-297`)
  - メニューは「ファイル」「表示」「設定」「ヘルプ」の 4 つ。
  - 左右の分割ペインで、左がリソース一覧とボタン (追加 / 編集 / 削除 / ↑ / ↓)、右が場所の表示とファイル ツリー。
  - 下にステータス バー。処理中は待ちカーソル。
- リソース
  - 種類は local / ssh / git。
  - 追加・編集ダイアログは種別で入力欄を切り替え、表示名を自動で決め、git の URL の判定を出す (`dialogs.py:15-153`)。
  - 削除は確認してから。↑ / ↓ で並べ替える (`app.py:649-689`)。
- git
  - ブランチ一覧を ls-remote で取る。main と master が先頭 (`gitrepo.py`)。
  - ブランチ一覧の開閉 (#14) と、右クリックでの取り直し (#16、差分更新、リモートで消えたブランチの印) がある (`app.py:506-631`)。
- ファイル ツリー (`app.py:739-907`)
  - フォルダは開いたときに読み込む。隠しファイルの表示を切り替えられる。
  - Enter とダブルクリックで開く。右クリックで「開く」「パスをコピー」。
  - F5 で再読み込みする。git は fetch し直す。
  - リソースごとに最後の場所を記憶し、選んだときに戻す。
- ファイルを開く (`opener.py:53-503`)
  - テキスト判定は、拡張子、BOM、NUL、utf-8 / cp932 / euc-jp で行う。
  - テキストは memo コマンド (`{file}` を置き換える) で開く。無ければメモ帳か xdg-open。
  - それ以外は関連付けアプリで開く。
  - Markdown は HTML にしてブラウザで開く。
    - 行番号を付けられる。Mermaid の図を描く。
    - HTML タグの扱いを text / safe / raw から選べる。
    - CSP と nonce、`<meta` / `<base` の無効化、head の並び順の決まり (cbtks/memo#79) がある。
- 外観 (`appearance.py`、`app.py:305-373`)
  - system / light / dark から選ぶ。system のときは 2 秒ごとに OS の明暗を調べる。
  - Windows はレジストリで判定し、タイトル バーも DWM でダークにする。Linux は `GTK_THEME` と gsettings で判定する。
- 設定 (`config.py`)
  - 場所は XDG、または `%APPDATA%` / `%LOCALAPPDATA%`。
  - 書き込みは一時ファイルに書いてから置き換える。値は正規化する。
  - 環境変数 `XVIEWER_DIR` でテスト用の場所に切り替えられる。
- セキュリティ上の決まり
  - `check_rel` で `..` を拒否する。Windows では `\` と `:` も拒否する。
  - ssh は `BatchMode=yes` と `--` を付ける。git は `GIT_TERMINAL_PROMPT=0` と `GCM_INTERACTIVE=never`。
  - ホスト鍵は専用の known_hosts にだけ書く。パスワードはメモリにだけ持つ。
- 導入 (`Makefile`): `make install` は sudo 不要。`~/.local` に起動スクリプト、`.desktop` (`StartupWMClass=Xviewer`)、アイコンを入れる。

Rust と Slint に移すときに難しい点:

- Slint にはツリー ビューと分割ペイン (サッシュ) が無いので作る必要がある。ツリーは、平らにした `ListView` に深さ、開閉、遅延読み込み、キー操作、右クリック、ダブルクリックを足して作る。
- xviewer の #14 / #16 の挙動の多くは、Tk の Treeview のイベント順への対処になっている。そこで、利用者に見える仕様 (README の使い方) を正として、UI から切り離した状態機械として作り直す。
- paramiko に当たる SSH ライブラリの選び方 (方式 U1)。
- markdown-it-py の出力、特に行番号の付け方を再現するライブラリの選び方 (方式 U2)。約 90 件のテストを期待 HTML として移植する。
- Slint の UI スレッドの外から UI に触れない。別スレッドの結果は `slint::invoke_from_event_loop` で戻す。
- 次の 4 点が Slint 1.19 でできるかは要確認。
  - Linux の WM_CLASS / app_id の設定。
  - Windows の HWND の取得 (タイトル バーのダーク化に要る)。
  - 右クリックの扱い。
  - `MenuBar` と `ContextMenuArea` が使えるか。

### 関連 issue

- rviewer: ほかの issue は無い。
- xviewer の open issue は次の 3 件で、どれも外観の改善。移植の範囲には入れず、xviewer の今の挙動を再現する。
  - #3: Windows のダイアログのタイトル バーをダークにする。
  - #4: GNOME 以外での明暗の判定。
  - #5: gsettings を定期起動せず、常駐して監視する。

## プロジェクトの流儀

rviewer にはまだ決まりが無いので、同じ作者の xviewer の流儀 (`CLAUDE.md`、`git log`、PR #15 / #17) に合わせます。決まりは S3 で rviewer の `CLAUDE.md` に書きます。

- ビルドとテスト。ターゲットは S3 で Makefile に作る。
  - ビルド: `cargo build` (`make build`)
  - 実行: `cargo run` (`make run`)
  - 全件テスト: `cargo test` (`make test`)
  - 部分実行: `cargo test <モジュール名>::` (例: `cargo test config::`)
  - 静的確認: `cargo fmt --check` と `cargo clippy --all-targets -- -D warnings` (`make check`)
  - Windows 向けのビルド確認: `cargo build --target x86_64-pc-windows-gnu` (`make check-windows`)
  - 導入と削除: `make install` / `make uninstall`。sudo 不要で、`PREFIX` の既定は `~/.local`。試すときは `PREFIX=<一時ディレクトリ>` を渡す。
- sudo の要るコマンドは使わない。
- テストは実際の設定ディレクトリやネットワークに触れない。
  - 設定の場所は環境変数 (U3 で決める名前) で一時ディレクトリに向ける。
  - git は一時ディレクトリに作ったリポジトリを `file://` で使う。
  - SSH は偽の実装に差し替える。
- コミット メッセージは日本語。1 行目に要約を書き、末尾に `(#1)` を付ける。例: `config.json の読み書きを追加 (#1)`。
- PR
  - 題は日本語の要約に `(#1)` を付ける。
  - 本文は「## 概要」「## 変更内容」「## テスト」の 3 節と、末尾の `Closes #1` で作る (PR #17 と同じ構成)。
  - 計画は `docs/issue/1/PLANS.md` にあると書く。
- push と PR の作成の前には、利用者の承認を得る。
- 画面の文言、エラー メッセージ、コメント、ドキュメントは日本語にする。

## 方式

以下は利用者が S2 で決めます。推奨は書いていますが、まだ決めていません。

### U1. SSH の実装 (決定: 未決)

| 案 | 内容 | 利点 | 欠点 |
|---|---|---|---|
| A | 外部の `ssh` コマンドだけ (xviewer の `SSHView` 相当) | 簡単。`~/.ssh/config`、ProxyJump、エージェントは OpenSSH がそのまま扱う | パスワード認証ができない。接続を使い回さないので遅い。Windows 11 では OpenSSH クライアントが要る (標準で入っている) |
| B | A と、純 Rust の `russh` + `russh-sftp` (paramiko 相当) の両方 | xviewer と同じ機能になる (パスワード、接続の使い回し、ホスト鍵の確認)。C ライブラリが要らない | 作る量が最も多い。`~/.ssh/config` の解釈、known_hosts、エージェント接続 (Windows は名前付きパイプ) を自分で書く。async (tokio) が入る |
| C | A と、`ssh2` (libssh2、C) の両方 | API が同期で、paramiko に近い | Windows のビルドで libssh2 と OpenSSL が要る (vendored にするとビルドが重い)。保守が停滞ぎみ |

推奨は **B** です。最初に A を作り、B は別ステップ (S10) にします。S10 は省略してもよく、省略すると A だけになります。

### U2. Markdown → HTML のライブラリ (決定: 未決)

| 案 | 内容 | 利点 | 欠点 |
|---|---|---|---|
| A | `comrak` | GFM 互換 (表、取り消し線)。AST にソースの行の位置 (sourcepos) がある。AST をたどって自分で描画すれば、行番号を細かく付けられる | markdown-it-py と細部の出力が違う (テストの期待値の書き直しが要る) |
| B | `pulldown-cmark` | 速く、広く使われている。イベントに byte offset がある | offset を行に直す処理と、行番号を入れる描画を自分で書く量が多い |
| C | `markdown-it` (Rust への移植) | markdown-it-py とトークンの構造 (`map`) が同じで、移植が素直 | 保守が活発でない。版が古い |

推奨は **A** です。S2 で A と C を試作して、行番号の代表的なケース 10 件 (段落、リスト、コード、HTML ブロック、引用、表) の出力を比べてから決めます。

### U3. 名前と設定の扱い (決定: 未決)

- 案 A: rviewer 専用にする。
  - 設定の場所は `~/.config/rviewer/` (Windows は `%APPDATA%\rviewer\`)、テスト用の環境変数は `RVIEWER_DIR`、WM_CLASS / app_id は `rviewer`。
  - config.json の形式は xviewer と同じにし、ファイルを写せば使えるようにする。
- 案 B: xviewer と設定を共有する (`~/.config/xviewer/` を読み書きする)。

推奨は **A** です。両方を入れても互いに壊さないためです。

### U4. 「同等」の範囲 (決定: 未決)

- tkinter の都合で生まれた細かな挙動は、Slint に合わせて変えてよいことにしたい。例: ブランチ一覧で ← を押すと親の行へ移る、選び直しても開き直さない。
- 推奨: 正とするのは、xviewer の README に書かれた使い方と、#14 / #16 の完了条件。キー操作は、Slint の自前のツリーで同じ結果になるように作る。

### U5. PR の分け方 (決定: 未決)

- 案 A: この issue で PR を 1 つ出す。
- 案 B: 節目ごとに PR を分ける。例: (1) 土台と非 UI のモジュール (S3-S9)、(2) UI (S11-S14)、(3) SSH ライブラリ版 (S10)。
- 推奨は **B** です。差分が数千行になり、1 つの PR ではレビューが難しいためです。B にする場合は、S19 の PR 発行を節目ごとに繰り返し、最後の PR にだけ `Closes #1` を付けます。

### 方式に関わる固定の選択 (比較不要)

- git は xviewer と同じく `git` コマンドを `std::process::Command` で呼ぶ。`gix` / `git2` では部分 clone (`--filter=blob:none`) と credential helper を同じように扱えない。
- 外部ライブラリの候補 (S3 で入れ、版は Cargo.lock で固定する)
  - 設定: `serde` / `serde_json`
  - 場所: `dirs`
  - 文字コード: `encoding_rs`
  - 一時ファイル: `tempfile`
  - ハッシュ: `sha1`
  - id: `uuid`
  - コマンドの分解: `shlex`
  - クリップボード: `arboard`
  - フォルダの選択: `rfd`
  - ブラウザと関連付けアプリ: `open`
  - nonce: `getrandom`
  - Windows のレジストリと DWM: `windows`
  - コマンドのタイムアウト: `wait-timeout`
- 構成は 1 つの crate で lib と bin に分ける。UI に依存しないモジュールは lib に置き、`slint` を使わない。xviewer の「`app.py` / `dialogs.py` 以外は tkinter を import しない」に当たる決まり。

## スコープ

### 対象

- リソース (local / ssh / git) の追加・編集・削除・並べ替えと、表示名の自動生成。
- git
  - ブランチ一覧の取得、開閉、取り直し (右クリック)。差分で更新し、リモートで消えたブランチには印を付ける。
  - bare clone (`--filter=blob:none`) と、ブランチごとの fetch。
- ファイル ツリー
  - 開いたときの読み込み、隠しファイルの切り替え、サブモジュールの表示。
  - Enter とダブルクリックで開く。右クリックで「開く」「パスをコピー」。
  - F5 での再読み込み。リソースごとに最後の場所を記憶して戻す。
- ファイルを開く
  - テキスト判定。memo コマンドと、無いときの代わり。関連付けアプリ。
  - Markdown → HTML: 行番号、Mermaid、text / safe / raw、CSP、nonce、sanitize、head の並び。
  - リモートのファイルはキャッシュに取り寄せる。
- SSH: ssh コマンド版。U1 が B か C なら、ライブラリ版 (パスワード、ホスト鍵の確認、接続の使い回し) も作る。
- 外観
  - system / light / dark と、system のときの OS への追従。
  - 配色 16 キー (xviewer と同じ値)。
  - Windows のタイトル バーのダーク化。
- 設定
  - config.json (xviewer と同じ形式) の読み書きと正規化。書き込みは一時ファイルから置き換える。
  - ウィンドウの大きさと位置、分割の位置、最後の場所の保存。
- メニュー
  - ファイル / 表示 / 設定 / ヘルプ。
  - キー: Ctrl+N、Ctrl+Q、F5。
  - 「テキストを開くコマンド」の設定、バージョンの表示。
- コマンド ライン: `-h` / `--help` (設定ファイルのパスを出す) と `-V` / `--version`。
- Ubuntu の `make install` / `make uninstall`: 起動ファイル、`.desktop`、アイコン。
- Windows 11: コンソール窓を出さない (`windows_subsystem = "windows"` と `CREATE_NO_WINDOW`)。
- テスト: xviewer のテストの内容を、Rust の単体テストとモデル層のテストに移す。

### 非スコープ

- xviewer の open issue #3 / #4 / #5 (外観の改善)。移植の範囲を xviewer の今の挙動に限るため。必要なら rviewer の別 issue にする。
- Windows のインストーラ (MSI など) と配布物の作成。issue の要件に無いため。Windows では、`cargo build --release` でできた exe を置くだけにする。
- macOS への対応。動作環境に無いため。ただし、関連付けアプリの `open` などは、`open` クレートが扱う範囲で書いておく。
- CI (GitHub Actions)。リポジトリに CI が無く、issue の要件にも無いため。Windows のビルドを継続して確かめたくなったら別 issue にする。
- xviewer から rviewer への設定の自動の引き継ぎ (U3 が A の場合)。形式は同じなので、手で写せば足りるため。
- アイコンの生成ツール (`tools/make_icon.py`) の移植。xviewer のアイコン (PNG / SVG) を写して使うため。

## ステップ

### S1. 準備  [x] 完了
- 担当: メイン
- 依存: なし
- 作業:
  - `git switch main && git pull --ff-only`
  - `git switch -c feature/issue1-rust-rewrite`
  - `docs/issue/1/PLANS.md` をコミットする (`issue #1 の対応計画を追加 (#1)`)。
- 完了条件: `git status` がクリーンで、`feature/issue1-rust-rewrite` にいる。

### S2. 方式の試作と決定  [~] 実行中
- 担当: general-purpose (試作)、メイン (比較結果の提示)
- 依存: S1
- 対象: スクラッチパス (リポジトリの外) の試作。比較結果は `docs/issue/1/PLANS.md` の「方式」に書く。
- 作業:
  1. Slint 1.19 の試作。次の 6 点が実現できるかを確かめ、できない点の代わりを書く。
     - 平らにした `ListView` で作るツリー: 深さのインデント、開閉の印、キー操作 (↑↓←→ Enter Space)、右クリックのメニュー、ダブルクリック。
     - ドラッグできる分割ペイン。
     - `MenuBar` (アクセラレータ キー付き)。
     - Linux の app_id / WM_CLASS の設定。
     - Windows の HWND の取得 (winit のハンドル)。
     - ウィンドウの大きさと位置の取得と設定。
  2. U2 の比較: comrak と markdown-it (Rust) で、行番号の代表的なケース 10 件の出力を作り、xviewer の期待 HTML との差を表にする。
  3. U1 の比較: russh + russh-sftp で、ローカルの sshd に鍵認証で `listdir` するだけの試作をする。Linux で動かし、Windows 向けのクロス ビルドが通るかも確かめる。宛先は `127.0.0.1`、`~/.ssh` は変えない。
  4. 結果を「方式」の各表に書き足し、U1-U5 の決定を求める。
- ⏸ 利用者確認: U1 (SSH)、U2 (Markdown)、U3 (名前と設定)、U4 (同等の範囲)、U5 (PR の分け方) を決めてもらう。決まった内容を「方式」に「決定: …」と書き、改訂履歴に書き足す。
- 完了条件: U1-U5 がすべて「決定」になり、PLANS.md をコミットした。

### S3. プロジェクトの土台  [ ] 未着手
- 担当: general-purpose
- 依存: S2
- 対象: `Cargo.toml`、`build.rs`、`src/main.rs`、`src/lib.rs`、`ui/app.slint`、`Makefile`、`CLAUDE.md`、`assets/icons/`
- 作業:
  - `cargo init --name rviewer`。lib (`src/lib.rs`) と bin (`src/main.rs`) に分ける。
  - `slint` と `slint-build` を入れ、空のウィンドウを出す。
  - `src/main.rs` に `#![cfg_attr(windows, windows_subsystem = "windows")]` を付ける。
  - 「方式」の固定の選択に挙げたクレートのうち、S4 以降ですぐ使うものを入れる。
  - xviewer の `xviewer/icons/*` を `assets/icons/` に写し、名前を rviewer に変える。
  - Makefile に次のターゲットを作る: `build` / `run` / `test` / `check` / `check-windows` / `install` / `uninstall`。
    - `install` は、xviewer の Makefile と同じ形で `$(PREFIX)/bin/rviewer`、`.desktop`、hicolor のアイコンを入れる。
  - rviewer の `CLAUDE.md` を書く。内容は、構成、「プロジェクトの流儀」、守ること。
    - 守ることは、xviewer の CLAUDE.md の「守ること」を Rust に置き換えたもの。例: lib は slint に依存しない、View のパスの決まり、外部コマンドの決まり、UI スレッドの決まり。
  - Linux のビルドに足りないシステムのパッケージがあれば、それを記録して利用者に知らせる (sudo では入れない)。
- 完了条件: `make build`、`make test`、`make check`、`make check-windows` がすべて通る。`make run` で空のウィンドウが出る (メインが目で見て確かめる)。

### S4. proc と config  [ ] 未着手
- 担当: general-purpose
- 依存: S3
- 対象: `src/proc.rs`、`src/config.rs`
- 作業:
  - proc
    - `run(args, env, timeout)`: stdin は null。既定のタイムアウトは 120 秒。Windows では `CREATE_NO_WINDOW` を付ける。
    - `BackendError` は日本語のメッセージを持つ。
    - `Interaction` は列挙型で、`NeedPassword { retry }` と `UnknownHostKey { host, key_type, fingerprint }` を持つ。
    - 外部プロセスを切り離して起動する `spawn_detached`。
  - config
    - xviewer の `config.py` の項目、既定値、正規化 (棚卸しの表のとおり) を serde で寛容に読む。
      - 型が違う値は既定値に戻す。
      - `resources` の要素が不正なら飛ばす。xviewer が捕まえていない AttributeError の件も、ここでは寛容に扱う。
    - 書き込みは一時ファイルからの rename にする。
    - `config_dir` / `cache_dir` / `data_dir` は、Linux は XDG、Windows は `APPDATA` / `LOCALAPPDATA`。U3 で決めた環境変数で上書きできるようにする。
  - テスト
    - xviewer の `tests/test_config.py` の約 16 件を同じ内容で移す。
    - proc は、タイムアウト、終了コードが 0 でないとき、コマンドが無いときを確かめる。
- 完了条件: `cargo test config::` と `cargo test proc::` が PASS。`make check` が通る。

### S5. appearance  [ ] 未着手
- 担当: general-purpose
- 依存: S4
- 対象: `src/appearance.rs`
- 作業:
  - `normalize_appearance`、`resolve_dark`、`palette` (LIGHT / DARK の 16 キー。値は xviewer の `appearance.py` と同じ)。
  - `system_prefers_dark`
    - Windows はレジストリの `AppsUseLightTheme`。
    - Linux は `GTK_THEME`、`gsettings get ... color-scheme`、`gtk-theme` の順に見る。gsettings のタイムアウトは 2 秒。判定できなければ `None`。
    - 判定の入力 (環境変数、コマンドの結果、レジストリ) は差し替えられる形にする。
  - テスト: xviewer の `tests/test_appearance.py` の約 12 件を移す。
- 完了条件: `cargo test appearance::` が PASS。

### S6. backends (View、Local、ssh コマンド)  [ ] 未着手
- 担当: general-purpose
- 依存: S4
- 対象: `src/backends.rs`
- 作業:
  - `trait View: Send + Sync`
    - メソッドは `list_dir(rel)`、`fetch(rel) -> PathBuf`、`local_dir(rel) -> Option<PathBuf>`、`key()`。
    - 型は `Entry { name, is_dir, special }`。
  - 補助関数
    - `check_rel`: `..` を拒否する。区切りは `/` だけ。
    - `join`、`sort_entries` (フォルダが先、次に小文字、次にそのまま)。
    - `store`: `.part` に書いてから置き換える。
    - `files_dir`: キーを NUL でつないだ sha1 の先頭 16 桁。
  - `LocalView`
    - シンボリック リンクは先を見る。
    - Windows では rel の `\` と `:` を拒否する。
    - ファイル名に UTF-8 でない部分があれば、置き換え文字 (lossy) で表示する。そうしたファイルは開けないことにし、エラーにする。
  - `SshCmdView`
    - 引数は `ssh -o BatchMode=yes -o ConnectTimeout=15 [-p port] -- host <cmd>`。
    - 一覧は `ls -1ApL` で取り、取得は `cat` で行う。
    - リモートのパスは `_remote_quote` 相当で引用する (`~` を `"$HOME"` にする)。
  - テスト: xviewer の `tests/test_backends.py` の 7 件を移す。ssh はコマンドの引数列と出力の解釈を確かめ、実機には繋がない。
- 完了条件: `cargo test backends::` が PASS。

### S7. gitrepo と GitView  [ ] 未着手
- 担当: general-purpose
- 依存: S6
- 対象: `src/gitrepo.rs`、`src/backends.rs`
- 作業:
  - 関数
    - `parse_url`: scheme 形式、scp 形式、Windows のドライブ、ローカルのパス。GitHub / GitLab の判定。
    - `repo_name`、`UrlInfo::label`。
    - `git_env`: `GIT_TERMINAL_PROMPT=0`、`GCM_INTERACTIVE=never`、`LC_ALL=C`。`GIT_SSH_COMMAND` が未設定なら BatchMode にする。
  - `Repo` の操作
    - `branches`: ls-remote。main と master を先頭にする。
    - `ensure_clone`: bare、blob:none、no-tags。`.part` から置き換える。タイムアウトは 600 秒。
    - `ensure_branch(refresh)`: プロセスで 1 回だけ fetch する。
    - `invalidate`、`ls_tree` (`-z`、commit は special)、`cat_file`。
    - リポジトリのディレクトリごとにロックを持つ。
  - `GitView` を backends に足す。
  - テスト: xviewer の `tests/test_gitrepo.py` を移す。一時ディレクトリの `file://` リポジトリを使う。
- 完了条件: `cargo test gitrepo::` と `cargo test backends::` が PASS。

### S8. opener (テキスト判定、memo、関連付けアプリ)  [ ] 未着手
- 担当: general-purpose
- 依存: S6
- 対象: `src/opener.rs`
- 作業:
  - テキスト判定
    - `TEXT_EXTS` / `TEXT_NAMES` / `BINARY_EXTS` は xviewer と同じ一覧にする。
    - `looks_like_text`: 先頭 8192 バイトを見る。BOM、NUL、utf-8 → cp932 → euc-jp (`encoding_rs`) の順で、末尾の 4 バイトは落とす。
    - `decode_text`。
  - 開く処理
    - memo コマンドの組み立て。分解は Linux が POSIX の shlex、Windows がクォートを外す。`{file}` を置き換え、無ければ末尾に足す。
    - コマンドが見つからなければ、Windows はメモ帳、Linux は関連付けアプリで開く。
    - `open_with_default` (`open` クレート)。
    - `open_file` が、Markdown、テキスト、それ以外に振り分ける。Markdown の変換は S9。
    - 起動の部分は差し替えられる形にする。
  - テスト: xviewer の `tests/test_opener.py` のうち、テキスト判定、memo、関連付けアプリ、振り分けの部分を移す。
- 完了条件: `cargo test opener::` が PASS。

### S9. opener (Markdown → HTML)  [ ] 未着手
- 担当: general-purpose
- 依存: S8
- 対象: `src/markdown.rs` (または `src/opener/markdown.rs`)
- 作業:
  - U2 で決めたライブラリで、CommonMark に表と取り消し線を足し、linkify は無しにする。
  - 3 つのモード
    - `text`: HTML を文字として出す。
    - `safe`: CSP、`sanitize_body`、`<meta` / `<base` の無効化。
    - `raw`: 何もしない。
  - head の並びは charset → base (local のときだけ) → CSP (raw 以外) → mermaid の script 2 つ → viewport → title → style。body の後に script を置かない。
  - nonce: ランダムで、外から渡す値は `[A-Za-z0-9_-]+` に限る。
  - Mermaid
    - `data_dir()/mermaid.min.js` があればそれを使い、SRI は付けない。
    - 無ければ jsDelivr の mermaid@11.4.1 を、xviewer と同じ sha384 の SRI と `crossorigin` 付きで読む。
    - テーマは `prefers-color-scheme` に従う。
  - 行番号: xviewer の規則 (棚卸し 1.5 の「行番号」) のとおりに付ける。CSS は xviewer と同じ。
  - `javascript:` のリンクを無効にする。
  - 出力先は `cache/html/<sha1>/<stem>.html` で、ブラウザで開く。失敗したら関連付けアプリで開く。
  - テスト
    - xviewer の `tests/test_opener.py` の Markdown の部分 (約 70 件) を移す。
    - 期待値が markdown-it-py の出力そのものに依存するもの (空白や改行の位置など) は、意味が同じ判定 (要素の有無、番号、順序) に書き直してよい。書き直した件は、件名と理由を進捗ログに残す。
- 完了条件: `cargo test markdown::` が PASS。CSP、head の並び、`sanitize_body`、nonce の件は、xviewer と同じ判定のままで PASS。

### S10. SSH のライブラリ版 (U1 が B か C のとき。A なら省略)  [ ] 未着手
- 担当: general-purpose
- 依存: S6
- 対象: `src/sshconn.rs`
- 作業:
  - `~/.ssh/config` の解釈: HostName / User / Port / IdentityFile / ProxyCommand / ProxyJump。ProxyJump があるときは ssh コマンド版に回す。
  - 認証はエージェント、鍵ファイル、パスワードの順に試す。パスワードはメモリにだけ持ち、失敗したら捨てて `NeedPassword { retry }` を返す。
  - ホスト鍵
    - `~/.ssh/known_hosts` と専用の known_hosts を読む。
    - 未知の鍵なら `UnknownHostKey` (指紋は `SHA256:<base64>`) を返す。
    - 了承されたら、専用の known_hosts にだけ書く。一致しない鍵は接続エラーにする。
  - 接続
    - リソースごとに 1 本の接続を使い回す。切れていたら 1 度だけ繋ぎ直す。
    - `drop` / `close_all`。
    - タイムアウトは接続 15 秒、認証 20 秒。
  - `ssh_view()` の選び方: 環境変数 `<U3 の接頭辞>_SSH=openssh` のとき、またはライブラリ版が使えないとき (ProxyJump があるなど) は ssh コマンド版を使う。
  - テスト: xviewer の `tests/test_sshconn.py` の 4 件を移す。接続部分は偽の SFTP に差し替える。
- 完了条件: `cargo test sshconn::` が PASS。手動で、`127.0.0.1` の sshd に鍵認証とパスワード認証で一覧が取れる (設定の場所は一時ディレクトリにし、`~/.ssh` は変えない)。

### S11. UI のモデル層 (状態機械)  [ ] 未着手
- 担当: general-purpose
- 依存: S5、S7、S9 (U1 が B か C なら S10 も)
- 対象: `src/model/` (slint に依存しない)
- 作業:
  - リソース一覧のモデル
    - リソースの行とブランチの行。開閉と選択を持つ。
    - ブランチ一覧の取得、開閉、取り直し。取り直しは差分で更新し、選択と右の表示は変えない。
    - リモートで消えたブランチには「(リモートにありません)」を付ける。
    - 古い取得結果は通し番号で捨てる。
  - ファイル ツリーのモデル
    - 平らな行の列を作る: 深さ、開閉、ダミー行、「(読めません)」。
    - 開いたときに読み込む。隠しファイルを切り替える。
    - 記憶した場所まで順に開き、そこを選ぶ。
  - 非同期の実行
    - 処理は別スレッドで実行し、結果をメッセージでモデルに戻す。
    - 世代番号で古い結果を捨てる。
    - `Interaction` を受けたら、利用者に尋ねる要求を出し、答えを受けて同じ処理をやり直す。
  - キー操作の意味: ↑↓←→ Enter Space、F5、ダブルクリック、右クリック。U4 の決定に従い、xviewer と同じ結果になるようにする。
  - テスト
    - xviewer の `tests/test_gui.py` の約 35 件のうち、状態遷移に関わるものをモデル層のテストとして移す。
      - ローカルの閲覧と場所の戻し、git のブランチからツリー。
      - #14 の開閉 5 件、#16 の取り直し 8 件、F5 の 2 件。
    - git は `file://`、ssh は偽の View を使う。
- 完了条件: `cargo test model::` が PASS。

### S12. UI (Slint): メイン ウィンドウ  [ ] 未着手
- 担当: general-purpose
- 依存: S11
- 対象: `ui/*.slint`、`src/ui/` (bin 側)
- 作業:
  - 画面
    - メニュー バー: ファイル / 表示 / 設定 / ヘルプ。項目と Ctrl+N / Ctrl+Q / F5 は xviewer と同じ。
    - 分割ペインの左に、ボタン列 (追加 / 編集 / 削除 / ↑ / ↓) とリソースのツリー。
    - 分割ペインの右に、場所の表示とファイル ツリー。
    - ステータス バー。エラーはエラー色で出す。処理中は待ちカーソル。
  - ツリーの部品: S2 の試作をもとに、2 つのツリーで同じ部品を使う。アイコン (folder / file / markdown / branch / repo / remote / special) を描く。
  - 右クリックのメニュー
    - git リソースの行だけに「ブランチ一覧を更新」を出す。
    - ファイルの行に「開く」「パスをコピー」を出す。コピーは `arboard`。
  - S11 のモデルと結ぶ。別スレッドの結果は `invoke_from_event_loop` で UI に戻す。
  - UI の結合テスト (`i-slint-backend-testing` で画面を出さずに動かす): 起動、ローカル リソースの表示、ファイルを開く要求の 3 件。この backend が使えなければ、使えない理由を進捗ログに残して省く。
- 完了条件: `make build` と `make test` が通る。`make run` で、ローカル リソースと `file://` の git リソースの閲覧、ファイルを開く操作、F5 ができる。メインが目で見て確かめ、結果を進捗ログに書く。

### S13. UI (Slint): ダイアログ  [ ] 未着手
- 担当: general-purpose
- 依存: S12
- 対象: `ui/dialogs.slint`、`src/ui/dialogs.rs`
- 作業:
  - リソースの追加と編集
    - 種別のラジオで入力欄を切り替える。表示名を自動で決める (`default_name`)。git の URL の判定を出す。
    - 「参照...」でフォルダを選ぶ (`rfd`)。
    - 入力エラーの表示。local のフォルダが無いときは「このまま登録しますか?」と確かめる。
    - Enter で OK、Esc で取り消す。
  - 編集で接続先が変わったときは、記憶した場所と、SSH の接続とパスワードを捨てる。
  - 削除の確認。文言は「一覧から削除しますか? (ファイルそのものは削除しません)」。
  - パスワードの入力 (伏せ字)。再入力のときは文言を変える。
  - ホスト鍵の確認 (指紋と種類を出す)。
  - 「テキストを開くコマンド...」の入力。空なら無視する。
  - 「rviewer について」。バージョンを出す。Slint の帰属表示が要るなら、ここに入れる (未決事項 R1)。
  - エラーのダイアログ。
  - 文言は xviewer と同じにする (`xviewer` の部分は `rviewer` に変える)。
- 完了条件: `make test` が通る。`make run` で各ダイアログを開き、OK と取り消しの両方を試す。結果をメインが進捗ログに書く。

### S14. UI (Slint): 外観、ウィンドウ、設定の保存  [ ] 未着手
- 担当: general-purpose
- 依存: S13
- 対象: `ui/theme.slint`、`src/ui/appearance.rs`、`src/ui/window.rs`
- 作業:
  - 外観
    - パレットを Slint の `global` に入れる。system / light / dark はメニューから選び、すぐに切り替える。
    - system のときは 2 秒ごとに別スレッドで OS の明暗を調べる。判定できなければ今の外観を保つ。
    - Windows では、DWM でタイトル バーをダークにする (属性 20、失敗したら 19)。HWND は S2 で確かめた方法で取る。
  - ウィンドウ
    - 大きさと位置、分割の位置を保存して戻す。既定は 1000x650。Wayland で位置が取れなければ、大きさだけにする。
    - ウィンドウのアイコン。Linux では app_id / WM_CLASS を `rviewer` にし、`.desktop` の `StartupWMClass` と揃える。
  - 保存
    - 場所とメニューの切り替えは 1 秒遅らせてまとめて保存する。
    - リソースの変更は、すぐ保存する。
    - 終了時に保存し、SSH の接続を閉じる。
  - コマンド ライン: `-h` / `--help` と `-V` / `--version`。
- 完了条件: `make test` が通る。`make run` で次を確かめる。
  - 外観の 3 つの切り替え。
  - 終了して起動し直したときに、大きさ、分割、最後の場所が戻る。
  - `PREFIX=<一時ディレクトリ> make install` / `make uninstall` が通る。

### S15. テスト全件と Windows 向けビルド  [ ] 未着手
- 担当: メイン
- 依存: S14
- 作業: `make check`、`make test`、`make check-windows`
- 完了条件: すべて通る。失敗があれば原因を特定し、該当するステップに戻る。

### S16. 手動確認 (Ubuntu と Windows 11)  [ ] 未着手
- 担当: メイン (Ubuntu)、利用者 (Windows 11)
- 依存: S15
- 作業
  - 確認の一覧を進捗ログに作る。項目は「スコープ / 対象」の各機能で、それぞれに操作と期待する結果を書く。
  - Ubuntu: メインが `make run` で一覧を確かめる。SSH は `127.0.0.1` に繋ぐ。git は公開リポジトリの https と `file://` を使う。
  - Windows 11: 利用者が実機で確かめる。
    - ビルドは `cargo build --release` (MSVC) か、クロス ビルドの exe。
    - 確かめる項目は、コンソール窓が出ないこと、ダークのタイトル バー、関連付けアプリ、メモ帳への代替、パスの `\` と `:` の拒否など。
- ⏸ 利用者確認: Windows 11 の実機での確認結果をもらう。
- 完了条件: 両 OS の確認の一覧がすべて済み、不具合は直したか、非スコープ / 別件として記録した。

### S17. レビュー  [ ] 未着手
- 担当: メイン (`/code-review`)
- 依存: S16
- 作業: `main` との差分をレビューし、指摘を直すか、採らない理由を記録する。
- 完了条件: 対応していない指摘が無い。直した場合は S15 をやり直し、すべて通る。

### S18. ドキュメント  [ ] 未着手
- 担当: general-purpose
- 依存: S17
- 対象: `README.md`、`CLAUDE.md`
- 作業
  - README.md: xviewer の README の構成に合わせて書く。
    - 必要なもの: git、ssh、memo、Slint のビルドに要るシステムのパッケージ。
    - ビルドと起動、導入と削除、使い方、設定ファイル、キャッシュ。
    - Markdown の HTML の扱いの注意。
    - Windows でのビルドと起動。
  - CLAUDE.md: S3 で書いた内容を、実装の結果に合わせて直す。
- 完了条件: README と CLAUDE.md に書いたコマンド、パス、設定項目が、実装と一致している。

### S19. PR 発行  [ ] 未着手
- 担当: メイン
- 依存: S18
- 作業:
  - コミットを整理する (書式は「プロジェクトの流儀」に従う)。
  - push して PR を作成する。
    - 本文は「## 概要」「## 変更内容」「## テスト」の 3 節にする。
    - 最後の PR にだけ `Closes #1` を付ける。
  - U5 が B なら、節目ごとにこのステップを繰り返す。
- ⏸ 利用者確認: push と PR 作成の前に、コミットの一覧と PR 本文の案を見せて承認を得る。
- 完了条件: PR の URL を進捗ログに書いた。

### S20. 後始末  [ ] 未着手
- 担当: メイン
- 依存: S19
- 作業: 非スコープの項目と、作業中に見つけた別件の不具合を issue にするかを利用者に確かめ、承認されたものを起票する。比較で却下した案は対象外。
- ⏸ 利用者確認: 起票する項目。
- 完了条件: 起票した issue の番号を進捗ログに書いた。

## リスクと未決事項

- R1. Slint のライセンス
  - Slint は GPL-3.0、Royalty-free、商用の 3 つから選ぶ形のライセンス。rviewer は MIT。
  - Royalty-free を使うなら、帰属表示 (`AboutSlint` を画面に出すか、Web ページに表示する) が要る。
  - どれを選び、どこに帰属表示を出すかは、利用者が決める (S2 で U1-U5 と一緒に確かめる)。
- R2. Slint の機能の不足。ツリー、分割ペイン、右クリック、MenuBar、app_id、HWND のどれかが 1.19 でできないと、S12 / S14 の作り方が変わる。S2 の試作で先に確かめる。
- R3. Markdown の出力の差。どのライブラリでも、markdown-it-py と完全には同じにならない。テストは意味が同じ判定に書き直し、書き直した件を記録する (S9)。
- R4. Windows の確認。この環境では Windows のクロス ビルドまでしか確かめられない。実機の確認は利用者に頼む (S16)。MSVC と GNU のどちらで配るかは、S16 で決める。
- R5. Linux のビルドに要るシステムのパッケージ (`libxkbcommon-dev` など) が足りないかもしれない。sudo で入れずに、利用者に知らせる (S3)。
- R6. 規模。xviewer は本体約 2,700 行とテスト約 170 件。Rust と自作の UI 部品で、それより大きくなる見込み。サブエージェント 1 回で終わらないステップ (S9、S11、S12) は、plans-exec がさらに細かく分けて実行する。
- R7. ファイル名の文字コード。Linux のファイル名は UTF-8 とは限らない。UTF-8 でない名前は lossy で表示し、開けないことにする (S6)。xviewer とは挙動が違う。

## 進捗ログ

<!-- plans-exec が追記する。YYYY-MM-DD S<番号>: <結果・判明したこと> -->

- 2026-12-10 S1: `feature/issue1-rust-rewrite` を main (`3df9088`) から作成し、PLANS.md をコミットした。

## 改訂履歴

- 2026-12-10 初版
- 2026-12-10 利用者が承認
