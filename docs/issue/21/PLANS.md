# issue #21: SSH の再接続のテスト reconnect_gives_up_when_server_gone がまれに失敗する

- 状態: 完了 (2026-12-26) <!-- レビュー待ち | 承認済み (YYYY-MM-DD) | 実行中 | 完了 (YYYY-MM-DD) | 中止 -->
- issue: https://github.com/cbtks/rviewer/issues/21
- ブランチ: `feature/issue21-testkit-drop`
- 作成: 2026-12-26

## 背景と目的

テスト用サーバーの `drop_connections` が、接続が閉じる前に戻るため、機械が混んでいると次の操作が前の接続で成功し、テストが失敗する。

完了条件:

1. 下の「再現」の負荷で、`drop_connections` を使うテストが 1 回も失敗しない
2. 全件のテストと静的確認が通る。CI も再実行なしで通る
3. アプリのコードを変えていない

## 現状の調査結果

行番号は `1e39eb8` のもの。ファイルは `crates/rviewer-core/src/remote/` の下。

- `testkit.rs:204` `drop_connections` は合図を送るだけで戻る。`serve` (`testkit.rs:251-265`) の各接続が、後から `handle.disconnect` を呼ぶ。
- 「閉じるのを待つ」だけでは直らない。russh 0.66.1 のサーバーは、切断を送った後、クライアントが閉じるのを待つ (`src/server/session.rs` の `run` の終わり)。`drop_connections` は同期の関数で、1 スレッドのテストではクライアントも止まるので、互いに待ち続ける (コードを読んでの判断)。
- `start_stream` が返す処理を捨てると、ソケットが閉じてセッションが終わる (russh の説明に明記)。
- rviewer だけにある `open_connections` は、合図の後、実際に閉じる前に減ることがある (`run_stream` のタスクは切り離されて残る)。同じ修正で正しくなる。
- 呼び出し元は 6 か所: `tests.rs:787` (Unix だけ)、`1126`、`1154`、`1388`、`hub_tests.rs:549`、`testkit.rs:1484`。このうち `tests.rs:1126` と `hub_tests.rs:549` は、接続や認証の回数も確かめるので、同じ原因で失敗しうる。
- rmemo は同じ問題を cbtks/rmemo#30 で直した (コミット `aa7a492e27`、`78b91687d3`)。

### 再現 (2026-12-26、この Windows 11 の PC、リポジトリの外の写し)

テストの実行ファイルを 6 並行、1 コアに限って約 40 秒繰り返した。

- 今のコード: 132 回中 52 回失敗。すべて issue と同じ箇所 (`tests.rs:1155`)
- 方式 A の試作: 87 回中 0 回
- 試作で、`drop_connections` を使うテストをまとめて (4 並行): 8 回中 0 回。回数が少ないので、S3 で増やす
- 試作での rviewer-core の単体テスト 400 件 (足した 1 件を含む)、fmt、rviewer-core の clippy: すべて成功

## プロジェクトの流儀

出典は `CLAUDE.md`。

- 静的確認は `make lint`、全件は `make test`、部分実行は `cargo test -p rviewer-core <名前>`。`make` が無ければ中の cargo コマンドを直接実行する。sudo は使わない。
- `~/.ssh`、本物の ssh-agent、実際の設定に触れない。コメントと文書は日本語。
- コミットは日本語の要約 + `(#21)`、2 行目は空行。attribution は付けない。
- PR の題も同じ形。本文は `## 概要` / `## 変更内容` / `## テスト` と `Closes #21`。計画の場所も書く。
- 作業ツリーにある `rviewer_1.1.0.0_x64.msix` は、コミットも削除もしない。

## 方式

- **A. サーバー側から閉じて待つ (採用)**: 合図を受けた接続は、セッションの処理を捨ててソケットを閉じる。`drop_connections` は全接続が閉じるまで待つ。直すのは `testkit.rs` だけで、rmemo と同じ形になり、試作で効果を確かめた。欠点は、SSH の切断のメッセージを送らなくなること (回線が急に切れたのと同じ形)。
- **B. メッセージを送り、少し待ってから閉じる**: 切断のメッセージも試せる。ただし、クライアントが止まっている間は、必ず時間切れまで待つ。
- **C. テストの側で待つ**: サーバーは変えない。ただし、`RemoteManager` にテスト用の口が要り、呼び出し元を 1 つずつ直すことになる。

決定 (2026-12-26 利用者): A。実装も rmemo に合わせる。

- rmemo の `testkit.rs` (`aa7a492e27` と `78b91687d3` の後の形。今の `main` でも同じ) の該当部分を、コメントとテストも含めてそのまま写す。
- 変えるのは 1 点だけ。rviewer にしかない `open_connections` のために `OpenGuard` を残し、合図を受けたときは `done` より先に捨てる (`drop_connections` から戻った時点で数も合うようにする)。

## スコープ

### 対象

- `testkit.rs` の `drop_connections`、`serve`、テスト 1 件の追加
- `CLAUDE.md` のコピー元の表

### 非スコープ

