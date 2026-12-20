# issue #12: Windows で、config.json をほかのアプリが開いていると設定の保存に失敗することがある

- 状態: 完了 (2026-12-20)
- issue: https://github.com/cbtks/rviewer/issues/12
- ブランチ: `feature/issue12-config-save`
- 作成: 2026-12-20

## 背景と目的

Windows では、`config.json` をほかのアプリが読み取りで開いているだけで、設定の保存が「アクセスが拒否されました」で失敗する。#8 で取り寄せたファイルについて直した問題と同じもの。

完了条件:

- `config.json` を読み取りで開いたままでも、Windows で保存できる。そのテストがある。
- 保存に失敗したとき、今と同じく一時ファイルが残らず、元の `config.json` が壊れない。

## 現状の調査結果

- `Config::save` (`crates/rviewer-core/src/config.rs:370`) は、同じフォルダの一時ファイルに書いてから、`tempfile` の `persist` (同 383 行) で置き換える。Windows の `persist` は、置き換え先が開かれていると os error 5 で失敗する。
- **再現した。** `origin/main` (`f5eae76`) の `config.rs` をリポジトリの外の小さな crate に写し、`config.json` を開いたまま保存するテストを書いたところ、os error 5 で失敗した。
- 失敗したときの影響: 呼び出し元は `App::save_now` (`crates/rviewer-core/src/model/app.rs:533`) だけ。
  - ステータス バーに「設定を保存できません: …」を出す。予約は消えるので、次に設定を変えるか終了するまで保存し直さない。
  - 終了時の保存 (`quit`、同 541 行) で失敗すると、そのまま終了するので利用者は気付けない。その回の変更が失われる。
- #8 の修正は `backends::persist_to` (`crates/rviewer-core/src/backends.rs:100`) にある。`keep` で一時ファイルを確定し、`std::fs::rename` で置き換え、失敗したら一時ファイルを消す。
- `persist` を使っている場所は、`Config::save` が最後の 1 か所。
- 既存のテスト: `config::tests` の `test_roundtrip` と `save_format_and_defaults` が保存を確かめている。`isolated()` が `RVIEWER_DIR` を一時ディレクトリに向けるので、実際の設定には触れない。
- `README.md` と `PRIVACY.md` は保存の方法に触れていない。保存するものと場所も変わらない。
- 関連: #8 (PR #11。同じ問題を取り寄せで直した)。

### 修正案の確認

同じ小さな crate に「方式」の P1 を当てると、`config.json` を開いたままの保存と、失敗時に一時ファイルが残らないことのテストを含め、49 件がすべて通った (Windows 11)。この crate にあるのは `config`、`osdep`、`appearance`、`proc` だけで、`backends` の変更と全件のテストは S3 と S4 で確かめる。リポジトリのコードは変えていない。

## プロジェクトの流儀

出典: `CLAUDE.md`、マージ済み PR #11 / #13、`git log`。

- 開発機 (Windows) には `make` が無い。cargo コマンドを直接実行する。
- テスト全件: `cargo test --workspace`。部分実行: `cargo test -p rviewer-core <名前の一部>`。Windows でも全件が通る。
- `-p` を付けると feature の組が変わり、依存ライブラリの再コンパイルが走ることがある。`cargo test --workspace --no-run` でビルドし、表示された 2 つの実行ファイルを直接走らせると速い。それぞれ `crates/rviewer-core` と `crates/rviewer` を作業フォルダにし、全件のときは同時に走らせる。
- 静的確認: `cargo fmt --all --check` と `cargo clippy --workspace --all-targets -- -D warnings`。コミットの前に通す。
- 実際の設定 (`%APPDATA%\rviewer`) に触れない。`RVIEWER_DIR` を一時ディレクトリに向ける。sudo の要るコマンドは使わない。
- 動きの OS 差は作らない。コメントとドキュメントは日本語。
- コミットメッセージ: 日本語の要約の末尾に `(#12)`。2 行目は空行、3 行目以降に必要なら詳細。
- PR: 題は日本語の要約に `(#12)`。本文は `## 概要` / `## 変更内容` / `## テスト` と末尾の `Closes #12`。計画が `docs/issue/12/PLANS.md` にあると書く。
- push と PR の作成の前に、利用者の承認を得る。

## 方式

置き換えに `std::fs::rename` を使うことは、#8 の比較で決めたものに合わせる (再試行やロックより失敗が少なかった。`docs/issue/8/PLANS.md` の「方式」)。決めるのは、処理の置き場所。

決定: P1 (利用者の承認、2026-12-20)。

