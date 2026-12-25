# issue #37: テキストを開くコマンドが xmemo のとき、SSH のファイルを /ssh:ホスト名:/path の形で渡し、remote-ssh で開く

- 状態: 完了 (2026-12-26) <!-- レビュー待ち | 承認済み (YYYY-MM-DD) | 実行中 | 完了 (YYYY-MM-DD) | 中止 -->
- issue: https://github.com/cbtks/rviewer/issues/37
- ブランチ: `feature/issue37-xmemo-remote`
- 作成: 2026-12-25

## 背景と目的

SSH のファイルはキャッシュに取り寄せた写しを開くので、xmemo で編集してもサーバーに反映されない。コマンドが xmemo のときは `/ssh:[user@]host[#port]:/絶対パス` を渡し、xmemo の remote-ssh で開く。

完了条件:

1. SSH のリソースのテキスト ファイルを開くと、xmemo に `/ssh:...` が渡る。編集して保存すると、サーバーのファイルに反映される
2. ユーザー名、ポート、IPv6、`~` で始まるパス、空白や日本語を含むパスでも、正しい場所が渡る
3. 次の動きは変わらない: ローカルと git のリソース、Markdown、テキスト以外、`xmemo` 以外のコマンド、`xmemo` が見つからないとき
4. 「方式」で決めた扱いが README に書いてある
5. テストがあり、Ubuntu と Windows 11 の実機で確かめてある

## 現状の調査結果

行番号は `df6acdf` のもの。`origin/main` (`893b400`、版 1.1.1) との差は版、`STORE.md`、`docs` だけで、`crates/` は同じ。

### rviewer (`crates/rviewer-core/src/`)

- `model/job.rs:164` `SystemBackend::open_file`: `View::fetch` で取り寄せ、`base_dir` を入れた `OpenOptions` を `opener::open_file_in` (`opener.rs:581`) に渡す。
- `opener.rs:516` `send_to_memo`: `build_memo_command` (322 行) で `{file}` を置き換えるか末尾に足し、`command_exists` なら起動、無ければメモ帳か関連付けられたアプリに回す。
- `backends.rs:423` `SshLibView` (既定): `with_path` が `~` と相対のルートをサーバーのホームから絶対パスに解く。ホームは `hub::Entry::home` が覚えるので、一度調べた後は、場所を求めるための通信は要らない。
- `backends.rs:316` `SshCmdView`: `~/.ssh/config` の接続先か踏み台に ProxyCommand があるときと、`RVIEWER_SSH=openssh` のときに使う (`ssh_impl`)。`~` はリモートのシェルが解くので、絶対パスは分からない。
- テキストの判定 (`is_text_file`) は、拡張子と名前で決まらなければ、先頭の 8 KB (`SNIFF_LEN`) だけを読んで決める。
- テストの土台: `opener.rs` の `Fake` (Launcher)、`remote/hub_tests.rs` の `T` (testkit の SFTP サーバー)、`SystemBackend::with` (OS、環境、Launcher を差し替えられる)。

### xmemo (rmemo)

