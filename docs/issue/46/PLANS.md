# issue #46: MCP のリソースを追加したときに、rv の配置と rv --init を自動で行う

- 状態: 完了 (2026-12-31)
- issue: https://github.com/cbtks/rviewer/issues/46
- ブランチ: `feature/issue46-rv-setup`
- 作成: 2026-12-30

## 背景と目的

MCP のリソース (#41) を使い始めるには、Claude Code が動くコンピューターで、利用者が先に `rv` を置き、`rv --init` を実行する必要がある (README の「始め方」)。リソースの追加で「MCP」を選んだら、rviewer がこの 2 つを行い、手作業を不要にする。

- `rv` を `~/.local/bin` に置く
- `rv --init` を実行する

完了の条件は issue の 6 項目。S9 と S11 で 1 つずつ確かめる。

## 現状の調査結果

行番号は `5cb2f07` のもの。`crates/rviewer-core/src/` は `core/`、`crates/rviewer/` は `gui/` と書く。

### 追加から待ち受けまで

- 追加のダイアログの OK → `Input::ResourceAdded` → `App::resource_added` (`core/model/app.rs`) → `listen` → `Backend::start_mcp` → `McpService::start`。編集は `resource_edited` で、接続先かフォルダが変わったときに `listen` する。
- `core/mcp/service.rs` の `session` は、`rv_config::load` で `rv.json` を読み、無ければ「準備待ち」にして、1 秒から 60 秒の間隔で読み直す。`rv.json` ができれば、操作なしで待ち受けが始まる。
- パスワードと未知のホスト鍵は、状態 `NeedsAction` → ダイアログ → `Then::Listen` → `listen` でやり直す。
- 「準備待ち」の案内の文は `core/model/mcp.rs` の `panel` にある。

### SSH

- **コマンドを実行する機能も、書き込む機能も無い。** `core/remote/` にあるのは SFTP の読み取りとポート転送だけ。書き込みは、rmemo から写すときに削った。
- russh 0.66.1 の `Channel` には `exec`、`data`、`eof`、`wait` があり、終了コード (`ExitStatus`) と標準エラー (`ExtendedData`) も受け取れる。
- `connect::open_link` は、SFTP を開かずに踏み台を通して接続する。`forward::open_forward` が、`PromptState::fork` でパスワードとホスト鍵の答えを共有する手本になる。
- `testkit` は SFTP と転送だけに応え、`exec_request` を実装していない。

### `rv`

- `tools/rv/rv` は 1 ファイル、約 18 KB。先頭で Python 3.9 以上かを確かめる。rviewer の実行ファイルにも MSIX にも入っていない。
- `rv --init` は、`rv.json` があればトークンと種類を変えない。SKILL は、端末でなければ `--skill` を付けたときだけ置く。内容の違う SKILL があれば、`--skill` を付けても上書きせず、終了コード 1 を返す (`rv.json` は作られる)。トークンは出力しない。
- `make install-rv` は、説明の 1 行目 (`Makefile` の `RV_MARK`) で見分け、別の `rv` は上書きしない。
- 確かめたこと: `rv` の中身を標準入力から渡し、`python3 -c '<読んで実行する 1 行>' --init --skill` で動かせた (sh、bash、dash。`HOME` は一時フォルダ)。zsh と fish は、この PC に無いので試していない。
- `.gitattributes` が `eol=lf` なので、Windows でビルドしても、埋め込む `rv` は LF になる。

### Windows

- `rv` は `python "<場所>"` で実行する (`command_words`)。`~/.local/bin` を `PATH` に入れる必要は無い。
- **Store 版 (MSIX) は、AppData への新しい書き込みが、パッケージ専用の場所に振り替えられる** (#6 の計画)。rviewer から起動した Python にも及ぶと、`rv --init` の `rv.json` が実際の `%APPDATA%\rviewer` にできず、Claude Code が動かす `rv` から見えない。まだ確かめていない。`~/.local/bin` と `~/.claude` は AppData の外なので、振り替えの対象ではない。

### 関係するテストと issue

- テスト: `core/mcp/service_tests.rs`、`core/mcp/rv_tests.rs` (本物の `rv` を Python で動かす)、`core/remote/forward_tests.rs`、`core/model/tests.rs`、`gui/src/tests.rs`、`tools/rv/test_rv.py`。
- #47 (ヘルプ) の TIPS は、この issue の動きを前提にしている。
- #43: 窓を最小の大きさにすると、追加のダイアログの OK を押せない。文を足すと、より起きやすくなる。
- #45: Store の掲載文に MCP を書く。

## プロジェクトの流儀

出典は `CLAUDE.md`。

- 静的確認は `make lint`、全件は `make test`、部分実行は `cargo test -p rviewer-core <名前>` / `cargo test -p rviewer <名前>` / `python3 -B -m unittest discover -s tools/rv`、Windows 向けは `make check-windows`。sudo は使わない。
- 実際の設定、`~/.ssh`、`~/.claude`、`~/.local/bin`、ssh-agent に触れない。SSH のテストは testkit だけを使う。`rv` を動かすときは、`HOME`、`RVIEWER_DIR`、`CLAUDE_CONFIG_DIR` を一時フォルダに向ける。
- ロジックは `rviewer-core` に置き、Slint に依存させない。UI スレッドで通信しない。外部コマンドに端末で入力させない (`proc`)。
- `rv` は Python 3.9 以上の標準ライブラリだけの 1 ファイル。先頭の版の確認まで古い Python でも進めるよう、新しい構文を使わない。Claude Code の設定は書き換えない。
- トークンは、記録にも画面にも出さない。
- 文言、コメント、ドキュメントは日本語。テストの名前は英語の snake_case。
- SSH の実装は rmemo を参照する (読むだけ)。rmemo から写したファイルを変えたら、`CLAUDE.md` の表も直す。
- コミットは日本語の要約 + `(#46)`。PR の題も同じ形で、本文は `## 概要` / `## 変更内容` / `## テスト` と `Closes #46`。計画の場所も書く。attribution は付けない。
- push と PR の作成の前に、利用者の承認を得る。

## 方式

### 比較

決定: B (2026-12-30、利用者。Q1)

| 案 | 内容 | 利点 | 欠点 |
|---|---|---|---|
| A | SFTP で `rv` を書き、SSH で `rv --init --skill` を実行する | 手順が issue の文のとおり | SSH への書き込みと実行の両方が要る。上書きの判定などを、手元用と SFTP 用に 2 つ作る |
| **B (採用)** | `rv` に `--install` を足す。rviewer は `rv` の中身を標準入力で Python に渡し、`rv` が自分を `~/.local/bin` に置いてから `rv --init --skill` を実行する | 置く処理は `rv` の 1 か所で、ローカルとリモート、Ubuntu と Windows で同じ。SFTP の書き込みは要らない。Python が無い、古いことも、何も置く前に分かる | SSH でコマンドを実行する機能が要る (A も同じ) |
| C | rviewer が SFTP で `rv`、`rv.json`、SKILL を直接書く | SSH でコマンドを実行しない | `rv --init` を実行しないので issue と違う。設定と SKILL を作る処理を Rust にも持つ。Python が無くても気付かない |

### 流れ

```
追加のダイアログの OK
  → 準備中: python3 で rv --install を実行 (rv は標準入力で渡す)
       ├─ ローカル: 子プロセス
       └─ リモート: SSH の exec (踏み台も可)
            ├ ~/.local/bin/rv を置く
            └ rv --init --skill を実行 (rv.json と SKILL)
  → rv.json を読む → 待ち受け中 (今と同じ)
```

### `rv --install`

1. 自分の中身を得る。標準入力から実行されたときは、起動の 1 行が渡す `RV_SOURCE`。ファイルから実行されたときは、そのファイル。
2. `~/.local/bin/rv` を調べる (Windows は `%USERPROFILE%\.local\bin\rv`)。

   | 今あるもの | すること |
   |---|---|
   | 無い | 置く。フォルダも作る |
   | 中身が同じ | 書かない。実行の権限が無ければ付ける |
   | 中身の違う、この `rv` (説明の 1 行目で見分ける) | 置き換える |
   | この `rv` を指すシンボリック リンク | 変えずに使う (リポジトリの `rv` をリンクしている場合に、元を壊さない) |
   | 別のもの (フォルダ、壊れたリンクを含む) | 変えずに、理由を出して終了コード 1。`--init` も実行しない |

3. 一時ファイルに書いてから置き換える (`write_atomic`、権限は 0755)。
4. 置いた `rv` を `[sys.executable, <置いた場所>, "--init", "--skill"]` で実行し、その終了コードを返す。SKILL に書くコマンド (Windows) が、置いた場所を指すようにするため。

起動の 1 行は次のもの。`-I` は、ホームにある `json.py` などを読み込まないため。

```sh
python3 -I -B -c 'import sys;s=sys.stdin.buffer.read();exec(compile(s,"rv","exec"),{"__name__":"__main__","RV_SOURCE":s})' --install
```

Python は、Linux と SSH 先が `python3`、Windows の手元が `python` (SKILL に書くコマンドと同じ)。

### rviewer の側

- `rv` は `include_str!` で `rviewer-core` に埋め込む。ダウンロードはしない。
- 新しい `core/mcp/setup.rs` が準備を受け持つ。ローカルは `proc` の、標準入力を渡せる新しい関数、リモートは新しい `core/remote/exec.rs` を使う。
- `core/remote/exec.rs`: `open_link` で、閲覧とは別に接続する。端末 (pty) は使わない。標準出力と標準エラーは合わせて 64 KB まで、時間は 60 秒まで。踏み台には対応し、ProxyCommand は待ち受けと同じくエラーにする。
- SSH で実行するのは、上の固定の 1 行だけ。利用者の入力や設定の値を、コマンドに混ぜない。
- `start_mcp` に `setup: bool` を足す。true なら、`rv.json` を読む前に準備を行い、状態「準備中」を出す。
- 結果は、新しい知らせ `McpEvent::Setup(Result<(), String>)` で `App` に返す。

  | 準備の結果 | その後 |
  |---|---|
  | 成功 | `rv.json` を読み、待ち受ける |
  | パスワードかホスト鍵の確認が要る | 「操作待ち」。答えたら、準備からやり直す |
  | 接続の失敗 (やり直せば通りうるもの) | 「切断」。張り直しのときに、準備からやり直す |
  | 接続の失敗 (認証、ProxyCommand など) | 「エラー」 |
  | Python が無い、別の `rv` がある、SKILL の内容が違う、書けない、時間切れなど | 理由を右側とステータス バーに出し、`rv.json` を読みに進む。前からあれば、待ち受けを始められる |

- 準備が済むか、最後の行の失敗になるまで、`App` はリソースごとに「準備が要る」と覚える (メモリだけ。`config.json` には書かない)。
- 右側の理由には `rv` の出力を使う。制御文字を除き、長ければ切る。

### 決まったこと (2026-12-30、利用者)

- **Q1. 方式**: 上の表の B にする。
- **Q2. いつ実行するか**: 次のときだけ。起動時には実行しない (利用者が消したものを勝手に戻さないため)。
  - MCP のリソースを追加して OK を押したとき。issue は「MCP を選んだ際」だが、種別を選んだ時点では接続先が決まっていない。
  - 編集で、MCP の接続先か待ち受ける場所を変えたとき、または種別を MCP に変えたとき。
  - 「準備待ち」か、前の準備が失敗しているときに「再接続」を押したとき。登録済みのリソースでも使えるようにするため。
- **Q3. 確認を取るか**: 確認のダイアログは出さず、追加・編集のダイアログに「OK を押すと、Claude Code が動くコンピューターに `~/.local/bin/rv`、`rv.json`、SKILL を置きます」と書く。`rv --init` を手で実行したときは SKILL を置くかを尋ねるが、ここでは尋ねずに置くことになる (#47 の TIPS の文とも合う)。
- **Q4. すでに `rv` があるとき**: 上の表のとおり、この `rv` なら置き換え、別の `rv` なら触らない。版は比べないので、古い rviewer で追加すると、新しい `rv` が古いものに戻る。
- **Q5. リソースを削除したとき**: `rv`、`rv.json`、SKILL を残す。ほかの rviewer や端末からも使えるため。消し方は README に書く。
- **Q6. Store 版の Windows の「ローカル」**: 特別な扱いはせず、Python を普通に起動する (S2 で、振り替えが起きないと分かった)。

## スコープ

### 対象

- `tools/rv/rv`、`tools/rv/test_rv.py`
- `core/`: `proc.rs`、`remote/` (`exec.rs`、`mod.rs`、`testkit.rs`)、`mcp/` (`setup.rs`、`service.rs`、`mod.rs`)、`model/` (`app.rs`、`mcp.rs`、`job.rs`)
- `gui/`: `ui/dialogs.slint`、`src/shell.rs`、`src/tests.rs`
- `README.md`、`CLAUDE.md`、`PRIVACY.md` (日本語と英語)、`packaging/msix/STORE.md`

### 非スコープ

- Python の導入: 利用者の環境を大きく変える。無いことを知らせるだけにする。
- `PATH` の変更: 利用者のシェルの設定を書き換えることになる。
- Claude Code の設定 (`permissions.allow` など) の書き換え: #41 の方針のまま。
- SSH 先が Windows の場合: 今の MCP も、接続先の `~/.config/rviewer/rv.json` だけを見る。
- ProxyCommand を使う接続先: 待ち受けが対応していない。
- rviewer を新しくしたときの、`rv` の自動の更新: 起動時に書き込むことになる (Q2)。#49 で扱う。
- ヘルプの内容: #47 で行う。
- ダイアログの OK が隠れる問題 (#43) の修正: 別の issue がある。悪くしないことだけを確かめる。

## ステップ

### S1. 準備  [x] 完了
- 担当: メイン
- 依存: なし
- 作業: `git pull --ff-only` で `main` を最新にして `feature/issue46-rv-setup` を作り、この計画をコミットする (`issue #46 の計画を追加 (#46)`)
- 完了条件: 作業ブランチ上で `git status` がクリーン

### S2. 試作: Store 版の Windows での書き込み先  [x] 完了
- 担当: general-purpose (プログラムと手順の作成)、利用者 (Windows 11 での実行)
- 依存: S1
- 対象: 一時フォルダだけ (リポジトリは変えない)
- 作業:
  - Microsoft の文書で、パッケージのアプリの子プロセスにも AppData の振り替えが及ぶかと、`PROC_THREAD_ATTRIBUTE_DESKTOP_APP_POLICY` の使い方を調べる
  - パッケージとして動くプログラムから `python` を普通に起動した場合と、パッケージの外に出して起動した場合のそれぞれで、`%APPDATA%\rviewer-test46\` と `%USERPROFILE%\.local\rviewer-test46\` に書き、パッケージの外の PowerShell からどこに見えるかを確かめる手順を作る。`winapp` で登録する、使い捨てのパッケージ (rviewer とは別の Name) を使い、終わったら登録を外して試験用のフォルダを消す
- ⏸ 利用者確認: Windows 11 での実行と結果。Q6 の扱いの決定
- 完了条件: Q6 の扱いが決まり、進捗ログに書いた。S3 と S4 は、結果を待たずに進めてよい

### S3. `rv --install`  [x] 完了
- 担当: general-purpose
- 依存: S1
- 対象: `tools/rv/rv`、`tools/rv/test_rv.py`
- 作業:
  - 「方式」の `rv --install` を実装する。`USAGE` に足し、ほかのオプションやファイルと一緒に指定されたら、使い方の誤り (終了コード 2) にする。`VERSION` を `1.1.0` にする
  - 見分けに使う 1 行目の説明 (`__doc__` の 1 行目) は変えない
  - 子の `rv --init` の出力は、そのまま流す。OS のエラーは、日本語の `Error` にする
  - テスト: 新しく置く (Linux は権限 0755)、同じ中身なら書かない、古い `rv` を置き換える、別の `rv` とフォルダと壊れたリンクは変えずに失敗し `rv.json` も作らない、この `rv` へのリンクは残す、2 回続けて実行してもトークンが変わらない、内容の違う SKILL を残して終了コード 1、標準入力から渡して実行できる、置いた `rv` が単独で動く、出力にトークンが出ない
- 完了条件: `python3 -B -m unittest discover -s tools/rv` と `cargo test -p rviewer-core rv_tests` が通る

### S4. 子プロセスと SSH でのコマンドの実行  [x] 完了
- 担当: general-purpose
- 依存: S1
- 対象: `core/proc.rs`、`core/remote/exec.rs` (新規)、`exec_tests.rs` (新規)、`mod.rs`、`testkit.rs`
- 作業:
  - `proc.rs`: 標準入力に渡すバイト列を受け取り、終了コードと標準出力と標準エラーを返す関数を足す。0 以外の終了も値として返す。時間切れ、窓を出さないこと、別スレッドでの読み取りは `run` と共通にし、`run` の動きは変えない。相手が標準入力を読まずに終わっても失敗にしない
  - `remote/exec.rs`: `run(entry, loc, command, stdin, timeout)`。`forward.rs` と同じ形で `PromptState::fork` と `open_link` を使う。`exec` → `data` → `eof` → 終了を待つ。出力の上限、時間切れ、接続の後始末 (途中で future を捨てた場合を含む) を扱う。exec の拒否、終了コードの無い終了 (シグナル、切断) は、日本語のエラーにする
  - 失敗の分け方 (`Interaction`、やり直せるか) は `ForwardError` と揃える。`connect_failure` を共通にする
  - `testkit.rs`: `exec_request` に応える。受け取ったコマンドと標準入力を記録し、テストが決めた結果 (出力、終了コード、拒否、応答しない) を返す。本物の `rv` を試すために、テストの `HOME` でコマンドを `sh -c` に渡す設定も付ける (unix だけ)
  - テスト: 出力と終了コード、18 KB 以上の標準入力、出力の上限、時間切れ、拒否、途中の切断、パスワードと未知のホスト鍵、踏み台、ProxyCommand、閲覧の接続と同時に使えること
- 完了条件: `cargo test -p rviewer-core remote::`、`cargo test -p rviewer-core proc::`、`make lint`、`make check-windows` が通る

### S5. 準備の処理と待ち受けへの組み込み  [x] 完了
- 担当: general-purpose
- 依存: S2、S3、S4
- 対象: `core/mcp/setup.rs` (新規)、`service.rs`、`mod.rs`、`service_tests.rs`、`rv_tests.rs`、`core/model/job.rs`、`start_mcp` を実装しているテストの偽の `Backend` (`core/model/tests.rs`、`gui/src/tests.rs`)
- 作業:
  - `setup.rs`: `include_str!` した `rv` と、起動の 1 行を持つ。ローカルは `OpenContext` の `os` と `env` で子プロセスの環境 (`HOME`、`RVIEWER_DIR` など) を決める。Windows の Store 版でも、普通に起動する (Q6)
  - Python が見つからないこと (ローカルは起動の失敗、リモートは終了コード 127) を、「Python 3.9 以上が必要です」と分かる文にする。Windows の `python` が Store の案内だけのもの (終了コード 9009) も同じ扱いにする
  - `service.rs`: `McpState::Preparing` と `McpEvent::Setup` を足し、「方式」の表のとおりに動かす。準備が済んだら、張り直しでは実行しない。準備の間も、停止とほかのリソースの待ち受けを妨げない
  - `Backend::start_mcp` に `setup` を足す
  - テスト: 何も無い状態から、本物の `rv` で待ち受け中になり、続けて `rv <ファイル>` で開ける (ローカルと、testkit の SSH)。表の失敗ごとの動き。パスワードを答えた後に準備からやり直す。`setup` が false なら何も置かない。知らせにトークンが出ない。埋め込んだ `rv` に CR が無い。リモートに渡すコマンドが固定の 1 行である
- 完了条件: `cargo test -p rviewer-core mcp::`、`make lint`、`make check-windows` が通る

### S6. 状態機械  [x] 完了
- 担当: general-purpose
- 依存: S5
- 対象: `core/model/app.rs`、`core/model/mcp.rs`、`core/model/tests.rs`
- 作業:
  - 「準備が要る」の印と、前の準備の失敗の理由を、リソースごとに持つ。Q2 の決定のとおりに印を付け、`McpEvent::Setup` で消す。削除と、MCP 以外への変更でも消す
  - `listen` は印を見て `start_mcp` に渡す。停止を待ってから始めるとき、パスワードとホスト鍵に答えた後も、印を保つ
  - `McpStatus::Preparing` (文言は「準備中」) を足す。`panel` は、準備の失敗の理由を出す (待ち受け中でも出す)。「準備待ち」の案内を、「再接続」を押すと `rv` を置き直すことと、手で行う方法に直す
  - ステータス バーに、成功なら「rv を置きました」、失敗なら理由の 1 行目を出す。ダイアログは出さない
  - テスト: 追加、編集 (名前だけ、フォルダだけ、接続先、種別)、起動時、状態ごとの「再接続」で、`setup` の値が正しい。準備の途中の削除と、古い `seq` の知らせを捨てること
- 完了条件: `cargo test -p rviewer-core model::` と `make lint` が通る

### S7. 画面  [x] 完了
- 担当: general-purpose
- 依存: S6
- 対象: `gui/ui/dialogs.slint`、`gui/src/shell.rs`、`gui/src/tests.rs`
- 作業:
  - 種別が MCP のとき、置くものの説明 (Q3) を 1、2 行で出す。追加と編集の両方
  - 状態「準備中」の表示を確かめる。色は配色の表から引く
  - テスト: 説明が MCP のときだけ出る、追加すると `setup` が true で始まる、準備の失敗の理由が右側に出る
  - スナップショットを作り、既定の大きさで OK が見えることと、#43 が起きる窓の高さが今より大きくならないかを確かめる。大きくなるなら、文を短くするか置き場所を変える
- 完了条件: `cargo test -p rviewer` と `make lint` が通る。スナップショットを目で確かめた

### S8. テスト全件とレビュー  [x] 完了
- 担当: メイン (`/code-review`)
- 依存: S7
- 作業:
  - `make lint`、`make test`、`make check-windows` を実行する
  - `main` との差分をレビューする。重点: コマンドに外からの値が混ざらないか、別の `rv` やリンク先を壊さないか、トークンが出ないか、サーバーの出力をそのまま画面に出して困らないか、止めたときに接続や子プロセスが残らないか
  - 指摘は直すか、採らない理由を進捗ログに書く。直したら全件をやり直す
- 完了条件: 全件が通り、未対応の指摘が無い

### S9. Ubuntu での確認  [x] 完了
- 担当: メイン、利用者
- 依存: S8
- 作業:
  - 隔離した環境 (`HOME`、`RVIEWER_DIR`、`CLAUDE_CONFIG_DIR` が一時フォルダ) で rviewer を起動し、ローカルの MCP を追加する。`~/.local/bin/rv`、`rv.json`、SKILL ができ、待ち受け中になり、置いた `rv` でファイルが開くこと。別の `rv` があるとき、Python が見つからないときの表示
  - zsh と fish がある環境があれば、起動の 1 行を試す
- ⏸ 利用者確認: 画面の見え方と文言
- 完了条件: 結果を進捗ログに書いた

### S10. ドキュメント  [x] 完了
- 担当: general-purpose
- 依存: S9
- 対象と作業:
  - `README.md`: 「始め方」を、リソースを追加するだけの手順に直す。手で置く方法は残す。置くもの、置き換える条件、うまくいかないとき (Python が無い、別の `rv` がある、端末で `rv` が見つからない)、消し方を書く。状態の表に「準備中」を足し、「準備待ち」を直す。`rviewer` は閲覧用という説明に、例外を書く
  - `PRIVACY.md` (日本語と英語): rviewer が、手元か SSH 先に `rv`、`rv.json`、`SKILL.md` を置くこと、そのために SSH 先で Python を実行すること、残ることを書く。更新日を直す
  - `packaging/msix/STORE.md` (日本語と英語): `rv` を利用者が置くという説明を直す。元のファイルを変更しないという説明に反しないかを確かめる
  - `CLAUDE.md`: モジュールの表 (`proc`、`remote`、`mcp`、`model`)、`tools/rv` (`--install`、`rviewer-core` に埋め込まれること)、「守ること」(SSH 先で実行するのは固定の 1 行だけ)、rmemo の表 (`testkit` など)
- 完了条件: 記載が実装と一致している。`make test` が通る

### S11. PR 発行と Windows 11 の実機での確認  [x] 完了
- 担当: メイン、利用者
- 依存: S10
- 作業:
  - コミットを整理し、push して PR を作る。CI (Ubuntu、Windows、`msix`) を確かめる
  - 利用者が Windows 11 で確かめる手順を示す: SSH 先の Linux (`rv` が無い利用者かサーバー) に MCP を追加し、手作業なしで待ち受け中になり、Claude Code に頼むとファイルが開くこと。ローカルでも同じこと (自分でビルドした版と、`package.ps1 -Run` のパッケージ版)。Python が無いときの表示
  - `package.ps1 -Run` の登録を外すと、同じ場所を使う Store 版の設定も消えることを、手順に書く
- ⏸ 利用者確認: push と PR 作成の前に、コミットの一覧と PR の本文の案の承認。実機での結果
- 完了条件: PR の URL を記録し、CI が通った。issue の「完了の条件」を 1 つずつ確かめた

### S12. 後始末  [x] 完了
- 担当: メイン
- 依存: S11
- 作業: 非スコープの項目と、作業中に見つけた別件を起票するか確認する
- ⏸ 利用者確認: 起票する項目
- 完了条件: 起票した issue の番号を記録した

## リスクと未決事項

未決事項: なし。

リスク:

- 今まで SSH 先を読むだけだった rviewer が、初めて SSH 先でコマンドを実行し、ファイルを置く。実行するのは固定の 1 行だけ、置くのは `rv`、`rv.json`、SKILL だけに限る。
- `~/.local/bin` が無かった Ubuntu では、作った直後は `PATH` に入らず、ログインし直すまで Claude Code から `rv` が見つからないことがある。`PATH` は変えず、README と失敗したときの案内で伝える。
- SSH 先が、コマンドの実行を許していない (`ForceCommand` など) か、ログイン時に文字を出す設定だと、準備に失敗するか、余分な出力が混ざる。成否は終了コードだけで決め、失敗しても手で置く方法は使える。
- SSH 先の `python3` は、対話しないシェルの `PATH` で探す。pyenv などだけで入れた Python は見つからないことがある。
- Windows で Microsoft Store 版の Python を使うと、Python 自身が AppData への書き込みを振り替え、`rv.json` が rviewer から見えず「準備待ち」のままになる可能性がある (未確認)。README に書く。
- SSH 先のシェルの設定に `RVIEWER_DIR` があると、`rv.json` が別の場所にでき、「準備待ち」のままになる。今の README にある制限と同じ。
- 利用者が書き換えた SKILL は残すので、`rv` の新しい版で SKILL の文が変わっても、自動では新しくならない。

## 進捗ログ

<!-- plans-exec が追記する。YYYY-MM-DD S<番号>: <結果・判明したこと> -->

- 2026-12-30 S1: `5cb2f07` から `feature/issue46-rv-setup` を作り、計画をコミットした
- 2026-12-30 S3: `rv --install` を追加。`rv` のテスト 42 件が通った (Windows は CI で確かめる)。1 MiB を超えるファイルは「別のもの」とみなす。Windows は `NUL` を端末とみなすので、子の `rv --init` には空のパイプを渡す
- 2026-12-30 S2 (途中): 試作と手順を作った (`target/issue46-s2.zip`。コミットしない)。Windows 11 での実行は利用者の結果待ち。文書で分かったこと:
  - AppData に新しく作るファイルは、パッケージごとの場所に振り替わる。AppData の外は振り替わらない。子プロセスに及ぶかは、文書と実際の報告が合わず、実機で確かめる
  - Microsoft Store 版の Python は、rviewer と関係なく自分でも AppData を振り替えるとみられる。その場合、手で実行した `rv --init` の `rv.json` も rviewer から見えない (未確認。試作の対照で確かめる)
- 2026-12-30 S4: `proc::run_with_input` と `remote::exec::run`、testkit の exec への対応を追加。`remote::` 150 件、`proc::` 17 件、lint、Windows 向けの確認が通った。失敗は `ExecError` で、接続の失敗と切断 (`Connect`。中身は `ForwardError`) と、接続の後の失敗と全体の時間切れ (`Run`) に分けた
- 2026-12-30 S2 (途中): Windows 11 (10.0.26300) での 1 回目の結果。`python` は Python install manager の実行エイリアス (`WindowsApps\python.exe`) で、実体は `%LOCALAPPDATA%\Python\pythoncore-3.15-64\python.exe` (3.15.2)
  - パッケージのプロセス自身の書き込みは振り替わった (試験は有効)。普通の起動でも breakaway でも、子と孫はパッケージの外で動き、`rv.json` は実際の `%APPDATA%` にできた。手で実行した場合も同じ
  - エイリアスを経由したので外に出た可能性があり、エイリアスでない `python.exe` (python.org 版など) でも同じかは分からない。実体の `python.exe` を直接指定して、もう 1 回確かめる
- 2026-12-30 S2: 2 回目 (実体の `python.exe` を直接指定) も同じ結果。普通の起動で、子も孫もパッケージの外で動き、`rv.json` は実際の `%APPDATA%` にできた。Q6 は「普通に起動する」で確定。Microsoft Store 版の Python は、この PC に無いので試していない
- 2026-12-30 S5: `mcp::setup` と、`McpState::Preparing`、`McpEvent::Setup`、`start_mcp` の `setup` を追加。全件 (rviewer 81 件、rviewer-core 566 件)、lint、Windows 向けの確認が通った。知らせの順は「準備中 → `Setup` → 接続中 → 待ち受け中など」。操作待ち、切断、エラーのときは `Setup` を送らない。ローカルの準備は、途中で止めても子プロセスが最長 60 秒残る
- 2026-12-30 S6: 追加、接続先か種別の変更、「準備待ち」か準備の失敗の後の「再接続」で準備を頼むようにし、結果を右側とステータス バーに出す。`model::` 99 件と全件 (rviewer 81 件、rviewer-core 570 件)、lint、Windows 向けの確認が通った
- 2026-12-30 S7: 追加・編集のダイアログに、置くものの説明を 1 行足した。編集では「接続先 (場所) を変えると」と書く。MCP のときは「(空なら自動)」を表示名の欄の右へ移し、OK が隠れ始める窓の高さは前と同じ (ローカル 356px、SSH 442px)。右側の長い理由は最小の窓でも読めて「再接続」を押せる。Windows のフォントで説明が 1 行に収まるかは S11 で見る
- 2026-12-30 S8: レビューの指摘は 4 件 (セキュリティの指摘は無し)
  - 直した: Windows で環境変数の名前が `Path` だと落ちるテスト。Python が 3.9 より古いときの理由の文字化け (UTF-8 で書く)
  - 採らない: 切断の後の準備のやり直しで「準備中」を出すこと。つながらない間、「切断」と交互に出てちらつく。「接続中」も同じ扱い
  - S10 で行う: `PRIVACY.md`、`CLAUDE.md`、`README.md`、`STORE.md` の更新
- 2026-12-30 S9: 隔離した環境で起動するスクリプトを用意し、利用者に画面の確認を依頼した (結果待ち)
- 2026-12-30 S10: `README.md`、`PRIVACY.md`、`STORE.md`、`CLAUDE.md` を更新した。`rv` のテスト 43 件と cargo のテスト全件が通った。`SKILL_TEMPLATE` を変えた版では、前の版の SKILL が「内容の違う SKILL」になり、準備が失敗と出る (README に書いた)
- 2026-12-30 S11: 利用者の承認を得て、push と PR の作成を行った。S9 の画面の確認の結果は、まだ受け取っていない
- 2026-12-30 S11: PR #48 (https://github.com/cbtks/rviewer/pull/48) を作った。CI は 3 つとも通った (Windows は rviewer 82 件、rviewer-core 532 件、`rv` 43 件のうち 10 件は飛ばす)。Windows 11 の実機での確認を利用者に依頼した
- 2026-12-30 S9: 利用者が Ubuntu で確かめ、問題なしとの回答を得た (依頼したのは、隔離した環境でのローカルの追加で、何も無い状態、別の `rv` がある状態、Python が見つからない状態の 3 つ)
- 2026-12-31 S11: 利用者が Windows 11 で確かめ、問題なしとの回答を得た (CI の MSIX から取り出した exe で、ローカルと SSH 先の追加、それぞれの Claude Code から開くこと)。パッケージ版での確認は、今は実施できないとのことで省いた。パッケージから起動した Python の書き込み先は S2 の試作で確かめてあるが、パッケージ版の rviewer での通しの確認は残っている
- 2026-12-31 S12: 置いた `rv` と SKILL の更新を #49 に起票した。#45 に、パッケージ版での通しの確認を足し、審査向けの注記の項目を今回の変更に合わせた

## 改訂履歴

- 2026-12-30 初版
- 2026-12-30 利用者の承認。Q1 から Q5 を推奨のとおりに決定。Q6 は S2 の結果で確定する
- 2026-12-30 S2 の結果で Q6 を「普通に起動する」に確定し、S5 と対象の記述を直した