- アプリの再接続の処理 (`remote/mod.rs`): 不具合は見つかっていない。
- rmemo の `7b3ee6bf36` (cbtks/rmemo#31) の取り込み: rmemo の終了時の確認のテストのためのもので、この issue とは関係しない。
- 受け取り済みの SFTP の操作が、切断の後に動くこと: 別のタスクで動くため。今のテストには影響しないので、説明に書くだけにする。
- ほかのまれに失敗するテストの調査: 報告が無い。

## ステップ

### S1. 準備  [x] 完了
- 担当: メイン
- 依存: なし
- 作業: `git pull --ff-only` で `main` を最新にし、`feature/issue21-testkit-drop` を作る。`docs/issue/21/PLANS.md` をコミットする (`issue #21 の計画を追加 (#21)`)
- 完了条件: 作業ブランチにいて、`git status` に出るのは前からある msix だけ

### S2. testkit の修正とテスト  [x] 完了
- 担当: general-purpose
- 依存: S1
- 対象: `crates/rviewer-core/src/remote/testkit.rs`
- 作業:
  - rmemo の `crates/memo-core/src/remote/testkit.rs` (コミット `78b91687d3`) から、次をコメントごと写す。rmemo は読むだけで、変更しない
    - `Shared.kill` の型 `broadcast::Sender<std::sync::mpsc::Sender<()>>`
    - `SftpServer::drop_connections` の本体と説明、`SftpEnv::drop_connections` の説明。`done` を配り、`recv_timeout` (10 秒) が `Disconnected` になるまで待つ
    - `serve` の接続ごとのタスク。`start_stream` を `Box::pin` で包み、合図を受けたら `drop(session)`、`drop(kill)`、`drop(done)` の順に捨てる
    - テスト `testkit_drop_connections_waits_until_closed`。接続の数は、rmemo と同じく `kill.receiver_count()` で確かめる
    - `Disconnect` の import の削除
  - rviewer だけの違いとして、タスクの `guard` (`OpenGuard`) を残し、`drop(kill)` と `drop(done)` の間で `drop(guard)` する
  - 先頭のコメントに、取り込んだ rmemo のコミットを書く
- 完了条件: `cargo test -p rviewer-core remote::` が PASS。待たない実装に一時的に戻すと、足したテストが失敗する (確かめたら元に直す)。該当部分の rmemo との差が `OpenGuard` だけ

### S3. 全件と負荷での確認  [x] 完了
- 担当: メイン
- 依存: S2
- 作業:
  - `make lint` と `make test`
  - 「再現」と同じ負荷を、使うコアを分けて同時に、約 1 分ずつかける。(1) このテストだけ、(2) `drop_connections` を使うほかのテスト。(2) は 50 回以上になるまで繰り返す
  - 負荷のスクリプトは一時ディレクトリに置き、コミットしない
- 完了条件: すべて PASS、負荷での失敗が 0 回。回数を進捗ログに書く

### S4. レビュー  [x] 完了
- 担当: メイン (`/code-review`)
- 依存: S3
- 作業: `main` との差分をレビューし、指摘を直すか、採らない理由を進捗ログに書く
- 完了条件: 未対応の指摘が無い。直したら S3 をやり直す

### S5. ドキュメント  [x] 完了
- 担当: メイン
- 依存: S4
- 対象: `CLAUDE.md` の「rmemo からコピーしたコード」の表の `remote/` の行
- 作業: `drop_connections` の修正を rmemo の `aa7a492e27` と `78b91687d3` から取り込んだことと、違いが `OpenGuard` だけであることを足す。README は、利用者向けの動きが変わらないので直さない
- 完了条件: 記載が実装と一致している

### S6. PR 発行  [x] 完了
- 担当: メイン
- 依存: S5
- 作業: コミットを整理し、push して PR を作る
- ⏸ 利用者確認: push の前に、コミットの一覧と PR 本文の案を示して承認を得る
- 完了条件: PR の URL を記録し、CI (Ubuntu、Windows、msix) が再実行なしで通った

### S7. 後始末  [x] 完了
- 担当: メイン
- 依存: S6
- 作業: 作業中に見つけた別件があれば、issue にするかを確認する
- ⏸ 利用者確認: 起票する項目 (あれば)
- 完了条件: 結果を進捗ログに書いた

## リスクと未決事項

- 未決事項は無い。
- `agent_key_that_breaks_the_connection_is_skipped_on_reconnect` は Unix だけのテストで、この PC では動かせない。CI の Ubuntu で確かめる。失敗したら、テストを合わせて直す前に、アプリの不具合でないかを調べて知らせる。
- 切断のメッセージを受け取ったときのクライアントの動きは、テストされなくなる。今のテストに、それを名指しで確かめるものは無い。

## 進捗ログ

- 2026-12-26: 再現、原因の確認、方式 A の試作を行い、計画を作成
- 2026-12-26: 利用者が計画を承認
- 2026-12-26 S1: `feature/issue21-testkit-drop` を `main` (`1e39eb8`) から作成し、計画をコミット
- 2026-12-26 S2: 完了。rmemo の `78b91687d3` から写した。差は `drop(guard)` の 1 行だけ。数十行を写すだけなので、メインが行った。待たない実装では、足したテストが失敗することを確かめた
- 2026-12-26 S3: 完了 (Windows 11)。全件は rviewer-core 400 件、rviewer 72 件 (1 件は対象外) が PASS。fmt、clippy、ドキュメントのテストも通った。1 コアに限った約 50 秒の負荷での失敗は、このテストだけ (6 並行) で 97 回中 0 回、`drop_connections` を使うほかの 4 件 (4 並行) で 69 回中 0 回、足したテスト (4 並行) で 59 回中 0 回
- 2026-12-26 S4: 完了。`/code-review` (high) の重要な指摘は無し
- 2026-12-26 S5: 完了。`CLAUDE.md` のコピー元の表に、取り込んだコミットと違いを足した
- 2026-12-26 S6: 完了。PR は https://github.com/cbtks/rviewer/pull/40 。CI は Ubuntu、Windows、msix が再実行なしで通った。Unix だけのテスト `agent_key_that_breaks_the_connection_is_skipped_on_reconnect` も Ubuntu で PASS
- 2026-12-26 S7: 完了。別件は見つからず、起票するものは無い

## 改訂履歴

- 2026-12-26 初版
- 2026-12-26 利用者の指示により、方式を A に決定し、S2 の実装とテストを rmemo に合わせた
