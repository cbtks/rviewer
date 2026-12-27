# issue #41: リソースの種類に MCP を追加し、Claude Code から頼んだファイルを開く

- 状態: 完了 (2026-12-27) <!-- レビュー待ち | 承認済み (YYYY-MM-DD) | 実行中 | 完了 (YYYY-MM-DD) | 中止 -->
- issue: https://github.com/cbtks/rviewer/issues/41
- ブランチ: `feature/issue41-mcp`
- 作成: 2026-12-26

## 背景と目的

Windows から SSH で Linux に入り、Linux の上の Claude Code で開発している。Claude Code が作った Markdown、テキスト、Excel などを、「XXX を rviewer で表示して」と頼むだけで、Windows のブラウザ、xmemo、Office アプリで見たい。Windows から Linux へは SSH で接続できるが、逆はできない。

次の 3 つを作る。

- **rviewer の「MCP」のリソース**: 追加すると、ローカルかリモート (SSH 先) の 127.0.0.1 でポートが開き、rviewer が MCP の要求を受けてファイルを開く。
- **コマンド `rv`**: Claude Code が動くコンピューターに置く。`rv <ファイル>` で、rviewer に MCP でファイルを開くよう頼む。トークン、ポート、開ける種類は `rv` の設定に持ち、`rv --init` で作る。
- **SKILL**: Claude Code に、表示を頼まれたら `rv` を使うことを教える。

完了条件は issue の「完了の条件」の 12 項目。ただし、登録のコマンド (`claude mcp add`) は `rv --init` と SKILL に置き換える (S1 で issue を直す)。S14 と S16 で 1 つずつ確かめる。

## 現状の調査結果

行番号は `1e39eb8` のもの。`crates/rviewer-core/src/` は `core/`、`crates/rviewer/` は `gui/` と書く。

### リソースと状態機械

- `ResourceType` は `Local` / `Ssh` / `Git` (`core/config.rs:59`)。`Resource` は `kind, name, path, host, port, url, id` (`:96`)。`Debug` を derive している。
- 知らない種類のリソースは、警告を出して読み飛ばし、次の保存で消える (`Config::apply_json`)。
- 種類で分かれる `match`: `kind_label` / `default_name` / `populate` (`core/model/resources.rs:59, 72, 167`)、`form::check` (`core/model/form.rs:65`)、`make_view` (`core/backends.rs:702`)。`app.rs` は `== Git` で分け、それ以外は `show_view` に進む (`on_res_select`、`core/model/app.rs:1034`)。
- `App::new` は起動時に仕事を出さない (`app.rs:342`)。`resource_edited` (`:1140`) は `kind, host, port, url` が変わったときだけ接続を捨てる。
- 仕事 (`Job`) は、終わるまで「読み込み中...」を出す (`submit`、`app.rs:564`)。続くものには使えない。別スレッドから `App` に自発的に知らせる仕組みは無い。
- パスワードと未知のホスト鍵は、`Failure::Interaction` → `App::interact` (`app.rs:730`) → ダイアログ → 答えて仕事をやり直す、の流れ。リソースの `id` で結び付く。

### 開く処理