| 案 | 内容 | 利点 | 欠点 |
|---|---|---|---|
| **P1. `osdep` に共通の関数を置く (推奨)** | `osdep::replace_file(tmp, dest) -> io::Result<()>` を作り、`Config::save` と `backends::persist_to` の両方から呼ぶ | 置き換えの方法と注意点が 1 か所になる。OS の違いを集める `osdep` の役割に合い、`config` も `backends` も既に `osdep` を使っている | #8 で直した `backends.rs` にも手が入る (動きは変わらない) |
| P2. `Config::save` に同じ処理を書く | `config.rs` だけを変える | 変更が最も小さい | 同じ処理と注意点が 2 か所に分かれる |
| P3. `Config::save` から `backends::persist_to` を呼ぶ | 既存の関数をそのまま使う | 新しい関数が要らない | `backends` は `config` に依存しているので、依存が循環する。エラーの型も違い、メッセージにパスが加わる |

## スコープ

### 対象

- `crates/rviewer-core/src/osdep.rs`: `replace_file` とそのテスト
- `crates/rviewer-core/src/config.rs`: `Config::save` とテスト
- `crates/rviewer-core/src/backends.rs`: `persist_to` の中身
- `CLAUDE.md`: `osdep` の説明

### 非スコープ

- 削除の共有を許さずに開いているアプリがあるときの保存: `rename` でも失敗し、今と同じくエラーを表示する。相手が閉じるまで置き換えられない。
- 保存に失敗したときの自動の再試行と、終了時に失敗したことの通知: 原因の大半が無くなる見込みで、足すなら画面の動きの検討が要る。
- 2 つの rviewer を同時に動かしたとき、後から保存した内容で上書きされること: 以前からの動きで、今回の失敗とは別の問題。

## ステップ

### S1. 準備  [x] 完了
- 担当: メイン
- 依存: なし
- 作業:
  - `main` に切り替えて最新にし、`feature/issue12-config-save` を作る
  - `docs/issue/12/PLANS.md` をコミットする (`issue #12 の計画を追加 (#12)`)
- 完了条件: `git status` がクリーンで、作業ブランチ上にいる

### S2. 失敗するテストの追加  [x] 完了
- 担当: general-purpose
- 依存: S1
- 対象: `crates/rviewer-core/src/config.rs` のテスト
- 作業: `isolated()` を使い、次の 2 件を足す
  - `save_while_reader_has_file_open`: 保存した `config.json` を `fs::File::open` で開いたまま、`show_hidden` を `true` にしてもう一度 `save` し、成功すること。読み直すと `show_hidden` が `true` で、設定のフォルダには `config.json` だけがあること
  - `save_failure_leaves_no_temp`: `config.json` の場所に空でないフォルダを置くと `save` がエラーになり、`.config-*.json` が残らないこと
- 完了条件: Windows で `save_while_reader_has_file_open` だけが os error 5 で失敗し、`config::` のほかのテストは PASS (修正の前に不具合を捉えていることの確認。ここではコミットしない)

### S3. 修正  [x] 完了
- 担当: general-purpose (S2 と同じサブエージェントでよい)
- 依存: S2
- 対象: `osdep.rs`、`config.rs`、`backends.rs` (いずれも `crates/rviewer-core/src/`)
- 作業:
  - `osdep.rs` に `pub fn replace_file(tmp: tempfile::NamedTempFile, dest: &Path) -> io::Result<()>` を足す。中身は今の `persist_to` と同じ順 (`into_temp_path().keep()` → `fs::rename` → 失敗なら `fs::remove_file`)。`persist` を使わない理由と、`keep` を先に行う理由のコメントも `persist_to` から移す
  - `osdep.rs` の先頭の「rviewer の都合で変えた点」に、`replace_file` を足したことを書く
  - `Config::save` の `persist` を `osdep::replace_file(tmp, &self.path)` に変える。直前のコメント「失敗したときは TempFile の drop で…」を、今の動きに合わせて直す
  - `backends::persist_to` は `osdep::replace_file` を呼び、今と同じ形 (`<dest>: <エラー>`) の `BackendError` に変える。関数の型と、呼び出し元は変えない
  - `osdep.rs` にテスト `replace_file_keeps_dest_on_failure` を足す。置き換え先が空でないフォルダのときにエラーになり、フォルダの中身がそのままで、一時ファイルが消えること
- 完了条件: `config::`、`osdep::`、`backends::` のテストが全件 PASS。`grep -rn "\.persist(" crates` が 0 件

