# issue #34: Microsoft Store に提出するため、バージョンを 1.1.1 に上げる

- 状態: 完了 (2026-12-24)
- issue: https://github.com/cbtks/rviewer/issues/34
- ブランチ: `release/1.1.1` (前回の `release/1.1.0` にならう)
- 作成: 2026-12-24

## 背景と目的

1.1.0 は Partner Center で提出したが、全く進まなかったので中止した。その後に入った #27、#29、#30 も含めて、1.1.1 として出し直す。

完了条件: 版上げの PR がマージされ、`main` の CI の `rviewer_1.1.1.0_x64.msix` を利用者が Partner Center に提出している。認定の完了は待たない。

## 現状の調査結果

- 版を書いてあるのは `Cargo.toml:6` (`1.1.0`) と `packaging/msix/Package.appxmanifest:36` (`1.1.0.0`)。`Cargo.lock` の `rviewer` と `rviewer-core` も変わる。
- `Cargo.lock` には、版が同じ `1.1.0` の無関係な crate が多い。一括置換はしない。
- `README.md` の `1.1.0` は xmemo の版、`1.0.0` は更新元の版とファイル名の例なので、変えない。
- `package.ps1` は、MSIX の版を `Cargo.toml` から作る。
- 前回 (#25、PR #26、`ad94674`) も、変えたのは上の 3 ファイルだけ。
- `main` (`df6acdf`) の CI は成功している。開いている PR は無い。
- `STORE.md` の掲載文と審査の注記は、#29 の `xmemo` を反映済み。#27 の拡大表示と「このバージョンの最新情報」は載っていない。
- `STORE.md` の `runFullTrust` の理由の英文は約 620 文字で、長すぎて入力できない (利用者の報告)。上限の文字数は、Microsoft の文書の検索では見つからなかった。
- Store で公開済みの版は 1.0.0 (`docs/issue/9/PLANS.md`)。1.1.0 は出ていないので、最新情報は 1.0.0 からの変更を書く。
- 1.1.0 の提出が進まなかった原因は、リポジトリの記録からは分からない。

## プロジェクトの流儀 (`CLAUDE.md`)

- この PC では、`Makefile` の中の cargo コマンドを直接実行する。環境変数 `RUSTFLAGS` は設定しない。
- コミットと PR の題は日本語で、末尾に `(#34)`。attribution は付けない。
- PR の本文は「概要」「変更内容」「テスト」の 3 節と `Closes #34`。計画の場所も書く。

## 方式

比較不要: 前回と同じ版上げと、`STORE.md` の文の修正。コードは変えない。

## 非スコープ

- #33 (同名のファイルがあるとテキストを開けない): 1.1.1 に含めない (利用者が決定)。
- #18、#21、#23: 今回の提出に要らない。
- 1.1.0 の提出が進まなかった原因の調査: Partner Center 側の情報が要る。
- ルートの `rviewer_1.1.0.0_x64.msix`: 利用者のファイルなので、触らず、コミットもしない。

## ステップ

### S1. 準備 [x] 完了
- 担当: メイン / 依存: なし
- 作業: `main` を最新にして `release/1.1.1` を作り、`docs/issue/34/PLANS.md` をコミットする。
- 完了条件: 作業ブランチにいて、未コミットは既存の `.msix` だけ。

### S2. 版を上げる [x] 完了
- 担当: メイン (3 行の変更なので、サブエージェントは使わない) / 依存: S1
- 作業: `Cargo.toml` を `1.1.1`、`Package.appxmanifest` を `1.1.1.0` にし、`cargo update --workspace --offline` で `Cargo.lock` に反映する。
- 完了条件: `Cargo.lock` の差分が `rviewer` と `rviewer-core` の版の 2 行だけ。`cargo metadata --locked --no-deps` が成功する。

### S3. 確認 [x] 完了
- 担当: メイン / 依存: S2
- 作業: `cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` を実行する。
- 作業: `cargo build --release -p rviewer` の exe の、ファイルの版と製品の版を見る。
- 完了条件: すべて成功し、exe の版が `1.1.1`。新しいテストは、動きが変わらないので足さない。

### S4. STORE.md を直す [x] 完了
- 担当: メイン / 依存: S1
- 作業 1: 機能の一覧に 1 行ずつ足す。
  - 日本語: 「大きな Mermaid の図を、クリックで拡大表示」
  - 英語: "Click a large Mermaid diagram to enlarge it"
- 作業 2: `runFullTrust` の理由の英文を、次の文 (約 250 文字) に置き換える。日本語の控えも同じ内容に縮め、長い文は入力できなかったことを一言書く。

  > rviewer is a Win32 desktop app. It lists and opens files in any local folder the user adds, runs the user's git and ssh commands, reads ~/.ssh and uses ssh-agent to connect over SSH, and opens files in other apps. No admin rights, services or drivers.

- 作業 3: 日本語の掲載に「このバージョンの最新情報」、英語の掲載に "What's new in this version" の節を、説明の後に足す。どの版の文かと、出すたびに書き直すことも書く。
  - 日本語の案 (1.0.0 からの変更):
    - ウィンドウの位置を終了時に保存し、次の起動で戻すようにしました。
    - Markdown の大きな Mermaid の図を窓の幅まで広げ、クリックで拡大表示できるようにしました。
    - テキストを開くコマンドの既定を xmemo に変えました。以前の版で保存した設定は変わりません。
    - 設定の保存、git リポジトリの取得、画面の表示の不具合を直しました。
  - 英語の案:
    - The window position is now saved on exit and restored at the next start.
    - Large Mermaid diagrams in Markdown now expand to the window width, and you can click them to enlarge.
    - The default command for text files is now xmemo. Settings saved by earlier versions are not changed.
    - Fixed problems with saving settings, fetching git repositories, and drawing the window.
- 作業 4: 「提出の手順」の 4 の「掲載」に、最新情報を版ごとに書き直して入れることを足す。
- 完了条件: 3 つの文が日本語と英語でそろい、内容が 1.0.0 からの変更と一致している。

### S5. レビュー [x] 完了
- 担当: メイン / 依存: S3、S4
- 作業: 差分を `/code-review` で確かめる。
- 完了条件: 未対応の指摘が無く、変更が版の 3 ファイル、計画、`STORE.md` だけ。

### S6. PR 発行 [x] 完了
- 担当: メイン / 依存: S5
- ⏸ 利用者確認: push と PR の作成の前に、コミットの一覧と PR の本文を示して承認を得る。
- 作業: 「版を 1.1.1 に上げる (#34)」の PR を作り、CI を見る。
- 完了条件: Ubuntu、Windows、`msix` のジョブが成功し、成果物が `rviewer_1.1.1.0_x64.msix`。

### S7. マージと成果物の取得 [x] 完了
- 担当: メイン / 依存: S6
- ⏸ 利用者確認: マージは利用者が行う (`Closes #34` で issue も閉じる)。
- 作業: `STORE.md` の手順 2 で、マージ後の `main` の CI から MSIX を取る。PR の成果物は使わない。
- 完了条件: `target\store\<コミット>` に `rviewer_1.1.1.0_x64.msix` があり、中のマニフェストの版が `1.1.1.0`。

### S8. Store への提出 [x] 完了
- 担当: 利用者 / 依存: S7
- ⏸ 利用者確認: 外部への公開なので、Partner Center の操作は利用者が行う。
- 作業: 1.1.0 の提出が残っていないことを確かめ、`STORE.md` の手順 4 で新しいパッケージを提出する。S4 で直した 3 つの文も入れる。
- 完了条件: 提出した日を利用者から聞いた。記録のコミットと push は、別に承認を得る。

### S9. 後始末 [-] 省略 (別件の不具合は見つからなかった)
- 担当: メイン / 依存: S8
- ⏸ 利用者確認: 作業中に別件が見つかったら、issue にするかを確かめる。無ければ省く。

## リスク

- 原因が分からないので、1.1.1 も同じように止まるかもしれない。その場合は Partner Center のサポートに問い合わせる。
- 中止した 1.1.0 のパッケージが下書きに残っていると、古いものを出すおそれがある。S8 で版を確かめる。
- `runFullTrust` の理由の上限が分からないので、短くした文もまだ長いかもしれない。入らなければ、S8 でさらに縮めて `STORE.md` も直す。

## 決定事項 (2026-12-24、利用者)

1. #33 は 1.1.1 に含めない。
2. Store の機能の一覧に、Mermaid の図の拡大表示を足す。

未決事項は無い。

## 進捗ログ

- 2026-12-24 S1: `main` (`df6acdf`) から `release/1.1.1` を作り、計画をコミットした。
- 2026-12-24 S2: 版を `1.1.1` / `1.1.1.0` にした。`Cargo.lock` の変更は 2 つの crate の版だけ。
- 2026-12-24 S3: Windows 11 で fmt、clippy、テストの全件 (rviewer-core 376 件、rviewer 72 件、ignored 1 件) が通った。リリース ビルドの exe の版は、ファイルと製品のどちらも `1.1.1`。
- 2026-12-24 S4: `STORE.md` に最新情報と図の拡大表示を足し、`runFullTrust` の理由を約 250 文字に縮めた。最新情報の内容は、1.0.0 からの履歴と照らした。
- 2026-12-24 S5: `/code-review` (low) の指摘は無かった。変更は、版の 3 ファイル、計画、`STORE.md` だけ。
- 2026-12-24 S6: PR #35 (https://github.com/cbtks/rviewer/pull/35) を作った。CI は Ubuntu、Windows、`msix` のすべてが成功し、成果物は `rviewer_1.1.1.0_x64.msix` (マニフェストの版も `1.1.1.0`)。
- 2026-12-24 S7: PR #35 がマージされた。`main` (`47a47aa`) の CI が成功し、成果物から `rviewer_1.1.1.0_x64.msix` を取った (マニフェストの版は `1.1.1.0`、SHA-256 は c409e3e2 で始まる)。
- 2026-12-24 S8: 利用者が Partner Center に 1.1.1 を提出した。短くした `runFullTrust` の理由は収まった。前の英文は 4 の項目の途中 (424〜528 文字目) まで入力できたので、上限は 500 文字と思われる (推定)。`STORE.md` に書いた。
- 2026-12-24 S9: 省略。issue にする別件は無かった。

## 改訂履歴

- 2026-12-24 初版
- 2026-12-24 第 2 版: 未決事項 2 件の決定を反映。利用者の指示で、`STORE.md` の `runFullTrust` の理由の短縮と「このバージョンの最新情報」の追加を S4 に足し、以降の番号をずらした。
