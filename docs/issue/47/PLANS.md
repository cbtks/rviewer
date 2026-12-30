# issue #47: ヘルプの「rviewer について」を機能の説明にし、今の内容は「バージョン情報」に移す

- 状態: 実行中 (承認 2026-12-31) <!-- レビュー待ち | 承認済み (YYYY-MM-DD) | 実行中 | 完了 (YYYY-MM-DD) | 中止 -->
- issue: https://github.com/cbtks/rviewer/issues/47
- ブランチ: `feature/issue47-help`
- 作成: 2026-12-31

## 背景と目的

「ヘルプ」には、バージョンとライセンスを出す「rviewer について」しかなく、rviewer で何ができるかをアプリの中で読めない。機能の説明を「rviewer について」に、今の内容を「バージョン情報」にする。

完了の条件は issue の 5 項目。S5 と S8 で 1 つずつ確かめる。

## 現状の調査結果

行番号は `901ea04` のもの。`crates/rviewer-core/src/` は `core/`、`crates/rviewer/` は `gui/` と書く。

- メニュー: `gui/src/menu.rs:148` の `help` に 1 項目 (`id::ABOUT`)。`ui/app.slint` は `menu-help` の行を順に出すだけなので、項目を足しても直さなくてよい。
- 流れ: `Command::About` → `core/model/app.rs:1849` が `Request::About { title: "rviewer", message }` を出す → `gui/src/dialogs.rs:175` の `present` が `Dlg.kind = 5` → `gui/ui/dialogs.slint:422` の表示 (版、MIT License、`AboutSlint`、OK)。閉じるのは OK、Enter、Esc (`gui/src/shell.rs:696`)。
- ダイアログの箱は、幅 460px (追加・編集は 540px)、高さは窓の高さまで。**中身をスクロールする作りは無く**、窓より高い中身は下が切れる (#43)。
- 右側の MCP の表示 `McpView` (`gui/ui/app.slint:86`) は `ScrollView` を使い、最小の窓でも読める。手本にできる。
- 開いている間のキーは、ダイアログの `FocusScope` だけが受ける。今は Enter と Esc だけ。
- Slint 1.19 の `StyledText` は Markdown を表示できるが、対応するのは段落、リスト、太字、コードなどで、**見出しは対応外** (`i-slint-common` の `styled_text.rs`)。
- Markdown を HTML にしてブラウザで開く処理は `core/opener.rs:603` の `open_markdown`。実在のファイルを渡す必要があり、行番号と HTML タグの設定に従う。
- `AboutSlint` の表示は、Slint の Royalty-free License の条件。README と CLAUDE.md に「rviewer について」に出すと書いてある。

### issue の文と実装の違い

| issue の文 | 実際 | 直し方 |
|---|---|---|
| xmemo 1.1.0 以上なら、リモートのファイルを直接編集 | 1.1.0 は対象外で、`/ssh:` に対応した 1.1.0 より後の版。その版は Store で未公開 (#39) | 「1.1.0 より後の版」にする |
| Markdown 以外も、リモートのまま開く (とも読める) | xmemo で直接開くのは SSH のテキストだけ。git は常に複製 | 「SSH のテキスト」と書く |
| リソース内のファイルは F5 で最新になる | F5 はツリーを読み直す (git は表示中のブランチを取得し直す)。開いてあるブラウザの表示は変わらず、rviewer から開き直すと新しくなる | そのとおりに書く |
| 一時ディレクトリの複製 | rviewer のキャッシュに取り寄せた複製 | 「手元に取り寄せた複製」 |
| MCP のリソースを追加したサーバに rv と SKILL が入る | #46 で実装済み。`rv.json` も作る。ローカルなら手元に入る | 文を合わせる |

### 関係するテスト

- `gui/src/menu.rs` の `labels_carry_keys_and_marks` (ヘルプの項目)、`every_entry_maps_to_a_command`
- `gui/src/tests.rs:1452` の `about_and_error_dialogs_close_with_enter_or_escape`、スナップショット `i-about`、`j-about-dark`
- `core/model/tests.rs:1780` 付近 (`Command::About`)

## プロジェクトの流儀

出典は `CLAUDE.md`。

- 静的確認は `make lint`、全件は `make test`、部分実行は `cargo test -p rviewer-core <名前>` / `cargo test -p rviewer <名前>`、Windows 向けは `make check-windows`。互いに関係しない確認は同時に動かす。sudo は使わない。
- 実際の設定に触れない。手動の確認は `RVIEWER_DIR=$(mktemp -d)` で隔離する。
- ロジックと文は `rviewer-core` に置き、Slint に依存させない。色は配色の表 (`Pal`) から引く。ダイアログは窓の中の膜で作る。OS で動きを変えない。
- 文言、コメント、ドキュメントは日本語。テストの名前は英語の snake_case。
- コミットは日本語の要約 + `(#47)`。PR の題も同じ形で、本文は `## 概要` / `## 変更内容` / `## テスト` と `Closes #47`。計画の場所も書く。attribution は付けない。
- push と PR の作成の前に、利用者の承認を得る。

## 方式

### 表示の方法 (Q1)

| 案 | 利点 | 欠点 |
|---|---|---|
| **A. 窓の中のダイアログ (スクロール)** | ほかのダイアログと同じ操作。ブラウザが要らず、外観の設定に従う。画面なしのテストで確かめられる | 見出しと箇条書きを出す部品と、キーでのスクロールを作る。文字の選択とリンクは無い |
| B. HTML にしてブラウザで開く | 変換は今の処理を使える。広い画面で読め、文字の選択と検索もできる | 押すと別のアプリに移る。説明の文をファイルに書き出す必要があり、行番号などの設定の影響も受ける |
| C. 右側に出す (MCP の状態と同じ) | 広い。スクロールの手本がある | 見ていたツリーを隠すので、戻し方と、リソースの選択との関係を決める必要がある |

推奨は **A**。文の量は窓 2 枚分ほどで、ブラウザに移るほど長くない。

決定: A (2026-12-31、利用者)

### A の作り

- 文は `core/help.md` (新規) に置き、`core/help.rs` (新規) が `include_str!` で埋め込む。見出し (`# `)、箇条書き (`- `)、段落だけを読み、`HelpLine { kind: Heading | Bullet | Paragraph, text }` の並びにする。ほかの記法は使わない。
- `Command::Help` と `Request::Help { title, lines }` を足す。`Command::About` は「バージョン情報」のまま使う (名前は変えない)。
- `Dlg.kind` に 6 を足す。箱の幅は 640px まで。`ScrollView` に見出し、箇条書き、段落を並べ、OK はスクロールの外に置く (最小の窓でも押せる)。
- キー: ↑ / ↓ で少し、PageUp / PageDown / Space で 1 画面、Home / End で端へ。Enter と Esc で閉じる。

### 利用者に決めてもらうこと

| | 内容 | 推奨 |
|---|---|---|
| Q1 | 表示の方法 | A (窓の中のダイアログ) |
| Q2 | メニューの並び | 「rviewer について」、「バージョン情報」の順。多くのアプリと同じく、版の情報を最後にする |
| Q3 | 「バージョン情報」のダイアログの題 | 今の「rviewer」を「バージョン情報」にする。中身は変えない |
| Q4 | 説明の文 | 下の案 |

決定: Q1 から Q3 は推奨のとおり。Q4 は、案の「写し」を「複製」に直したもの (2026-12-31、利用者。「写し」は口語で、マニュアルやヘルプでは使わない)

### 説明の文の案 (Q4)

issue の文をもとに、上の表の違いを直し、「使い方」を書いた。

```markdown
# 機能概要

rviewer は、ローカル ディレクトリ、リモート ディレクトリ (SSH)、git リポジトリをひとつの一覧で管理し、ツリーで中身を見るためのビューアです。主に、次のような使い方を想定した開発者向けのツールです。

- AI エージェントが生成した Markdown を手軽に読む
- ほかの人が作業中の git の worktree やブランチを、手元に展開せずにレビューする

このために、次の機能があります。

- Markdown のファイルは、ローカル、リモート、git のブランチのどこにあっても、行番号付きの HTML に変換して、手元の Web ブラウザで表示します (Mermaid の図にも対応)。
- Markdown 以外のファイルは、対応するアプリで開きます。ローカル以外のファイルは、手元に取り寄せた複製を開きます。
- テキストを開くコマンドが xmemo (1.1.0 より後の版) なら、SSH 先のテキストを複製でなくサーバーのファイルとして開き、編集してそのまま保存できます。
- MCP サーバーの機能で、AI エージェントに「XXXX を rviewer で表示して」と頼むと、そのファイルが手元で開きます (今は Claude Code だけに対応)。
- MCP サーバーは、SSH でつないだ先の Claude Code からも使えます。SSH のポート転送を使うので、SSH 先から手元のコンピューターに直接つながる必要はありません。

# 使い方

- 「ファイル」→「リソースを追加...」で、見たいフォルダ、SSH 先、git リポジトリを登録します。
- 左の一覧でリソースを選ぶと、右にファイルのツリーが出ます。git リポジトリは、ブランチを選ぶと出ます。
- ファイルをダブルクリックするか、選んで Enter を押すと開きます。
- Claude Code から開くには、種別「MCP」のリソースを追加します。「待ち受け中」になったら、Claude Code に「README.md を rviewer で表示して」のように頼みます。Claude Code が動くコンピューターに、Python 3.9 以上が必要です。
- テキストを開くアプリは、「設定」→「テキストを開くコマンド...」で変えられます。

# TIPS

- F5 で、表示中のツリーを最新にします (git は、表示中のブランチを取得し直します)。ブラウザで表示中の Markdown は、rviewer から開き直すと新しくなります。
- git のリソースを右クリックして「ブランチ一覧を更新」を選ぶと、ブランチの一覧を取り直します。
- Markdown の行番号と、Markdown の中の HTML タグの扱い (既定は、安全なタグだけを HTML として表示) は、「表示」メニューで変えられます。
- MCP のリソースを追加すると、Claude Code が動くコンピューターに、コマンド (~/.local/bin/rv)、その設定 (rv.json)、SKILL (~/.claude/skills/rv) が置かれます。
```

## スコープ

### 対象

- ヘルプのメニュー、2 つのダイアログ、説明の文、テスト、README と CLAUDE.md
- 利用者向けの文書 (README、PRIVACY.md、Store の掲載文) と画面の文言に残る「写し」「写す」を直す

### 非スコープ

- ほかのダイアログのスクロール (#43): 別の issue がある。今回の部品が手本になる。
- 説明の英語版: 画面の文言は日本語だけ (CLAUDE.md)。
- 説明の中のリンク、文字の選択、検索: 詳しい説明は README にある。
- Store の掲載文: 機能は変わらない。

## ステップ

### S1. 準備  [x] 完了
- 担当: メイン
- 依存: なし
- 作業: `main` を最新にして `feature/issue47-help` を作り、この計画をコミットする
- 完了条件: 作業ブランチの上で `git status` がきれい

### S2. 説明の文と状態機械 (`rviewer-core`)  [x] 完了
- 担当: general-purpose
- 依存: S1
- 対象: `core/help.md`、`core/help.rs` (新規)、`core/lib.rs`、`core/model/app.rs`、`core/model/tests.rs`
- 作業:
  - Q4 で決まった文を `help.md` に置き、`help::lines()` で行の並びにする。改行コードが CRLF でも同じ結果にする
  - `Command::Help` と `Request::Help { title: "rviewer について", lines }` を足す。`Request::About` の `title` を Q3 のとおりにする
  - テスト: 見出しが「機能概要」「使い方」「TIPS」の順、どの行も空でない、記法の印 (`#`、`-`、`` ` ``、`**`) が文に残らない、`Command::Help` で `Request::Help` が出る、`Command::About` は今までどおり
- 完了条件: `cargo test -p rviewer-core help` と `cargo test -p rviewer-core model::` が通る

### S3. メニューとダイアログ (`rviewer`)  [x] 完了
- 担当: general-purpose
- 依存: S2
- 対象: `gui/src/menu.rs`、`gui/src/dialogs.rs`、`gui/src/shell.rs`、`gui/ui/dialogs.slint`、`gui/src/main.rs` (必要なら)、`gui/src/tests.rs`
- 作業:
  - `id::HELP` を足し、メニューを Q2 の並びにする
  - `Dlg.kind == 6` を「A の作り」のとおりに作る。開くたびに先頭から表示する。種類 5 のコメントを「バージョン情報」に直す (`AboutSlint` は残す)
  - テスト: 2 つの項目からそれぞれのダイアログが出る。Enter、Esc、OK で閉じる。480x240 の窓でも OK を押せ、End で最後の行まで送れる。上下の端より先へは送らない。閉じて開き直すと先頭に戻る。種類 5 に `AboutSlint` がある
  - スナップショット: 説明の先頭と末尾 (ライトとダーク)、最小の窓、「バージョン情報」。画像を見て、切れや重なりが無いことを確かめる
- 完了条件: `cargo test -p rviewer`、`make lint`、`make check-windows` が通り、画像に問題が無い

### S4. テスト全件とレビュー  [~] 実行中
- 担当: メイン (`/code-review`)
- 依存: S3
- 作業: `make lint`、`make test`、`make check-windows`。差分をレビューし、指摘を直すか、採らない理由を進捗ログに書く
- 完了条件: 未対応の指摘が無く、全件が通る

### S5. Ubuntu での確認  [~] 実行中
- 担当: メイン、利用者
- 依存: S4
- 作業: `RVIEWER_DIR=$(mktemp -d) make run` で起動し、2 つの項目を開く。マウスのホイールとキーで最後まで読めるか、文と見え方に問題が無いかを見てもらう
- ⏸ 利用者確認: 見え方と文
- 完了条件: 結果を進捗ログに書いた

### S6. ドキュメント  [x] 完了
- 担当: general-purpose
- 依存: S5
- 対象: `README.md`、`CLAUDE.md`、`PRIVACY.md`、`packaging/msix/STORE.md`、`core/mcp/open.rs` (エラーの文言 1 か所)
- 作業:
  - README: 版の確かめ方 (90 行目付近)、メニューの表 (213)、「rviewer について」の説明 (219)、xviewer との違い (505)、Slint の表示の場所 (574)。説明のダイアログのキーも書く
  - CLAUDE.md: `AboutSlint` の場所 (「流儀」の Slint の項)、モジュールの表 (`help`、`model`)、`ui/dialogs.slint` の行。機能を変えたら `help.md` も直すことを「流儀」に足す
  - 「写し」を「複製」に、「写す」を「コピーする」か「複製する」に直す (README 14 行、PRIVACY.md と STORE.md の日本語が 1 行ずつ、`core/mcp/open.rs` の「写しに印を付けられません」)。コードのコメント、CLAUDE.md、過去の計画は変えない。文言に頼るテストがあれば合わせる
- 完了条件: `git grep -n "写" README.md PRIVACY.md packaging/msix/STORE.md` に、複製の意味の「写し」「写す」が無い。`make lint` と `make test` が通る。`git grep -n "rviewer について"` の結果が、どれも新しい意味に合っている (過去の計画とチェックリストは変えない)

### S7. PR 発行  [ ] 未着手
- 担当: メイン
- 依存: S6
- 作業: push して PR を作り、CI (Ubuntu、Windows、`msix`) を確かめる
- ⏸ 利用者確認: push と PR 作成の前に、コミットの一覧と本文の案の承認
- 完了条件: PR の URL を記録し、CI が通った

### S8. Windows 11 での確認  [ ] 未着手
- 担当: 利用者
- 依存: S7
- 作業: CI の MSIX から取り出した `rviewer.exe` で、S5 と同じことを確かめる。文字の折り返し、スクロール、ダークの見え方
- ⏸ 利用者確認: 結果
- 完了条件: 結果を進捗ログに書き、issue の「完了の条件」を 1 つずつ確かめた

### S9. 後始末  [ ] 未着手
- 担当: メイン
- 依存: S8
- 作業: 作業中に見つけた別件を起票するか確認する
- ⏸ 利用者確認: 起票する項目
- 完了条件: 起票した issue の番号、または無いことを記録した

## リスクと未決事項

- Store の掲載文は、リポジトリを直しても、次に提出するまで公開中のページは変わらない。
- 文が古くなる: 機能を変えたときに `help.md` の直し忘れが起きる。CLAUDE.md に書いて防ぐ。
- xmemo の版: 対応した版が公開されたら、「1.1.0 より後の版」を具体的な版に直せる。#39 で確かめるときに見直す。

## 進捗ログ

<!-- plans-exec が追記する。YYYY-MM-DD S<番号>: <結果・判明したこと> -->
- 2026-12-31 S1: `feature/issue47-help` を作り、計画をコミットした
- 2026-12-31 S2、S3: 説明の文と、スクロールするダイアログを足した。S2 だけではビルドが通らないので、1 つのコミットにした。説明の箱は、キーで送るために中の高さを参照するので、`if` で囲まず隠しておく。全件 (rviewer 87 件、rviewer-core 574 件、`rv` 43 件)、lint、Windows 向けの確認が通った。マウスのホイールは S5 で見る
- 2026-12-31 S6: 説明の文が決まっているので、S5 を待たずに始めた
- 2026-12-31 S6: README、CLAUDE.md を 2 つの項目に合わせ、利用者向けの文書とエラーの文言の「写し」「写す」を「複製」「コピーする」に直した。`tools/rv/rv` の先頭の説明にも「写す」があるが、画面に出ないコード内の説明なので変えていない。`make lint` と `make test` が通った
- 2026-12-31 S5: 利用者に画面の確認を依頼した (結果待ち)

## 改訂履歴

- 2026-12-31 初版
- 2026-12-31 利用者の承認。Q1 から Q3 は推奨のとおり、Q4 は「写し」を「複製」に直して決定。利用者向けの文書に残る「写し」も S6 で直すことにした
