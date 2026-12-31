# issue #45: 最新版を Microsoft Store に提出する (掲載文と審査向けの注記に MCP を書く)

- 状態: 完了 (2026-12-31)
- issue: https://github.com/cbtks/rviewer/issues/45
- ブランチ: `release/1.2.0` (前回の `release/1.1.1` にならう)
- 作成: 2026-12-31

## 背景と目的

1.1.1 の後に入った MCP (#41、#46)、xmemo の remote-ssh (#37)、ヘルプの説明 (#47) を Store に出す。

完了条件: #45 の 4 項目を満たした PR がマージされ、`main` の CI の MSIX を利用者が Partner Center に提出している。前回と同じく、認定の完了は待たない。

## 現状の調査結果

- Store で公開中の版は 1.1.1.0 (2026-12-31 に Store の公開カタログで確認)。最新情報は 1.1.1 からの変更を書く。
- 版があるのは `Cargo.toml:6` と `packaging/msix/Package.appxmanifest:36`。`Cargo.lock` は `rviewer` と `rviewer-core` の 2 行が変わる。
- `main` (`990c88e`) の CI は `msix` を含めて成功。開いている PR は無い。
- `STORE.md` の説明 (日英) と `PRIVACY.md` は MCP を反映済み。最新情報、機能の一覧、`runFullTrust` の理由、審査の注記は未反映。
- パッケージ版での MCP の通しの確認は未実施。#46 の試作では、パッケージから起動した Python の書き込みは実際の `%APPDATA%` に届いた。
- この PC: 開発者モードは有効、winapp 0.8.0、cargo-about 0.9.3、Python 3.15.2。Store 版の rviewer は入っていないので、`-Run` の登録を外しても Store 版の設定は消えない。
- この PC には `rv` (今の `tools/rv/rv` と同じ中身)、`rv.json`、SKILL が置いてある。そのまま試すと、新しく置く動きを確かめられない。
- Store の xmemo は 1.1.0 で、`/ssh:` に対応した版は申請中で、公開日は未定 (利用者より。#39 は確認できない)。
- 文字数: 最新情報は 1500 文字、機能は 1 つ 200 文字で 20 個まで (Microsoft の文書)。審査の注記の上限は文書に無い。`runFullTrust` の理由は 500 文字と推定 (#34)。

## プロジェクトの流儀 (`CLAUDE.md`)

- この PC では `Makefile` の中の cargo コマンドを直接実行する。`RUSTFLAGS` は設定しない。
- コミットと PR の題は日本語で末尾に `(#45)`。attribution は付けない。
- PR の本文は「概要」「変更内容」「テスト」と `Closes #45`。計画の場所も書く。
- 利用者向けの文は「写し」でなく「複製」、「頼む」でなく「依頼する」(#47 での指示) と書く。

## 方式

比較不要: 前回 (#34) と同じ版上げと文書の修正。コードは変えない。S4 で不具合が見つかったら止めて相談する。

## 非スコープ

- #49 (置いた `rv` と SKILL の更新): 今の版だけなら困らない。次に `rv` か SKILL を変える前に要る。
- #39: 対応した xmemo が申請中で、公開日は未定。
- #44、#43、#33、#23、#18: 以前からの問題で、今回の提出に要らない。
- ルートの `rviewer_1.1.0.0_x64.msix`: 利用者のファイルなので、触らず、コミットもしない。

## ステップ

### S1. 準備 [x] 完了
- 担当: メイン / 依存: なし
- 作業: `main` を最新にして `release/1.2.0` を作り、この計画を `docs/issue/45/PLANS.md` に置いてコミットする (`issue #45 の計画を追加 (#45)`)。
- 完了条件: 作業ブランチにいて、未コミットは既存の `.msix` だけ。

### S2. 版を上げる [x] 完了
- 担当: メイン / 依存: S1
- 作業: `Cargo.toml` を `1.2.0`、マニフェストの `Version` を `1.2.0.0` にし、`cargo update --workspace --offline` を実行する。
- 完了条件: `Cargo.lock` の差分が 2 つの crate の版だけ。`cargo metadata --locked --no-deps` が成功する。

### S3. STORE.md を直す [x] 完了
- 担当: メイン / 依存: S1
- 作業 1: 最新情報を日英とも 1.2.0 の文に置き換える (前の版は 1.1.1 と書く)。
  - ・「MCP」のリソースを追加しました。Claude Code に「README.md を rviewer で表示して」と依頼すると、そのファイルが画面に開きます。Claude Code が動くコンピューターに、Python 3.9 以上が必要です。
  - ・ヘルプの「rviewer について」で、機能と使い方の説明を読めるようにしました。
  - ・ダイアログを開いている間に、ホイールや Tab キーで後ろの画面が動く不具合を直しました。
  - Added the "MCP" resource. Ask Claude Code to show a file in rviewer, and it opens on your screen. Python 3.9 or later is required on the computer where Claude Code runs.
  - The Help menu now has a description of the features and how to use them (in Japanese).
  - Fixed a problem where the mouse wheel and the Tab key affected the window behind an open dialog.
- 作業 2: 機能の一覧に 1 行ずつ足す。
  - 「Claude Code に依頼したファイルを、手元の画面に表示 (MCP)」
  - "Ask Claude Code to open a file on your screen (MCP)"
- 作業 3: 説明の「Claude Code に頼んで」を「Claude Code に依頼して」に直す。
- 作業 4: `runFullTrust` の理由の "opens files in other apps." の後に次の文を足す (全体で約 380 文字)。日本語の控えもそろえる。
  - If the user adds an MCP resource, it runs the user's Python to place a helper command in the user profile, and listens on 127.0.0.1.
- 作業 5: 審査の注記の C と "To exit" の間に、次の D を足す。上限が分からないので、注記の全体を 2000 文字以内に収める。

```
D. MCP (optional; needs Python 3.9 or later: https://www.python.org/)
Lets Claude Code (an AI coding tool) ask rviewer to open a file. This test does not need Claude Code.
1. Create the folder C:\demo and save any text as test.md in it.
2. Press Ctrl+N, select "MCP (Claude Code から開く)", keep "ローカル" (Local), choose C:\demo with "参照...", and click "OK".
3. The app runs Python to place a command (.local\bin\rv) and a Claude Code skill (.claude\skills\rv) in the user profile, and %APPDATA%\rviewer\rv.json. The status becomes "待ち受け中" (Listening).
4. In PowerShell, run: python "$env:USERPROFILE\.local\bin\rv" C:\demo\test.md
   The file opens in the browser.
The app listens on 127.0.0.1 only while an MCP resource is registered, and refuses requests without its token or outside the chosen folder.
```

- 完了条件: 日英の内容がそろい、文字数が上の範囲に収まる。D の手順は S4 で実際に通す。

### S4. パッケージ版で MCP を通しで確かめる [x] 完了
- 担当: 利用者 (画面の操作)、メイン (準備、前後の比較、後片付け) / 依存: S2、S3
- ⏸ 利用者確認: 実際の `~/.local/bin/rv`、`%APPDATA%\rviewer\rv.json`、`~/.claude/skills/rv` を一時的に別名にしてよいか。確かめた後に元へ戻す。動いている rviewer は利用者が終了する (ポートが重なるため)。
- 作業:
  - 3 つを別名にし、`powershell -ExecutionPolicy Bypass -File packaging\msix\package.ps1 -Run` で登録して起動する。
  - 注記の D のとおりに操作する。3 つが実際の場所にでき、「待ち受け中」になり、`test.md` がブラウザで開くこと。
  - `C:\demo` で Claude Code を新しく起動し、「test.md を rviewer で表示して」と依頼して開くこと。
  - フォルダの外のファイルを `rv` で開こうとすると断られること。
  - rviewer を終了し、`package.ps1` の先頭にあるコマンドで登録を外す。できた 3 つを消し、別名にしたものを戻す。
- 完了条件: すべて期待どおりで、3 つのハッシュが始める前と同じ。結果を進捗ログに書いた。

### S5. ビルドとテスト [x] 完了
- 担当: メイン / 依存: S2
- 作業: `cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`、`python -B -m unittest discover -s tools/rv` を実行する。
- 作業: `package.ps1` で MSIX を作り、`THIRD-PARTY-NOTICES.txt` に `<copyright holders>` が残っていないことを見る (MCP で依存が増えたため)。
- 完了条件: すべて成功し、`target\dist\rviewer_1.2.0.0_x64.msix` ができ、exe の版が `1.2.0`。動きは変わらないので、新しいテストは足さない。

### S6. レビュー [x] 完了
- 担当: メイン / 依存: S3、S4、S5
- 作業: `/code-review` で差分を確かめ、掲載文を `README.md` と `PRIVACY.md` に照らす。
- 完了条件: 未対応の指摘が無く、変更が版の 3 ファイル、計画、`STORE.md` だけ。

### S7. PR 発行 [x] 完了
- 担当: メイン / 依存: S6
- ⏸ 利用者確認: push と PR の作成の前に、コミットの一覧と本文の案を示して承認を得る。
- 作業: 「版を 1.2.0 に上げ、Store の掲載文に MCP を書く (#45)」の PR を作り、CI を見る。
- 完了条件: 3 つのジョブが成功し、成果物が `rviewer_1.2.0.0_x64.msix`。

### S8. マージと MSIX の取得 [x] 完了
- 担当: 利用者 (マージ)、メイン (取得) / 依存: S7
- ⏸ 利用者確認: マージは利用者が行う。
- 作業: `STORE.md` の手順 2 で、マージ後の `main` の CI から取る。PR の成果物は使わない。
- 完了条件: `target\store\<コミット>` に MSIX があり、中のマニフェストの版が `1.2.0.0`。SHA-256 を記録した。

### S9. Store への提出 [x] 完了
- 担当: 利用者 / 依存: S8
- ⏸ 利用者確認: 外部への公開なので、Partner Center の操作は利用者が行う。
- 作業: スクリーンショットの 2 枚目「リソースの追加」を、`STORE.md` の「スクリーンショットの撮り方」で撮り直し、日英の両方に入れる。種別は MCP を選び、OK は押さずに撮る (押すと `rv` などを置くため)。ほかの 3 枚は、今の画面と違うところがあれば撮り直す。`STORE.md` の手順 4 で MSIX と日英の文を入れて提出する。公開中の説明は古いので、説明も入れ替える。
- 完了条件: 提出した日と、注記と理由が欄に収まったかを利用者から聞いた。

### S10. 記録と後始末 [x] 完了
- 担当: メイン / 依存: S9
- ⏸ 利用者確認: 記録の push と PR、認定の後のタグ `v1.2.0`、別件が見つかったときの起票。
- 作業: 結果と分かった文字数の上限を、計画と `STORE.md` に書く (前回の PR #36 と同じ形)。
- 完了条件: 計画の状態が「完了」。

## リスク

- 審査で、Python の実行とプロフィールへのファイルの配置について聞かれるかもしれない。理由と注記に書いて備える。不合格なら、理由を記録して相談する。
- 公開すると、今の `rv` と SKILL が利用者の PC に残る。後で SKILL の文を変えると、置いてある SKILL が「内容の違う SKILL」になり準備が失敗と出る (#49)。文を直すなら提出の前がよい。
- S4 を途中でやめると、`rv.json` のトークンが変わったままになる。別名にしたものを必ず戻す。

## 決定事項 (2026-12-31、利用者)

1. 版は `1.2.0` にする。
2. スクリーンショットは撮り直す。
3. xmemo の remote-ssh (#37) は最新情報に書かない。対応した xmemo は申請中で、公開日は未定。提出の前に公開されても、この計画では足さない。

未決事項は無い。

## 進捗ログ

- 2026-12-31 S1: `main` (`990c88e`) から `release/1.2.0` を作り、計画をコミットした。
- 2026-12-31 S2: 版を `1.2.0` / `1.2.0.0` にした。`Cargo.lock` の変更は 2 つの crate の版だけ。
- 2026-12-31 S3: `STORE.md` の最新情報、機能、説明、`runFullTrust` の理由 (384 文字)、審査の注記 (1995 文字) を直した。D の手順は S4 で通す。
- 2026-12-31 S5: lint、テストの全件 (rviewer 88 件、rviewer-core 536 件、`rv` 43 件のうち 10 件は飛ばす)、MSIX の作成が通り、exe の版は `1.2.0`。1 回目は `mcp::rv_tests` の 8 件が失敗した。テストが `LOCALAPPDATA` を一時フォルダに向けるので、Python install manager の実行エイリアスが、入れてある Python を見つけられないため。実体の `python.exe` を `PATH` の先頭に置くと全件通った。`<copyright holders>` は windows 系と Slint 系に残るが、著作権者は一覧の先頭に書いてあるので問題ない (完了条件の書き方が誤り)。
- 2026-12-31 S4: パッケージ版 (`package.ps1 -Run`) で、利用者が注記の D のとおりに操作し、すべて期待どおり。`rv`、`rv.json`、SKILL が無い状態から実際の場所に置かれ (`rv.json` も実際の `%APPDATA%`)、`127.0.0.1:8765` だけで待ち受け、`rv` と Claude Code のどちらからも `test.md` がブラウザで開いた。フォルダの外のファイルは断られた。確かめた後に登録を外し、別名にした 3 つを戻した (ハッシュは前と同じ)。
- 2026-12-31 S6: `/code-review` (low) の指摘は無かった。掲載文は `README.md` と `PRIVACY.md` の説明に合っている。変更は、版の 3 ファイル、計画、`STORE.md` だけ。
- 2026-12-31 S7: PR #51 (https://github.com/cbtks/rviewer/pull/51) を作った。CI は Ubuntu、Windows、`msix` のすべてが成功し、成果物は `rviewer_1.2.0.0_x64.msix` (マニフェストの版も `1.2.0.0`)。
- 2026-12-31 S8: PR #51 をマージ (`5b98838`)。`main` の CI (run 52929295358) は 3 つとも成功。提出用の MSIX を `target\store\5b98838333aae6dbe17ce426902b8f1829b28fb9cea3bc93f6d86b2bbc094f21` に取った。版は `1.2.0.0`、SHA-256 は `6ac00d2076cecde4828ba1a9ff04d11f6f7b8a250ec381b672423ba65db7d68c`。
- 2026-12-31 S9: 利用者が 1.2.0 を提出し、同じ日に認定を通って公開された。公開カタログの版も `1.2.0.0`。公開をスムーズにするため、掲載の変更は必要な分に絞った (利用者の判断)。`runFullTrust` の理由と審査の注記は 1.1.1 のままで、MCP の説明を足した文は使っていない。このため、欄に収まるかは分かっていない。スクリーンショットは撮り直したが、公開に必要な画面ではないと判断して入れていない。公開中の日本語の説明には MCP の段落がある。`STORE.md` との違いは `STORE.md` の「公開中の掲載との違い」に書いた。
- 2026-12-31 S10: 結果を計画と `STORE.md` に書いた。文字数の上限について、新しく分かったことは無い。issue にする別件は無かった。タグ `v1.2.0` は、利用者の承認を得てから付ける。

## 改訂履歴

- 2026-12-31 初版
- 2026-12-31 第 2 版: 未決事項 3 件の決定を反映。S9 に、撮り直す画面と撮り方を書いた。
- 2026-12-31 利用者の承認。
