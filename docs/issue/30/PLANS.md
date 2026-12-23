# issue #30: Mermaid の図の拡大表示で文字が小さくなるのと、生の HTML の図が描かれないのを直す

- 状態: 完了 (2026-12-23) <!-- レビュー待ち | 承認済み (YYYY-MM-DD) | 実行中 | 完了 (YYYY-MM-DD) | 中止 -->
- issue: https://github.com/cbtks/rviewer/issues/30
- ブランチ: `feature/issue30-mermaid-fixes`
- 作成: 2026-12-23

## 背景と目的

#27 (PR #28) で入れた `MERMAID_JS` の不具合 3 件を直す。rmemo に写したときのレビューで見つかり、rmemo ではコミット `27a7b62` で直してある。

完了条件:

1. 拡大表示を倍率 100% で見たとき、図の文字の書体と大きさが、本文の中の図と同じになる
2. ` ```mermaid ` のコード ブロックがある文書で、`<div class="mermaid">` の図も描かれる (safe と raw)
3. 拡大表示で、倍率の変わらない操作 (横のスワイプなど) をした後も、窓の大きさを変えると図が合わせ直される
4. テストが通り、1〜3 を Chrome と Firefox で確かめてある

## 現状の調査結果

行番号は `crates/rviewer-core/src/preview.rs` (`727511d`) のもの。原因はコードを読んで確かめた。ブラウザでの再現は S3 で行う。

| # | 場所 | 原因 |
|---|---|---|
| 1 | 160 行 `const inherited = getComputedStyle(pre);` | `pre` の書体 (等幅、90%) などを、複製した SVG にインラインで付ける。Mermaid が SVG に付ける書体と大きさ (16px) が打ち消される。CSS からの計算では 14.4px になる (rmemo は 13px) |
| 2 | 311 行 `mermaid.run({querySelector: "pre.mermaid"})` | 対象が `pre` だけ。#27 より前は `startOnLoad: true` で、Mermaid の既定の `.mermaid` が対象だった |
| 3 | `zoom` の先頭の `moved = true;` | 倍率が変わらなくても「操作した」とみなし、`resize` が `reset` を呼ばなくなる |

- rviewer と rmemo (最新の `main`) の `MERMAID_JS` の差は、名前 (`xv-` と `memo-`) と、この 3 点の修正だけ。
- 既存のテストで直すのは `safe_mermaid_nonce_cdn` だけ (1939 行で `mermaid.run` の引数を見ている)。
- mermaid.js は、` ```mermaid ` のコード ブロックがある文書にだけ入れる (`render_html` の `found_mermaid`)。生の HTML の図しかない文書では、#27 より前も今も描かれない。xviewer も同じ。
- 描いた後の処理 (広げる、拡大表示) の対象は `pre.mermaid > svg` なので、`<div class="mermaid">` の図には付かない。

## プロジェクトの流儀

出典は `CLAUDE.md`。

- 静的確認は `make lint`、テストの全件は `make test`、部分実行は `cargo test -p rviewer-core preview::`、Windows 向けの確認は `make check-windows`。sudo は使わない。
- 実際の設定に触れない。手動の確認は `RVIEWER_DIR=$(mktemp -d)` で隔離する。
- 文言とコメントは日本語。rmemo は読むだけで、変更しない。
- コミットは日本語の要約 + `(#30)`。PR の題も同じ形で、本文は `## 概要` / `## 変更内容` / `## テスト` と `Closes #30`。計画の場所も書く。
- push と PR の作成の前に利用者の承認を得る。

## 方式

比較不要: issue に直し方が書かれており、rmemo で同じ修正が済んでいる。`27a7b62` の 3 点を取り込む。

レビュー (S5) の後に、次の 2 点を足した (2026-12-23、利用者が決定)。rmemo の `MERMAID_JS` とは、この 2 点が違う。

- 中に別の `.mermaid` を含む要素は、描く対象から外す。`<div class="mermaid">` でコード ブロックを囲んだ文書で、図が構文エラーになるのを防ぐ。
- 拡大表示で、押した位置から 4px 以上動くまでは移動とみなさない。クリックの揺れの後も、窓の大きさに合わせ直す。

## スコープ

### 対象

- `crates/rviewer-core/src/preview.rs` の `MERMAID_JS`、コメント、テスト
- `README.md`、`CLAUDE.md`

### 非スコープ