- 表記の解析は `crates/memo-core/src/location.rs`。ホストとユーザー名に空白、制御文字、`@ : # / [ ]` は使えない。IPv6 だけは `[...]` で囲み、中は 16 進の数字と `:` と `.` だけ (ゾーン ID は不可)。
- パスの `..` は、サーバーに尋ねずに字句だけで畳む。シンボリック リンクを含むと、rviewer が見ているものと別のファイルを指しうる。
- ProxyCommand には対応せず、エラーになる。読めるのは 20 MB まで。
- 認証は xmemo が自分で行う。ホスト鍵は `~/.ssh/known_hosts` で確かめ、承認すると書き足す。rviewer 専用の `known_hosts` は見ない。
- **引数の `/ssh:` に対応したのは cbtks/rmemo#28 (2026-12-25 にマージ) で、版は 1.1.0 のまま。** 先に作られた 1.1.0 (Store で公開済みのもの) には入っていない。版は、次に Store に出すときに上げる決まり。この開発機の `~/.local/bin/xmemo` (2026-12-23 のビルド) も未対応。
- 未対応の xmemo に `/ssh:...` を渡すと、ローカルのパスとみなし、開けないというエラーになる。未対応のものが動いているところに、新しい xmemo から渡したときも同じ。
- xmemo には版を出力するオプションが無い (`xmemo --version` は画面を起動する)。実行して尋ねることはできない。
- 実行しなくても見分けられる。
  - 対応した xmemo の実行ファイルには、エラーの文言「場所が不正です」(`crates/rmemo/src/startup.rs:49`。rmemo#28 で追加) が入る。この開発機では、対応前の `~/.local/bin/xmemo` (43 MB) に無く、対応後の debug ビルドにあった。探す時間は約 10 ミリ秒 (ファイルがメモリに載っている状態)。対応後の release ビルドは無いので、まだ確かめていない。
  - Windows の Store 版は実行エイリアスから起動する。エイリアスは中身の無い特別なファイル (リパース ポイント) で、文言は探せない見込み。リンク先のパスにパッケージの版 (`cbtks.xmemo_1.1.0.0_x64__...`) が入るはずなので、版で見分ける。実機ではまだ確かめていない。

## プロジェクトの流儀

出典は `CLAUDE.md`。

- 静的確認は `make lint`、テストの全件は `make test`、部分実行は `cargo test -p rviewer-core <名前>`、Windows 向けの確認は `make check-windows`。sudo は使わない。
- 実際の設定、`~/.ssh`、ssh-agent に触れない。SSH のテストは testkit だけを使う。手動の確認は `RVIEWER_DIR=$(mktemp -d)` で隔離する。
- ロジックは `rviewer-core` に置く。文言、コメント、ドキュメントは日本語。rmemo は読むだけで、変更しない。
- コミットは日本語の要約 + `(#37)`。PR の題も同じ形で、本文は `## 概要` / `## 変更内容` / `## テスト` と `Closes #37`。計画の場所も書く。attribution は付けない。
- push と PR の作成の前に利用者の承認を得る。

## 方式

### 場所の受け渡し

- `View` に次の 2 つを足す。
  - `remote_location(&self, rel) -> Result<Option<String>, Failure>`: 既定は `Ok(None)`。`SshLibView` だけが `/ssh:...` を返す。
  - `read_head(&self, rel, len) -> Result<Vec<u8>, Failure>`: 先頭だけを読む。既定は `fetch` したファイルの先頭。`SshLibView` は SFTP で先頭だけを読み、キャッシュに書かない。
- `SystemBackend::open_file` は、次の順に決める。
  1. Markdown か、下の判定が「対応している」でないか、コマンドが見つからないか、場所が `None` なら、今と同じ (取り寄せて開く)。
  2. 名前でテキストと分かれば、取り寄せずに場所を xmemo に渡す。
  3. 名前でテキスト以外と分かれば、今と同じ (取り寄せて、関連付けられたアプリで開く)。
  4. 名前で決まらなければ、先頭の 8 KB だけを読む。テキストなら 2、違えば 3 と同じにする。
- xmemo が受け付けない表記 (上の「xmemo」の規則に合わないホストかユーザー名) と、パスに `..` の要素があるときは `None` にし、今と同じく写しを開く。

### 対応しているかの判定

決定: コマンドが xmemo で、`/ssh:` に対応しているかの判定は、起動時に 1 回だけ行う (2026-12-25、利用者の指示)。

- 起動時に、設定の `memo_command` を別スレッドで調べ、結果を `OnceLock` に覚える。画面の表示は待たせない。判定が終わる前に SSH のファイルを開いたときは、その仕事のスレッドが終わるのを待つ (判定は重ねて行わない)。
- 結果は、調べた `memo_command` の文字列と組にして持つ。開くときの `memo_command` が違えば、未対応とみなして写しを開く。
- このため、動いている間にコマンドを xmemo に変えたときと、xmemo を入れ直したときは、rviewer を起動し直すまで反映されない。README に書く。xmemo から別のコマンドに変えたときは、すぐに写しを渡す動きになる。
- 調べられないとき (見つからない、読めない、版が分からない) は、未対応とみなす。

### 決めたこと

4 つとも 2026-12-25 に利用者が決定した。

**Q1. `/ssh:` に対応しているかの見分け方。決定: A**

| 案 | 内容 | 利点 | 欠点 |
|---|---|---|---|
| **A. 実行ファイルを調べる (採用)** | ふつうの実行ファイルは、中に「場所が不正です」があるかを見る。Windows の実行エイリアスは、リンク先のパッケージの版が 1.1.0.0 より新しいかを見る | rmemo を変えずに済む。画面が出ない。古い xmemo では、今と同じく写しが開く | xmemo がこの文言を変えると、未対応とみなしてしまう (写しが開くだけで、エラーにはならない)。Windows だけの処理が増える |
| B. rmemo に専用の目印を足す | 実行ファイルに入る固定の文字列を rmemo で決め、それを探す。エイリアスは A と同じ | 文言の変更に左右されない | rmemo の変更が要る。今の `main` のビルドも未対応とみなす |
| C. `xmemo --version` などを足して尋ねる | rmemo にオプションを足し、起動時に実行する | 仕組みが分かりやすい | 今ある xmemo では画面が起動してしまうので、使えない |

A を選ぶ場合も、rmemo に「この文言を変えない」というコメントを足す issue を立てると確実になる (S11 で確認する)。

**Q2. `ssh` コマンド版で見ているリソース (ProxyCommand、`RVIEWER_SSH=openssh`)。決定: A**

| 案 | 内容 | 利点 | 欠点 |
|---|---|---|---|
| **A. 今と同じく写しを開く (採用)** | `SshCmdView` は `None` を返す | ProxyCommand のホストで、開けているものが開けなくならない。簡単 | `RVIEWER_SSH=openssh` のときは、xmemo が接続できるホストでも写しになる |
| B. ProxyCommand が無ければ渡す | リモートで `$HOME` を調べる処理を足す | `RVIEWER_SSH=openssh` でも編集できる | 処理と通信が増える |

**Q3. 渡す前の取り寄せ。決定: 取り寄せない**

対応した xmemo だと起動時に確かめられていれば、テキストは取り寄せずに場所だけを渡す (利用者の指示)。

- 名前で決まらないファイル (拡張子が無い、知らない拡張子) だけは、画像などを xmemo に渡さないように、先頭の 8 KB を読む。
- 名前でテキストと分かるファイルは、rviewer が中身に触れない。消えている、読めないなどのエラーは、xmemo のタブに出る。
- Windows で、キャッシュに置けない名前 (`a:b.txt` など) のために開けなかったテキストも、xmemo で開けるようになる。

**Q4. xmemo かどうかの判定。決定: 次の規則**

コマンドを分解した先頭の要素のファイル名が `xmemo`、Windows では大文字と小文字を区別せずに `xmemo` か `xmemo.exe`。フル パスと引数付きの指定も当てはまる。`env X=1 xmemo` のように別のコマンドを挟むものと、名前を変えたものは、xmemo とみなさない。`xmemo` という名前のシェル スクリプトは、Q1 の判定で未対応になり、写しが開く。

## スコープ

### 対象

- `crates/rviewer/src/main.rs`、`crates/rviewer-core/Cargo.toml` (`windows-sys` の feature)
- `crates/rviewer-core/src/`: 新しい `xmemo.rs`、`lib.rs`、`backends.rs`、`opener.rs`、`model/job.rs`、`remote/mod.rs`、`remote/fs.rs`、`remote/hub_tests.rs`
- `README.md`、`PRIVACY.md`、`packaging/msix/STORE.md`、`CLAUDE.md`

### 非スコープ

- rmemo の変更 (版を上げること、Store への提出を含む): 別のリポジトリ。
- rviewer の版を上げることと Store への提出: 出すときに別に行う。
- Markdown を xmemo で開くこと: issue の対象外。今と同じくブラウザで開く。
- パスワードと、承認したホスト鍵の xmemo への引き継ぎ: 秘密を別のアプリに渡すことになる。README に、別に尋ねられることを書く。
- 20 MB を超えるファイルを写しで開くこと: xmemo が理由を表示する。README に書く。

## ステップ

### S1. 準備  [x] 完了
- 担当: メイン
- 依存: なし
- 作業: `git pull --ff-only` で `main` を最新にして `feature/issue37-xmemo-remote` を作り、この計画をコミットする (`issue #37 の計画を追加 (#37)`)
- 完了条件: 作業ブランチ上で `git status` がクリーン

### S2. 場所の組み立て  [x] 完了
- 担当: general-purpose
- 依存: S1
- 対象: `remote/mod.rs`、`remote/fs.rs`、`backends.rs`、`remote/hub_tests.rs`
- 作業:
  - `remote/mod.rs` の `RemoteLocation` に `to_xmemo(&self) -> Option<String>` を足す
    - 形は `/ssh:[user@]host[#port]:/path`。`user` と `port` は、値があるときだけ付ける
    - `:` を含むホストは `[...]` で囲む。初めから `[...]` で囲まれていれば、重ねない
    - `None` にするもの: 「現状の調査結果」の規則に合わないホストかユーザー名、`/` で始まらないパス、`..` の要素か NUL を含むパス
  - `backends.rs` の `View` に、既定が `Ok(None)` の `remote_location` を足す。`SshLibView` は `with_path` で絶対パスにした `RemoteLocation` を受け取り、`to_xmemo` の結果を返す。`SshCmdView` は既定のままにし、理由をコメントに書く
  - `remote/fs.rs` に `read_head(mgr, loc, len)` を足す。`read_bytes` と同じくディレクトリと特殊なファイルを断り、大きさの上限は見ずに、先頭の `len` バイトまでを読む。`View::read_head` を足し、`SshLibView` で使う (`check_rel` は `with_path` が行う)
  - テスト
    - `to_xmemo` (`remote/mod.rs` の単体テスト): 別名だけ、ユーザー名とポート付き、`::1` と `[::1]`、空白・日本語・`#`・`:` を含むパス。`None` は、`@` を含むユーザー名、`#` や `/` を含むホスト、`fe80::1%eth0`、`..` を含むパス、相対パス
    - `hub_tests.rs`: ルートが `/home/user/w`、`~/w`、`~/w/`、`w` のどれでも `/ssh:test:/home/user/w/サブ/メモ 1.txt`。ルートが `/` と空のとき。`user@test` とポートの指定が付くこと。数字でないポートは付かないこと。`a/../../x` はエラー
    - `read_head`: `len` より短いファイル、ちょうど、長いファイル、空のファイル。20 MB を超えるファイルでも読める。フォルダ、FIFO、無いファイルはエラー。キャッシュにファイルができない。`LocalView` の既定の実装
    - `SshCmdView`、`LocalView`、`GitView` は `Ok(None)`
  - コミットする (`SSH のファイルの場所と先頭だけを返せるようにする (#37)`)
- 完了条件: `cargo test -p rviewer-core` が全件 PASS、`make lint` が通る

### S3. 起動時の判定  [x] 完了
- 担当: general-purpose
- 依存: S2
- 対象: 新しい `xmemo.rs`、`lib.rs`、`opener.rs`、`Cargo.toml`
- 作業:
  - `opener.rs`: `build_memo_command` から、文字列を分解する部分を `split_memo_command(os, template)` に分ける。`which` を、見つけたパスを返す `find_command(os, cmd) -> Option<PathBuf>` にする (`command_exists` の動きは変えない)
  - `xmemo.rs`
    - `is_xmemo(os, cmd) -> bool`: Q4 の規則。区切りは Linux が `/`、Windows が `/` と `\`
    - `contains_marker(reader) -> io::Result<bool>`: 「場所が不正です」の UTF-8 のバイト列を探す。1 MB ずつ読み、読む境目にまたがっても見つける (全部をメモリに載せない)
    - `alias_supports_ssh(target: &str) -> bool`: エイリアスのリンク先のパスから `cbtks.xmemo_<版>_` の版を取り、1.1.0.0 より大きければ真 (数字として比べる。`1.10.0.0` は `1.9.0.0` より新しい)。取れなければ偽
    - `parse_app_exec_link(buf: &[u8]) -> Option<String>`: リパース ポイント (`IO_REPARSE_TAG_APPEXECLINK`) のデータから、リンク先の exe のパスを取り出す。長さの足りないデータでも panic しない
    - `supports_ssh(os, memo_command) -> bool`: 分解、`is_xmemo`、`find_command`、エイリアスかふつうのファイルかの順に調べる。失敗はすべて偽。エイリアスのデータは、Windows だけの関数で、`FILE_FLAG_OPEN_REPARSE_POINT` を付けて開き、`FSCTL_GET_REPARSE_POINT` で読む
  - テスト (`xmemo.rs`)
    - `is_xmemo`: `xmemo`、`/usr/local/bin/xmemo`、`C:\Tools\XMEMO.EXE` (WIN) は真。`memo`、`xmemo2`、`xmemo.exe` (LIN)、`XMEMO` (LIN)、空は偽
    - `contains_marker`: 先頭、末尾、読む境目をまたぐ位置、無い、空
    - `alias_supports_ssh`: `1.1.0.0` は偽、`1.1.1.0`、`1.2.0.0`、`1.10.0.0` は真。別のパッケージ名と壊れた版は偽
    - `parse_app_exec_link`: 正しいデータ、別のタグ、途中で切れたデータ
    - `supports_ssh`: 一時フォルダに置いた、文言のある実行ファイルとない実行ファイルを、フル パスと `{file}` 付きで調べる。引用符が閉じていないコマンドは偽
  - コミットする (`xmemo が /ssh: に対応しているかを調べる (#37)`)
- 完了条件: `cargo test -p rviewer-core` が全件 PASS、`make lint` と `make check-windows` が通る

### S4. xmemo への受け渡し  [x] 完了
- 担当: general-purpose
- 依存: S3
- 対象: `opener.rs`、`model/job.rs`、`remote/hub_tests.rs`、`crates/rviewer/src/main.rs`
- 作業:
  - `opener.rs`
    - `is_text_file` から、名前だけで決める `text_by_name(name) -> Option<bool>` を分ける (決まらなければ `None`。`is_text_file` の動きは変えない)。`SNIFF_LEN` を `pub(crate)` にする
    - `send_location_to_memo(os, launcher, location, template) -> Result<Option<OpenedWith>, BackendError>` を足す。`build_memo_command` を場所の文字列で組み立てて起動する。コマンドが見つからなければ `Ok(None)`
    - `send_to_memo` と `OpenOptions` は変えない
  - `model/job.rs`: `SystemBackend` に、調べるコマンド、調べる関数、`Arc<OnceLock<bool>>` を持たせる。`with_ssh_probe(self, memo_command, probe)` で設定し、設定が無ければ未対応とする。`start_ssh_probe()` は別スレッドで `get_or_init` を呼ぶ。スレッドを作れなくても失敗にしない (最初に開くときに調べる)
  - `SystemBackend::open_file`: 「方式」の 1〜4 の順に決める。`options.memo_command` が調べたコマンドと違えば「対応している」とみなさない。通信の要らない条件 (コマンド、判定、名前) を先に見る。`remote_location` と `read_head` の `Failure` はそのまま返す (パスワードとホスト鍵を尋ねる流れに乗せる)
  - `main.rs`: 読み込んだ設定の `memo_command` と `xmemo::supports_ssh` を渡し、`Shell::install` の前に `start_ssh_probe()` を呼ぶ
  - テスト (`opener.rs`)
    - `text_by_name`: `a.txt`、`Makefile` は `Some(true)`、`a.png` は `Some(false)`、`data`、`a.xyz` は `None`
    - `send_location_to_memo`: `xmemo` は末尾に場所が付く。`xmemo {file}` は置き換わる。コマンドが無ければ `None` で、何も起動しない。LIN と WIN の両方で確かめる
  - テスト (`hub_tests.rs`、testkit と `SystemBackend::with` と、呼び出しを覚える Launcher)
    - 対応しているとき、`a.txt` を開くと `xmemo` に `/ssh:test:/home/user/w/a.txt` が渡り、キャッシュにファイルができない
    - 対応しているとき、拡張子の無いテキストは場所が渡り、キャッシュにファイルができない。拡張子の無いバイナリと `a.png` は、取り寄せて関連付けられたアプリで開く。`a.md` はブラウザで開く
    - 未対応のとき、判定の設定が無いとき、パスに `..` があるときは、キャッシュのパスが渡る。xmemo が見つからないときは、取り寄せて関連付けられたアプリで開く
    - 未接続でパスワードが要るとき、ルートが `~/w` なら `NeedPassword` が返り、パスワードを渡してやり直すと開く
    - 何度開いても、`start_ssh_probe` と同時に開いても、調べる関数が呼ばれるのは 1 回だけ
    - 開くときのコマンドが、調べたものと違えば (`gedit {file}` など)、キャッシュのパスが渡り、調べ直さない
  - コミットする (`SSH のテキスト ファイルを xmemo の remote-ssh で開く (#37)`)
- 完了条件: `cargo test --workspace` が全件 PASS、`make lint` が通る

### S5. テスト全件  [x] 完了
- 担当: メイン
- 依存: S4
- 作業: `make lint`、`make test`、`make check-windows`
- 完了条件: すべて成功。`reconnect_gives_up_when_server_gone` だけが失敗したときは、既知の #21 かを単独の実行で確かめる

### S6. レビュー  [x] 完了
- 担当: メイン (`/code-review`)
- 依存: S5
- 作業: `main` との差分をレビューし、指摘を直すか、採らない理由を進捗ログに書く
- 完了条件: 未対応の指摘が無い。直したら S5 をやり直す

### S7. ドキュメント  [x] 完了
- 担当: メイン
- 依存: S6
- 作業:
  - `README.md`
    - 「必要なもの」の xmemo の行: SSH のファイルをサーバー上で編集するには、引数の `/ssh:` に対応した版 (1.1.0 より後) が要る
    - 「ファイルの開き方」: コマンドが xmemo なら、SSH のテキストは `/ssh:...` で渡し、保存するとサーバーに反映される。写しのままになる場合 (xmemo 以外、ProxyCommand、`RVIEWER_SSH=openssh`、表せない場所)。未対応の xmemo では写しが開くこと。対応した xmemo に渡すときは手元に取り寄せないこと。対応の判定は起動時に 1 回だけで、コマンドを変えたり xmemo を入れ直したりしたら rviewer を起動し直すこと。xmemo を新しくしたら、動いている古い xmemo も起動し直すこと。保存するとサーバーのファイルが変わる (前の版では変わらなかった) こと。「閲覧用です」の段落を合わせて直す
    - 「SSH について」: xmemo は自分で接続する。パスワードとホスト鍵は別に尋ねられ、承認した鍵は xmemo が `~/.ssh/known_hosts` に書く。読めるのは 20 MB まで
    - 「xviewer との違い」に 1 行足す
  - `PRIVACY.md` (日本語と英語): 「外部のアプリに渡すもの」に、xmemo には SSH の接続先 (ユーザー名とポートを含むことがある) とサーバー上のパスを渡し、xmemo が自分で接続することと、このときキャッシュに写しを作らないことを書く。更新日を作業の日にする
  - `packaging/msix/STORE.md`: 「元のファイルは変更しません」と英語の対応する文を、rviewer 自身は変更しないことと、xmemo で開いた SSH のテキストは編集できることに直す
  - `CLAUDE.md`: 「守ること」の「閲覧用で、書き戻しはしない」と、`backends`、`opener`、`model` の行を合わせ、`xmemo` の行を足す。「rmemo からコピーしたコード」の `remote/` の行に、`to_xmemo` と `read_head` を足したことを書く
  - コミットする (`SSH のファイルを xmemo で編集できることを文書に反映 (#37)`)
- 完了条件: 記載が実装と一致している

### S8. Ubuntu の実機での確認  [x] 完了
- 担当: 利用者が操作する。メインは手順と設定ファイルを用意する
- 依存: S7
- 前提: 利用者が、rmemo の `main` の xmemo を入れ、動いている古い xmemo を終了しておく。接続先は利用者が選ぶ (実際の `~/.ssh` を使うので、利用者の了承が要る)
- 作業: `RVIEWER_DIR` を一時フォルダに向けて起動し、次を確かめる
  1. フォルダが空 (`~`) のリソースで、`a.txt` と `メモ 1.txt` を開く: xmemo に remote-ssh のタブで開き、保存するとサーバーに反映される
  2. フォルダが絶対パスで、ユーザー名とポートを指定したリソースでも、同じように開く
  3. xmemo が動いていないときと、動いているときの両方で開く
  4. Markdown はブラウザ、画像は関連付けられたアプリで開く
  5. ローカルと git のテキストは、今と同じように開く
  6. コマンドを `gnome-text-editor {file}` にすると、キャッシュの写しが開く
  7. `RVIEWER_SSH=openssh` で起動すると、xmemo でキャッシュの写しが開く
  8. 未対応の xmemo (rmemo の `d8aa70a` のビルドなど) をコマンドにして起動すると、写しが開く
  9. `RVIEWER_DIR` の `cache` に、1 で開いたファイルの写しが無い。拡張子の無いテキストも remote-ssh で開き、拡張子の無い画像は関連付けられたアプリに回る
  10. 6 の後でコマンドを `xmemo` に戻すと、起動し直さなくても remote-ssh で開く (起動時に調べたコマンドと同じため)。`gnome-text-editor {file}` で起動してから `xmemo` に変えると、起動し直すまでは写しが開く
- ⏸ 利用者確認: 接続先の了承と、1〜10 の結果
- 完了条件: 結果を進捗ログに書いた (接続先の名前は書かない)。問題があれば S2〜S4 に戻る

### S9. PR 発行  [x] 完了
- 担当: メイン
- 依存: S8
- 作業: コミットを整理し、push して PR を作り、CI (Ubuntu、Windows、`msix`) を確かめる
- ⏸ 利用者確認: コミットの一覧と PR の本文案を示し、push (S10 の後の完了の記録を含む) と PR 作成の承認を得る
- 完了条件: CI が通り、PR の URL を記録した

### S10. Windows 11 の実機での確認  [x] 完了
- 担当: 利用者 (手順はメインが示す)
- 依存: S9 (ブランチを実機で取り込むため、push の後、マージの前に行う)
- 前提: `/ssh:` に対応した xmemo を用意する (rmemo の `main` のビルドか、公開後の Store 版)
- 作業: `RVIEWER_DIR` を一時フォルダに向けて、S8 の 1〜5 を確かめる。加えて、次を確かめる
  - xmemo が見つからないとき、SSH のテキストがメモ帳で開く
  - Store 版の xmemo 1.1.0 (実行エイリアス) では、エラーにならず写しが開く
  - 1.1.0 より新しいパッケージ版の xmemo では、remote-ssh で開く。まだ無ければ、エイリアスのリンク先から版を読めることだけを確かめ、残りは公開の後に確かめる
  - パッケージ版の rviewer からでも、エイリアスを調べられる (任意。Store 版の rviewer を使っている PC では行わない)
- ⏸ 利用者確認: 結果
- 完了条件: 結果を進捗ログに書き、状態を完了にして、同じブランチに push した。問題があれば S2〜S4 に戻る

### S11. 後始末  [~] 起票する項目を利用者に確認中 (コードと文書の作業は無い)
- 担当: メイン
- 依存: S10
- 作業: 非スコープの項目と、作業中に見つけた別件を起票するか確認する
- ⏸ 利用者確認: 起票する項目
- 完了条件: 結果を利用者に伝えた

## リスクと未決事項

未決事項: なし。

リスク:

- 対応の判定は、xmemo の文言と、Windows のエイリアスの作りに頼る。変わったときは写しが開くだけで、エラーにはならない。
- 実行ファイルが対応していても、動いている xmemo が古いままだと、xmemo がエラーを出す。xmemo を起動し直せば済むので、対策しない。README に書く。
- xmemo が接続に失敗したときや、ファイルが消えていたときも、rviewer のステータス バーには「xmemo で開きました (サーバーのファイル)」と出る。理由は xmemo のタブに出る。
- これまで写しを開いていたので、試し書きをして保存しても元は変わらなかった。これからはサーバーのファイルが変わる。README に書く。

## 進捗ログ

- 2026-12-25 S1: 最新の `main` (`893b400`) から `feature/issue37-xmemo-remote` を作った。
- 2026-12-25 S2: 完了。計画との食い違いは無し。`cargo test -p rviewer-core` 412 件と `make lint` が通った。ホストに空白か制御文字があるときは、`None` でなくエラーになる (一覧や取り寄せと同じ)。
- 2026-12-25 S3: 完了。`cargo test -p rviewer-core` 417 件、`make lint`、`make check-windows` が通った。エイリアスのデータは、知られている版 (3) のときだけ読む。並びは公式の文書に無いので、S10 で確かめる。開発者モードで登録した xmemo はリンク先のパスに版が入らない見込みで、未対応とみなす。
- 2026-12-25 rmemo の `main` (`7794796`) を一時フォルダに release ビルドし、目印の文言が実行ファイルに入ることを確かめた。
- 2026-12-25 S4: 完了。判定は `SshProbe` にまとめた。コマンドが無いときに通信しないよう、`remote_location` の前にコマンドの有無を確かめる。実機での確認のため、判定の結果を `RVIEWER_DEBUG=1` の記録に書く。
- 2026-12-25 S5: 完了。`make lint`、`make test` (73 + 426 件。`snapshots` だけ ignored)、`make check-windows` が通った。
- 2026-12-25 S6: 完了。`/code-review` medium の指摘は軽微な 5 件。
  - (1) ステータス バーの文言が、サーバーのファイルを開いたときと写しを開いたときで同じ: 画面の文言が変わるので、S8 で利用者に相談する。→ 利用者の指示で、サーバーのファイルのときだけ末尾に「(サーバーのファイル)」を付けた (`OpenedWith::MemoRemote`)。
  - (2) コマンドの引数だけを変えても、起動し直すまで写しになる: 承認された方式 (文字列と組にして持つ) のまま。README に書いた。
  - (3) 20 MB を超えるテキストが開けない: 非スコープのまま。README に書いた。
  - (4) Windows で、rviewer.exe と同じフォルダに古い xmemo.exe があると、`PATH` の新しいものを調べて古いものを起動しうる: まれなので直さない。
  - (5) 文書が古い: S7 で直した。
- 2026-12-25 S7: 完了。`README.md`、`PRIVACY.md`、`STORE.md`、`CLAUDE.md` を直した。
- 2026-12-25 S8: 完了。利用者が Ubuntu の実機で 1〜10 を確かめ、すべて問題なし。xmemo は rmemo の `7794796` の release ビルド、未対応の版は PC に入っているものを使った。
- 2026-12-26 S9: 完了。PR #38 (https://github.com/cbtks/rviewer/pull/38)。`a4bd993` の CI は、Ubuntu、Windows、`msix` のすべてが成功。Windows でも `xmemo` と、xmemo に場所を渡すテストが通った。
- 2026-12-26 S10: 完了。利用者が Windows 11 の実機で確かめ、すべて問題なし (新しいステータス バーの文言、xmemo が見つからないときのメモ帳、Store 版の xmemo 1.1.0 で写しが開くことを含む)。
  - Store 版の実行エイリアスを `fsutil reparsepoint query` で見ると、版は 3、文字列はファミリ名、AUMID、リンク先の exe、`0` の順で、`parse_app_exec_link` の想定と一致した。リンク先のフォルダ名は `cbtks.xmemo_1.1.0.0_x64__...` で、版を取れる形。
  - 未確認: 1.1.0 より新しいパッケージ版の xmemo で remote-ssh で開くこと (まだ公開されていないため、公開の後に確かめる)。パッケージ版の rviewer からエイリアスを調べること (任意の項目)。

## 改訂履歴

- 2026-12-25 初版
- 2026-12-25 利用者の指示で、xmemo が `/ssh:` に対応しているかを起動時に 1 回だけ判定する方式にした。Q1 を見分け方の選択に変え、S3 (起動時の判定) を足して、以降の番号を繰り下げた
- 2026-12-25 Q1、Q2、Q4 は推奨案に決定。Q3 は利用者の指示で、対応した xmemo に渡すときは取り寄せないことにし、S2、S4、S7、S8 を直した
- 2026-12-25 承認
- 2026-12-25 利用者の指示で、サーバーのファイルを開いたときのステータス バーの文言を「<名前> を xmemo で開きました (サーバーのファイル)」にした
