# CLAUDE.md

rviewer は、Python 製のファイルビューア xviewer (cbtks/xviewer) を Rust と Slint で作り直したもの。ローカルのフォルダ、SSH 先、git リポジトリのファイルを閲覧する。「MCP」のリソースは、Claude Code などから頼まれたファイルを開く (issue #41。`docs/issue/41/PLANS.md`)。Ubuntu (Wayland / X11) と Windows 11 で動く。利用者向けの説明は `README.md`。設計の経緯と進捗は `docs/issue/1/PLANS.md`。Windows の配布物 (Microsoft Store 向けの MSIX) の経緯は `docs/issue/6/PLANS.md`。

issue #1 (xviewer の Rust での再実装) の機能は一通りできている。UI に依存しない `rviewer-core` (状態機械の `model` を含む) と、Slint の画面の `rviewer` があり、Ubuntu と Windows 11 の実機で手動の確認を済ませた (一覧は `docs/issue/1/CHECKLIST.md`)。「予定」と書いたものはもう無い。

## コマンド

- ビルド: `make build` (`cargo build --workspace`)。リリース用は `cargo build --release`。
- 実行: `make run` (`cargo run -p rviewer --`)。手動で試すときは `RVIEWER_DIR=$(mktemp -d) make run`。
- テストの全件: `make test` (`cargo test --workspace` と `python3 -B -m unittest discover -s tools/rv`)。画面は開かない。`rv` につなぐテスト (`mcp::rv_tests`) は、Python が無ければ理由を出して飛ばす (環境変数 `CI` があれば失敗)。
- テストの部分実行: `cargo test -p rviewer-core <テスト名の一部>` (例: `cargo test -p rviewer-core osdep::`)。
- 静的確認: `make lint` (`cargo fmt --all --check` と `cargo clippy --workspace --all-targets -- -D warnings`)。コミットの前に通す。
- Windows 向けの確認 (Linux 上): `make check-windows`。`rustup target add x86_64-pc-windows-gnu` が要る。SSH のライブラリ (ring) を入れた後は、mingw のコンパイラ (Ubuntu は `gcc-mingw-w64-x86-64`) も要る。`build.rs` が exe のリソースを作るので、`windres` (同じパッケージと一緒に入る binutils) も要る。実行は実機でしか確かめられない。
- MSIX の作成 (Windows): `powershell -ExecutionPolicy Bypass -File packaging\msix\package.ps1`。`target\dist\rviewer_<版>.0_x64.msix` ができる。`-Run` を付けると、パッケージとして登録して起動する (開発者モードが要る)。外すコマンドは `package.ps1` の先頭のコメント。winapp CLI 0.8.0 と cargo-about 0.9.3 (`cargo install cargo-about --locked --features cli`) が要る。winapp は初回に NuGet から `Microsoft.Windows.SDK.BuildTools` を取得する。
- アイコン (`rviewer.ico`) の作り直し: PNG を変えたら `RVIEWER_UPDATE_ICO=1` を付けて `cargo test -p rviewer ico_`。
- Windows に `make` が無いときは、`Makefile` の中の cargo コマンドを直接実行する。
- 導入と削除: `make install` / `make uninstall`。sudo は使わない。`PREFIX` の既定は `~/.local`。試すときは `PREFIX=$(mktemp -d)` を渡す。
- コマンド `rv` の導入と削除: `make install-rv` / `make uninstall-rv` (`make install` には含めない)。別の `rv` は上書きも削除もしない (見分けるのは、`Makefile` の `RV_MARK` = `rv` の説明の 1 行目)。
- Windows でも `cargo test --workspace` の全件が通る。失敗があれば、新しい不具合として調べる。
- CI (`.github/workflows/ci.yml`): PR と `main` への push で、Ubuntu と Windows の clippy とテスト (`rv` のテストを含む)、Ubuntu の fmt を確かめ、`msix` ジョブが `package.ps1` で MSIX を作る (Windows のリリース ビルドの確認を兼ねる。成果物 `rviewer-msix` は 30 日残り、Store への提出に使う)。winapp CLI と cargo-about の版は、`ci.yml` に SHA-256 と一緒に書いてある。上げるときは両方を直し、`package.ps1`、`README.md`、ここの版もそろえる。`RUSTFLAGS` は設定しない (`crt-static` が効かなくなる)。action はコミットで指定する。
- sudo の要るコマンドは使わない。
- 標準入力を待つコマンド (`cat` や対話シェル) を残さない。
- debug ビルドは `[profile.dev] debug = 0` にしてある。外すと target が 7 GB を超える。

## 実際のデータに触れない

- 設定の場所は `~/.config/rviewer` (Windows は `%APPDATA%\rviewer`)。テストでも手動の確認でも、実際のものに触れない。xviewer の `~/.config/xviewer` にも触れない。
- テストは `RVIEWER_DIR` (または `osdep::Env` の `with("RVIEWER_DIR", ...)`) を一時ディレクトリに向ける。`RVIEWER_DIR` があるとき、設定はその直下、キャッシュはその下の `cache`、データはその下の `data` になる (xviewer の `XVIEWER_DIR` と同じ)。パッケージ版でも `RVIEWER_DIR` が最優先。実際の設定を読み書きするテストを書かない。
- `package.ps1 -Run` の登録を外すと、パッケージ版の設定とキャッシュも消える。Store から入れたものを使っている PC では、同じ場所を使うので気を付ける。
- 手動で試すときも `RVIEWER_DIR=$(mktemp -d) cargo run -p rviewer --` のように隔離する。X11 (`env -u WAYLAND_DISPLAY`) で起動すれば、`xprop` で WM_CLASS を見たり、窓に `WM_DELETE_WINDOW` を送って終了時の保存を確かめたりできる。
- SSH のテストは `~/.ssh` と本物の ssh-agent に触れない。`Env` の `home` を一時ディレクトリにし、`SSH_AUTH_SOCK` を持たせず、エージェントを使わない設定にする。接続先は `remote::testkit` (rmemo から写した、同じプロセスで動くループバックの SSH / SFTP サーバー。feature `testkit`) だけ。手動で SSH を試すときも、利用者の了承が無ければ、一時ディレクトリを `HOME` にする。
- git のテストは、一時ディレクトリに作ったリポジトリを `file://` で使う。ネットワークに触れない。
- `rv` は `~/.claude` (SKILL) と `rv.json` を書く。`rv --install` は `~/.local/bin/rv` も書く。テストや手動の確認では、`HOME`、`RVIEWER_DIR`、`CLAUDE_CONFIG_DIR` を一時ディレクトリに向ける。
- rviewer で MCP のリソースを追加すると `rv --install` が動く。手動で MCP を試すときは、`RVIEWER_DIR` だけでは足りないので、`HOME` (Windows は `USERPROFILE`) と `CLAUDE_CONFIG_DIR` も一時ディレクトリにする。準備を通すテストは、`Env` の `home` を一時ディレクトリにする。SSH は testkit の `ExecMode` で応える。
- 環境変数: `RVIEWER_DIR` (設定の場所)、`RVIEWER_DEBUG=1` (詳しい記録を `error.log` に書く。場所は Linux が `~/.local/share/rviewer/error.log`、Windows が `%LOCALAPPDATA%\rviewer\error.log`。`RVIEWER_DIR` があればその下の `data`)、`RVIEWER_SSH=openssh` (SSH を `ssh` コマンド版 `SshCmdView` にする。既定はライブラリ版 `SshLibView` で、`~/.ssh/config` に ProxyCommand があるホストだけ `ssh` コマンド版)、`SLINT_BACKEND=winit-software` (Slint の環境変数。OpenGL を使わずに描く。窓の中が黒い、白いときの回避策)。

## 流儀

- コミットメッセージは日本語。1 行目は要約で、末尾に `(#1)` のように issue 番号を付ける。2 行目は空行にして、3 行目以降に必要なら詳細を書く。例: `config.json の読み書きを追加 (#1)`
- PR の題は日本語の要約に `(#1)` を付ける。本文は `## 概要` / `## 変更内容` / `## テスト` の 3 節と、末尾の `Closes #<番号>` で作る。計画が `docs/issue/<番号>/PLANS.md` にあると書く。
- push と PR の作成の前には、利用者の承認を得る。
- 画面の文言、エラー メッセージ、コメント、ドキュメントは日本語。
- 利用者向けの文書と画面の文言では「写し」でなく「複製」と書く (「写し」は口語のため)。動詞は「写す」でなく「コピーする」か「複製する」。
- 機能を変えたら、「rviewer について」に出す説明 (`crates/rviewer-core/src/help.md`) も直す。
- ダイアログは窓の中の膜で作る。開いている間は、下のツリーやメニューに入力を渡さない。入力欄は `if` の中で `take-focus` により初期フォーカスを取る。
- ロジックは GUI に依存しない `rviewer-core` に置き、画面なしでテストする。`rviewer` は、状態を Slint に映して、入力を `rviewer-core` に渡す層にする。
- OS ごとの値 (設定、キャッシュ、データの場所) は `rviewer-core::osdep` に集める。`Os` と `Env` を引数に取る形にして、どちらの OS の動きも Linux 上でテストする。
- 動きの OS 差は作らない。両方の OS で同じにする。例外: ウィンドウの位置の復元は Windows と X11 だけ (Wayland では、アプリが位置を取ることも決めることもできない。`docs/issue/19/PLANS.md`)。
- Slint は `Cargo.toml` で `=1.19.1` に固定し、`i-slint-backend-testing` も同じ版にそろえる。Slint のライセンスは Royalty-free 2.0 で、「バージョン情報」に `AboutSlint` を出して帰属を表示する (`ui/dialogs.slint`)。上げるときは、`unstable-winit-030` の API と、Windows のメニューバー (femtovg との組み合わせ) を確かめる。
- ウィンドウの app_id は `io.github.cbtks.Rviewer`。`slint::set_xdg_app_id` で付け、`data/io.github.cbtks.Rviewer.desktop` の `StartupWMClass` と揃える。変えるときは両方を揃える。
- MSIX のマニフェスト (`packaging/msix/Package.appxmanifest`) の `Identity` の `Name` と `Publisher`、`PublisherDisplayName` は、Partner Center の製品 ID と一致させ、変えない。`Application` の `Id` も、公開の後は変えない。`Name` を変えざるを得ないときは、`osdep` の `OWN_FAMILY_PREFIX` も揃える (揃えないと、パッケージ版の場所を使わなくなる)。
- Store に出す版は、出すたびに上げる。MSIX の版は `Cargo.toml` の版に `.0` を足したもので (`package.ps1` が付ける)、最後の数字 (Revision) は 0、最初の数字は 1 以上にする。`Cargo.toml` を上げたら、マニフェストの `Version` も合わせる。
- MSVC の exe には Visual C++ のランタイムを含める (`.cargo/config.toml` の `crt-static`)。環境変数 `RUSTFLAGS` があると効かない。`package.ps1` は、ランタイムを要求する exe を包まずに止まる。
- 依存ライブラリを足すか上げたら、`package.ps1` を通して、MSIX に入れるライセンスの一覧 (`target\msix\layout\THIRD-PARTY-NOTICES.txt`) を確かめる。`<copyright holders>` のままの項目は、`about.hbs` の先頭に著作権者を書く。
- `rmcp` は `Cargo.toml` で `=3.17.0` に固定する。上げるときは、`mcp::server` の保護の設定 (`Host` はループバックだけ、`Origin` 付きは 403、本文の上限) と、`rv` の要求が通ること (`cargo test -p rviewer-core mcp::`)、ライセンスの一覧を確かめる。
- 保存するもの、通信先、外部に渡すものを変えたら、`PRIVACY.md` (日本語と英語) も直す。Store の掲載文は `packaging/msix/STORE.md`。

## 守ること

xviewer の「守ること」を Rust に置き換えたもの。

- **`rviewer-core` は Slint に依存しない。** 画面なしで単体テストするため。Slint を使うのは `rviewer` だけ。
- **View のパスは「リソースのルートからの相対パス」で、`/` 区切り、ルートは `""`。** 受け取ったら `backends::check_rel` で正規化し、`..` は拒否する。リモートの名前は `\` や `:` を含みうるので、Windows ではキャッシュのパスを作る前に拒否する (キャッシュの外に書かせない)。Windows で長すぎるパスは、`backends::cache_path` がフォルダの部分を `.rviewer-long\<ハッシュ>` に縮める。
- **ssh / git / ファイル取得は UI スレッドで行わない。** 別スレッドに出し、結果は `slint::invoke_from_event_loop` で UI に戻す。UI のオブジェクトを別スレッドから触らない。表示を切り替えたら世代を進め、古い結果は捨てる。
- **利用者の操作が要る失敗 (パスワード、未知のホスト鍵) は、専用のエラーで返す。** UI が尋ねてから同じ処理をやり直す。それ以外の失敗は日本語のメッセージを持つエラーにする。
- **外部コマンドに端末で入力させない。** ssh は `BatchMode=yes`、git は `GIT_TERMINAL_PROMPT=0`。Windows ではコンソール窓を出さないよう `CREATE_NO_WINDOW` を付ける (`proc::run`)。
- **ホスト鍵は rviewer 専用の `known_hosts` (設定ディレクトリ) にだけ書く。** `~/.ssh/known_hosts` は書き換えない。パスワードはメモリ上にだけ持ち、保存しない。
- **MCP の準備で SSH 先で実行するのは、`mcp::setup` の固定の 1 行だけ。** 利用者の入力や設定の値をコマンドに混ぜない。`rv` の中身は標準入力で渡す。
- **MCP の準備で置くのは、`rv`、`rv.json`、SKILL だけ。** 起動時には置かない (利用者が消したものを戻さないため)。`PATH` と Claude Code の設定は変えない。
- **MCP から開くものは、必ず `mcp::policy` を通す (`mcp::open`)。** 頼む側 (`extensions` を含む) は信用しない。`DENIED` は `extensions` より優先する。
- **MCP のトークンは、記録にも画面にも出さない。** rviewer はメモリ上にだけ持つ。
- **`policy::DEFAULT_EXTENSIONS` と `rv` の `DEFAULT_EXTENSIONS` は、順序も含めて同じにする** (`test_rv.py` が確かめる)。
- git は作業ツリーを作らない。キャッシュに `--bare --filter=blob:none` の clone を置く。git は `git` コマンドを `std::process::Command` で呼ぶ。
- **Markdown の HTML で実行してよい script は、rviewer が head に置く nonce 付きのもの (mermaid.js と、初期化と図の拡大表示の `MERMAID_JS`) だけ。** CSP の `script-src` は nonce で絞る。body の後に script を置かない。CSP と `<meta` / `<base` の置き換えを外すのは設定が `raw` のときだけ。
- リモートのファイルはキャッシュに元の名前で取り寄せてから開く。閲覧用で、書き戻しはしない。例外: SSH のテキストは、`/ssh:` に対応した xmemo には、取り寄せずに場所だけを渡す (読み書きは xmemo が行う。`docs/issue/37/PLANS.md`)。このほかに rviewer が手元や SSH 先に置くのは、MCP の準備のファイルだけ (`docs/issue/46/PLANS.md`)。
- 色は `appearance::palette()` の配色の表から引き、直接書かない。

## crate の構成

ワークスペースは 2 つの crate。

### `crates/rviewer-core` (GUI に依存しない。Slint を使わない)

| モジュール | 内容 | 状態 |
|---|---|---|
| `osdep` | OS ごとの違い (設定 `config_dir`、キャッシュ `cache_dir`、データ `data_dir` の場所、`~/.ssh`、URL を開く) と、`rv` の設定の場所 `rv_config_path` (`RVIEWER_DIR` があればその直下。無ければ Windows は実際の `%APPDATA%\rviewer` で、パッケージでも振り替え先にしない。Linux は `~/.config/rviewer` で、`XDG_CONFIG_HOME` は見ない)、一時ファイルでの置き換え `replace_file` (保存や取り寄せでは、`tempfile` の `persist` ではなくこれを使う。`persist` は、置き換え先をほかが開いていると Windows で失敗する)。`Os` / `Env`。Windows でパッケージ (MSIX) として動くときは、`Env::from_process()` がファミリ名を取り、3 つの場所を `%LOCALAPPDATA%\Packages\<ファミリ名>\LocalCache\{Roaming,Local}\rviewer` の下にする (AppData への書き込みの振り替え先と同じ。外部のアプリに実在のパスを渡すため)。自分のパッケージ (`cbtks.rviewer_`) のときだけ使う | あり (rmemo から写した) |
| `proc` | 外部コマンドの実行 (端末で入力させない、タイムアウト、Windows の窓を出さない)。標準入力にバイト列を渡し、0 以外の終了も値で返す `run_with_input`。`BackendError`、`Interaction`、両方をまとめる `Failure` | あり |
| `config` | `config.json` の読み書き (xviewer と同じ形式。`geometry` は大きさだけ。位置は rviewer で足した `window_position`。MCP のリソースだけが `mcp_place` を持つ。ポートとトークンは持たない) | あり |
| `placement` | 終了時のウィンドウの位置とディスプレイの構成 (`WindowPosition`)、次の起動で戻してよいかの判定 `restore` (構成が違うか、上端が画面の外なら戻さない) | あり |
| `appearance` | 外観 (system / light / dark) の判定と配色 (18 キー。ダイアログの膜の `scrim` は rviewer で足した)。判定の入力は `SystemProbe` で差し替える | あり |
| `backends` | View (`LocalView`、`SshCmdView`、`SshLibView`、`GitView`)、`make_view`、`ssh_view`、パスの検査、キャッシュへの取り寄せ、xmemo に渡す場所 `remote_location` (`SshLibView` だけ)、先頭だけを読む `read_head`、MCP から開くときの版ごとの写し `SshLibView::fetch_versioned` | あり |
| `gitrepo` | URL の判定、`Repo` (ls-remote、bare の部分 clone、fetch、ls-tree、cat-file) | あり |
| `opener` | テキストの判定、テキストを開くコマンド (既定は `xmemo`)、関連付けアプリ、Markdown をブラウザで開く。関連付けに回さないエディタ起動 `send_to_editor`。xmemo に SSH の場所を渡す `send_location_to_memo`。起動は `Launcher` で差し替える | あり |
| `xmemo` | テキストを開くコマンドが xmemo で、引数の `/ssh:` に対応しているかを、実行せずに調べる (xmemo に版を出力するオプションは無く、何を付けても画面が開く)。ふつうの実行ファイルは中の文言「場所が不正です」(rmemo の `startup.rs`)、Windows の実行エイリアスはリンク先のパッケージの版 (1.1.0.0 より新しいか) で見る。分からなければ未対応とし、写しを開く | あり |
| `preview` | Markdown から HTML を作る (comrak。行番号、Mermaid、text / safe / raw、CSP、nonce) | あり (rmemo から写した) |
| `sshconfig`, `remote` | `~/.ssh/config` の解析、SSH / SFTP (接続の使い回し、認証、ProxyJump、known_hosts)、リモート ポート転送 `remote::forward` (閲覧とは別の、SFTP を開かない接続。ProxyJump は可、ProxyCommand は不可)、コマンドの実行 `remote::exec` (同じく別の接続で、pty は使わない。出力は 64 KB まで。ProxyJump と ProxyCommand の扱いは転送と同じ)、同期に呼ぶための `remote::hub` (`exec_aside` は、閲覧の接続の順番を待たない使い捨ての接続)、testkit | あり (rmemo から写した。`forward` と `hub` は rviewer で作った) |
| `mcp` | MCP のリソース。`policy` (開いてよいかの判定。通信しない。`DEFAULT_EXTENSIONS` と、必ず断る `DENIED`)、`open` (リンクを解決して範囲と種類を確かめて開く)、`rv_config` (`rv.json` を手元か SFTP で読む)、`setup` (準備: 埋め込んだ `rv` を標準入力で Python に渡して `--install` を実行する。手元は子プロセス、SSH は `remote::exec`)、`server` (HTTP の保護と `open_file` のツール。`rmcp` と `hyper`)、`service` (スレッド `rviewer-mcp`、準備、待ち受けと張り直し) | あり |
| `help` | 「rviewer について」に出す機能の説明。文は `help.md` に置いて `include_str!` で埋め込み、`lines()` が行の並びにする。読む記法は見出し (`# `)、箇条書き (`- `)、段落だけで、1 行が 1 項目 (段落を途中で改行しない) | あり |
| `model` | UI の状態機械 (`App`: `Input` を受けて `Update` を返す)、汎用のツリー、リソース一覧、ファイル ツリー、キー、仕事と `Backend` (`SystemBackend` が、xmemo の対応の判定を起動時に 1 回だけ行って覚える)、ダイアログの入力の検証 (`form`)、MCP の状態の見せ方 (`mcp`。`McpPanel`)。「rviewer について」(`Command::Help`。`help` の行を渡す) と「バージョン情報」(`Command::About`)。`App` は、準備が要るリソースの印と、準備の失敗の理由をメモリにだけ持つ (`config.json` には書かない) | あり |

### `crates/rviewer` (Slint の UI と実行ファイル)

状態を Slint に映して、入力を `rviewer-core::model::App` に渡す層。ロジックは置かない。

| ファイル | 内容 |
|---|---|
| `build.rs` | `ui/app.slint` のコンパイル。release 以外では Slint のデバッグ情報を出す (テストの `ElementHandle` に要る)。Windows 向けのときは、`embed-resource` で exe にアイコンとバージョン情報を埋め込む |
| `ui/app.slint` | `MainWindow`: メニュー バー、ボタン列、自作の `Splitter`、2 つのツリー、MCP のリソースの状態 `McpView` (`file-tree` は `if` で囲まず、隠して上に重ねる)、場所の表示、ステータス バー。キーは全体の `FocusScope` だけで受ける |
| `ui/tree.slint` | ツリーの共通部品 (`ListView` + `FocusScope`、行の高さ 22px、開閉の印、アイコン、選択、右クリックの `ContextMenuArea`) |
| `ui/theme.slint`, `src/theme.rs` | 配色 (`Pal`、18 キー) と待ちの状態。色は `appearance::palette()` から入れる |
| `ui/icons.slint` | 16x16 のアイコン (xviewer の図形と色。配色の表に無いので、ここだけ色を直接書く) |
| `src/main.rs` | 起動。Config を読み、`SystemBackend` で `App` を作る。xmemo の対応の判定を別スレッドで始める。`windows_subsystem = "windows"`、app_id |
| `src/shell.rs` | `Input` を `App::handle` に渡し、`Update` を画面に映す。仕事は別スレッドで実行して `invoke_from_event_loop` で戻す。行の差し替え (`Replace`) はクリックの処理の外に後回しにする。ツリーがフォーカスを得たら `Input::Focus` で model に伝える。待ち行列の次のダイアログは、閉じた後に 0ms の `Timer` で出す (同期で出すと初期フォーカスが取れない)。MCP の知らせは `Deps::mcp_sink` で UI スレッドに移して `Input::Mcp` にする (`Input::Startup` は `main.rs` が送る) |
| `src/menu.rs` | メニューの項目。ラベルにキーを併記し、チェックとラジオはラベルの `✓` / `●` で表す。アクセラレータは登録しない |
| `src/keys.rs` | Slint のキーを `model::Key` に変える |
| `src/clipboard.rs` | クリップボード (arboard) |
| `src/session.rs` | ウィンドウの大きさ (`WxH`) の変換 |
| `src/placement.rs` | ウィンドウの位置の取得と復元。`BackendSelector` で winit のハンドラを登録し、窓を作る直前の `resumed` で位置を渡す (作った後に動かすとちらつく)。登録は `MainWindow::new` より前。renderer の名前は指定しない (`SLINT_BACKEND` が効かなくなる)。最大化、最小化、全画面のまま終了したら、前の大きさと位置を残す |
| `src/winos.rs` | Windows 専用の仕上げ: メニューバーの分の窓の高さ (`fit_frame_to_menu`)、タイトル バーとメニューのダーク化 (`apply_chrome`。DWM の属性 20、失敗したら 19。muda 0.21.2 の非公開のメッセージ `MENU_UPDATE_THEME` に頼る)、`-h` / `-V` のための親のコンソールへの接続 (`attach_parent_console`)、画面が消灯から点灯に変わったときの描き直し (`watch_display`。消灯中に OpenGL で描いたものは画面に出ないため。`request_redraw` は前の要求が残っていると何もしないので `InvalidateRect` を使う) |
| `src/render_watch.rs` | 起動の監視と描画の記録 (`docs/issue/4/PLANS.md`)。窓を出して 10 秒の時点で、最初の 1 枚が描かれていないか UI スレッドが応答しないときだけ、`error.log` に 1 回書く。最小化と消灯では書かない。`RVIEWER_DEBUG=1` のときは描画の方式と最初の 1 枚も書く。描いたものが画面に出たかは分からない |
| `src/errlog.rs` | エラーとパニックの記録。標準エラーと `error.log` (`osdep::data_dir` の下) へ追記する (Windows の GUI アプリには標準エラーが無いため)。200KB を超えたら後ろの 100KB に縮める。`RVIEWER_DEBUG=1` のときだけ、起動の段階、`dispatch` の Input の種類 (中身は書かない)、仕事の開始と終わり、外観の判定、xmemo の対応の判定、`winos` の Windows API の戻り値を書く。`install_panic_hook` は `main` の最初に入れる |
| `src/winit_hook.rs` | winit のイベントを Slint より先に見る。`ModifiersChanged` で xkb の Control の状態 (CapsLock を Ctrl にする `caps:ctrl_modifier` を含む) を、Slint に Control の押下として教える |
| `src/cli.rs` | コマンド ライン (`-h` / `--help`、`-V` / `--version`。xviewer と同じく先頭の引数だけを見る) |
| `ui/dialogs.slint`, `src/dialogs.rs` | ダイアログ (追加・編集 (種別に MCP)、削除の確認、パスワード、ホスト鍵、テキストを開くコマンド、「rviewer について」、「バージョン情報」、エラー)。「rviewer について」は機能の説明を縦にスクロールして出し、↑ ↓、PageUp / PageDown / Space、Home / End で送る。「バージョン情報」は版、ライセンス、`AboutSlint`。窓の中に膜を張る形で、値と答えは `Dlg` グローバルでやりとりする。フォルダの選択だけ OS のダイアログ (`rfd`、Linux は xdg-portal) で、`FolderPicker` で差し替える |
| `src/icon_file.rs` | `rviewer.ico` を PNG から作り、検証する (テスト専用) |
| `src/tests.rs` | 画面なしのテスト (`i-slint-backend-testing`)。スナップショットは `RVIEWER_SHOTS=<出力先> cargo test -p rviewer snapshots -- --ignored` |
| `assets/icons/` | アプリのアイコン (`rviewer-*.png`、`rviewer.svg`。xviewer から写した)。`rviewer.ico` は 6 つの PNG から作った、Windows の exe に埋め込むもの |

外観は、system のとき 2 秒ごとに別スレッドで OS の明暗を調べて追従する (`shell.rs`。判定と時計は `Deps` で差し替える)。

## `tools/rv`

Claude Code などが動くコンピューターで、rviewer にファイルを開くよう頼むコマンド。

- `rv` は、Python 3.9 以上の標準ライブラリだけを使う 1 ファイルに保つ (写すだけで使えるように)。SKILL の文章もこの中に持つ。
- `rv --install` は、自分を `~/.local/bin/rv` に置いて、`--init --skill` を実行する。`rv` は `rviewer-core` の `mcp::setup` に `include_str!` で埋め込まれ、rviewer はこれで準備する (`rv` を変えたら rviewer のビルドも変わる)。
- `rv` を見分ける目印は、`rv` の `MARK`、`__doc__` の 1 行目、`Makefile` の `RV_MARK` の 3 つを同じにする。変えると、置いてある `rv` が別物とみなされる。
- `rv --install` を標準入力から実行する Python の 1 行は、`mcp::setup` と `test_rv.py` (`BOOTSTRAP`) にある。両方を揃える。
- `SKILL_TEMPLATE` を変えると、前の版が置いた SKILL は「内容の違う SKILL」になり、準備は失敗と表示される (上書きしない)。
- 先頭の版の確認まで古い Python でも進めるよう、f-string などの新しい構文を使わない。
- テストは `test_rv.py` (`unittest` だけ)。`python3 -B -m unittest discover -s tools/rv`。本物の MCP のサーバーにつなぐテストは `rviewer-core` の `mcp::rv_tests`。
- 要求の形 (`PROTOCOL`、ヘッダー) は `mcp::server` と、`rv.json` の形は `mcp::rv_config` と揃える。
- Claude Code の設定は書き換えない。

## `packaging/msix`

Microsoft Store 向けの MSIX (x64、署名なし。署名は Store が行う)。`target/msix/` は作業用で、コミットしない。

| ファイル | 内容 |
|---|---|
| `Package.appxmanifest` | マニフェスト。言語は、画面に合わせて `ja-JP` だけ。画像の作り方は先頭のコメント |
| `Assets/` | `rviewer.svg` から winapp CLI で作った画像 |
| `about.toml`, `about.hbs` | 依存ライブラリのライセンスの一覧を作る cargo-about の設定とひな形。使ってよいライセンスは `about.toml` の `accepted` だけ |
| `package.ps1` | リリース ビルド、レイアウト (ライセンスの一覧を含む) の作成、MSIX の作成 (`-Run` で登録と起動)。Windows PowerShell 5.1 で読めるよう、BOM 付きの UTF-8 で保存する |
| `STORE.md` | Store の掲載文 (日本語と英語) と、提出の手順の控え |

## `third_party/crossfont`

crossfont 0.9.0 (Apache-2.0) をコピーして、`[patch.crates-io]` で差し替えている。理由: Wayland (GNOME) では winit が sctk-adwaita で窓の枠を自分で描くが、`ab_glyph` は無い文字を別のフォントで補わないので、日本語の窓の見出しが化ける。feature `wayland-csd-adwaita-crossfont` (Linux だけ) で crossfont を使いたいが、sctk-adwaita 0.10 が求める crossfont 0.8 は `fontconfig-sys` 5 に依存し、Slint の fontique は `fontconfig-sys` 6 に依存する。両方が `links = "fontconfig"` を持つので同時には使えない。winit が crossfont 0.9 に対応したら、`third_party/` と `[patch.crates-io]` を外す。

## rmemo からコピーしたコード

rmemo (`/home/chiba/git/rmemo`) からコピーしたコードは、共有せず rviewer で持つ。コピー元のコミットは `161e005241cbf22e742b22aa837f6badd936e476700eb8b8b45ae914ec2fcf07`。コピーしたファイルの先頭のコメントにも、コピー元のパスとコミットを書く。rmemo 側を直したときは、必要なら取り込む。

| rviewer | コピー元 (rmemo) | 変えた点 |
|---|---|---|
| `third_party/crossfont/` | `third_party/crossfont/` | なし (ディレクトリごと) |
| `Cargo.toml` の `[patch.crates-io]` | `Cargo.toml` | `[profile.dev] debug = 0` を足した |
| `Makefile` | `Makefile` | 名前の置き換え。`build` / `check-windows` とアイコンの導入を足した |
| `crates/rviewer-core/src/osdep.rs` | `crates/memo-core/src/osdep.rs` | フォントと改行を削った。`RVIEWER_DIR`、`~/.config/rviewer` にし、`data_dir` を `config_dir` に改名した。`cache_dir` と新しい `data_dir` を足した (xviewer と同じ 3 つの場所)。パッケージ (MSIX) のときの場所を足した。`runtime_dir` を削った。`Env::get` を公開した。一時ファイルでの置き換え `replace_file` と、`rv` の設定の場所 `rv_config_path` を足した |
| `crates/rviewer/src/main.rs`、`build.rs`、`Cargo.toml` | `crates/rmemo/` の同名のファイル | 起動を rviewer の流れに書き直した。`build.rs` はデバッグ情報と、Windows の exe のリソースを足した |
| `crates/rviewer/src/winos.rs` | `crates/rmemo/src/winos.rs` | `fit_frame_to_menu`、`apply_chrome`、`hwnd` に絞った。`attach_parent_console` と `watch_display` を足した。記録は `errlog` へ |
| `crates/rviewer/src/errlog.rs` | `crates/rmemo/src/errlog.rs` | 環境変数を `RVIEWER_DEBUG`、場所を `osdep::data_dir` にした。キーの記録を起動の段階などの `debug` に置き換えた。パニックのフックは元のフックも呼ぶ。時刻にミリ秒を付けた |
| `crates/rviewer/src/winit_hook.rs` | `crates/rmemo/src/winit_hook.rs` | `ModifiersChanged` の処理だけ。IME の処理を削った |
| `crates/rviewer-core/src/preview.rs` | `crates/memo-core/src/preview.rs` | memo-core への依存を外した。xviewer の出力に合わせた (クラス名 `xv-ln`、text にも CSP、Mermaid の初期化の保護、head の並び、viewport、`<base>` はローカルのときだけ、CSS、Mermaid のローカルのパス)。大きな Mermaid の図を窓の幅まで広げ、クリックで拡大表示する (`MERMAID_CSS`、`MERMAID_JS`)。手元のファイルを参照させない指定 (`RenderOptions::local_files` と `csp` の引数) は rviewer だけの変更。これを rmemo に写したときの `MERMAID_JS` の修正 3 点 (拡大表示の書体、生の HTML の図、窓の大きさへの合わせ直し) を、rmemo の `27a7b62` から取り込んだ。入れ子の図を描く対象から外すことと、クリックの揺れを移動とみなさないことは、rviewer だけの変更 |
| `crates/rviewer-core/src/sshconfig.rs` | `crates/memo-core/src/sshconfig.rs` | エラーの文言を日本語にした |
| `crates/rviewer-core/src/remote/` (`mod`、`connect`、`auth`、`hostkey`、`fs`、`testkit`、`tests`) | `crates/memo-core/src/remote/` | 書き込みと worker を削った。known_hosts は 2 つを読み、専用のものにだけ書く。タイムアウトを接続 15 秒、認証 20 秒にした。取得はキャッシュの一時ファイルへ順に書く (上限なし)。`RemoteLocation::to_xmemo` (xmemo の表記にする。規則は rmemo の `location.rs` に合わせる) と `fs::read_head` を足した。`hub.rs`、`hub_tests.rs`、`fs_tests.rs` は rviewer で作った。issue #41 で足したもの (rviewer だけ): `forward.rs`、`forward_tests.rs`、`connect.rs` の `open_link` / `Link` / `ForwardSink` と転送のチャネルの受け入れと拒否、`fs::realpath` と `RemoteStat::is_regular`、`hub` の `exec_aside` と `PromptState::fork`、testkit の転送への対応。issue #46 で足したもの (rviewer だけ): `exec.rs`、`exec_tests.rs`、`testkit.rs` の exec への対応、`forward.rs` の `connect_failure` を `exec` と共通にする変更。ポートの再利用で失敗しうるテスト 2 件の修正を、rmemo の `09d022bc58` から取り込んだ。testkit の `drop_connections` が接続の閉じるまで待つ修正を、rmemo の `aa7a492e27` と `78b91687d3` から取り込んだ (違いは、`open_connections` を減らす `OpenGuard` だけ) |

コピーしたコードを足したら、この表に足す。rmemo の `remote::is_dead` は russh-sftp のエラーの文言に頼っているので、russh / russh-sftp を上げるときは確かめる。
