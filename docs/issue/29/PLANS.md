# issue #29: テキスト ファイルを開くコマンドの既定を xmemo に変更する (Windows、Ubuntu)

- 状態: 完了 (2026-12-24) <!-- レビュー待ち | 承認済み (YYYY-MM-DD) | 実行中 | 完了 (YYYY-MM-DD) | 中止 -->
- issue: https://github.com/cbtks/rviewer/issues/29
- ブランチ: `feature/issue29-xmemo-default`
- 作成: 2026-12-24

## 背景と目的

テキストを開くコマンドの既定を、`memo` から `xmemo` ([rmemo](https://github.com/cbtks/rmemo)) に変える。

完了条件:

1. 設定が無い状態で起動すると、Ubuntu と Windows のどちらでも、テキスト ファイルが `PATH` にある `xmemo` で開く。空白や日本語を含むパスでも開く
2. `xmemo` が見つからないときは、今と同じく、Windows はメモ帳、Ubuntu は関連付けられたアプリで開く
3. 利用者が `memo` 以外に変えたコマンドは、更新の後もそのまま使われる
4. 既存の設定の `memo` が、「方式」で決めたとおりに扱われ、README に書いてある
5. 既定値と既存の設定の扱いのテストがあり、Ubuntu と Windows 11 の実機で確かめてある

## 現状の調査結果

行番号は `c7b2323` のもの。

- 既定値の `"memo"` は 4 か所に直接書いてある: `config.rs:248` (`Config::new`)、`config.rs:336` (`apply_json`。値が無いか空のとき)、`opener.rs:343` (`build_memo_command`。空のとき)、`opener.rs:506` (`OpenOptions::default`)。どちらも `crates/rviewer-core/src/` の下。
- `Config::to_json` は `memo_command` を必ず書く。利用者が変えていなくても `"memo_command": "memo"` が残り、選んだ値と区別できない。xviewer の既定も `memo` で、`config.json` を写した場合も同じ。
- `Config::apply_json` は知らない項目を無視する。設定に項目を足しても、前の版の rviewer で読める。
- ダイアログの答え (`Input::MemoCommand`、`model/app.rs:456`) は、前後の空白を除いてすぐ保存する。
- コマンドは `opener.rs` の `which` が `PATH` (Windows は `PATHEXT` も) から探し、無ければ `send_to_memo` がメモ帳か関連付けられたアプリに回す。ここは変えなくてよい。
- 引用符が閉じていないときの文言「memo コマンドの引用符が閉じていません」(`opener.rs:341`) は画面に出る。文言を確かめるテストは無い。
- `memo` を既定として確かめているテスト: `config.rs` の `save_format_and_defaults` と `lenient_types`、`opener.rs` の `memo_command_build`、`memo_command_windows_strips_quotes`、`open_text_goes_to_memo`、`model/tests.rs:1557`。`model/tests.rs` の偽の `Backend` (169 行) と文言 (1062、1246 行) も `memo` を使う。
- Windows の Store 版の xmemo は、cbtks/rmemo#26 (マージ済み) で実行エイリアス `xmemo.exe` を宣言した。1.1.0 から `xmemo` で起動できる。issue のコメントによると、Windows 11 の実機で、rviewer からパッケージ版の xmemo でテキストが開くことを確認済みで、rviewer 側の変更は要らない。Store で 1.1.0 が公開済みかは確かめていない。
- この開発機 (Ubuntu) の `PATH` には `xmemo` があり、`memo` は無い。

## プロジェクトの流儀

出典は `CLAUDE.md`。

- 静的確認は `make lint`、テストの全件は `make test`、部分実行は `cargo test -p rviewer-core config::` など、Windows 向けの確認は `make check-windows`。sudo は使わない。
- 実際の設定に触れない。手動の確認は `RVIEWER_DIR=$(mktemp -d)` で隔離する。
- 文言、コメント、ドキュメントは日本語。rmemo と xviewer は読むだけで、変更しない。
- コミットは日本語の要約 + `(#29)`。PR の題も同じ形で、本文は `## 概要` / `## 変更内容` / `## テスト` と `Closes #29`。計画の場所も書く。
- push と PR の作成の前に利用者の承認を得る。

## 方式

### 既定値

`config.rs` に `pub const DEFAULT_MEMO_COMMAND: &str = "xmemo";` を置き、4 か所ともこれを使う。設定のキー `memo_command` と、コードの中の名前 (`build_memo_command`、`OpenedWith::Memo` など) は変えない。

### 既存の設定の `memo`

決定: B (2026-12-24、利用者が決定)。保存されている `memo` には触れず、変えたい人は「設定」→「テキストを開くコマンド...」で変える。

| 案 | 内容 | 利点 | 欠点 |
|---|---|---|---|
| A1. 1 回だけ置き換える | 値がちょうど `memo` で、移行済みの印が無ければ `xmemo` にする。保存するときは必ず印を書く | 既存の環境でも既定が変わる。後から `memo` を選び直せる | 設定の項目が 1 つ増える。わざと `memo` を使っている人も 1 回は変わる |
| A2. 読むたびに置き換える | 印を持たず、`memo` はいつも `xmemo` とみなす | 最も簡単 | ダイアログで `memo` を選んでも、次の起動で `xmemo` になる。避けるには `memo {file}` と書く必要がある |
| A3. `PATH` を見て置き換える | `memo` が無く `xmemo` があるときだけ置き換える | `memo` を使えている人の動きが変わらない | 設定の読み込みが `PATH` に依存する。両方ある環境では変わらない |
| **B. 新しい設定だけ変える (採用)** | 既存の値には触れない | 処理が増えない | 既存の環境では何も変わらない |

B での動き:

- `xmemo` になるのは、`config.json` が無いとき、壊れているとき、`memo_command` が無いか空のとき。
- 保存されている `memo` は、xviewer から写した設定も含めて、`memo` のまま使う。`memo` が見つからなければ、今と同じくメモ帳か関連付けられたアプリで開く。
- 移行の処理と、設定の項目は足さない。

### Store 版の xmemo

比較不要: rmemo 側で実行エイリアスに対応済み。rviewer は README に「1.1.0 から」と書くだけにする。

## スコープ

### 対象

- `crates/rviewer-core/src/`: `config.rs`、`opener.rs`、`model/tests.rs`
- `README.md`、`PRIVACY.md`、`packaging/msix/STORE.md`、`CLAUDE.md`

### 非スコープ

- 版を上げることと Store への提出: 出すときに別に行う (#25 と同じ)。
- 設定のキーとコードの中の `memo` の名前の変更: 既存の設定を読めなくなるか、動きの変わらない差分が増えるだけになる。
- 既存の設定の `memo` の置き換え: 「方式」で B に決めた。
- 1.1.0 より前の Store 版の xmemo を探して起動すること: 更新すれば使える。
- xviewer の既定の変更: 別のリポジトリ。
- コマンドが `PATH` に無くても、カレント ディレクトリに同じ名前のファイルがあると、ほかのアプリに回さずエラーになること (`opener.rs` の `command_exists`。S4 で見つけた): `memo` のときからの動きで、既定の変更とは別の不具合。

## ステップ

### S1. 準備  [x] 完了
- 担当: メイン
- 依存: なし
- 作業: `main` を最新にして `feature/issue29-xmemo-default` を作り、この計画をコミットする (`issue #29 の計画を追加 (#29)`)
- 完了条件: 作業ブランチ上で `git status` がクリーン

### S2. 修正とテスト  [x] 完了
- 担当: general-purpose
- 依存: S1
- 対象: `crates/rviewer-core/src/` の `config.rs`、`opener.rs`、`model/tests.rs`
- 作業:
  - `config.rs`: `DEFAULT_MEMO_COMMAND` を足し、`Config::new` と `apply_json` で使う
  - `opener.rs`: `build_memo_command` と `OpenOptions::default` で `config::DEFAULT_MEMO_COMMAND` を使う。「空なら `memo`」のコメントを直す。引用符の文言を「テキストを開くコマンドの引用符が閉じていません」にする
  - 「現状の調査結果」に挙げたテストの期待値を `xmemo` に直す。`model/tests.rs` の偽の `Backend` と文言もそろえる。`Fake::with_cmd("memo")` で既定の動きを見ているテスト (`binary_goes_to_associated_app`、`unknown_binary_content_goes_to_associated_app`、`markdown_opens_in_browser`) も `xmemo` にする (`memo` のままだと、既定のコマンドがある場合の確認にならない)
  - `config.rs` にテストを足す
    - `memo_command_defaults_to_xmemo`: `memo_command` が無い、空、`null` のとき、どれも `xmemo`
    - `saved_memo_command_is_kept`: `memo`、`memo --new {file}`、`gedit {file}`、`C:\\tools\\memo.exe` は、読んで保存し、読み直してもそのまま
  - `opener.rs` にテストを足す: `open_text_path_with_space_and_japanese`。`メモ 1.txt` を既定の設定で開くと、LIN と WIN のどちらでも、`xmemo` とパスの 2 要素で起動する
  - `git grep -n '"memo"' crates` で残りを確かめ、既定値として使う所が無いことを見る (残るのは、保存された `memo` を確かめるテストだけ)
  - コミットする (例: `テキストを開くコマンドの既定を xmemo にする (#29)`)
- 完了条件: `cargo test -p rviewer-core` が全件 PASS、`make lint` が通る

### S3. テスト全件  [x] 完了
- 担当: メイン
- 依存: S2
- 作業: `make lint`、`make test`、`make check-windows`
- 完了条件: すべて成功。`reconnect_gives_up_when_server_gone` だけが失敗したときは、既知の #21 かを単独の実行で確かめる

### S4. レビュー  [x] 完了
- 担当: メイン (`/code-review`)
- 依存: S3
- 作業: `main` との差分をレビューし、指摘を直すか、採らない理由を進捗ログに書く
- 完了条件: 未対応の指摘が無い。直したら S3 をやり直す

### S5. ドキュメント  [x] 完了
- 担当: メイン (小さな変更なので自分で行う)
- 依存: S4
- 作業:
  - `README.md`
    - 「必要なもの」の `memo` の行を、`xmemo` ([rmemo](https://github.com/cbtks/rmemo)) にする。Windows の Store 版は 1.1.0 から使えることを書く
    - 「ファイルの開き方」の「その他のテキスト」の `memo` 2 か所を `xmemo` にする。前の版で設定を保存した環境では `memo` のまま変わらないことと、`xmemo` にするにはダイアログで変えることを足す
    - 「設定ファイル」の表の `memo_command` の既定を `xmemo` に直す
    - 「xviewer との違い」に、既定のコマンドが違うことと、xviewer の `config.json` を写したときは `memo` のまま使うことを足す
  - `PRIVACY.md`: 44 行と 122 行の既定のコマンドを `xmemo` にし、5 行と 83 行の更新日を作業の日にする
  - `packaging/msix/STORE.md`: 178 行の `a command named "memo"` を `"xmemo"` にする
  - `CLAUDE.md`: `opener` の行の「memo」を「テキストを開くコマンド (既定は `xmemo`)」にする
  - コミットする (例: `既定のコマンドが xmemo になったことを文書に反映 (#29)`)
- 完了条件: 記載が実装と一致し、`git grep -n '`memo`\|"memo"' -- '*.md' ':!docs'` に残るのが、既存の設定と xviewer の説明だけ

### S6. Ubuntu の実機での確認  [x] 完了
- 担当: メインが準備し、利用者が操作する
- 依存: S5
- 作業: 一時フォルダに `a.txt` と `メモ 1.txt` を作り、それをリソースにした設定を `RVIEWER_DIR` の一時フォルダに置いて、次を確かめる。起動するコマンドはメインが示す
  1. `memo_command` の無い設定: どちらのファイルも xmemo で開き、ステータス バーに `xmemo` と出る
  2. `"memo_command": "memo"` の設定: 終了した後も `memo` のまま。`memo` が `PATH` に無ければ、関連付けられたアプリで開く
  3. 2 の状態から、ダイアログで `xmemo` に変える: xmemo で開き、起動し直しても `xmemo` のまま
  4. `"memo_command": "gedit {file}"`: 変わらない
  5. `xmemo` の無い `PATH` (`xdg-open` は残す) で起動: 関連付けられたアプリで開く
- ⏸ 利用者確認: 1〜5 の結果
- 完了条件: 結果を進捗ログに書いた。問題があれば S2 に戻る

### S7. PR 発行  [x] 完了
- 担当: メイン
- 依存: S6
- 作業: コミットを整理し、push して PR を作り、CI (Ubuntu、Windows、`msix`) を確かめる
- ⏸ 利用者確認: コミットの一覧と PR の本文案を示し、push (S8 の後の完了の記録を含む) と PR 作成の承認を得る
- 完了条件: CI が通り、PR の URL を記録した

### S8. Windows 11 の実機での確認  [x] 完了
- 担当: 利用者 (手順はメインが示す)
- 依存: S7 (ブランチを実機で取り込むため、push の後、マージの前に行う)
- 作業: `RVIEWER_DIR` を一時フォルダに向けて `cargo run -p rviewer` で起動し、次を確かめる
  1. S6 の 1〜4 と同じ内容 (`memo` が無いときはメモ帳。4 のコマンドは Windows にあるものに替える。開く先は、実行エイリアスか `PATH` にある `xmemo.exe`)
  2. `xmemo` が見つからないとき (エイリアスを切るか、`PATH` から外す)、メモ帳で開く
  3. 任意: パッケージ版の rviewer (`package.ps1 -Run`) からも xmemo で開く。Store 版の rviewer を使っている PC では、同じ設定の場所を使うので行わないか、先に `config.json` を写しておく
- ⏸ 利用者確認: 結果
- 完了条件: 結果を進捗ログに書き、状態を完了にして、同じブランチに push した。問題があれば S2 に戻る

### S9. 後始末  [ ] PR の作成の後に行う。結果は利用者に伝え、ここには記録しない
- 担当: メイン
- 依存: S8
- 作業: 非スコープの項目と、作業中に見つけた別件を起票するか確認する
- ⏸ 利用者確認: 起票する項目
- 完了条件: 結果を利用者に伝えた

## リスクと未決事項

未決事項: なし。既存の設定の `memo` の扱いは、利用者が B に決めた (2026-12-24)。

リスク:

- 一度でも設定を保存した環境では、更新しても `memo` のまま変わらない。README に変え方を書く。
- Store の xmemo が 1.1.0 より前の PC では、更新するまでメモ帳で開く。rviewer の次の版は、xmemo 1.1.0 の公開の後に出すのがよい。

## 進捗ログ

- 2026-12-24 S1: 最新の `main` (`c7b2323`) から `feature/issue29-xmemo-default` を作った。
- 2026-12-24 S2: 完了。計画との食い違いは無し。`opener.rs` のコメントで、既定のコマンド名と読める「memo」4 か所も直した。
- 2026-12-24 S3: 完了。`make lint`、`make test` (402 + 73 件。`snapshots` だけ ignored)、`make check-windows` が通った。
- 2026-12-24 S4: 完了。`/code-review` medium の指摘は 2 件。(1) 文書が `memo` のまま: S5 で直した。(2) `command_exists` がカレント ディレクトリのファイルも見る: 以前からの動きなので直さず、非スコープに書いた。
- 2026-12-24 S5: 完了。`README.md`、`PRIVACY.md`、`STORE.md`、`CLAUDE.md` を直した。
- 2026-12-24 S6: 完了。利用者が Ubuntu (Wayland) の実機で 1〜5 を確かめ、すべて期待どおりだった。4 は `gedit` が無いので `gnome-text-editor {file}` で確かめた。
- 2026-12-24 S7: 完了。https://github.com/cbtks/rviewer/pull/32 を作った。CI は、1 回目に Ubuntu で `reconnect_gives_up_when_server_gone` だけが失敗した (既知の #21 と同じ行、同じメッセージ)。失敗したジョブを再実行し、すべて通った。
- 2026-12-24 S8: 保留。xmemo 1.1.0 が Microsoft Store の認定中で、まだ確かめられない。認定が終わって確認が済むまで、PR #32 はマージしない (利用者が決定)。
- 2026-12-24 S8: 完了。xmemo 1.1.0 が Microsoft Store で公開された後に、利用者が Windows 11 の実機で確かめ、問題は無かった。任意の 3 (パッケージ版の rviewer) を行ったかは聞いていない。

## 改訂履歴

- 2026-12-24 初版
- 2026-12-24 承認。既存の設定の `memo` は変えない (B) に決定。移行の処理とそのテストを外し、S2、S5、S6、S8 を直した
- 2026-12-24 S8 は xmemo 1.1.0 の認定の後に行い、それまで PR をマージせずに待つことにした (利用者が決定)