- `SystemBackend::open_file` (`core/model/job.rs`) が、SSH のテキストの xmemo への受け渡し (#37)、取り寄せ、種類ごとの起動を行い、`OpenedWith` を返す。`View` と相対パスを渡せば使える。
- `check_rel` (`core/backends.rs:84`) は `..` を拒否するが、シンボリック リンクは見ない。`LocalView` も SFTP もリンクをたどる。`remote/fs.rs` には、パスを解決する公開の関数が無い (`canonicalize` はホームを調べるときだけ使う)。
- `opener::text_by_name` (`core/opener.rs`) は `.bat`、`.ps1`、`.vbs`、`.sh`、`.desktop`、`.html` をテキストとみなし、`memo_command` で開く。Windows ではコマンドが無ければメモ帳なので、実行されない。Linux では関連付けられたアプリに回るので、実行されうる。
- 取り寄せは、同じ名前のファイルを置き換える (`persist_to`)。前の写しを Excel が開いていると、Windows では置き換えに失敗しうる。Excel は、フォルダが違っても同じ名前のブックを 2 つ開けない。

### SSH

- russh 0.66.1 に `Handle::tcpip_forward(address, port)`、`cancel_tcpip_forward`、`Handler::server_channel_open_forwarded_tcpip` がある。拒否は `Error::RequestDenied`。`Channel::into_stream()` は `AsyncRead + AsyncWrite`。
- **russh の既定では、サーバーから来た転送のチャネルを受け入れる。** 今の `ClientHandler` (`core/remote/connect.rs:107`) は `check_server_key` だけを実装している。
- `RemoteManager` は、切れたことを次の操作まで気付かず、裏で張り直さない。接続のたびに SFTP も開く (`build`、`connect.rs:360`)。
- `Hub::exec` は終わるまでリソースごとの `op` を握るので、続く処理に使えない (`core/remote/hub.rs:310`)。`PromptState` は `Entry` ごとで、覚えたパスワードは張り直しに使える。
- ProxyCommand のホストは `ssh` コマンド版で、`proc.rs` には続く子プロセスを管理する仕組みが無い。
- `testkit` は転送 (`tcpip_forward`) に応えない。russh の `server::Handler::tcpip_forward` と `channel_open_forwarded_tcpip` で足せる。

### 画面

- ダイアログは `gui/ui/dialogs.slint` と `gui/src/dialogs.rs`。種類は自作の `Radio` 3 つで、`Dlg.f-type` の番号で欄を切り替える (`kind_index` / `index_kind`)。
- 右側は `gui/ui/app.slint` の場所の表示と `file-tree`。`file-tree` は `MainWindow` の関数から参照されるので、`if` で囲めない。
- 読み取り専用で選べる文章の部品は無い。コピーは `Request::CopyToClipboard`。

### MCP のライブラリ (2026-12-26 に試作して確認)

- `rmcp` 3.17.0 は、axum 無しで hyper につなげる。同じ関数で、`TcpListener` と `tokio::io::duplex` の両方に応えられた。
- curl で、MCP 2026-07-28 と、それより古い 4 つの版の要求に応えた。トークン無しは 401、不正な `Origin` は 403。
- 増える crate は最大で 43 (rviewer にすでにあるものを除く)。ライセンスは、すべて `about.toml` の `accepted` で受け入れられる。axum、openssl、aws-lc-rs は入らない。
- `x86_64-pc-windows-gnu` の `cargo check` が通った。
- **まだ試していないこと:** 本物の Claude Code からの接続、russh のチャネルとの組み合わせ、Windows での実行。S2 で前の 2 つを確かめる。

### Claude Code

- 途中で切れた HTTP のサーバーには、5 回まで自動でつなぎ直す。その後と、最初の接続の失敗の後は `/mcp` で Reconnect が要る。
- HTTP の要求は、既定で 60 秒で時間切れになる。

## プロジェクトの流儀

出典は `CLAUDE.md`。

- 静的確認は `make lint`、全件は `make test`、部分実行は `cargo test -p rviewer-core <名前>` / `cargo test -p rviewer <名前>`、Windows 向けは `make check-windows`。sudo は使わない。
- 実際の設定、`~/.ssh`、ssh-agent に触れない。SSH のテストは testkit だけを使う。手動の確認は `RVIEWER_DIR=$(mktemp -d)` で隔離する。
- ロジックは `rviewer-core` に置き、Slint に依存させない。UI スレッドで通信しない。色は `appearance::palette()` から引く (アイコンは除く)。OS で動きを変えない。
- 文言、コメント、ドキュメントは日本語。テストの名前は、内容を表す英語の snake_case。
- SSH の実装は rmemo を参照する (読むだけ)。rmemo から写したファイルを変えたら、`CLAUDE.md` の表も直す。
- コミットは日本語の要約 + `(#41)`。PR の題も同じ形で、本文は `## 概要` / `## 変更内容` / `## テスト` と `Closes #41`。計画の場所も書く。attribution は付けない。
- push と PR の作成の前に利用者の承認を得る。

## 方式

### 全体

```
Claude Code ─(SKILL)→ rv <ファイル> ─HTTP (MCP)→ 127.0.0.1:<ポート>
                                                     ├─ ローカル: rviewer の TcpListener ──┐
                                                     └─ リモート: SSH の転送のチャネル ────┤
                                                                                           ↓
                              rviewer: トークンの確認 → rmcp → open_file → 範囲と種類の確認 → 開く
```

- rviewer の側は MCP のサーバー (`rmcp` 3.17.0 と `hyper`) のままにする。`rv` 以外の MCP のクライアントからも使える。
- Claude Code に MCP のサーバーとして登録しない。`rv` は実行のたびに接続するので、rviewer を後から起動しても、つなぎ直しの操作が要らない。人が端末で `rv` を使うこともできる。
- 専用のスレッド `rviewer-mcp` (tokio の current_thread) で、すべての MCP のリソースを受け持つ。MCP のリソースが無ければ起動しない。取り寄せと起動は `spawn_blocking` に出す。
- リモートでは、転送のチャネルをそのまま HTTP の処理に渡す。手元ではポートを開かない。
- 転送の接続は、閲覧や取り寄せとは別に張る。`PromptState` は、同じリソースの `Hub` の `Entry` のものを使い、パスワードを共有する。
- `ClientHandler` は、転送を頼んだ最終の接続先のチャネルだけを受け入れ、それ以外 (踏み台、閲覧の接続) では拒否する。

### `rv` コマンド

Python 3.9 以上で動く、1 つのファイルのスクリプト (`tools/rv/rv`)。標準ライブラリだけを使い、SKILL の文章も中に持つので、このファイルを写すだけで使える。Windows では `python <rv の場所>` で実行する。

| 使い方 | 動き |
|---|---|
| `rv <ファイル>...` | 絶対パスにして `open_file` を呼び、結果を 1 行ずつ出す。1 つでも失敗したら終了コード 1 |
| `rv --init` | 設定を作り、SKILL を置くかを尋ねる。設定があれば、トークンと種類は変えない |
| `rv --init --port <番号>` | ポートを指定する (既定は 8765) |
| `rv --init --new-token` | トークンを作り直す |
| `rv --init --skill` | 尋ねずに SKILL を置く。端末でないとき (Claude Code からなど) は、これを付けたときだけ置く |
| `rv -h` / `rv -V` | 使い方と版 |

設定は `~/.config/rviewer/rv.json` (Windows は `%APPDATA%\rviewer\rv.json`、`RVIEWER_DIR` があればその直下)。Linux では 0600。

```json
{
  "port": 8765,
  "token": "<32 バイトの乱数の 16 進>",
  "extensions": [".pdf", ".xlsx", ".docx", ".pptx", ".png", "..."]
}
```

- `extensions` は、関連付けられたアプリで開いてよい種類。初期値は PDF、Office、画像、音声、動画。利用者が書き換えられる。Markdown とテキストは、この表に関係なく開ける。
- `rv` はこの表をツールの引数として渡し、判定は rviewer がまとめて行う (テキストかどうかの判定を 2 か所に持たないため)。
- 接続できないときは、「rviewer を起動し、MCP のリソースが待ち受け中かを確かめてください」と出す。401 のときは、rviewer での「再接続」を案内する。
- `XDG_CONFIG_HOME` は見ない。rviewer が SFTP で読むとき、サーバーの環境変数が分からないため。

### SKILL

`~/.claude/skills/rv/SKILL.md` に置く。原本は `rv` のスクリプトの中に持つ。

- 内容: 「rviewer で表示して」「開いて見せて」などと頼まれたら `rv <パス>` を実行すること、失敗したときは出力をそのまま伝えて別の方法で開こうとしないこと、`rv` の設定を書き換えないこと。
- SKILL に書くコマンドは、Linux では `rv`、Windows では `python "<rv の場所>"`。
- 許可は `rv` の実行だけを求める (`allowed-tools`)。書き方は `Bash(rv *)`。これを付けた SKILL は、呼び出すときに Claude Code が許可を求めることがある (S2 で確認)。尋ねられないようにするには、利用者が Claude Code の設定の `permissions.allow` に `Skill(rv)` と `Bash(rv *)` を足す。`rv --init` は、この方法を案内するだけで、Claude Code の設定は書き換えない。
- 同じ場所に中身の違うファイルがあれば、上書きの前に尋ねる。

### rviewer の設定の項目

`Resource` に `mcp_place` (`local` / `ssh`) を足す。MCP 以外では `config.json` に書かない。`host`、`port` (SSH のポート)、`path` (開いてよいフォルダ) は今の項目を使う。

ポートとトークンは `rv.json` だけに持つ (Q6 の推奨案)。rviewer は、待ち受けを始めるときと張り直すときに、ローカルならファイルを、リモートなら SFTP で `~/.config/rviewer/rv.json` を読む。

- 認証済みの SSH を通して、同じ利用者のファイルを読むので、トークンを書き写さずに済む。
- rviewer はトークンをメモリの上にだけ持ち、保存も記録もしない。
- パッケージ (MSIX) として動く rviewer も、`rv.json` は実際の `%APPDATA%\rviewer` から読む。

### 状態

`Backend` に `start_mcp(res, seq, options, sink)` と `stop_mcp(res_id)` を足す。状態は `sink` から `Input::Mcp { res_id, seq, event }` で `App` に届く。`seq` はリソースごとに開始のたびに増やし、古い知らせを捨てる。

| 状態 | 意味 | 張り直し |
|---|---|---|
| 接続中 | 開始か張り直しの途中 (`rv.json` の読み取りを含む) | - |
| 準備待ち | `rv.json` が無い。`rv --init` の実行を案内する | 切断と同じ間隔で続ける |
| 待ち受け中 | 使える | - |
| 切断 | 通信の失敗、ポートが使用中、転送の拒否 | 1、2、4… 60 秒の間隔で続ける |
| 操作待ち | パスワードか未知のホスト鍵の確認が要る | 答えたらやり直す。取り消したら止まる |
| エラー | 認証の失敗、ホスト鍵の不一致、ProxyCommand など、続けても直らないもの | しない。「再接続」で始める |

- 前の接続がサーバーに残っていると、しばらくポートが使えない。そのため、転送の拒否も張り直しの対象にする。
- 転送の接続の keepalive は 15 秒 (3 回応答が無ければ切断とみなす)。
- 閲覧と同じパスワードのダイアログを使い、どの MCP のリソースのものかを文言に入れる。

### ツール

`open_file { path, extensions? }` だけ。`extensions` を省いたら、`rv` の初期値と同じ表を使う。説明と結果は日本語。説明には、絶対パスで渡すことと、利用者の画面で開くだけで中身は返らないことを書く。

1. `path` が絶対パスでなければ断る。リモートは `/` で始まるもの、ローカルは OS の絶対パス。
2. 「開いてよいフォルダ」と `path` を、リンクを解決した絶対パスにする。フォルダの下になければ断る (Q3)。
3. ふつうのファイルでなければ断る。
4. 解決した後の名前で種類を確かめる。Markdown とテキストは開く。ほかは、`extensions` にあり、かつ rviewer が必ず断る種類 (Q1) でないものだけを開く。
5. 解決した後のフォルダをルートにした `View` を作り、`SystemBackend` の開く処理に渡す。
6. 「`<名前>` を `<アプリ>` で開きました」を返し、ステータス バーにも出す。

- 断った理由と失敗は、ツールのエラー (`isError`) として返す。
- パスワードなどの操作が要るときは、「rviewer の画面で接続の確認が必要です」を返し、ダイアログを出す。
- 50 秒を過ぎたら、「取り寄せを続けています。終わったら開きます」を返し、処理は続ける。
- Linux で `DISPLAY` も `WAYLAND_DISPLAY` も無いときは、窓を出せず rviewer 自体が起動しないので、特別な処理はしない。

### HTTP の保護

- 127.0.0.1 だけで待ち受ける。転送も `127.0.0.1` を指定して頼む。
- `Authorization: Bearer` を、時間が一定の比較で確かめる。違えば 401。
- `Host` と `Origin` を確かめる (`enforce_origin_validation`)。`Origin` が付いた要求は、すべて 403。
- 本文は 64 KB まで、リソースごとの同時の接続は 16、同時に開く処理は 4 まで。ヘッダーの読み取りは 10 秒で切る。

### Office などの写し

リモートのファイルを関連付けられたアプリで開くときは、`cache/files/<ハッシュ>/` に次のように置く (MCP から開くときだけ)。

- 前の写しと中身が同じなら、それを開く。
- 違えば、`売上.xlsx`、`売上 (2).xlsx` のように、使っていない名前で置く。前の写しを Excel が開いていても失敗せず、新しい内容が開く。
- 7 日より古い写しは、次に同じファイルを開くときに消す。消せなければそのままにする。

Markdown とテキストは、今の取り寄せのまま。

### 決まったこと (2026-12-27、利用者)

- Q2: Markdown の設定が「全てのタグをHTML表示(危険)」でも、MCP から開くときは `safe` にする。
- Q3: 「開いてよいフォルダ」の外を指すシンボリック リンクは断る。フォルダの初期値は、ローカルもリモートも `~`。
- Q4: ProxyCommand を使う接続先は対象外にし、理由を表示する。踏み台 (ProxyJump) には対応する。
- Q5: 待ち受けの一時停止は付けない。右側に「再接続」だけを置く。
- ファイルを開くコマンド `rv` を用意し、Claude Code は `rv` を使う SKILL で開く。開ける種類とトークンは `rv` の設定に持ち、`rv --init` で作る。

- Q1: 実行される種類とマクロ付きの Office は、`rv` の設定にあっても rviewer が必ず断る。
  - 対象は `.exe`、`.com`、`.msi`、`.msix`、`.lnk`、`.url`、`.hta`、`.scr`、`.cpl`、`.jar`、`.reg`、`.chm`、`.appimage`、`.deb`、`.rpm` など。表の全体は S5 で作り、S11 で抜けを確かめる。拡張子の無いバイナリも断る。`.zip` などは、`rv` の設定に足せば開ける。
  - 理由: `rv.json` とトークンは SSH 先の Claude Code も読み書きできる。種類の確認がそこだけだと、Claude が読んだ文章の指示などで、手元のプログラムを実行できてしまう。
  - `.bat`、`.ps1` などのテキストは「テキストを開くコマンド」で開くので、実行されない。Linux でそのコマンドが見つからないときは、関連付けに回さずに断る。
- Q6: ポートとトークンは、rviewer が `rv.json` を読んで得る。rviewer のダイアログに欄は置かない。
- Q7: `rv` は Python のスクリプト 1 つで作る。写すだけで動き、中を見て直せる。Rust の案は、使うコンピューターごとにビルドが要るので採らない。

`rv` という名前は、ほかのソフト (動画の再生ソフト OpenRV など) でも使われている。`make install-rv` は、`PATH` に別の `rv` があれば警告する。

## スコープ

### 対象

- 新しい `tools/rv/` (`rv` と `test_rv.py`)、`Makefile`、`.github/workflows/ci.yml`
- `core/`: `config.rs`、`backends.rs`、`lib.rs`、新しい `mcp/`、`model/`、`remote/`、`Cargo.toml`
- `gui/`: `ui/dialogs.slint`、`ui/app.slint`、`ui/icons.slint`、`src/dialogs.rs`、`src/shell.rs`、`src/main.rs`、`src/tests.rs`
- `README.md`、`CLAUDE.md`、`PRIVACY.md`、`packaging/msix/STORE.md`

### 非スコープ

- git のリソースのファイルを MCP から開くこと: 主なユースケースに要らない。
- 127.0.0.1 以外での待ち受け: 外から接続できるようになり、危険が増える。
- Claude Code に MCP のサーバーとして直接登録する使い方 (`claude mcp add`) の案内: `rv` で足りる。できなくはしない。
- `rv` のパッケージ化 (PyPI など) と、MSIX に `rv` を入れること: ファイルを 1 つ写せば使える。
- 開いたファイルを窓のツリーで選ぶこと: MCP のリソースはファイルの一覧を持たない。
- 窓から Office のファイルを開き直すときの、置き換えの失敗: 窓の動きは変えない。S16 で起きると分かれば、別の issue にする。
- 版を上げることと Store への提出: 出すときに別に行う。

## ステップ

### S1. 準備  [x] 完了
- 担当: メイン
- 依存: なし
- 作業: `git pull --ff-only` で `main` を最新にして `feature/issue41-mcp` を作り、この計画をコミットする (`issue #41 の計画を追加 (#41)`)。issue #41 の本文を、`rv` と SKILL を使う内容に直す
- ⏸ 利用者確認: issue の本文の案
- 完了条件: 作業ブランチ上で `git status` がクリーン。issue を直した

### S2. 試作: SKILL、rv、SSH の転送  [x] 完了
- 担当: general-purpose
- 依存: S1
- 対象: 一時フォルダだけ (リポジトリは変えない)
- 作業: 使い捨てのプログラムで確かめる
  - russh 0.66.1 のサーバーとクライアントを同じプロセスで動かし、`tcpip_forward` で開いたポートに HTTP で接続し、`Channel::into_stream()` を `rmcp` + `hyper` に渡して応える
  - そのポートに `open_file` の要求を送るだけの仮の `rv` を作る。1 回の POST で済む手順 (MCP 2026-07-28) を使う
  - 一時フォルダをプロジェクトにして `.claude/skills/rv/SKILL.md` を置き、`claude -p "<ファイル> を rviewer で表示して"` で、SKILL から `rv` が実行されることを確かめる。`~/.claude` は変えない
  - `allowed-tools` の書き方、許可を求められるか、Claude Code のサンドボックスが有効なときに 127.0.0.1 へ接続できるかを見る (公式の文書でも確かめる)
- 完了条件: 頼むと `rv` が呼ばれ、転送を通して絶対パスが届く。結果を進捗ログに書いた。起動したものはすべて止めた
- ⏸ 利用者確認: うまく動かないときだけ。方式を見直す

### S3. SSH のリモート ポート転送  [x] 完了
- 担当: general-purpose
- 依存: S2
- 対象: `core/remote/connect.rs`、`mod.rs`、`hub.rs`、`testkit.rs`、新しい `forward.rs` と `forward_tests.rs`
- 作業:
  - `ClientHandler` に、転送のチャネルの送り先 (`Option<mpsc::Sender<Channel<Msg>>>`) を足し、`server_channel_open_forwarded_tcpip` を実装する。送り先が無いか、いっぱいなら拒否する。コールバックの中では待たない
  - `build` を、踏み台を通して最終の接続先まで張る部分と、SFTP を開く部分に分ける (今の動きは変えない)
  - `forward.rs`: `open_forward(entry, loc, port) -> Result<Forward, Failure>`。SFTP を開かずに接続し、`127.0.0.1:<port>` の転送を頼む。`Forward` は、チャネルの受け口、接続 (踏み台を含む) の終わりを待つ関数、転送を取り消して閉じる関数を持つ。ProxyCommand が要る接続先は、接続せずにエラーにする。keepalive は 15 秒
  - エラーを、張り直してよいもの (通信、時間切れ、転送の拒否) と、よくないもの (認証、ホスト鍵の不一致、設定) に分ける
  - `hub.rs`: 失敗を `Failure` に変える処理を、`op` を握らずに `forward.rs` から使えるようにする
  - `testkit`: `tcpip_forward` と `cancel_tcpip_forward` に応える。許可のつまみ `allow_remote_forward`、開いたポートの記録、接続が切れたら待ち受けを止める処理を足す
  - テスト: 転送したポートに書いた内容が届いて返る。同時に 2 本。拒否。使用中のポート。接続を切ると終わりが分かり、張り直せる。未知のホスト鍵と `NeedPassword` が返り、答えると通る。踏み台越し。閲覧の接続に来た転送のチャネルは拒否される。ProxyCommand はエラー
- 完了条件: `cargo test -p rviewer-core remote::` が PASS、`make lint` と `make check-windows` が通る。コミット (`SSH のリモート ポート転送を追加 (#41)`)

### S4. 設定とダイアログの検証  [x] 完了
- 担当: general-purpose
- 依存: S2
- 対象: `core/config.rs`、`core/model/form.rs`、`core/model/resources.rs`、`core/model/tree.rs`、`core/backends.rs` の `make_view`
- 作業:
  - `ResourceType::Mcp` (`"mcp"`) と `mcp_place` を足す。MCP 以外の JSON は、今と 1 バイトも変えない。知らない場所のリソースは、警告を出して読み飛ばす
  - `ResourceForm` に項目を足し、`check` で確かめる: 開いてよいフォルダ (空は不可)、リモートなら接続先と SSH のポート (今の SSH と同じ規則)、ローカルならフォルダの有無 (`ConfirmMissing`)。ローカル、または同じ接続先の MCP のリソースがほかにあれば断る (同じ `rv.json` のポートを使うため。`check` に今のリソースの一覧を渡す)
  - 表示名の既定は `MCP (ローカル)` / `MCP (<接続先>)`。`Icon::Mcp` を足す
  - `make_view` は、MCP にはエラーを返す (ファイルの一覧を持たないため)
  - テスト: 読み書きの往復、MCP 以外の JSON が変わらないこと、壊れた値、検証の各規則
- 完了条件: `cargo test -p rviewer-core` が PASS、`make lint` が通る。GUI のほうは、`match` が足りずに止まる箇所だけ仮に埋める。コミット (`リソースの種類に MCP を追加 (#41)`)

### S5. 開いてよいかの判定と、開く処理  [x] 完了
- 担当: general-purpose
- 依存: S3、S4
- 対象: 新しい `core/mcp/mod.rs`、`policy.rs`、`open.rs`、`core/remote/fs.rs`、`core/backends.rs`、`core/model/job.rs`
- 作業:
  - `policy.rs` (通信しない関数): 絶対パスの確認、フォルダの下かの判定 (要素ごとに比べる。`/a/b` は `/a/bc` を含まない。Windows は大文字と小文字を区別しない)、`extensions` の判定と、必ず断る種類の表 (Q1)
  - `remote/fs.rs` に `realpath` を足す。ローカルは `std::fs::canonicalize` を使い、Windows の `\\?\` を外す (`\\?\UNC\` は `\\` に戻す)
  - `open.rs`: 「ツール」の 1〜6。`OpenOptions` の `markdown_html` は Q2 に従う。ルートを解決したフォルダにした `Local` / `Ssh` の `Resource` (id は MCP のもの) から `View` を作る
  - `SystemBackend::open_file` から、種類ごとに開く部分を分け、「Office などの写し」の取り寄せ (`SshLibView::fetch_versioned`) を使えるようにする。窓から開くときの動きは変えない
  - 名前で決まらないファイルは、先頭の 8 KB で判定する。テキストなら開き、違えば断る
  - テスト (testkit と、呼び出しを覚える Launcher)
    - Markdown、テキスト、`.xlsx` が、ブラウザ、コマンド、関連付けに渡る。ローカルとリモートの両方
    - `/ssh:` に対応した xmemo には、場所が渡る
    - 断るもの: 相対パス、`..` でフォルダの外、外を指すリンク、フォルダ、無いファイル、`extensions` に無い種類、`extensions` にあっても `.exe` と `.lnk`、`.exe` を指す `.txt` という名前のリンク、拡張子の無いバイナリ、Linux でコマンドが無いときの `.desktop`
    - 写し: 同じ中身なら同じパス、変わったら ` (2)`、7 日より古いものは消える
    - `raw` の設定でも、HTML は `safe` で作られる
- 完了条件: `cargo test -p rviewer-core` が PASS、`make lint` と `make check-windows` が通る。コミット (`MCP から頼まれたファイルを開く処理を追加 (#41)`)

### S6. MCP のサーバーと待ち受け  [x] 完了
- 担当: general-purpose
- 依存: S5
- 対象: `core/mcp/server.rs`、`core/mcp/service.rs`、`core/mcp/rv_config.rs`、`core/Cargo.toml`、`core/model/job.rs`
- 作業:
  - 依存を足す: `rmcp = "=3.17.0"` (`default-features = false`、`server`、`macros`、`transport-streamable-http-server`)、`hyper` (`server`、`http1`)、`hyper-util` (`tokio`)、`http-body-util`、`bytes`
  - `server.rs`: 「HTTP の保護」のとおりに要求を確かめ、`rmcp` に渡す `serve_io(io, ...)`。`open_file` のツール (50 秒の打ち切りを含む)
  - `rv_config.rs`: `rv.json` を読む (ローカルと SFTP。64 KB まで)。無い、壊れている、ポートが範囲の外、トークンが短い (32 文字未満) を分ける。トークンの型は `Debug` で伏せる
  - `service.rs`: 始めるときと張り直すときに `rv.json` を読む。スレッド `rviewer-mcp`、リソースごとの開始と停止、「状態」の表の張り直し。停止では、待ち受け、接続、転送を閉じ、終わるまで待つ (上限 3 秒)
  - `Backend` に `start_mcp`、`stop_mcp`、設定の変更を伝える `set_mcp_options` (`memo_command` と Markdown の設定) を足し、`SystemBackend` で実装する。`close_all` は、SSH を閉じる前に MCP を止める。`drop_resource` は MCP を止めない (止めるのは `stop_mcp`)
  - テスト
    - HTTP: 新旧の版の手順でツールを呼べる。トークン無しと違うものは 401、`Origin` 付きと不正な `Host` は 403、`/mcp` 以外は 404、大きすぎる本文は断る。エラーの文と記録にトークンが出ない
    - ローカル: 待ち受けて開ける。停止するとポートが空く。使用中なら「切断」になり、空くと「待ち受け中」になる
    - リモート (testkit): 転送を通して開ける。`drop_connections` の後に張り直す。転送の拒否、パスワード待ち、認証の失敗の状態。答えると続く
    - `rv.json` が無いと「準備待ち」になり、置くと待ち受ける。トークンとポートを変えて再接続すると、新しい値になる。壊れた `rv.json` の理由が出る。エラーにトークンが出ない
    - 停止した後に、古い `seq` の知らせが来ない
- 完了条件: `cargo test -p rviewer-core` が PASS (`mcp::` は続けて 10 回)、`make lint` と `make check-windows` が通る。コミット (`MCP のサーバーと待ち受けを追加 (#41)`)

### S7. 状態機械  [x] 完了
- 担当: general-purpose
- 依存: S6
- 対象: `core/model/app.rs`、`core/model/resources.rs`、`core/model/tests.rs`
- 作業:
  - `Input::Startup` (MCP のリソースをすべて始める) と `Input::Mcp { res_id, seq, event }` を足す
  - 追加で始める。編集で、待ち受けに関わる項目 (場所、接続先、SSH のポート、フォルダ) が変わったら始め直す。名前だけなら始め直さない。削除と、ほかの種類への変更で止める。`memo_command` と Markdown の設定を変えたら `set_mcp_options` を呼ぶ
  - 一覧の行に、`Tree::node_mut` で状態を出す (選択と開閉を変えない)
  - MCP を選んだら、ファイルのツリーを空にし、右側に出す内容 (`McpPanel`: 状態、理由、ポート、開いてよいフォルダ、準備の案内) を `Update` で返す。ほかを選んだら消す
  - `Command` に「再接続」を足す。F5 は、MCP を選んでいれば「再接続」と同じ
  - 操作待ちは、今のパスワードとホスト鍵のダイアログで尋ね、答えたら始め直す。同じリソースのダイアログを重ねて出さない。答える前に削除か編集をされたら、答えを捨てる
  - 開いた結果は、ステータス バーに出す。断ったものと失敗も出すが、ダイアログは出さない
  - テスト: 上の各項目と、古い `seq` を捨てること。`TestBackend` に新しい関数を足す
- 完了条件: `cargo test -p rviewer-core model::` が PASS、`make lint` が通る。コミット (`MCP の状態と操作を model に追加 (#41)`)

### S8. 画面  [x] 完了
- 担当: general-purpose
- 依存: S7
- 対象: `gui/` の「スコープ」のファイル
- 作業:
  - ダイアログ: 種別に「MCP」。待ち受ける場所のラジオ、接続先、SSH のポート、開いてよいフォルダ。参照ボタンはローカルのときだけ。`dialog_browse` が、選んでいる種類の欄に入れるようにする
  - 右側: MCP を選んだときだけ、ツリーの場所に、状態、理由、ポート、フォルダ、「再接続」を出す。「準備待ち」のときは、Claude Code が動くコンピューターで `rv --init` を実行するよう案内する
  - `ui/icons.slint` に MCP のアイコンを足す
  - `shell.rs`: 別スレッドの知らせを `invoke_from_event_loop` で `Input::Mcp` にする `sink`。`Deps` で差し替えられるようにする。`main.rs` は `focus_initial` の後に `Input::Startup` を送る
  - テスト (`gui/src/tests.rs`): ダイアログの追加と編集、場所の切り替えで欄が変わること、状態の表示の更新、再接続、ほかのリソースを選ぶとツリーに戻ること、起動時に始まり終了時に止まること。`snapshots` に、ダイアログと右側の表示を明暗で足す
- 完了条件: `make test` と `make lint` が通り、スナップショットの画像をメインが見て崩れが無い。コミット (`MCP のリソースの画面を追加 (#41)`)

### S9. `rv` と SKILL  [x] 完了
- 担当: general-purpose
- 依存: S6 (S7、S8 と並行してよい)
- 対象: 新しい `tools/rv/rv`、`tools/rv/test_rv.py`、`Makefile`、`.github/workflows/ci.yml`、新しい `core/mcp/rv_tests.rs`
- 作業:
  - 「`rv` コマンド」と「SKILL」のとおりに作る。先頭は `#!/usr/bin/env python3`。古い Python では、必要な版を出して終わる。HTTP は `http.client` を使う (環境変数のプロキシを通さないため)。応答を待つ上限は 60 秒
  - 設定は、一時ファイルに書いてから置き換える。フォルダは 0700、ファイルは 0600 で作る。トークンは `secrets.token_hex(32)` で作り、画面に出さない
  - 要求の形と SKILL の文章は、S2 の試作 (進捗ログ) に合わせる。応答の前に接続が切れたときも、日本語で案内する
  - `rv --init` の最後に、許可の設定と、Claude Code のサンドボックスを使っているときの `sandbox.excludedCommands` (`rv *`) を案内する
  - 相対パスは作業フォルダから絶対パスにする。シンボリック リンクは解決しない (rviewer が判定する)。`-` で始まるファイル名は `--` の後に書ける
  - 出力は UTF-8 にそろえる (Windows の端末や、`LANG=C` でも日本語で失敗しない)
  - `make install-rv` / `make uninstall-rv` (`PREFIX` の既定は `~/.local`)。`make install` には含めない。`PATH` の別の `rv` の警告は `make install-rv` で出す
  - `make test` に `python3 -m unittest discover -s tools/rv` を足し、CI でも Ubuntu と Windows で動かす
  - テスト (`test_rv.py`。`unittest` だけを使う。`HOME` と `RVIEWER_DIR` は一時フォルダにする)
    - `--init`: 新しく作る、もう一度実行しても値が変わらない、`--port`、`--new-token`、壊れた設定、権限 (unix)、SKILL を置く、違う中身があれば端末でないときは上書きしない
    - 開く (偽の HTTP サーバー): 送る内容、複数のファイル、相対パス、空白と日本語、断られたとき、401、接続できないとき、の出力と終了コード。トークンが出力に出ない
  - テスト (`rv_tests.rs`): 本物の MCP サーバーに `rv` をつないで開ける。`rv --init` が作った `rv.json` を `rv_config.rs` が読める。`extensions` の初期値が rviewer の表と同じ。Python が無ければ、理由を出して飛ばす。CI では必ず動かす (環境変数 `CI` があれば失敗にする)
- 完了条件: `make test` と `make lint` が通る。`PREFIX=$(mktemp -d) make install-rv` で入り、写した `rv` だけで `--init` が動く。コミット (`rviewer にファイルを開くよう頼むコマンド rv と SKILL を追加 (#41)`)

### S10. テスト全件  [x] 完了
- 担当: メイン
- 依存: S8、S9
- 作業: `make lint`、`make test`、`make check-windows`
- 完了条件: すべて成功

### S11. レビュー  [x] 完了
- 担当: メイン (`/code-review` と `/security-review`)
- 依存: S10
- 作業: `main` との差分をレビューする。外からの要求で手元のアプリを開く機能なので、安全の面も見る (範囲と種類の判定の抜け、トークンの漏れ、転送のチャネルの受け入れ)。指摘を直すか、採らない理由を進捗ログに書く
- 完了条件: 未対応の指摘が無い。直したら S10 をやり直す

### S12. ドキュメント  [x] 完了
- 担当: general-purpose
- 依存: S11
- 作業:
  - `README.md`: MCP のリソースと `rv` の使い方 (入れ方。`make install-rv` か、`tools/rv/rv` を写す。Python 3.9 以上、`rv --init`、リソースの追加、頼み方)、`rv.json` の項目と開ける種類、Claude Code の許可の設定 (`Skill(rv)`、`Bash(rv *)`)、サンドボックスが有効だと Linux では 127.0.0.1 に届かないことと `sandbox.excludedCommands`、必ず断る種類、範囲、写しであること、ProxyCommand の扱い、サーバーの `AllowTcpForwarding` と `GatewayPorts` (`yes` だと、サーバーの外からもポートに届く)、トークンの扱い (`rv.json` にだけ残る。`rv --init --new-token` の後は「再接続」)、古い版に戻すと MCP の登録が消えること、「xviewer との違い」
  - `PRIVACY.md` (日本語と英語): 待ち受けと転送、受け取るもの (パス)、返すもの (ファイル名と、開いたアプリか失敗の理由)、保存するもの (`rv.json`、写し)、リモートの `rv.json` を読むこと。更新日
  - `packaging/msix/STORE.md`: 説明に 1 項目足す
  - `CLAUDE.md`: crate の構成 (`mcp/`、`remote/forward.rs`)、`tools/rv` の節 (標準ライブラリだけ、1 つのファイルに保つ、テストの方法)、コマンド (`make install-rv`)、「守ること」(MCP から開くものは `mcp::policy` を必ず通す、トークンを記録しない)、rmemo からコピーした `remote/` の行
- 完了条件: 記載が実装と一致している。コミット (`MCP のリソースを文書に反映 (#41)`)

### S13. ライセンスの一覧の確認  [x] 完了
- 担当: メイン
- 依存: S10
- 作業: `cargo tree -e normal --target x86_64-pc-windows-msvc -f '{p} {l}'` で、増えた crate のライセンスが `about.toml` の `accepted` に収まることを確かめる。`package.ps1` は Windows でしか動かないので、一覧の `<copyright holders>` のままの項目は、S15 の CI の成果物で確かめる
- 完了条件: 結果を進捗ログに書いた

### S14. Ubuntu の実機での確認  [x] 完了
- 担当: 利用者が操作する。メインは手順を用意する
- 依存: S12、S13
- 作業: `RVIEWER_DIR` を一時フォルダに向けて起動し、次を確かめる
  1. `make install-rv` と `rv --init` を実行し、ローカルの MCP を追加して、Claude Code に頼んで Markdown、テキスト、画像を開く。端末から `rv` を直接使っても開く。`RVIEWER_DIR` は、rviewer、`rv`、Claude Code で同じ値にする
  2. rviewer を起動し直すと、自動で待ち受ける
  3. フォルダの外のファイルと実行される種類は開かず、Claude Code に理由が出る
  4. 許可の設定をする前と後で、対話の Claude Code が許可を求めるか
  5. rviewer を終了した状態で頼むと理由が出て、起動した後にもう一度頼むと、ほかの操作なしで開く
- ⏸ 利用者確認: `~/.claude/skills/rv/` に SKILL を置くことの了承と、1〜5 の結果
- 完了条件: 結果を進捗ログに書いた。問題があれば該当のステップに戻る

### S15. PR 発行  [x] 完了
- 担当: メイン
- 依存: S14
- 作業: コミットを整理し、push して PR を作り、CI (Ubuntu、Windows、`msix`) を確かめる。`msix` の成果物で、ライセンスの一覧を見る
- ⏸ 利用者確認: コミットの一覧と PR の本文案を示し、push (S16 の後の完了の記録を含む) と PR 作成の承認を得る
- 完了条件: CI が通り、PR の URL を記録した

### S16. Windows 11 の実機での確認  [x] 完了
- 担当: 利用者 (手順はメインが示す)
- 依存: S15 (ブランチを実機で取り込むため、マージの前に行う)
- 作業: 自分でビルドした版を、`RVIEWER_DIR` を一時フォルダに向けて起動し、主なユースケースを確かめる
  1. Linux に `tools/rv/rv` を写して `rv --init` を実行し、Windows の rviewer にリモートの MCP を追加する。`ssh -R` は使わない (Linux の側では `RVIEWER_DIR` を使わない)
  2. Linux の Claude Code から頼み、Markdown はブラウザ、テキストは xmemo、`.xlsx` は Excel で開く。`.xls` も開き、写しに「インターネットから」の印が付いている (プロパティの「セキュリティ」)
  3. Excel で開いたまま、Claude Code に作り直させてもう一度頼み、新しい内容が開く
  4. スリープからの復帰と、ネットワークの切断の後、rviewer を起動し直さずに使える
  5. rviewer を最小化していても開く
  6. パスワードか未知のホスト鍵の確認が要る接続先で、起動時にダイアログが出る (当てはまる接続先があれば)
  7. Windows のファイアウォールの警告が出ない
  8. ローカルの MCP で待ち受ける (Windows に Python があれば、`rv` で開くことも)
  9. MSIX 版でも 1〜3 (CI の成果物か `package.ps1 -Run`。Store から入れたものを使っている PC では、同じ設定の場所を使うので、方法を相談する)
- ⏸ 利用者確認: 1〜9 の結果
- 完了条件: 結果を進捗ログに書き、状態を完了にして、同じブランチに push した。問題があれば該当のステップに戻る

### S17. 後始末  [x] 完了
- 担当: メイン
- 依存: S16
- 作業: 非スコープの項目と、作業中に見つけた別件を起票するか確認する
- ⏸ 利用者確認: 起票する項目
- 完了条件: 起票した issue の番号を記録した

## リスクと未決事項

未決事項: なし。

リスク:

- Claude Code のサンドボックス (既定では無効) が有効だと、Linux では `rv` が 127.0.0.1 に届かない。`sandbox.excludedCommands` に足せば届く (公式の文書による。試していない)。README に書く。
- サーバーが `AllowTcpForwarding no` だと、リモートは使えない。理由を表示する。
- サーバーが `GatewayPorts yes` だと、127.0.0.1 を頼んでも、サーバーの外からもポートに届く。トークンで守られるが、通信は暗号化されない。rviewer からは分からないので、README に書く。
- 切れた後、サーバーに前の接続が残っている間は、同じポートを使えない。空くまで張り直しを続ける。
- トークンは、SSH 先で同じ利用者として動くプログラム (Claude Code を含む) なら読める。トークンが防ぐのは、ほかの利用者からの要求。同じ利用者のプログラムに対する守りは、rviewer の側の範囲 (Q3) と種類 (Q1) の確認になる。
- Claude Code が動くコンピューターに Python 3.9 以上が要る。Windows のローカルで使うときは、Python を別に入れる必要がある。
- 1 つのサーバーの同じ利用者には、同時に 1 つの rviewer しかつなげない (同じポートを使うため)。後のものは「切断」になり、理由を表示する。
- 依存が最大で 43 crate 増え、ビルドの時間と exe の大きさが増える。S10 で大きさを記録する。

## 進捗ログ

- 2026-12-27 S1: 最新の `main` (`c457c78`) から `feature/issue41-mcp` を作った。計画の行番号 (`1e39eb8`) の後に、PR #40 (testkit の `drop_connections` が、接続が閉じるまで待つ修正。#21) が入っている。issue の本文は、利用者の承認を得て `rv` と SKILL を使う内容に直した。
- 2026-12-27 S2: 完了。試作で、依頼文から SKILL、`rv`、SSH の転送を通って、rmcp のサーバーに絶対パスが届いた。
  - 要求は 1 回の POST で済む。要るもの: `Content-Type: application/json`、`Accept: application/json, text/event-stream`、`Authorization`、`MCP-Protocol-Version: 2026-07-28`、`Mcp-Method: tools/call`、`Mcp-Name: open_file`、本文の `params._meta` の `io.modelcontextprotocol/protocolVersion` と `io.modelcontextprotocol/clientCapabilities`。
  - `tcpip_forward` は、ポートを指定すると 0 を返す。使用中のポートと拒否は、どちらも `RequestDenied`。
  - Claude Code 2.1.358 の `-p` では、`allowed-tools` を持つ SKILL の呼び出しが、許可が無いと拒否された。`Skill(rv)` を許すと通り、`rv` の実行は追加の許可なしで通った。`/rv <ファイル>` は許可なしで通った。対話での動きは S14 で確かめる。断られた理由は、そのまま利用者に伝えられた。
  - 公式の文書では、サンドボックスが有効だと、Linux の `rv` は 127.0.0.1 に届かない。
- 2026-12-27 S3: 完了。`remote::` のテスト 135 件、`make lint`、`make check-windows` が通った。
  - `open_forward` のエラーは、張り直してよいかを持つ `ForwardError`。閉じるのは呼び出し側 (`Forward::close`) で、`hub.drop_resource` と `close_all` は閉じない。
  - `PromptState` は、答えを共有し、問い合わせは使い手ごとに覚える (`fork`)。このため閲覧でも、古いパスワードの失敗の途中で入力した新しいパスワードは、捨てずに試すようになった。
  - パスワード認証の途中で通信が切れると、russh の都合で「認証の失敗」に見えることがある (前からの動き。直さない)。
- 2026-12-27 S4: 完了。テスト全件 (73 + 437 件) と `make lint` が通った。`Resource` にトークンを持たせないので、`Debug` は derive のまま。同じ場所かは、接続先の字面で比べる (ホスト名は大文字と小文字を区別しない。`~/.ssh/config` の別名は見分けない)。
- 2026-12-27 S5: 完了。`rviewer-core` のテスト 473 件、`make lint`、`make check-windows` が通った。窓と MCP は同じ `OpenContext` を使う。計画より厳しくした点:
  - 関連付けられたアプリに渡す前に中身の先頭を見て、プログラム (MZ、ELF、Mach-O) なら断る。
  - 名前でテキストかどうか決まらない種類は、`extensions` にあっても中身を見て、テキストなら「テキストを開くコマンド」で開く。
  - 手元の Windows では、フォルダの外の UNC パスに触れない (接続するだけで認証の情報が送られるため)。
  - 残る点 (S11 で見直す): `.xls`、`.doc`、`.ppt`、ODF はマクロを含みうる。写しには「インターネットから」の印 (Mark of the Web) が付かないので、守りは Office の側のマクロの設定だけになる。断る種類は表なので、抜けがありうる。取り寄せる大きさに上限は無い。
- 2026-12-27 S9 (前半): `rv` 本体、SKILL、`Makefile`、CI を、S6 と並行して先に作った (Rust のコードに依存しないため)。`rv` のテスト 25 件が、Python 3.14 と 3.9 で通った。
  - 相対パスの `..` は、Linux では畳まずに送る (字面で畳むと、リンクのフォルダを通るときに別のファイルになるため)。解決は rviewer が行う。
  - 環境変数 `CLAUDE_CONFIG_DIR` があれば、SKILL はその下の `skills/rv/` に置く。
  - 未確認: Windows の SKILL の `allowed-tools` (`python "<場所>"`) が、Claude Code で一致するか。
- 2026-12-27 S6: 完了。テスト全件 (73 + 491 件) を 3 回、`make lint`、`make check-windows` が通った。`Cargo.lock` に 24 個の crate が増え、既存の版は変わっていない。決めたこと:
  - HTTP の接続は 1 本につき要求 1 つで閉じ、1 本にかける時間にも上限 (70 秒) を置く。遅い相手が接続の枠を占め続けないようにするため。
  - 同時に開く処理は 4 つまで。超えた分は待たせずに断り、もう一度頼むよう返す。
  - `stop_mcp` は最大で約 3.5 秒待つので、S7 と S8 では UI スレッドから直接呼ばない。
  - 残る点 (S11 で見直す): 待ち受けを止めても、始まっている開く処理は止まらないので、直後にアプリが開くことがある。
- 2026-12-27 S9: 完了。本物の `rv` を MCP のサーバーにつなぐテスト 7 件 (SSH の転送を通すものを含む) を足した。不具合は見つからなかった。SSH を通すテストは unix だけ (テストのサーバーのパスは仮想で、Windows では `rv` がドライブを補うため)。Windows では、まだ動かしていない。
- 2026-12-27 S7: 完了。テスト全件 (73 + 522 件)、`rv` のテスト、`make lint`、`make check-windows` が通った。決めたこと:
  - 停止は仕事 (`Job`) にし、終わるまで同じリソースを始めない (遅れた停止が、新しい待ち受けを止めないように)。
  - フォルダだけの変更では、接続とパスワードを残して始め直す。
  - 開く処理の途中でパスワードなどが要るときは、答えを覚えるだけで、自動では開き直さない。もう一度頼むよう、ステータス バーに出す。
- 2026-12-27 S8: 完了。スナップショット (明暗) をメインが見て、崩れが無いことを確かめた。決めたこと:
  - 「再接続」は、右側のボタンと F5 だけ。右クリックのメニューには足さない。
  - ダイアログが 2 つ以上待っていると、次のものが出ない既存の不具合を直した (MCP の問い合わせで起こりやすくなるため)。
  - 残る点: 最小の窓 (480x240) では、追加のダイアログの下が切れて OK を押せない。終了のとき、待ち受けの停止を最大で約 3.5 秒待つ。「参照...」は `~` を展開しないので、ホームから開かないことがある (S14 で確かめる)。
- 2026-12-27 S10: 完了。`make test` (81 + 522 件と `rv` の 25 件) を 3 回、`make lint`、`make check-windows`、リリース ビルドが通った。
- 2026-12-27 S13: 完了。Windows 向けで増えた crate のライセンスは、すべて MIT か Apache-2.0 (`about.toml` の `accepted` に収まる)。`<copyright holders>` の確認は、S15 の CI の成果物で行う。
- 2026-12-27 S11: `/code-review` と `/security-review` を行った。頼まれただけでプログラムが実行される抜け、範囲の抜け、認証の抜けは見つからなかった。
  - 直したもの: 断る種類の追加 (マクロを持てる形式、スクリプト)。ソース コードの種類 (`.tcl`、`.csproj` など) はテキストに加えてエディタで開く。SSH の Markdown を MCP から開くときは、CSP で `file:` を許さない (共有フォルダを指す画像で、Windows の認証情報が送られうるため)。`rv.json` は専用の接続で読む (取り寄せの間も張り直せる)。フォルダの相対パスと `~` の解釈を揃えた。`make install-rv` は別の `rv` を上書きしない。`rv --init` は `rv.json` の権限を 0600 に狭める。
  - 直さないもの: rviewer が待ち受けていない間に、同じサーバーのほかの利用者がポートを使うと、`rv` が送るトークンを読める。できるのは許可したフォルダの中のファイルを開かせることまでなので、README に書く。SSH では、大きいファイルを取り寄せている間、次の「開く」は待たされる。
  - 利用者の判断待ち: `.xls`、`.doc`、`.ppt`、ODF の扱い (写しに Mark of the Web を付ける案を推奨)。
- 2026-12-27 S12: 完了。`README.md`、`PRIVACY.md`、`STORE.md`、`CLAUDE.md` に反映した。旧形式の Office の扱いだけは、決まってから書く (README に `TODO(#41)` の印)。Store に出すときは、`STORE.md` の審査向けの説明と「最新情報」にも MCP を書く (S17 で確かめる)。
- 2026-12-27 S14 完了。利用者が Ubuntu の実機で確かめた。1、2、3、5 は期待どおり。4 は、`permissions.allow` に `rv` の項目が無い状態でも許可を求められなかった (SKILL の `allowed-tools` か、Claude Code の権限のモードによると見られるが、どちらかは確かめていない)。設定を足した後の比較はしていない。README の許可の案内は「尋ねられないようにするには」という書き方なので、そのまま残す
- 2026-12-27 S11: 完了。旧形式の Office と ODF は、利用者の決定で、Windows で SSH 先から取り寄せた写しに Mark of the Web (`ZoneId=3`) を付けて開く (`mcp::open` の `mark_from_internet`)。付けられなければ開かない。`.xlsx` などと「ローカル」のファイルには付けない。テスト全件 (81 + 532 件、`rv` 28 件)、lint、`make check-windows` が通った。実際の代替データ ストリームへの書き込みは S15 の CI (Windows)、Office の動きは S16 で確かめる
- 2026-12-27 S15: 完了。https://github.com/cbtks/rviewer/pull/42 を作った。最初の CI は Windows で 1 件失敗した (テストが、JSON の中で `\` が `\\` になるのを考えていなかった)。直した後は、Ubuntu、Windows、`msix` のすべてが通った。Windows で、写しに Mark of the Web が付くことも確かめた (代替データ ストリームの読み書きのテスト)。`msix` の成果物のライセンスの一覧で、著作権者の欄が空のものは `about.hbs` で補っている `windows-*` と Slint のライブラリだけ
- 2026-12-27 S16 (途中): 利用者が Windows 11 の実機で、SSH 経由の表示 (Markdown、テキスト、`.xlsx`)、Excel で開いたままの作り直し、最小化、スリープと切断からの復帰、起動時の動き (ファイアウォールの警告なし) を確かめた。`.xls` はファイルが無いので省いた (印が付くことは CI で確認済み)。ローカルの MCP は「準備待ち」のままだった。原因は、`rv --init` を実行した PowerShell に `RVIEWER_DIR` が無く、rviewer と別の場所に `rv.json` を作ったこと。画面から分からなかったので、「準備待ち」の理由に、探した場所を出すようにした。残り: ローカルの MCP のやり直しと、MSIX 版。Microsoft Store 版の Python は AppData への書き込みを専用の写しに振り替えるので (Python の公式文書)、`rv.json` が rviewer から見えない見込み。実機では確かめていない (利用者の Python は、振り替えの無いことを確かめた)
- 2026-12-27 S16 (途中): `RVIEWER_DIR` をそろえてやり直し、ローカルの MCP が Windows 11 で待ち受け、`rv` で開くことを利用者が確かめた。残りは MSIX 版。利用者の PC に Store 版は入っていない (自分でビルドしたものを使っている) ので、パッケージとして登録して確かめ、終わったら外す
- 2026-12-27 S16: 完了。CI が作った MSIX を展開して `Add-AppxPackage -Register` で登録し、SSH 経由の表示、Excel で開いたままの作り直し、ローカルの MCP と `rv` が期待どおり動くことを利用者が確かめた。CI は、「準備待ち」の表示を直したコミット (`15fb5c8`) まで Ubuntu、Windows、`msix` のすべてが通った
- 2026-12-27 S17: 完了。利用者の承認を得て、#43 (最小の窓でダイアログの下が切れる)、#44 (窓から開いた SSH 先の Markdown の画像)、#45 (Store へ出すときの掲載文と審査向けの注記) を起票した。SSH で大きいファイルを取り寄せている間に次の「開く」が待たされることと、終了に最大で約 3.5 秒かかることがあることは、起票しない

## 改訂履歴

- 2026-12-26 初版
- 2026-12-27 利用者の指示で、ファイルを開くコマンド `rv` と SKILL を使う方式にした。Claude Code への MCP の登録をやめ、トークン、ポート、開ける種類を `rv` の設定に移した。S9 (`rv` と SKILL) を足して以降の番号を繰り下げ、S1、S2、S4〜S8、S12、S14、S16 を直した。Q2〜Q5 は推奨案に決定。Q1 と Q6 を書き直し、Q7 を足した
- 2026-12-27 Q1 と Q6 は推奨案に決定。Q7 は利用者の指示で Python にし、S9、S12、S14、S16 と「スコープ」を直した
- 2026-12-27 承認 (Q1、Q6、Q7 の回答をもって)
- 2026-12-27 S2 の結果で、SKILL の許可とサンドボックスの案内を S9、S12、S14 に足した (方式は変えない)
