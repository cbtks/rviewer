# issue #8: Windows で失敗するテスト 19 件を直す

- 状態: 完了 (2026-12-20)
- issue: https://github.com/cbtks/rviewer/issues/8
- ブランチ: `feature/issue8-windows-tests`
- 作成: 2026-12-20

## 背景と目的

Windows での `cargo test --workspace` は、`main` (`fc5814d`) で 19 件失敗する (rviewer-core 17 件、rviewer 2 件)。新しい失敗を見分けにくく、CI (#5) の Windows のジョブも通せない。19 件のうち 15 件は、製品の不具合が原因で失敗している。

完了条件:

- Windows で `cargo test --workspace` の全件が通る (`#[ignore]` の `snapshots` を除く)。
- テストを消したり、Windows で丸ごと飛ばしたりして通さない。

## 現状の調査結果

2026-12-20 に Windows 11 (rustc 1.100.1、git 2.56.1) で実行して、19 件の失敗を再現した。原因は 4 つ。

| 原因 | 件数 | テスト | 種類 |
|---|---|---|---|
| A. git のキャッシュのフォルダ名に使えない文字が入る | 14 | `gitrepo::tests` の 3 件 (`test_branches_and_tree`、`test_refresh_sees_new_commit`、`test_ls_tree_commit_is_special`)、`model::tests` の 11 件 (`git_*` 2 件、`branch_list_*` 2 件、`refresh_branches_*` 5 件、`context_menu_only_on_git_row`、`f5_git_refetches_and_reopens_same_place`) | 製品の不具合 |
| B. 同じファイルへの置き換えが重なると、アクセス拒否になる | 1 | `backends::tests::test_store_concurrent_same_destination` | 製品の不具合 |
| C. `Os::Linux` を渡しながら、Windows の実在のパスを使っている | 3 | `model::form::tests::local_existing_and_missing_folder`、rviewer の `add_dialog_local_enter_adds_and_returns_focus` と `missing_local_folder_asks_before_registering` | テストの問題 |
| D. Linux でだけ正当な名前を、Windows の `PathBuf` で確かめている | 1 | `backends::tests::test_cache_path_windows_rejections` | テストの問題 |

### A. git のキャッシュのフォルダ名

- `Repo::new` (`crates/rviewer-core/src/gitrepo.rs:183`) は、フォルダ名を `<repo_name(url)>-<ハッシュ>` にする。`repo_name` (同 132 行) は、URL にパスの部分が無いと URL 全体を返す。
- `file://C:\...\work` は `/` が無いのでホスト名だけの URL と読まれ、フォルダ名が `file://C:\...\work-<ハッシュ>` になる。clone の前のフォルダ作成が os error 123 で失敗する。`git` 自体はこの URL を読める。
- テストだけの問題ではない。利用者が `file://C:\...` を登録しても失敗する。`https://example.com` のようなパスの無い URL や、名前に `:` などを含む URL でも、同じ形のフォルダ名になる。

### B. 同じファイルへの置き換え

- `persist_to` (`crates/rviewer-core/src/backends.rs:100`) は、`tempfile` の `persist` で置き換える。Windows ではこれが `MoveFileExW` で、置き換え先をほかが開いていると os error 5 で失敗する。
- 3 つのリモートの View (`SshCmdView`、`SshLibView`、`GitView`) の `fetch` が、すべてここを通る。仕事は別スレッドで並行に動くので、製品でも起こりうる。外部のアプリが読んでいる間に同じファイルを開き直したときも同じ。

8 スレッドで 60 回ずつ (計 480 回)、256 KB のファイルを同じ場所に置き換えて、失敗の数を測った。「開いたまま」の 2 列は 1 スレッドで 3 回。

| 案 | 書き込みだけ | 別のスレッドが読み続ける | 削除の共有を許して開いたまま | 削除の共有を許さずに開いたまま |
|---|---|---|---|---|
| 今のまま (`persist`) | 183 / 480 | 478 / 480 | 3 / 3 | 3 / 3 |
| B1. 置き換えをロックで 1 つずつにする | 0 / 480 | 449 / 480 | 3 / 3 | 3 / 3 |
| B2. 失敗したら 1 秒まで再試行する | 0 / 480 | 6 / 480 (合計 10 秒) | 3 / 3 | 3 / 3 |
| **B3. `std::fs::rename` を使う** | **0 / 480** | **0 / 480** | **0 / 3** | 3 / 3 |

### C と D

- C: `default_name` (`model/resources.rs:72`) は、`os` が Linux なら `/` だけを区切りとして扱う。この動きは正しい。テストが一時ディレクトリの `C:\...\docs` を `Os::Linux` と一緒に渡すので、表示名がパス全体になる。
- D: `C:x` は Linux では正当なファイル名だが、Windows の `PathBuf` に足すとドライブの指定になり、`cache_path` の「`base` の下か」の検査で正しく拒否される。ほかの 4 つの名前は Windows でも通る。

### 修正案の確認

リポジトリの外の写しに、下の「方式」の修正 (新しいテストを除く) を当てて実行した。**rviewer-core 348 件、rviewer 57 件がすべて通り、失敗は 0 件**だった (`snapshots` の 1 件は `#[ignore]`)。リポジトリのコードは変えていない。

### 関連

- #5 (CI): この issue の後に Windows のジョブを通せる。#4 (窓が黒いまま固まる) と #9 (CI での MSIX) は別件。
- 見つかった経緯: `docs/issue/6/PLANS.md` の非スコープと S15。

## プロジェクトの流儀

出典: `CLAUDE.md`、マージ済み PR #7 / #10、`git log`。

- 開発機 (Windows) には `make` が無い。cargo コマンドを直接実行する。
- テスト全件: `cargo test --workspace`。部分実行: `cargo test -p rviewer-core <名前の一部>`。
- `-p` を付けると feature の組が変わり、依存ライブラリの再コンパイルが走ることがある。全件を速く確かめるときは、`cargo test --workspace --no-run` でビルドし、表示された 2 つの実行ファイルを同時に走らせる。それぞれ `crates/rviewer-core` と `crates/rviewer` を作業フォルダにする。
- 静的確認: `cargo fmt --all --check` と `cargo clippy --workspace --all-targets -- -D warnings`。コミットの前に通す。
- 実際の設定 (`%APPDATA%\rviewer`) に触れない。`RVIEWER_DIR` を一時ディレクトリに向ける。sudo の要るコマンドは使わない。
- 動きの OS 差は作らない。コメントとドキュメントは日本語。
- コミットメッセージ: 日本語の要約の末尾に `(#8)`。2 行目は空行、3 行目以降に必要なら詳細。
- PR: 題は日本語の要約に `(#8)`。本文は `## 概要` / `## 変更内容` / `## テスト` と末尾の `Closes #8`。計画が `docs/issue/8/PLANS.md` にあると書く。
- push と PR の作成の前に、利用者の承認を得る。

## 方式

決定: 次の A〜D で進める (利用者の承認、2026-12-20)。

- **A: フォルダ名に使えない文字を `_` に置き換える。** 対象は制御文字と `\ / : < > " | ? *`。後ろにハッシュが付くので、置き換えで名前が重なっても別のフォルダになる。どちらの OS でも同じにする。普通の URL のフォルダ名は変わらず、今のキャッシュを使い続けられる。テストの URL だけを `file:///C:/...` に直す案は、製品の不具合が残るので採らない。
- **B: B3 (`std::fs::rename`)。** 測定の結果が最も良く、待ち時間もロックも要らない。
- **C: 実在のパスを使うテストには `Os::current()` を渡す。** Windows 形式のパスの表示名は、`default_name_local` が `Os::Windows` を渡して、どちらの OS でも確かめている。
- **D: `C:x` の 1 つだけを、Windows で実行するときに飛ばす。** 残りの名前は Windows でも確かめる。

## スコープ

### 対象

- `crates/rviewer-core/src/gitrepo.rs`、`crates/rviewer-core/src/backends.rs`
- `crates/rviewer-core/src/model/form.rs` と `crates/rviewer/src/tests.rs` (テストだけ)
- `CLAUDE.md` の「19 件が失敗する」の記述

### 非スコープ

- CI の追加: #5 で扱う。
- 削除の共有を許さずに開いているアプリがあるときの置き換え: B3 でも失敗し、今と同じくエラーを表示する。開いている側が閉じるまで置き換えられず、別名で保存するなら仕様の検討が要る。
- `file://C:\...` の既定の表示名が URL 全体になること: 動作に支障は無く、利用者が表示名を付けられる。`parse_url` の解釈を変えると影響が広い。

## ステップ

### S1. 準備  [x] 完了
- 担当: メイン
- 依存: なし
- 作業:
  - `main` を最新にし、`feature/issue8-windows-tests` を作る
  - `docs/issue/8/PLANS.md` をコミットする (`issue #8 の計画を追加 (#8)`)
- 完了条件: `git status` がクリーンで、作業ブランチ上にいる

### S2. 修正: git のキャッシュのフォルダ名 (A)  [x] 完了
- 担当: general-purpose
- 依存: S1
- 対象: `crates/rviewer-core/src/gitrepo.rs`
- 作業:
  - 名前の中の制御文字と `\ / : < > " | ? *` を `_` に置き換える非公開の関数 `cache_name(&str) -> String` を足す
  - `Repo::new` のフォルダ名を `cache_name(&repo_name(&url))` から作る。`repo_name` は表示名にも使うので変えない。ハッシュは今と同じく元の URL から作る
  - `Repo::dir` のコメントを、置き換えのことが分かるように直す
  - テスト `test_repo_dir_replaces_unsafe_chars` を足す。`file://C:\Users\me\work`、`https://example.com`、`https://example.com/a:b` のそれぞれで、`dir` の親が `<cache>/git` で、フォルダ名に上の文字が無いこと。`https://example.com/a:b` と `https://example.com/a_b` が別のフォルダになること
  - 既存の `test_repo_dir` (普通の URL の名前) は変えない
- 完了条件: `cargo test -p rviewer-core gitrepo::` と `cargo test -p rviewer-core model::tests::` が全件 PASS

### S3. 修正: ファイルの置き換え (B) と `C:x` (D)  [x] 完了
- 担当: general-purpose
- 依存: S2 (同じ crate のビルドが重ならないよう、順に行う)
- 対象: `crates/rviewer-core/src/backends.rs`
- 作業:
  - `persist_to` を、次の順の処理に変える
    1. `tmp.into_temp_path().keep()` で一時ファイルを確定する。Windows で付く「一時ファイル」の属性もここで外れるので、必ず置き換えの前に行う
    2. `fs::rename(&path, dest)` で置き換える
    3. 失敗したら `path` を `fs::remove_file` で消し、今と同じ形 (`<dest>: <エラー>`) の `BackendError` を返す
  - `std::fs::rename` を使う理由 (`persist` は Windows で、置き換え先が開かれていると失敗する) をコメントに書く
  - テスト `test_store_while_reader_has_file_open` を足す。`store` で書いたファイルを `fs::File::open` で開いたまま、もう一度 `store` して成功すること。開いていたハンドルからは古い中身、パスからは新しい中身が読めること
  - テスト `test_store_failure_leaves_no_temp` を足す。`dest` が空でないフォルダのときにエラーになり、`.rviewer-*.part` が残らないこと
  - `test_cache_path_windows_rejections` の Linux の名前の確認で、`C:x` だけを `cfg!(windows)` のときに飛ばす。理由をコメントに書く
- 完了条件: `cargo test -p rviewer-core backends::` が全件 PASS

### S4. 修正: テストに渡す OS (C)  [x] 完了
- 担当: general-purpose
- 依存: S3
- 対象: `crates/rviewer-core/src/model/form.rs`、`crates/rviewer/src/tests.rs`
- 作業:
  - `local_existing_and_missing_folder` の `check` に渡す `Os::Linux` を `Os::current()` に変える。ほかのテストは変えない
  - `crates/rviewer/src/tests.rs` の `Deps { os: Os::Linux, .. }` (222 行付近) を `Os::current()` に変える。この値は追加と編集のダイアログの検証だけが使う。`Config::at` と `SystemBackend::with` の `Os::Linux` は変えない
- 完了条件: `cargo test -p rviewer-core model::form::` が PASS し、`cargo test -p rviewer` が全件 PASS (`snapshots` は ignored)

### S5. テスト全件と静的確認  [x] 完了
- 担当: メイン
- 依存: S4
- 作業:
  - `cargo fmt --all --check` と `cargo clippy --workspace --all-targets -- -D warnings`
  - `cargo test --workspace` の全件
  - 並行の試験は偶然通ることがあるので、rviewer-core のテストの実行ファイルで `test_store_` を 20 回繰り返す
  - 修正を論理的な単位でコミットする
- 完了条件: すべて通り、失敗が 0 件。失敗があれば原因を特定し、該当ステップに戻る

### S6. レビュー  [x] 完了
- 担当: メイン (`/code-review`)
- 依存: S5
- 作業: `main` との差分をレビューし、指摘を直すか、採らない理由を進捗ログに書く
- 完了条件: 未対応の指摘が無い。直したときは S5 をやり直して全件 PASS

### S7. ドキュメント  [x] 完了
- 担当: メイン
- 依存: S6
- 対象: `CLAUDE.md`
- 作業: 「コマンド」の「Windows での `cargo test --workspace` は、以前から 19 件が失敗する…」の項目を、「Windows でも `cargo test --workspace` の全件が通る」に変える。`README.md` は失敗に触れておらず、`PRIVACY.md` も保存するものが変わらないので直さない。`docs/issue/6/PLANS.md` は当時の記録なので直さない
- 完了条件: `CLAUDE.md` に「19 件」が残っていない

### S8. PR 発行  [x] 完了
- 担当: メイン
- 依存: S7
- 作業:
  - コミットを整理し、push して PR を作る (書式は「プロジェクトの流儀」)
  - Linux でテストを実行したかどうかを、PR の「テスト」に事実のとおり書く
- ⏸ 利用者確認: push と PR 作成の前に、コミットの一覧と PR の本文案を示して承認を得る。あわせて、Ubuntu での `make test` と `make lint` の実行を依頼する (利用者は了承済み、2026-12-20)
- 完了条件: PR の URL を記録した

### S9. 後始末  [x] 完了
- 担当: メイン
- 依存: S8
- 作業: 非スコープの項目と、作業中に見つけた別件を issue にするかを利用者に確認し、承認されたものを起票する
- ⏸ 利用者確認: 起票する項目
- 完了条件: 起票した issue の番号、または起票しないことを記録した

## リスクと未決事項

- **決定 (2026-12-20): 設定の保存は、この issue では変えない。** `Config::save` (`crates/rviewer-core/src/config.rs:383`) も `persist` を使うので、`config.json` をほかが開いている間は同じ理由で保存に失敗しうる。失敗しているテストは無く、実際に起きた報告も無い。S9 で起票するかを決める。
- リスク: この開発機では Linux での動作を確かめられない。A は使えない文字を含む名前のときだけ動きが変わり、B は Linux では今と同じ rename になる見込みだが、確認は Ubuntu での実行が要る (S8)。
- リスク: 使えない文字を含む名前のリポジトリは、Linux でキャッシュのフォルダ名が変わる。次に開いたときに clone し直し、古いフォルダはキャッシュに残る。
- リスク: B3 の結果は、開発機の一時フォルダ (Windows 11) で測ったもの。ネットワーク ドライブなど別の種類のファイル システムでは確かめていない。

## 進捗ログ

<!-- plans-exec が追記する。YYYY-MM-DD S<番号>: <結果・判明したこと> -->

- 2026-12-20 S1: `main` (`fc5814d`) から作業ブランチを作り、計画をコミットした。
- 2026-12-20 S2: `cache_name` を足し、`Repo::new` のフォルダ名にだけ使った。gitrepo の 10 件と model の 41 件が PASS。
- 2026-12-20 S3: `persist_to` を `fs::rename` に変え、テスト 2 件を足した。backends の 17 件が PASS。
- 2026-12-20 S4: 実在のパスを使うテストに `Os::current()` を渡した。model::form の 7 件が PASS。
- 2026-12-20 S5: fmt と clippy が通り、Windows で全件 PASS (rviewer-core 351 件、rviewer 57 件。`snapshots` は ignored)。`test_store_` の繰り返しは 20 回とも PASS。
- 2026-12-20 S6: `/code-review` (high) の指摘は 0 件。コードは変えていない。
- 2026-12-20 S7: `CLAUDE.md` の「19 件が失敗する」を、全件が通ることに変えた。
- 2026-12-20 S8: 利用者の承認を得て push し、PR を作成した: https://github.com/cbtks/rviewer/pull/11 。Ubuntu での `make test` と `make lint` は、利用者の結果待ち。
- 2026-12-20 S8: 利用者が Ubuntu で実行した結果、`make test` は全件 PASS (rviewer-core 377 件、rviewer 58 件)。`make lint` (fmt と clippy) も通った。
- 2026-12-20 S8: 利用者が PR #11 をマージした (`2c58a00`)。issue #8 も閉じた。
- 2026-12-20 S9: 利用者の承認を得て、設定の保存 (`Config::save`) の件を #12 として起票した。排他で開かれたファイルの取り寄せと、`file://C:\...` の既定の表示名は起票していない。

## 改訂履歴

- 2026-12-20 初版
- 2026-12-20 利用者の承認を受け、方式、設定の保存の扱い、Ubuntu での確認を決定として記録