### S4. テスト全件と静的確認  [x] 完了
- 担当: メイン
- 依存: S3
- 作業:
  - `cargo fmt --all --check` と `cargo clippy --workspace --all-targets -- -D warnings`
  - `cargo test --workspace` の全件
  - 修正とテストをコミットする
- 完了条件: すべて通り、失敗が 0 件。失敗があれば原因を特定し、S3 に戻る

### S5. レビュー  [x] 完了
- 担当: メイン (`/code-review`)
- 依存: S4
- 作業: `main` との差分をレビューし、指摘を直すか、採らない理由を進捗ログに書く
- 完了条件: 未対応の指摘が無い。直したときは S4 をやり直して全件 PASS

### S6. ドキュメント  [x] 完了
- 担当: メイン
- 依存: S5
- 対象: `CLAUDE.md`
- 作業:
  - 「crate の構成」の `osdep` の行に、ファイルの置き換え `replace_file` を足す。保存や取り寄せの置き換えには `tempfile` の `persist` ではなくこれを使う、と書く
  - 「rmemo からコピーしたコード」の `osdep.rs` の行の「変えた点」に、`replace_file` を足したことを書く
  - `README.md` と `PRIVACY.md` は、書いてある内容が変わらないので直さない
- 完了条件: `CLAUDE.md` の記述が実装と一致している

### S7. PR 発行  [x] 完了
- 担当: メイン
- 依存: S6
- 作業:
  - コミットを整理し、push して PR を作る (書式は「プロジェクトの流儀」)
  - 利用者に Ubuntu で `make test` と `make lint` を実行してもらい (了承済み、2026-12-20)、結果を PR の「テスト」に書く
- ⏸ 利用者確認: push と PR 作成の前に、コミットの一覧と PR の本文案を示して承認を得る。あわせて、非スコープの項目を起票するかと、S8 の記録を同じブランチに push してよいかも尋ねる
- 完了条件: PR の URL と Ubuntu の結果を記録した

### S8. 後始末  [x] 完了
- 担当: メイン
- 依存: S7
- 作業:
  - S7 で承認された項目だけを起票する
  - PR の URL、Ubuntu の結果、起票の結果を計画に書き、状態を「完了」にして、**PR のマージの前に** push する (#8 では、マージの後に記録したので PR がもう 1 つ要った)
  - 記録を push したら、マージしてよいことを利用者に伝える
- 完了条件: 完了の記録が PR に含まれている

## リスクと未決事項

- 未決事項は無い。処理の置き場所は P1、非スコープは上のとおりに決まった (2026-12-20)。
- リスク: `backends::persist_to` は #8 で直したばかりの処理。中身を移すだけにとどめ、#8 で足した `test_store_` の 3 件で動きが変わらないことを確かめる。
- リスク: この開発機では Linux での動作を確かめられない。Linux の `persist` も rename で置き換えるので動きは変わらない見込みだが、S7 の Ubuntu での実行で確かめる。

## 進捗ログ

<!-- plans-exec が追記する。YYYY-MM-DD S<番号>: <結果・判明したこと> -->

- 2026-12-20 S1: `main` (`f5eae76`) から作業ブランチを作り、計画をコミットした。
- 2026-12-20 S2: テスト 2 件を足した。修正の前は `save_while_reader_has_file_open` だけが os error 5 で失敗し、不具合を捉えていることを確かめた。
- 2026-12-20 S3: `osdep::replace_file` を作り、`Config::save` と `backends::persist_to` から呼ぶ形にした。`.persist(` は 0 件になった。
- 2026-12-20 S4: fmt と clippy が通り、Windows で全件 PASS (rviewer-core 354 件、rviewer 57 件。`snapshots` は ignored)。
- 2026-12-20 S5: `/code-review` (high) の指摘は 0 件。コードは変えていない。
- 2026-12-20 S6: `CLAUDE.md` の `osdep` の説明と、コピーしたコードの表に `replace_file` を足した。
- 2026-12-20 S7: 利用者の承認を得て push し、PR を作成した: https://github.com/cbtks/rviewer/pull/14 。Ubuntu での確認は、利用者の結果待ち。非スコープの 2 件は起票しない案を示し、起票の希望は無かった。
- 2026-12-20 S7: 利用者が Ubuntu で実行した結果、`make test` は全件 PASS (rviewer-core 380 件、rviewer 58 件)。`make lint` (fmt と clippy) も通った。
- 2026-12-20 S8: 起票した issue は無い。完了の記録を、マージの前に PR #14 へ入れた。

## 改訂履歴

- 2026-12-20 初版
- 2026-12-20 利用者の承認を受け、方式 (P1)、非スコープ、Ubuntu での確認を決定として記録