- 生の HTML の図しかない文書でも描くこと: #27 より前からの動きで、xviewer も同じ。直すには、mermaid.js を入れる条件を変える必要があり、CDN と通信する文書も増える。
- `<div class="mermaid">` の図を広げることと、拡大表示にすること: #27 で決めた対象はコード ブロックの図。rmemo も同じ扱い。
- 拡大表示の背景色を rmemo の `Canvas` に揃えること: rviewer の背景色は本文と同じで、問題が無い。
- 上の 2 点の rmemo への反映: 別のリポジトリ。
- 版を上げること: Store に出すときに別に行う。

## ステップ

### S1. 準備  [x] 完了
- 担当: メイン
- 依存: なし
- 作業: `main` を最新にして `feature/issue30-mermaid-fixes` を作り、この計画をコミットする (`issue #30 の計画を追加 (#30)`)
- 完了条件: 作業ブランチ上で `git status` がクリーン

### S2. 修正とテスト  [x] 完了
- 担当: general-purpose
- 依存: S1
- 対象: `crates/rviewer-core/src/preview.rs`
- 作業: `git -C /home/chiba/git/rmemo show 27a7b62 -- crates/memo-core/src/preview.rs` を見て、同じ修正をする
  - `view`: `getComputedStyle(pre)` を `getComputedStyle(svg)` にし、理由のコメントも写す。`widen` の `getComputedStyle(pre)` (139 行) は余白を測るものなので変えない
  - `zoom`: 先頭の `moved = true;` を消し、`next` を求めた後に `if (next !== scale) moved = true;` を置く。コメントも写す。`pointermove` の `moved = true;` は残す
  - `load` の処理: `await mermaid.run();` にし、コメントも写す
  - `safe_mermaid_nonce_cdn` の 1939 行を `assert!(MERMAID_JS.contains("await mermaid.run();"));` にする
  - テスト `mermaid_raw_html_div_kept` を足す: コード ブロックの図と `<div class="mermaid">` の図がある文書で、safe と raw では `<div class="mermaid">` が body にそのまま残り、text では文字 (`&lt;div`) になる。どれでも `<script` は 2 つ
  - コミットする (例: `Mermaid の図の拡大表示の文字と、生の HTML の図を直す (#30)`)
- 完了条件: `cargo test -p rviewer-core preview::` が全件 PASS、`make lint` が通る。rmemo の `MERMAID_JS` との差が名前だけになる

### S3. ブラウザでの確認  [x] 完了
- 担当: general-purpose
- 依存: S2
- 作業:
  - 作業用フォルダに、横長のフローチャート、シーケンス図、`<div class="mermaid">` の図を含む Markdown を作り、`render_html` で修正の前 (`727511d`) と後の HTML を作る。出力用のコードはコミットしない
  - headless の Chrome と Firefox に本物の入力を送り、修正の前で 3 件が再現し、後で直ることを確かめる。プロファイルは一時フォルダに作り、利用者のものは使わない
    1. 本文の中の図と拡大表示の図で、文字の `font-family` と `font-size` (計算後の値) を比べる
    2. safe と raw で `<div class="mermaid">` の中に `svg` ができる。text では文字のまま
    3. 開いた直後に横だけのホイール (`deltaX` だけ) を送り、窓の大きさを変えると、図が全体の収まる大きさで中央に来る。拡大した後では、倍率が保たれる
  - 修正の後で、拡大表示の操作 (ホイール、ドラッグ、`+` / `-` / `0`、Esc、「閉じる」) が今までどおり動くことと、Chrome で CSP の違反が無いことを確かめる
- 完了条件: 全項目の結果 (1 は前後の数値) を進捗ログに書いた。問題があれば S2 に戻る

### S4. テスト全件  [x] 完了
- 担当: メイン
- 依存: S2 (S3 と並べて行ってよい)
- 作業: `make lint`、`make test`、`make check-windows`
- 完了条件: すべて成功。`reconnect_gives_up_when_server_gone` だけが失敗したときは、既知の #21 かを単独の実行で確かめる

### S5. レビュー  [x] 完了
- 担当: メイン (`/code-review`)
- 依存: S3、S4
- 作業: `main` との差分をレビューし、指摘を直すか、採らない理由を進捗ログに書く
- 完了条件: 未対応の指摘が無い。直したら S4 と、S3 の該当部分をやり直す

