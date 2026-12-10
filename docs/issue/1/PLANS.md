# issue #1: xviewer を Rust で再実装する

- 状態: 完了 (2026-12-11。PR 2 のマージ待ち)
- issue: https://github.com/cbtks/rviewer/issues/1
- ブランチ: `feature/issue1-rust-rewrite` (PR 1、マージ済み)、`feature/issue1-ui` (PR 2)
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

rviewer にはまだ決まりが無いので、同じ作者の xviewer の流儀 (`CLAUDE.md`、`git log`、PR #15 / #17) と、Rust + Slint の作りは rmemo の流儀 (`/home/chiba/git/rmemo/CLAUDE.md`) に合わせます。決まりは S3 で rviewer の `CLAUDE.md` に書きます。

- ビルドとテスト。ターゲットは S3 で Makefile に作る。
  - ビルド: `cargo build --workspace` (`make build`)
  - 実行: `cargo run -p rviewer --` (`make run`)。手動で試すときは `RVIEWER_DIR=$(mktemp -d)` を付けて実際の設定に触れない。
  - 全件テスト: `cargo test --workspace` (`make test`)
  - 部分実行: `cargo test -p rviewer-core <モジュール名>::` (例: `cargo test -p rviewer-core config::`)
  - 静的確認: `cargo fmt --all --check` と `cargo clippy --workspace --all-targets -- -D warnings` (`make lint`)
  - Windows 向けのビルド確認: `cargo check --workspace --all-targets --target x86_64-pc-windows-gnu` と、同じターゲットの clippy (`make check-windows`)
  - 導入と削除: `make install` / `make uninstall`。sudo 不要で、`PREFIX` の既定は `~/.local`。試すときは `PREFIX=<一時ディレクトリ>` を渡す。
- sudo の要るコマンドは使わない。
- テストは実際の設定ディレクトリやネットワークに触れない。
  - 設定の場所は環境変数 `RVIEWER_DIR` で一時ディレクトリに向ける。
  - git は一時ディレクトリに作ったリポジトリを `file://` で使う。
  - SSH は rmemo から写す testkit (同じプロセスで動くループバックの SSH / SFTP サーバー) を使う。`~/.ssh` と本物の ssh-agent には触れない。
- コミット メッセージは日本語。1 行目に要約を書き、末尾に `(#1)` を付ける。例: `config.json の読み書きを追加 (#1)`。
- PR
  - 題は日本語の要約に `(#1)` を付ける。
  - 本文は「## 概要」「## 変更内容」「## テスト」の 3 節と、末尾の `Closes #1` で作る (PR #17 と同じ構成)。
  - 計画は `docs/issue/1/PLANS.md` にあると書く。
- push と PR の作成の前には、利用者の承認を得る。
- 画面の文言、エラー メッセージ、コメント、ドキュメントは日本語にする。

## 方式

2026-12-10 に、利用者が U1-U7 と R1 をすべて推奨どおりに決めました。

S2 の途中で、利用者から「Slint / SSH の実装は rmemo (`/home/chiba/git/rmemo`) を参照する」と指示がありました。rmemo は memo を Rust + Slint で作り直したもので、Ubuntu (Wayland) と Windows 11 で動いています。構成は `memo-core` (GUI 非依存) と `rmemo` (Slint) の 2 crate です。そのため、各方式は rmemo の実装を流用する前提で比べ直しました。試作はすべて scratchpad (リポジトリの外) で行いました。

### U1. SSH の実装 (決定: B、2026-12-10)

| 案 | 内容 | S2 の結果 |
|---|---|---|
| A | 外部の `ssh` コマンドだけ (xviewer の `SSHView` 相当) | パスワード認証ができず、接続も使い回さないので、xviewer と機能に差が出る |
| B | A と、`russh =0.66.1` (暗号は ring) + `russh-sftp =4.0.0`。rmemo の実装をコピーして削る | rmemo の `memo-core` の remote 関連のテスト 141 件が通った。Windows 向けクロス ビルドは ring なら通る (既定の aws-lc-rs は NASM が無くて失敗)。exe は約 10 MB 増える |
| C | A と、`ssh2` (libssh2) | Windows 向けクロス ビルドは通り、exe も小さい。ただしテスト用のサーバーが無いので、実際の sshd が無ければテストできない |

B で rmemo から流用できるもの (`crates/memo-core/src/` の下):
- `sshconfig.rs` (`~/.ssh/config` の自前の解析): Match、`Key=value` 形式、`%h` などの展開に対応している。russh-config は `Key=value` やタブ区切りを無視するので使わない。
- `remote/`
  - 接続の使い回しと、切れたら 1 回だけ張り直す処理 (`mod.rs` の `RemoteManager::call`)。
  - 認証: エージェント → 鍵 → 暗号化した鍵 → パスワード (`auth.rs`)。Windows のエージェントは名前付きパイプ。
  - ProxyJump の多段 (`connect.rs`)。
  - known_hosts のハッシュ形式と SHA256 の指紋 (`hostkey.rs`)。
  - 一覧と読み取り (`fs.rs`)。一覧はリンク先を stat し、壊れたリンクはフォルダでない扱いにする。
  - ワーカー スレッド 1 本の実行器 (`worker.rs`)。
  - 同じプロセスで動くテスト用の SSH / SFTP サーバー (`testkit.rs`)。
- 認証とホスト鍵の問い合わせは `Prompter` トレイトで行う。これを xviewer の `NeedPassword` / `UnknownHostKey` (Interaction) に結び付ける。

B で足すもの:
- known_hosts を「読むのは `~/.ssh/known_hosts` と専用のもの、書くのは専用のものだけ」にする。rmemo は `~/.ssh/known_hosts` に書く。
- `Entry.special` の判定 (mode の種別が FIFO などのとき)。
- 取得したファイルをキャッシュに `.part` で書いて置き換える処理。
- ProxyCommand は rmemo も対応していない。ProxyCommand があるときだけ ssh コマンド版 (A) に回す。ProxyJump はライブラリ版で扱える。

推奨は **B** です。理由は 3 つあります。
- rmemo で同じ版が両 OS で動いている。
- testkit を使えば、実際の sshd 無しでテストできる。
- ProxyJump とエージェントまで既にある。

S6 で A を作り、S10 で rmemo からコピーして B を作ります。

### U2. Markdown → HTML のライブラリ (決定: comrak (rmemo の preview を流用)、2026-12-10)

rmemo の `crates/memo-core/src/preview.rs` (comrak。実装が約 775 行、テストが 70 件) は、xviewer の `opener.py` の Markdown 部分を移したものです。代表 10 件と追加 20 件の計 30 件で、xviewer の出力と比べました。

- 行番号の位置と番号は 30 件すべて一致した。
- 差は見た目に影響しないものだけだった。
  - 取り消し線が `<s>` ではなく `<del>` になる。
  - 項目の先頭が生 HTML か Mermaid のとき、改行が 1 つ入る。
  - `javascript:` のリンクは、文字として残さず、中の文字だけにする。どちらも `href` は出ない。

xviewer に合わせるために、rmemo の preview に直すこと (実装で約 50〜100 行):
1. クラス名を `memo-ln` から `xv-ln` に変える。
2. CSP と `<meta` / `<base` の無効化を、text モードにも当てる。rmemo は safe だけ。
3. Mermaid の初期化を `if (window.mermaid)` で守る。
4. head の並びを xviewer に合わせる: charset → base → CSP → script → viewport → title → style。viewport の meta を足す。
5. `<base>` を、ローカルのファイルのときだけ付ける。
6. Mermaid のローカルのパスを `data_dir()/mermaid.min.js` にする。
7. memo-core に依存する部分を外す。

markdown-it (Rust) は試作していません。0.6.1 (2024-07) から更新が止まっていて、インデント コードに元の行の位置 (srcmap) が付かないためです。

推奨は **comrak (rmemo の preview を流用)** です。

### U3. 名前と設定の扱い (決定: A、2026-12-10)

- 案 A: rviewer 専用にする。
  - 設定の場所は `~/.config/rviewer/` (Windows は `%APPDATA%\rviewer\`)、テスト用の環境変数は `RVIEWER_DIR`。
  - app_id は rmemo (`io.github.cbtks.Rmemo`) に倣って `io.github.cbtks.Rviewer` にし、`.desktop` の `StartupWMClass` と揃える。
  - config.json の形式は xviewer と同じにし、ファイルを写せば使えるようにする。
- 案 B: xviewer と設定を共有する (`~/.config/xviewer/` を読み書きする)。

推奨は **A** です。両方を入れても互いに壊さないためです。

### U4. 「同等」の範囲 (決定: 推奨どおり、2026-12-10)

- tkinter の都合で生まれた細かな挙動は、Slint に合わせて変えてよいことにしたい。例: ブランチ一覧で ← を押すと親の行へ移る、選び直しても開き直さない。
- 推奨: 正とするのは、xviewer の README に書かれた使い方と、#14 / #16 の完了条件。キー操作は、Slint の自前のツリーで同じ結果になるように作る。
- S2 で分かった、xviewer と変えざるを得ない点:
  - Wayland ではウィンドウの位置を取得も設定もできない。そのため大きさだけを保存する (rmemo と同じ)。X11 と Windows でも位置は保存しない。両方の OS で同じ動きにするという rmemo の流儀に合わせるためです。
  - Linux の Slint のメニューはチェック印を描かない。そのため rmemo と同じく、ラベルに `✓` / `●` を付ける。

### U5. PR の分け方 (決定: B、2026-12-10)

- 案 A: この issue で PR を 1 つ出す。
- 案 B: 節目ごとに PR を分ける。例: (1) 土台と非 UI のモジュール (S3-S10)、(2) UI (S11-S14)。
- 推奨は **B** です。差分が数千行になり、1 つの PR ではレビューが難しいためです。B にする場合は、S19 の PR 発行を節目ごとに繰り返し、最後の PR にだけ `Closes #1` を付けます。

### U6. crate の構成と、rmemo のコードの持ち方 (決定: 2 crate のワークスペース、rmemo のコードはコピー、2026-12-10)

- 構成
  - 案 A: rmemo と同じ 2 crate のワークスペースにする。`crates/rviewer-core` (GUI 非依存、Slint を使わない) と `crates/rviewer` (Slint の UI と実行ファイル)。
  - 案 B: 1 つの crate を lib と bin に分ける (初版の計画)。
  - 推奨は **A** です。rmemo と同じ形にすると、コピーしたコードと流儀 (CLAUDE.md、Makefile、CI) をそのまま移せるためです。core 側を画面なしでテストするという決まりも、crate の境界で守られます。
- rmemo のコード (sshconfig、remote、testkit、preview、osdep の Env / Os) の持ち方
  - 案 A: rviewer にコピーし、rviewer の都合で削ったり直したりする。コピー元の版 (rmemo のコミット) を CLAUDE.md に記録する。
  - 案 B: rmemo と共有する crate に切り出す。rmemo 側の変更が要る。
  - 推奨は **A** です。B は rmemo のリポジトリを変える必要があり、この issue の範囲を超えるためです。コードを二重に持つことになるので、共有するかどうかは後で別の issue にします。

### U7. フォルダの選択 (決定: A (`rfd`)、2026-12-10)

- 案 A: `rfd` (OS 標準のダイアログ)。Linux は xdg-portal。両 OS でビルドは通った。ただし、ダイアログが出て結果が戻ることまでは確かめていない。
- 案 B: rmemo の自作のダイアログ (`filedialog`) をフォルダ選択用に流用する。rmemo は rfd をやめて自作にした (rmemo の `docs/issue/2/PLANS.md`)。
- 推奨は **A** です。必要なのはローカルのフォルダを 1 つ選ぶことだけで、テキストの入力欄にも直接書けるからです。S13 で実機で動かして、使えなければ B にします。

### R1. Slint のライセンス (決定: (a)、2026-12-10)

- Royalty-free 2.0 の条件は、次のどちらかの帰属表示。
  - (a) 一番上のメニューから開ける About の画面に、`AboutSlint` の部品を出す。
  - (b) バイナリを配る Web ページに、Slint のバッジを出す。
- 推奨は **(a)** です。rmemo と同じく、「rviewer について」に `AboutSlint` を小さく出します。

### S2 で分かった Slint の事実 (計画に反映する)

- **ツリー:** 平らにした `[Row]` の `VecModel` を `ListView` に出し、`FocusScope` で包めば作れた。
  - インデント、開閉の印、↑↓←→ Enter Space、ダブルクリック、選択の追従スクロールが動いた。スクロールは `content-y` で行う。2 つのツリーでのフォーカスの分離もできた。
  - クリックの処理の中で `set_vec` すると、ダブルクリックが取れなくなる。行数が同じなら `set_row_data` で差分だけを書く。
- **右クリックのメニュー:** `ContextMenuArea`、または `TouchArea.pointer-event` + `PopupWindow` で作れた。
- **分割ペイン:** 自作の `Splitter` で作れた。ドラッグは `pos + (mouse-x - pressed-x)` の増分で足す。
- **MenuBar**
  - Linux では、Slint が窓の中に描く (約 40px)。Windows ではネイティブのメニューになる。
  - rmemo はメニューにアクセラレータを登録せず、キーを自前のキー処理で受けている。Windows では femtovg とネイティブのメニューの組み合わせで黒い帯が出るので、rmemo の `winos::fit_frame_to_menu` の対策が要る見込み。
- **app_id:** `slint::set_xdg_app_id()` で付く。X11 の WM_CLASS で確かめた。Wayland では未確認。
- **HWND:** winit 経由で取れる (rmemo の `winos.rs`)。DWM の呼び出しは Windows 向けのビルドが通った。
- **別スレッドの結果:** `invoke_from_event_loop` で UI に戻せた。
- **パスワードの欄:** `LineEdit` の `input-type: InputType.password` で伏せ字になった。
- **モーダル:** 窓の中に膜を張る形にする (rmemo の `dialog.slint`)。膜ではキーは止まらないので、モーダルの間はキーを自分で止める。
- **ビルド**
  - Linux のビルドで足りないシステムのパッケージは無かった。
  - debug ビルドは `[profile.dev] debug = 0` にしないと、target が 7 GB を超える。
  - release の exe は約 23〜24 MB (strip 後、SSH 抜き)。
  - Wayland の窓の見出しで日本語が化けるのを防ぐため、rmemo の `[patch.crates-io] crossfont` (`third_party/crossfont`) の差し替えも持ってくる。
- **版の固定:** Slint と `i-slint-backend-testing` は `=1.19.1` に固定する。画面なしのテストができる。

### 方式に関わる固定の選択 (比較不要)

- git は xviewer と同じく `git` コマンドを `std::process::Command` で呼ぶ。`gix` / `git2` では部分 clone (`--filter=blob:none`) と credential helper を同じように扱えない。
- 外部ライブラリの候補 (S3 で入れる)。rmemo と同じものは同じ版にし、Slint と russh は `=` で固定する。
  - 設定: `serde` / `serde_json`
  - 場所: rmemo の `osdep` (Os / Env を引数に取り、両 OS の動きを Linux 上でテストする)
  - 文字コード: `encoding_rs`
  - 一時ファイル: `tempfile`
  - ハッシュ: `sha1`
  - id: `uuid`
  - コマンドの分解: `shlex`
  - クリップボード: `arboard`
  - フォルダの選択: U7 で決める
  - ブラウザと関連付けアプリ: rmemo の `osdep` の URL を開く処理に合わせる
  - nonce: `getrandom`
  - Windows のレジストリと DWM: rmemo と同じ `windows-sys`
  - コマンドのタイムアウト: `wait-timeout`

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
- SSH: ライブラリ版 (パスワード、ホスト鍵の確認、接続の使い回し、ProxyJump)。ProxyCommand のあるホストは ssh コマンド版。
- 外観
  - system / light / dark と、system のときの OS への追従。
  - 配色 16 キー (xviewer と同じ値)。
  - Windows のタイトル バーのダーク化。
- 設定
  - config.json (xviewer と同じ形式) の読み書きと正規化。書き込みは一時ファイルから置き換える。
  - ウィンドウの大きさ (位置は保存しない。U4)、分割の位置、最後の場所の保存。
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
- rmemo と共有する crate への切り出し (U6)。rmemo のリポジトリを変える必要があり、この issue の範囲を超えるため。
- ProxyCommand のライブラリ版での扱い。rmemo も対応しておらず、ssh コマンド版に回せば使えるため。
- ウィンドウの位置の保存 (U4)。Wayland で位置を扱えないため。
- 改行を含むリモートのファイル名が `ssh` コマンド版で 2 つに分かれる件 (S17 の指摘)。xviewer と同じ動きで、`ssh` コマンド版は ProxyCommand のホストでしか使わないため。
- git と `ssh` コマンド版の取得にサイズの上限が無く、メモリに読む件 (S17 の指摘)。xviewer と同じ動きのため。
- rmemo から写した `remote::fs::read_bytes` / `MAX_READ_BYTES` / `RemoteError::TooLarge` が使われなくなった件。rmemo のテストとの対応を保つために残した。

## ステップ

### S1. 準備  [x] 完了
- 担当: メイン
- 依存: なし
- 作業:
  - `git switch main && git pull --ff-only`
  - `git switch -c feature/issue1-rust-rewrite`
  - `docs/issue/1/PLANS.md` をコミットする (`issue #1 の対応計画を追加 (#1)`)。
- 完了条件: `git status` がクリーンで、`feature/issue1-rust-rewrite` にいる。

### S2. 方式の試作と決定  [x] 完了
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
  2. U2 の比較: rmemo の preview (comrak) と xviewer の出力を比べる (利用者の指示で rmemo を参照)。
  3. U1 の比較: rmemo の remote (russh + russh-sftp) の調査と、Windows 向けのクロス ビルドの確認。
  4. 結果を「方式」に書き、決定を求める。
- ⏸ 利用者確認: U1-U7 と R1。2026-12-10 に、すべて推奨どおりと決まった。
- 完了条件: U1-U7 と R1 がすべて「決定」になり、PLANS.md をコミットした。

### S3. プロジェクトの土台  [x] 完了
- 担当: general-purpose
- 依存: S2
- 対象: `Cargo.toml` (ワークスペース)、`crates/rviewer-core/`、`crates/rviewer/` (`build.rs`、`src/main.rs`、`ui/app.slint`)、`third_party/crossfont/`、`Makefile`、`CLAUDE.md`、`.gitignore`、`crates/rviewer/assets/icons/`
- 作業:
  - rmemo (`/home/chiba/git/rmemo`、読み取りのみ) の `Cargo.toml`、`crates/*/Cargo.toml`、`Makefile`、`CLAUDE.md`、`.github/workflows/ci.yml` を読み、同じ形でワークスペースを作る。
    - `[workspace]` の members は `crates/rviewer-core` と `crates/rviewer`。edition、license (MIT)、resolver は rmemo に合わせる。
    - `[patch.crates-io] crossfont` と `third_party/crossfont` を rmemo から写す (Wayland の窓の見出しの日本語対策)。
    - `[profile.dev] debug = 0` を入れる (debug の target が 7 GB を超えるため)。
  - `crates/rviewer-core`: GUI 非依存の lib。Slint に依存しない。空のモジュール構成と、rmemo の `memo-core::osdep` (Os / Env) を写したものを置く。コピー元の rmemo のコミットを CLAUDE.md に書く。
  - `crates/rviewer`: bin。`slint =1.19.1` と `slint-build`、dev-dependency に `i-slint-backend-testing =1.19.1`。features は rmemo と同じ (`unstable-winit-030` など)。空のウィンドウを出す。
    - `src/main.rs` に `#![cfg_attr(windows, windows_subsystem = "windows")]` を付ける。
    - `slint::set_xdg_app_id("io.github.cbtks.Rviewer")` を、ウィンドウを作った後、表示の前に呼ぶ。
  - 「方式」の固定の選択に挙げたクレートのうち、S4 以降ですぐ使うものを入れる。rmemo と同じクレートは同じ版にする。
  - xviewer の `xviewer/icons/*` を `crates/rviewer/assets/icons/` に写し、名前を rviewer に変える。
  - Makefile のターゲットは rmemo に合わせる: `build` / `run` / `test` / `lint` / `check-windows` / `install` / `uninstall`。
    - `install` は rmemo の形に合わせ、`$(PREFIX)/bin/rviewer`、`.desktop` (`StartupWMClass=io.github.cbtks.Rviewer`)、hicolor のアイコンを入れる。
  - rviewer の `CLAUDE.md` を、rmemo の CLAUDE.md の構成で書く。
    - 内容は、コマンド、実際のデータに触れない (`RVIEWER_DIR`、`~/.ssh` に触れない)、流儀、crate の構成。
    - 守ることには、xviewer の CLAUDE.md の「守ること」を Rust に置き換えたものも入れる。例: core は Slint に依存しない、View のパスの決まり、外部コマンドの決まり、UI スレッドの決まり。
  - CI は非スコープなので作らない。
- 完了条件: `make build`、`make test`、`make lint`、`make check-windows` がすべて通る。`RVIEWER_DIR=$(mktemp -d) make run` で空のウィンドウが出る (メインが目で見て確かめる)。

### S4. proc と config  [x] 完了
- 担当: general-purpose
- 依存: S3
- 対象: `crates/rviewer-core/src/proc.rs`、`crates/rviewer-core/src/config.rs`
- 作業:
  - proc
    - `run(args, env, timeout)`: stdin は null。既定のタイムアウトは 120 秒。Windows では `CREATE_NO_WINDOW` を付ける。
    - `BackendError` は日本語のメッセージを持つ。
    - `Interaction` は列挙型で、`NeedPassword { retry }` と `UnknownHostKey { host, key_type, fingerprint }` を持つ。
    - 外部プロセスを切り離して起動する `spawn_detached`。
  - config
    - xviewer の `config.py` の項目、既定値、正規化を serde で寛容に読む。
      - 型が違う値は既定値に戻す。
      - `resources` の要素が不正なら飛ばす。xviewer が捕まえていない AttributeError の件も、ここでは寛容に扱う。
    - `geometry` は大きさ (`WxH`) だけを読み書きする。xviewer の `WxH+X+Y` を読んだときは位置を捨てる (U4)。
    - 書き込みは一時ファイルからの rename にする。
    - `config_dir` / `cache_dir` / `data_dir` は、Linux は XDG、Windows は `APPDATA` / `LOCALAPPDATA` の下の `rviewer`。`RVIEWER_DIR` で上書きできるようにする。OS と環境は osdep の Os / Env を引数に取り、Windows の動きも Linux 上でテストする。
  - テスト
    - xviewer の `tests/test_config.py` の約 16 件を同じ内容で移す。
    - proc は、タイムアウト、終了コードが 0 でないとき、コマンドが無いときを確かめる。
- 完了条件: `cargo test -p rviewer-core config::` と `cargo test -p rviewer-core proc::` が PASS。`make lint` が通る。

### S5. appearance  [x] 完了
- 担当: general-purpose
- 依存: S4
- 対象: `crates/rviewer-core/src/appearance.rs`
- 作業:
  - rmemo の `memo-core::theme` を読み、使える部分は合わせる。
  - `normalize_appearance`、`resolve_dark`、`palette` (LIGHT / DARK の 16 キー。値は xviewer の `appearance.py` と同じ)。
  - `system_prefers_dark`
    - Windows はレジストリの `AppsUseLightTheme`。
    - Linux は `GTK_THEME`、`gsettings get ... color-scheme`、`gtk-theme` の順に見る。gsettings のタイムアウトは 2 秒。判定できなければ `None`。
    - 判定の入力 (環境変数、コマンドの結果、レジストリ) は差し替えられる形にする。
  - テスト: xviewer の `tests/test_appearance.py` の約 12 件を移す。
- 完了条件: `cargo test -p rviewer-core appearance::` が PASS。

### S6. backends (View、Local、ssh コマンド)  [x] 完了
- 担当: general-purpose
- 依存: S4
- 対象: `crates/rviewer-core/src/backends.rs`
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
  - `SshCmdView` (ProxyCommand のあるホストと、`RVIEWER_SSH=openssh` のときに使う。S10 参照)
    - 引数は `ssh -o BatchMode=yes -o ConnectTimeout=15 [-p port] -- host <cmd>`。
    - 一覧は `ls -1ApL` で取り、取得は `cat` で行う。
    - リモートのパスは `_remote_quote` 相当で引用する (`~` を `"$HOME"` にする)。
  - テスト: xviewer の `tests/test_backends.py` の 7 件を移す。ssh はコマンドの引数列と出力の解釈を確かめ、実機には繋がない。
- 完了条件: `cargo test -p rviewer-core backends::` が PASS。

### S7. gitrepo と GitView  [x] 完了
- 担当: general-purpose
- 依存: S6
- 対象: `crates/rviewer-core/src/gitrepo.rs`、`crates/rviewer-core/src/backends.rs`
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
- 完了条件: `cargo test -p rviewer-core gitrepo::` と `cargo test -p rviewer-core backends::` が PASS。

### S8. opener (テキスト判定、memo、関連付けアプリ)  [x] 完了
- 担当: general-purpose
- 依存: S6
- 対象: `crates/rviewer-core/src/opener.rs`
- 作業:
  - テキスト判定
    - `TEXT_EXTS` / `TEXT_NAMES` / `BINARY_EXTS` は xviewer と同じ一覧にする。
    - `looks_like_text`: 先頭 8192 バイトを見る。BOM、NUL、utf-8 → cp932 → euc-jp (`encoding_rs`) の順で、末尾の 4 バイトは落とす。
    - `decode_text`。
  - 開く処理
    - memo コマンドの組み立て。分解は Linux が POSIX の shlex、Windows がクォートを外す。`{file}` を置き換え、無ければ末尾に足す。
    - コマンドが見つからなければ、Windows はメモ帳、Linux は関連付けアプリで開く。
    - `open_with_default`: rmemo の osdep の URL を開く処理に合わせる。
    - `open_file` が、Markdown、テキスト、それ以外に振り分ける。Markdown の変換は S9。
    - 起動の部分は差し替えられる形にする。
  - テスト: xviewer の `tests/test_opener.py` のうち、テキスト判定、memo、関連付けアプリ、振り分けの部分を移す。
- 完了条件: `cargo test -p rviewer-core opener::` が PASS。

### S9. Markdown → HTML (rmemo の preview を流用)  [x] 完了
- 担当: general-purpose
- 依存: S8
- 対象: `crates/rviewer-core/src/preview.rs`
- 作業:
  - rmemo の `crates/memo-core/src/preview.rs` を、実装とテストごと写す。memo-core に依存する部分 (location、storage の HtmlMode など) は rviewer-core の型に置き換える。
  - xviewer に合わせて直す (「方式 U2」の 1〜7)。
    - クラス名を `xv-ln` / `xv-ln-block` にする。
    - CSP と `<meta` / `<base` の無効化を text モードにも当てる (`mode != Raw`)。
    - Mermaid の初期化を `if (window.mermaid)` で守る。
    - head の並びを charset → base → CSP → script → viewport → title → style にし、viewport の meta を足す。
    - `<base>` はローカルのファイルのときだけ付ける (`Option`)。
    - Mermaid のローカルのパスを `data_dir()/mermaid.min.js` にする。CDN は jsDelivr の mermaid@11.4.1 と xviewer と同じ sha384 の SRI。
  - 出力先は `cache/html/<sha1>/<stem>.html` で、ブラウザで開く。失敗したら関連付けアプリで開く。opener の `open_file` から呼ぶ。
  - テスト
    - rmemo のテスト 70 件を、上の直しに合わせて直す。
    - xviewer の `tests/test_opener.py` の Markdown の部分で、rmemo のテストに無いものを足す。少なくとも `test_mermaid_initialize_guarded`、`test_markdown_no_base_without_base_dir`、text モードの CSP、head の並び。
    - 取り消し線の `<del>`、項目内の改行、`javascript:` のリンクの描き方の違いは、xviewer との違いとして許容し、進捗ログに書く。
- 完了条件: `cargo test -p rviewer-core preview::` が PASS。CSP、head の並び、`<meta` / `<base` の無効化、nonce の件は、xviewer と同じ判定で PASS。

### S10. SSH のライブラリ版 (rmemo の remote を流用)  [x] 完了
- 担当: general-purpose
- 依存: S6
- 対象: `crates/rviewer-core/src/sshconfig.rs`、`crates/rviewer-core/src/remote/`
- 作業:
  - rmemo の `crates/memo-core/src/sshconfig.rs` と `remote/{mod,connect,auth,hostkey,fs,worker,testkit}.rs` を写す。`russh =0.66.1` (default-features を切って ring) と `russh-sftp =4.0.0` は rmemo と同じ指定にする。testkit は feature `testkit` にする。
  - rviewer に要らないもの (書き込み、`atomic_write`、Document への依存、保護操作など) を削る。
  - 直すこと
    - known_hosts: 読むのは `~/.ssh/known_hosts` と専用の `config_dir()/known_hosts`。書くのは専用のものだけ。
    - `Prompter` を `Interaction` に結び付ける。パスワードはメモリにだけ持ち、失敗したら捨てて `NeedPassword { retry }`。未知の鍵は `UnknownHostKey` (指紋は `SHA256:<base64>`)。
    - 一覧の `Entry.special`: mode の種別が FIFO / ソケット / デバイスのとき。
    - 取得はキャッシュに `.part` で書いて置き換える (backends の `store`)。読み取りの上限は rmemo の 20 MB をそのまま使う。
    - `~` は `fs::home` で解く。タイムアウトは接続 15 秒、認証 20 秒にする。
  - `SshLibView` を backends に足す。`ssh_view()` の選び方は次のとおり。
    - `RVIEWER_SSH=openssh` のとき、または `~/.ssh/config` に ProxyCommand があるときは `SshCmdView`。
    - それ以外は `SshLibView`。ProxyJump はライブラリ版で扱う。
  - リソースの編集・削除と終了で、接続とパスワードを捨てる (`drop` / `close_all`)。
  - テスト
    - rmemo の remote と sshconfig のテストのうち、残した機能のもの。
    - xviewer の `tests/test_sshconn.py` の 4 件を、testkit のサーバーで移す。
    - 一覧 (リンク先がフォルダのリンク、壊れたリンク)、専用の known_hosts への書き込み、ProxyCommand で ssh コマンド版に回ること。
    - `~/.ssh` と本物の ssh-agent に触れない (rmemo の CLAUDE.md と同じ決まり)。
- 完了条件: `cargo test -p rviewer-core --features testkit remote` と `cargo test -p rviewer-core sshconfig::` が PASS。`make check-windows` が通る。

### S11. UI のモデル層 (状態機械)  [x] 完了
- 担当: general-purpose
- 依存: S5、S7、S9、S10
- 対象: `crates/rviewer-core/src/model/` (Slint に依存しない)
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
    - 行の変化を「同じ行数なら行ごとの書き換え、変わるなら差し替え」の形で UI 側に渡せるようにする (S2: クリックの処理の中で `set_vec` するとダブルクリックが取れない)。
  - キー処理: ↑↓←→ Enter Space、F5、Ctrl+N、Ctrl+Q をモデル側で解釈する。rmemo の `keymap` と同じく、メニューにアクセラレータを登録せず、キーはここだけで処理する。
  - 非同期の実行
    - 処理は別スレッドで実行し、結果をメッセージでモデルに戻す。
    - 世代番号で古い結果を捨てる。
    - `Interaction` を受けたら、利用者に尋ねる要求を出し、答えを受けて同じ処理をやり直す。
  - テスト
    - xviewer の `tests/test_gui.py` の約 35 件のうち、状態遷移に関わるものをモデル層のテストとして移す。
      - ローカルの閲覧と場所の戻し、git のブランチからツリー。
      - #14 の開閉 5 件、#16 の取り直し 8 件、F5 の 2 件。
    - git は `file://`、ssh は偽の View を使う。
- 完了条件: `cargo test -p rviewer-core model::` が PASS。

### S12. UI (Slint): メイン ウィンドウ  [x] 完了
- 担当: general-purpose
- 依存: S11
- 対象: `crates/rviewer/ui/*.slint`、`crates/rviewer/src/`
- 作業:
  - 画面
    - メニュー バー: ファイル / 表示 / 設定 / ヘルプ。項目は xviewer と同じ。
      - キーはラベルに併記するだけで、アクセラレータは登録しない (rmemo の `menu.rs` と同じ)。
      - チェックとラジオは、ラベルに `✓` / `●` を付けて表す (Linux の Slint のメニューが印を描かないため)。
      - Windows では rmemo の `winos::fit_frame_to_menu` の対策を入れる。
    - 自作の分割ペインの左に、ボタン列 (追加 / 編集 / 削除 / ↑ / ↓) とリソースのツリー。
    - 分割ペインの右に、場所の表示とファイル ツリー。
    - ステータス バー。エラーはエラー色で出す。処理中は待ちカーソル。
  - ツリーの部品: S2 の試作 (`/tmp/claude-1000/s/101604924707/scratchpad/slint-proto/ui/app.slint` の `Tree`。消えていれば PLANS.md の「S2 で分かった Slint の事実」から作る) をもとに、2 つのツリーで同じ部品を使う。アイコン (folder / file / markdown / branch / repo / remote / special) を描く。
  - 右クリックのメニュー (`ContextMenuArea`)
    - git リソースの行だけに「ブランチ一覧を更新」を出す。
    - ファイルの行に「開く」「パスをコピー」を出す。コピーは `arboard`。
  - S11 のモデルと結ぶ。別スレッドの結果は `invoke_from_event_loop` で UI に戻す。
  - UI の結合テスト (`i-slint-backend-testing` で画面を出さずに動かす): 起動、ローカル リソースの表示、ファイルを開く要求の 3 件。
- 完了条件: `make build` と `make test` が通る。`RVIEWER_DIR=$(mktemp -d) make run` で、ローカル リソースと `file://` の git リソースの閲覧、ファイルを開く操作、F5 ができる。メインが目で見て確かめ、結果を進捗ログに書く。

### S13. UI (Slint): ダイアログ  [x] 完了
- 担当: general-purpose
- 依存: S12
- 対象: `crates/rviewer/ui/dialogs.slint`、`crates/rviewer/src/dialogs.rs`
- 作業:
  - ダイアログは rmemo の `dialog.slint` と同じく、窓の中に膜を張る形にする。開いている間は、下のツリーにキーを渡さない。
  - リソースの追加と編集
    - 種別のラジオで入力欄を切り替える。表示名を自動で決める (`default_name`)。git の URL の判定を出す。
    - 「参照...」でフォルダを選ぶ (`rfd`、Linux は xdg-portal)。`rfd` は別スレッドで呼び、結果を `invoke_from_event_loop` で戻す。
    - 入力エラーの表示。local のフォルダが無いときは「このまま登録しますか?」と確かめる。
    - Enter で OK、Esc で取り消す。
  - 編集で接続先が変わったときは、記憶した場所と、SSH の接続とパスワードを捨てる。
  - 削除の確認。文言は「一覧から削除しますか? (ファイルそのものは削除しません)」。
  - パスワードの入力 (伏せ字)。再入力のときは文言を変える。
  - ホスト鍵の確認 (指紋と種類を出す)。
  - 「テキストを開くコマンド...」の入力。空なら無視する。
  - 「rviewer について」。バージョンと、`AboutSlint` (rmemo の `subwindows.slint` と同じ大きさ) を出す。
  - エラーのダイアログ。
  - 文言は xviewer と同じにする (`xviewer` の部分は `rviewer` に変える)。
- 完了条件: `make test` が通る。`make run` で各ダイアログを開き、OK と取り消しの両方を試す。「参照...」でフォルダを選んで結果が欄に入ることも確かめる (U7。入らなければ利用者に報告し、rmemo の自作ダイアログへの切り替えを相談する)。結果をメインが進捗ログに書く。

### S14. UI (Slint): 外観、ウィンドウ、設定の保存  [x] 完了
- 担当: general-purpose
- 依存: S13
- 対象: `crates/rviewer/ui/theme.slint`、`crates/rviewer/src/` (外観、ウィンドウ、保存)
- 作業:
  - 外観
    - パレットを Slint の `global` に入れる。system / light / dark はメニューから選び、すぐに切り替える。
    - system のときは 2 秒ごとに別スレッドで OS の明暗を調べる。判定できなければ今の外観を保つ。
    - Windows では、DWM でタイトル バーをダークにする (rmemo の `winos.rs` の方法。属性 20、失敗したら 19)。
  - ウィンドウ
    - 大きさと分割の位置を保存して戻す。既定は 1000x650。位置は保存しない (U4)。大きさは rmemo の `session.rs` と同じく、論理 px で保存し `set_size(LogicalSize)` で戻す。
    - ウィンドウのアイコン。app_id は `io.github.cbtks.Rviewer` で、`.desktop` の `StartupWMClass` と揃える。
  - 保存
    - 場所とメニューの切り替えは 1 秒遅らせてまとめて保存する。
    - リソースの変更は、すぐ保存する。
    - 終了時に保存し、SSH の接続を閉じる。
  - コマンド ライン: `-h` / `--help` と `-V` / `--version`。
- 完了条件: `make test` が通る。`make run` で次を確かめる。
  - 外観の 3 つの切り替え。
  - 終了して起動し直したときに、大きさ、分割、最後の場所が戻る。
  - `PREFIX=<一時ディレクトリ> make install` / `make uninstall` が通る。

### S15. テスト全件と Windows 向けビルド  [x] 完了
- 担当: メイン
- 依存: S14
- 作業: `make check`、`make test`、`make check-windows`
- 完了条件: すべて通る。失敗があれば原因を特定し、該当するステップに戻る。

### S16. 手動確認 (Ubuntu と Windows 11)  [x] 完了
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

### S17. レビュー  [x] 完了
- 担当: メイン (`/code-review`)
- 依存: S16
- 作業: `main` との差分をレビューし、指摘を直すか、採らない理由を記録する。
- 完了条件: 対応していない指摘が無い。直した場合は S15 をやり直し、すべて通る。

### S18. ドキュメント  [x] 完了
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

### S19. PR 発行  [x] 完了
- 担当: メイン
- 依存: S18
- 作業:
  - コミットを整理する (書式は「プロジェクトの流儀」に従う)。
  - push して PR を作成する。
    - 本文は「## 概要」「## 変更内容」「## テスト」の 3 節にする。
    - 最後の PR にだけ `Closes #1` を付ける。
  - U5 の決定 (B) により、PR を 2 つに分ける。
    - PR 1: 土台と UI 以外 (S3〜S10)。S10 が済んだら、S15 (UI 以外の範囲)、S17、S18 (CLAUDE.md) を済ませてから出す。
    - PR 2: UI (S11〜S14) と残りのドキュメント。PR 1 のマージ後に `main` から続ける。こちらにだけ `Closes #1` を付ける。
- ⏸ 利用者確認: push と PR 作成の前に、コミットの一覧と PR 本文の案を見せて承認を得る。
- 完了条件: PR の URL を進捗ログに書いた。

### S20. 後始末  [x] 完了
- 担当: メイン
- 依存: S19
- 作業: 非スコープの項目と、作業中に見つけた別件の不具合を issue にするかを利用者に確かめ、承認されたものを起票する。比較で却下した案は対象外。
- ⏸ 利用者確認: 起票する項目。
- 完了条件: 起票した issue の番号を進捗ログに書いた。

## リスクと未決事項

- R1. Slint のライセンス: 決定済み。Royalty-free 2.0 で、「rviewer について」に `AboutSlint` を出す (S13)。
- R2. Slint の機能の不足: S2 の試作で、ツリー、分割ペイン、右クリック、MenuBar、app_id、HWND はすべて作れると確かめた。残るのは、Wayland での app_id の効き目、Windows の実機での動き (メニューの黒い帯、DWM)。S16 で確かめる。
- R3. Markdown の出力の差: 30 件で行番号は一致した。`<del>`、項目内の改行、`javascript:` のリンクの描き方は違いとして許容する (S9)。
- R4. Windows の確認。この環境では Windows のクロス ビルドまでしか確かめられない。実機の確認は利用者に頼む (S16)。MSVC と GNU のどちらで配るかは、S16 で決める。
- R5. Linux のビルドに要るシステムのパッケージ: S2 で、追加のパッケージ無しでビルドできた。
- R6. 規模。xviewer は本体約 2,700 行とテスト約 170 件。rmemo から写すコード (preview 約 1,850 行、remote と sshconfig と testkit で数千行) が加わる。サブエージェント 1 回で終わらないステップ (S9、S10、S11、S12) は、plans-exec がさらに細かく分けて実行する。
- R7. ファイル名の文字コード。Linux のファイル名は UTF-8 とは限らない。UTF-8 でない名前は lossy で表示し、開けないことにする (S6)。xviewer とは挙動が違う。
- R8. rmemo とのコードの二重管理 (U6)。rmemo 側で直した不具合は、rviewer に手で写す必要がある。コピー元の rmemo のコミットを CLAUDE.md に記録して追えるようにする。
- R9. russh-sftp のエラーの文言。rmemo の `remote::is_dead` は russh-sftp のエラーの文言に頼っている。版を上げるときは確かめ直す (rmemo の CLAUDE.md と同じ注意)。

## 進捗ログ

<!-- plans-exec が追記する。YYYY-MM-DD S<番号>: <結果・判明したこと> -->

- 2026-12-10 S1: `feature/issue1-rust-rewrite` を main (`3df9088`) から作成し、PLANS.md をコミットした。
- 2026-12-10 S2: 利用者の指示で、Slint / SSH の実装は rmemo を参照することにした。scratchpad で Slint の試作 (画面なしのテスト 9 件が PASS、Wayland と X11 で実ウィンドウを確認、Windows 向けのクロス ビルドが通った)、rmemo の preview と xviewer の出力の比較 (30 件で行番号が一致)、rmemo の remote の調査 (テスト 141 件が PASS) を行い、結果を「方式」に書いた。U1-U7 と R1 の決定待ち。
- 2026-12-10 S2: 利用者が U1-U7 と R1 をすべて推奨どおりに決めた。決定に合わせて、スコープと S3〜S14、S19、リスクを直した。
- 2026-12-10 S3: 2 crate のワークスペース、crossfont の差し替え、osdep (rmemo `161e005` から。フォントと改行と runtime_dir を削り、`RVIEWER_DIR` と `cache_dir` にした)、空のウィンドウ、Makefile、`.desktop`、アイコン、CLAUDE.md を作った。`make build` / `make test` (11 件) / `make lint` / `make check-windows` が通り、X11 で窓が出て WM_CLASS が `io.github.cbtks.Rviewer` になることを `xprop` で確かめた。`PREFIX` を一時ディレクトリにした `make install` / `make uninstall` も通った。未使用の依存は cargo が警告するので、計画と違い、クレートは使う各ステップで足すことにした (版は rmemo に合わせる)。
- 2026-12-10 S4: proc (`run`、`spawn_detached`、`BackendError`、`Interaction`、両方をまとめる `Failure`) と config (xviewer の test_config.py の全件を移した。config 18 件、proc 12 件) を作った。osdep の `data_dir` (rmemo では設定の場所) を `config_dir` に改名し、xviewer と同じく設定 / キャッシュ / データの 3 つにした (Windows のキャッシュは `%LOCALAPPDATA%\rviewer\cache`)。xviewer との違い: `locations` の保存順がキーの順になる、`WxH` の形でない geometry は空にする。config が使う `normalize_appearance` だけを `appearance.rs` に先に置いた。
- 2026-12-10 S5: 外観の判定と配色を作った (xviewer の test_appearance.py の全 11 件を移した)。配色は計画の「16 キー」ではなく、xviewer の実際の 17 キー。判定の入力は `SystemProbe` で差し替え、Windows の分岐も Linux 上でテストする。レジストリは `windows-sys` 0.61 で読む。
- 2026-12-10 S6: View トレイト、LocalView、SshCmdView、`check_rel` / `store` / `files_dir` などを作った (xviewer の test_backends.py の 7 件と追加 4 件)。`make_view` と `LocalView::new` は Os / Env を引数に取る。git は S7 で足す (`TODO(S7)`)。S5 と S6 は並行で実行し、テスト全件 (core 61 件)、`make lint`、`make check-windows` が通った。
- 2026-12-10 S7: gitrepo (`parse_url`、`Repo` の ls-remote / 部分 clone / fetch / ls-tree / cat-file) と GitView を作った (xviewer の test_gitrepo.py を全件と追加 4 件。git のテストは `file://` で、利用者の git の設定から切り離した)。xviewer と違い、clone に失敗したら `.part` の残骸を消す。
- 2026-12-10 S8: opener (テキスト判定、memo コマンド、関連付けアプリ、`open_file` の振り分け) を作った (18 件)。起動は `Launcher` トレイトで差し替える。memo コマンドの分解は Python の `shlex.split` に合わせて自前で書いた (shlex クレートは使わない)。Markdown はまだ memo に渡す (`TODO(S9)`)。S7 と S8 は並行で実行し、テスト全件 (core 88 件)、`make lint`、`make check-windows` が通った。
- 2026-12-10 S9: rmemo の preview (comrak) を写し、U2 の 1〜7 を直した (preview 81 件、opener 24 件)。xviewer と同じ入力の 186 文書のうち 164 が完全に一致し、残りは許容した 3 点 (`<del>`、項目内の改行、`javascript:` のリンク) と、text モードで HTML に見える行が段落とつながる場合 (例: `> <!-- c -->\n> text` が xviewer は 1 段落、rviewer は 2 段落) だけ。最後の件は利用者の判断待ち (推奨: 違いとして許容)。対応の無い xviewer のテスト 3 件 (markdown-it-py が無いとき、monkeypatch) は移していない。
- 2026-12-10 S10: rmemo の sshconfig と remote (connect / auth / hostkey / fs / testkit) を写し、rmemo の worker の代わりに、専用スレッド 1 本で同期に呼べる `remote::hub` を作った。known_hosts は 2 つを読み、専用 (0600) にだけ書く。`SshLibView` と `ssh_view()` (ProxyCommand と `RVIEWER_SSH=openssh` は `SshCmdView`、ProxyJump はライブラリ版) を足した。remote 96 件、sshconfig 23 件。暗号化した鍵のパスフレーズは尋ねず、その鍵を飛ばす (xviewer にもパスフレーズの問い合わせは無い)。testkit の SFTP 拒否は russh が時間切れまで待つ。S9 と S10 は並行で実行し、テスト全件 294 件、`make lint`、`make check-windows` が通った。
- 2026-12-10 S15 (PR 1 の分): テスト全件、`make lint`、`make check-windows` が通った。
- 2026-12-10 S17 (PR 1 の分): `/code-review` (high、`main` との差分) の指摘 9 件のうち 7 件を直した (Windows でリモートの名前がキャッシュの外を指す件、同じリソースへの SSH の操作が重なると問い合わせを失う件、読めないリモートのフォルダが空に見える件、一時ファイルの衝突、SshLibView の 20 MB の上限、英語のエラー、配色のコメント)。テスト全件 304 件、`make lint`、`make check-windows` が通った。採らなかった 2 件 (改行を含むリモートのファイル名が `ssh` コマンド版で分かれる、git と `ssh` コマンド版の取得にサイズの上限が無い) は xviewer と同じ動きなので非スコープに足した。`proc::run` の失敗は xviewer と違い「<コマンド> が失敗しました (終了コード N): <stderr>」の前置きが付く。
- 2026-12-10 S18 (PR 1 の分): CLAUDE.md を今の実装に合わせた (モジュールの表、守ること、環境変数、rmemo からコピーしたコードの表)。rviewer crate の rmemo 由来のファイルに、コピー元の先頭のコメントを足した。
- 2026-12-10 S9: 利用者が、text モードで HTML に見える行が段落とつながる場合の違いを、違いとして許容すると決めた。
- 2026-12-10 S19 (PR 1): 利用者が push と PR 1 の作成を承認した。PR 1: https://github.com/cbtks/rviewer/pull/2 。PR 2 (UI) は、PR 1 のマージ後に `main` から続ける。
- 2026-12-10 S19 (PR 1): PR #2 がマージされた (`15f8382`)。PR 2 用に `feature/issue1-ui` を `main` から作った。
- 2026-12-10 S11: `rviewer-core::model` (汎用の平らなツリー、リソース一覧、ファイル ツリー、キー、仕事と `Backend` トレイト、状態機械 `App`) を作った (53 件)。入力 `Input` を受けて `Update` (行の差分 `Patch` / `Replace`、ステータス、待ち、要求、別スレッドの仕事、保存) を返す。時計は `advance(now_ms)` で知らせる。xviewer の test_gui.py の状態遷移の件 (#14 の 5 件、#16 の 8 件、F5 など) を移し、外観・WM_CLASS・メニューの見た目の件は S12〜S14 に回した。U4 で xviewer と変えた動き: 何も選んでいないときの ↑↓ は端を選ぶ、Home / End / PageUp / PageDown を足した、リソース行のダブルクリックは何もしない、「...」と「(読めません)」は選べない、→ は閉じていて子があるときだけ開く、パスワードの文言から「鍵のパスフレーズ」を外した、リソースの削除でも SSH の接続とパスワードを捨てる。テスト全件 (core 357 件)、`make lint`、`make check-windows` が通った。
- 2026-12-10 S12: メイン ウィンドウ (メニュー、ボタン列、分割ペイン、2 つのツリー、場所、ステータス、右クリックのメニュー、クリップボード、終了時の大きさと分割の保存) を作った。core の model は変えていない。画面なしのテスト 17 件。画面なしで描いたスナップショット 5 枚 (起動直後、フォルダを開いた状態、ブランチ一覧、右クリックのメニュー、ダーク) をメインが見て、配置、アイコン、選択の色、ダークの配色を確かめた。実ウィンドウは X11 と Wayland で起動してエラーが無いことまで確かめた。xdotool が無く、実ウィンドウでのクリックは確かめられていない (S16 で確かめる)。ダイアログ系の要求は S13 まで仮の扱い。起動時の大きさと分割の復元、メニューからの外観の切り替えは S14 の分を先に入れた。処理が終わってもステータスが「読み込み中...」のまま残るのは xviewer と同じ。テスト全件、`make lint`、`make check-windows` が通った。
- 2026-12-10 S13: ダイアログ (追加・編集、削除の確認、パスワード、ホスト鍵、テキストを開くコマンド、About と `AboutSlint`、エラー) を窓の中の膜で作った。入力の検証は core の `model::form` (6 件)。画面なしのテスト 13 件を足した (rviewer 32 件、core 363 件)。スナップショット (追加ダイアログ、ホスト鍵、About のライトとダーク) をメインが見て確かめた。xviewer との違い: 入力エラーは別のダイアログでなくダイアログ内の赤字、About は別窓でなく膜。「参照...」(rfd) は、ポータルのダイアログが開くところまで確かめた。フォルダを選んで欄に入るところは人の操作が要るので、S16 で確かめる。キーボードだけでの種別のラジオの切り替えは無い (マウスか Tab)。
- 2026-12-10 S14: 外観の追従 (system のとき 2 秒ごとに別スレッドで判定、判定できなければ保つ。起動時だけ UI スレッドで 1 回読む)、Windows のタイトル バーとメニューのダーク化 (rmemo の `apply_chrome`)、ウィンドウのアイコン、終了時の保存と `close_all`、`-h` / `-V` (Windows は親のコンソールに付けて出す) を作った (rviewer 45 件)。X11 の実窓で、閉じる操作で大きさと分割が config.json に保存され、起動し直すと戻ることを確かめた。`PREFIX` を一時ディレクトリにした `make install` / `make uninstall` が通った。メインが `rviewer -V` / `-h` の出力を確かめた。Windows の実機と、Wayland の実窓での操作は未確認 (S16)。
- 2026-12-10 S15: テスト全件 (rviewer 45 件、core 363 件)、`make lint`、`make check-windows` が通った。
- 2026-12-10 S16: 確認の一覧を `docs/issue/1/CHECKLIST.md` に作った (Ubuntu 17 項目、Windows 8 項目)。Windows 向けの release の exe をクロス ビルドした (`target/x86_64-pc-windows-gnu/release/rviewer.exe`、約 46 MB、Windows に標準の DLL だけを使う)。マウスとキーを実窓に送る道具がこの環境に無いので、Ubuntu の操作の確認も利用者に頼む。
- 2026-12-10 S16 (1 回目の結果): 利用者が CHECKLIST.md に記入した。Ubuntu は U10、U14 以外の 15 項目が OK。U10: CapsLock を Ctrl にしていると CapsLock+Q で終了できない (本当の Ctrl+Q、メニュー、閉じるボタンと、大きさの保存は OK)。rmemo の `winit_hook` の ModifiersChanged の処理を写して直す。U14: `RVIEWER_DIR` に known_hosts ができない。書く場所は `config_dir()/known_hosts` で正しいので、試したホストが `~/.ssh/known_hosts` に載っていて確認が出なかった可能性がある (利用者に確認中)。W1: Windows では窓が黒いまま何も操作できない (クロス ビルドの exe も Windows でビルドした exe も同じ)。W2〜W8 は確かめられていない。Ubuntu 側では原因が分からないので、rmemo に倣ってエラーログ (`error.log`、パニックのフック、`RVIEWER_DEBUG=1` で起動の段階を記録) を足し、利用者に実機で記録を取ってもらう。
- 2026-12-10 S16: U10 の修正 (`winit_hook.rs`、rmemo から写した) と、エラーログ (`errlog.rs`、rmemo から写した。パニックのフック、`RVIEWER_DEBUG=1` で起動の段階、Input の種類、仕事、外観の判定、Windows の API の戻り値) を足した (rviewer 53 件)。Linux で error.log に起動の段階が書かれることを確かめた。Windows 向けの release の exe を作り直し、利用者に記録を取ってもらう。
- 2026-12-10 S16: 利用者の回答。U14 は動きに問題なく、CHECKLIST.md の期待する結果の書き方の誤り (確認が出たときだけ書かれることを書いていなかった) だったので、項目を直して OK にした。W1 の「黒い窓」は、見出しが「rviewer」のアプリの窓で中が真っ黒 (コンソール窓ではない)。error.log の記録を待つ。
- 2026-12-10 S16: W1 の切り分け。新しい exe は、`RVIEWER_DIR` と `RVIEWER_DEBUG=1` を付けても、どちらか一方を外しても、正しく描画された。前回と同じコミット (`d4e224a`) から作り直した exe も正しく描画された。前回の黒い窓は再現せず、一時的な状態によるものと判断した。原因は分からないまま。また起きたら `RVIEWER_DEBUG=1` の error.log で調べる。利用者が W2 以降を確かめる。
- 2026-12-10 S16: 利用者が W1〜W8 (Windows 11) を確かめ、すべて OK。U10 (CapsLock+Q) の修正も確かめた。Ubuntu 17 項目、Windows 8 項目がすべて OK になった。
- 2026-12-10 S17: `/code-review` (high) で PR 2 の差分 (`main...HEAD`) をレビューした。指摘 8 件のうち 7 件を直した (再現するテストを先に書いた。rviewer 56 件、core 368 件)。(1) ツリーの空いた所のクリックで model のフォーカスが変わらない → ツリーの `focus-gained` で `Input::Focus` を送る。(2) 選ばれていない git 行の開閉の印のクリックで閉じたままになる → 選択で一覧が開く行は印で反転させない (xviewer も最終的に開く)。(4) 待ち行列の次のダイアログでフォーカスが取れない → 閉じた後に 0ms の Timer で出す。(5) 捨てた結果の後にステータスが「読み込み中...」のまま → busy が 0 になったら「準備完了」に戻し、「<名前> を開いています...」を上書きしない (xviewer にも同じ問題があった)。(6) 膜の色の直書き → 配色に `scrim` を足した (18 キー)。(7) ポートの検査 → ASCII の数字で 1〜65535 (範囲外の文言は新規)。(8) SSH のフォルダだけの編集で接続とパスワードを捨てる → `kind` / `host` / `port` / `url` が変わったときだけ捨てる。採らなかった指摘: (3) 選ばれている行を選び直すと右が取り直される。Tk 8.6 は同じ選択でも `<<TreeviewSelect>>` を出し、xviewer も取り直す (xviewer の app.py と test_gui.py に記述がある)。失敗後に選び直して取り直す使い方もあるので、xviewer に合わせて今のままにした。
- 2026-12-10 S18 (PR 2 の分): README.md を xviewer の README の構成で書いた (必要なもの、ビルドと起動、使い方とキー、SSH、git、設定とキャッシュの場所、エラー ログ、Markdown の HTML の扱い、xviewer との違い、ライセンス)。CLAUDE.md を実装の結果に合わせた。書いたコマンド、パス、設定項目、キーは実装と突き合わせた。ついでに、errlog.rs の先頭のコメントの Windows のログの場所の誤り (正しくは `%LOCALAPPDATA%\rviewer\error.log`) と、SSH の追加ダイアログのヒント「鍵認証で接続できる必要があります」(ライブラリ版はパスワード認証もできるので削った) を直した。
- 2026-12-11 S19 (PR 2): 利用者の承認を得て `feature/issue1-ui` を push し、PR 2 を作成した: https://github.com/cbtks/rviewer/pull/3 (`Closes #1`)。
- 2026-12-11 S20: 利用者が選んだ 3 件を起票した: #4 (Windows で窓が黒いまま固まることがある)、#5 (CI)、#6 (Windows 向けの配布物)。ほかの範囲外の項目は起票しない。

## 改訂履歴

- 2026-12-10 初版
- 2026-12-10 利用者が承認
- 2026-12-10 S9 の text モードの違いを許容すると決めた (利用者の判断)。
- 2026-12-10 S2 の結果で改訂。利用者の指示により rmemo を参照することにし、論点 U6 (crate の構成とコードの持ち方) と U7 (フォルダの選択) を足した。決定 (すべて推奨どおり) に合わせて、プロジェクトの流儀、スコープ、S3〜S14 (2 crate のワークスペース、rmemo の preview / remote / sshconfig / testkit / osdep の流用、ウィンドウの位置を保存しない、メニューの印をラベルで表す)、S19 (PR を 2 つに分ける)、リスクを書き直した。