### S6. ドキュメント  [x] 完了
- 担当: メイン (小さな変更なので自分で行う)
- 依存: S5
- 対象: `README.md`、`CLAUDE.md`
- 作業:
  - `README.md` の「Markdown の HTML の扱い」の図の説明に、「広げるのと拡大表示は `mermaid` のコード ブロックの図が対象で、`<div class="mermaid">` で書いた図には効かない。`<div class="mermaid">` の図は、コード ブロックの図が同じ文書にあるときだけ描く」という内容を 1 項目足す
  - `CLAUDE.md` の「rmemo からコピーしたコード」の表の `preview.rs` の行に、`MERMAID_JS` の修正 3 点を rmemo の `27a7b62` から取り込んだことを足す
  - `PRIVACY.md` と `STORE.md` は直さない (保存するもの、通信先、外部に渡すものが変わらない)
- 完了条件: 記載が実装と一致している

### S7. PR 発行  [x] 完了
- 担当: メイン
- 依存: S6
- 作業: コミットを整理し、push して PR を作り、CI (Ubuntu、Windows、`msix`) を確かめる。結果と完了の記録を、マージの前に同じブランチに push する
- ⏸ 利用者確認: コミットの一覧と PR の本文案を示し、push (完了の記録を含む) と PR 作成の承認を得る
- 完了条件: CI が通り、PR の URL を記録した

### S8. 後始末  [ ] PR の作成の後に行う。結果は利用者に伝え、ここには記録しない
- 担当: メイン
- 依存: S7
- 作業: 非スコープの項目と、作業中に見つけた別件を起票するか確認する
- ⏸ 利用者確認: 起票する項目
- 完了条件: 結果を利用者に伝えた

## リスクと未決事項

未決事項: なし。次の点は利用者が決めた (2026-12-23)。

1. **生の HTML の図しかない文書の扱い**: 非スコープとし、README に書くだけにする。

リスク:

- `mermaid.run()` の対象が `.mermaid` の全要素に広がるので、文書の HTML が `mermaid` クラスを別の用途で使っていると、構文エラーの図になる。#27 より前と同じ動きなので受け入れる。
- 拡大表示の文字の大きさは、画面なしのテストでは確かめられない。S3 で確かめる。

## 進捗ログ

- 2026-12-23 S1: 最新の `main` (`727511d`) から `feature/issue30-mermaid-fixes` を作った。
- 2026-12-23 S2: 完了。`preview::` の 85 件と `make lint` が通った。rmemo の `MERMAID_JS` との差は名前だけ。
- 2026-12-23 S4: 完了。S3 と並べて行った。`make lint`、`make test` (399 + 73 件。`snapshots` だけ ignored)、`make check-windows` が通った。
- 2026-12-23 S3: 完了。headless の Chrome 159 と Firefox 162 で、3 件とも修正の前に再現し、後で直った (数値は両方で同じ)。(1) 本文の中の文字は 16px の trebuchet ms。拡大表示では、前はフローチャートが 14.4px に縮み、シーケンス図は 16px のまま等幅になっていた。後はどちらも本文と同じ。(2) safe と raw の `<div class="mermaid">` は、後だけ描かれる。text では文字のまま。(3) 横だけのホイールの後に 1200x800 から 800x600 にすると、前は倍率が 0.346 のままはみ出し、後は 0.231 で中央に来る。拡大した後では、倍率が保たれる。後の版で、クリック、Enter、ホイール、ドラッグ、`+` / `-` / `0`、Esc、「閉じる」が動いた。Chrome で CSP の違反は無し。窓の大きさは、ブラウザの表示領域の変更で試した。ピンチ、Space、行番号ありは見ていない。
- 2026-12-23 S5: 完了。`/code-review` high の指摘は 3 件で、すべて直した。(1) `<div class="mermaid">` でコード ブロックを囲むと、`mermaid.run()` で図が構文エラーになる (Chrome で再現。#27 より前も同じ)。(2) クリックの 1〜2px の揺れで、窓の大きさに合わせ直さなくなる (#27 から。Chrome と Firefox で再現)。(3) `preview.rs` の先頭に、取り込んだ rmemo のコミットが無い。S3 の全項目と (1)、(2) を Chrome と Firefox で確かめ直し、すべて期待どおりだった。2 本指のピンチも Chrome の模擬の入力で動いた。`make lint`、`make test` (399 + 73 件)、`make check-windows` が通った。
- 2026-12-23 S6: 完了。`README.md` と `CLAUDE.md` を直した。
- 2026-12-23 S7: 完了。https://github.com/cbtks/rviewer/pull/31 を作り、CI がすべて通った。

## 改訂履歴

- 2026-12-23 初版
- 2026-12-23 承認。生の HTML の図しかない文書は非スコープに決定
- 2026-12-23 レビューの指摘により、入れ子の図の除外と、クリックの揺れの無視を「方式」に足した (利用者が決定)
