# issue #27: Markdown のプレビューで、横に長い Mermaid の図を読めるようにする

- 状態: 完了 (2026-12-23) <!-- レビュー待ち | 承認済み (YYYY-MM-DD) | 実行中 | 完了 (YYYY-MM-DD) | 中止 -->
- issue: https://github.com/cbtks/rviewer/issues/27
- ブランチ: `feature/issue27-mermaid-size`
- 作成: 2026-12-23

## 背景と目的

本文の幅が 980px に限られ、Mermaid が図をその幅まで縮めるので、横に長い図の文字が読めない。幅 2991px の図は 32% になり、16px の文字が約 5px になる。

完了条件 (方式 A + C の場合):

1. 本文の幅より大きい図が、窓の幅まで広がる。小さい図の大きさは今と変わらない
2. 図をクリックすると拡大表示になり、拡大縮小、移動、閉じる操作ができる
3. 行番号の有無と、text / safe / raw のどれでも動く。CSP は変えない
4. HTML の生成のテストがあり、Chrome と Firefox で操作を確かめてある

## 現状の調査結果

- 幅の制限は `crates/rviewer-core/src/preview.rs:41` の `CSS`。
- 図は `rewrite_code` が `<pre class="mermaid">` にする。行番号ありでは、トップレベルのブロックを `render_numbered` が `<div class="xv-ln-block">` で包み、番号 (`.xv-ln`) を左の外側に置く。
- script は `render_html` が head に 2 つ置く (mermaid.js と初期化)。Mermaid の図が無い文書には置かない。初期化は `startOnLoad: true` で、描き終わりを知る処理は無い。
- CSP の `style-src` は `'unsafe-inline'`、`script-src` は nonce だけ。この計画の方式は、この CSP のまま動く。
- 変更の影響を受ける既存のテスト (`preview.rs` の `tests`):
  - `safe_mermaid_nonce_cdn`: 初期化の script の全文を比べている。直す必要がある
  - `mermaid_theme_does_not_change_csp`: `<script` が 2 つであることを見る。script を増やさなければそのまま通る
  - `css_matches_xviewer`: 図の無い文書の `<style>` の全文を比べる。図の CSS を、図のある文書にだけ足せばそのまま通る
  - `mermaid_script_once`、`line_numbers_mermaid_unchanged`、`mermaid_theme_follows_browser`: `mermaid.initialize` が 1 回であることと、`theme` の式を見る。どちらも保つ
- 参照先の rmemo の `preview.rs` には、図の大きさの対策は無い。
- 関連する open issue / PR は無い。

### 試作の結果 (2026-12-23)

リポジトリの外で、同じ CSS、CSP、Mermaid 11.4.1 (CDN、SRI 付き) の HTML を作り、headless の Chrome で測った。Firefox では試していない。

| 窓の幅 | 今の縮小率 | A (行番号なし) | A (行番号あり) |
|---|---|---|---|
| 1920px | 32% | 61% | 58% |
| 1200px | - | 37% | 34% |
| 800px | - | 24% | 23% |

- 図は幅 2991px のフローチャート。どの幅でも、ページの横スクロールは出ず、番号と図は重ならなかった。
- 小さい図 (幅 約 207px) は 100% のままだった。
- C は、クリックで開く、ホイールで拡大、ドラッグで移動、Esc で閉じる、のすべてが CSP の下で動いた。
- リストの中の図は A の対象にしていないので 30% のまま。C で読める。
- 判明した注意点:
  - `mermaid.run` に引数を渡すときは `querySelector` も渡す。無いと `Nodes and querySelector are both undefined` で失敗する。
  - 構文エラーの図があると `mermaid.run` は reject する。ほかの図は描かれているので、reject でも後の処理を続ける。
  - 拡大表示の間、後ろのページのスクロールバーが残る。`html:has(dialog.xv-view[open]) { overflow: hidden; }` などで消す。

## プロジェクトの流儀

出典は `CLAUDE.md`。

- 静的確認は `make lint`、テストの全件は `make test`、部分実行は `cargo test -p rviewer-core preview::`。sudo は使わない。
- 実際の設定に触れない。手動の確認は `RVIEWER_DIR=$(mktemp -d)` で隔離する。
- 文言とコメントは日本語。動きの OS 差は作らない。
- コミットは日本語の要約 + `(#27)`。PR の題は日本語の要約 + `(#27)`、本文は `## 概要` / `## 変更内容` / `## テスト` と `Closes #27`。計画の場所も書く。
- push と PR の作成の前に利用者の承認を得る。
- 公開リポジトリなので、確認に使った非公開の文書の名前と中身を、コミット、PR、テストに書かない。

## 方式

**決定 (2026-12-23、利用者): A + C。**

| 案 | 利点 | 欠点 |
|---|---|---|
| A だけ | 変更が小さい。操作が要らない | 1920px の窓でも 61%。狭い窓とリストの中の図には効かない |
| B 原寸で横スクロール | 文字が必ず読める | 全体を見渡せない。大きな図は縦にも場所を取る |
| C だけ | 窓の幅によらず読める | 毎回クリックが要る。script が増える |
| **A + C (採用)** | 普段は広く見渡せ、細部は拡大で読める | script が増え、CLAUDE.md の決まりを広げる |
| D 外部の拡大ライブラリ (svg-pan-zoom など) | 自作が減る | 読み込む script と通信先が増える。必要な操作は自作で足りる |

A + C の設計:

- **A**: 描いた後に、図の本来の幅 (SVG の `viewBox` の幅 + `pre` の左右の padding) を CSS 変数 `--xv-nat` に入れ、クラス `xv-mm` を付ける。幅は `max(100%, min(窓の幅 - 余白, 本来の幅))`、左右の margin で中央に置く。
  - 付ける相手は、行番号なしでは `body` の直下の `pre.mermaid`、行番号ありでは `body` の直下の `.xv-ln-block`。包む div ごと広げるので、番号は図の左に付いて動く。
  - リスト、引用、`<details>` などの中の図は広げない。
  - 印刷では広げない (`@media print`)。
- **C**: 図のクリックか、図にフォーカスして Enter で、窓全体の `<dialog>` (`showModal`) に SVG の複製を出す。

  | 操作 | 動き |
  |---|---|
  | 開いたとき | 全体が収まる大きさ。本来の大きさより大きくはしない |
  | ホイール、ピンチ、`+` / `-` | 拡大縮小 (5%〜800%)。ホイールとピンチはその位置、キーは窓の中央が中心 |
  | ドラッグ | 移動 |
  | `0` | 開いたときの大きさに戻す |
  | Esc、右上の「閉じる」ボタン | 閉じる |

  - 図の中のリンクを押したときと、文字を選択しているときは開かない。
  - 拡大は SVG の幅と高さを変えて行う (`transform` で引き伸ばさないので、文字がぼやけない)。
- CSS は `MERMAID_CSS`、script は `MERMAID_JS` という定数にし、図のある文書にだけ入れる。script は今の初期化の `<script>` の中に入れ、数を増やさない。CSP は変えない。
- `startOnLoad` は `false` にし、`load` で `mermaid.run({querySelector: "pre.mermaid"})` を呼ぶ。mermaid.js を読めないときに原文を表示する動き (`if (window.mermaid)`) は保つ。

## スコープ

### 対象

- `crates/rviewer-core/src/preview.rs` の CSS、script、テスト
- `README.md`、`CLAUDE.md`

### 非スコープ

- リストや引用の中の図を広げること: 字下げの位置と番号の扱いが複雑になる。拡大表示で読める。
- 画像 (`<img>`) の拡大表示: issue の対象ではない。ブラウザの機能で画像だけを開ける。
- 図の配置や文字の大きさ (Mermaid の設定) を変えること: 図の見た目が文書の作者の意図から変わる。
- xviewer と rmemo への反映: 別のリポジトリ。

## ステップ

### S1. 準備  [x] 完了
- 担当: メイン
- 依存: なし
- 作業: `main` を最新にして `feature/issue27-mermaid-size` を作り、この計画をコミットする (`issue #27 の計画を追加 (#27)`)
- 完了条件: 作業ブランチ上で `git status` がクリーン

### S2. 図を窓の幅まで広げる (A)  [x] 完了
- 担当: general-purpose
- 依存: S1
- 対象: `crates/rviewer-core/src/preview.rs`
- 作業:
  - 「方式」の A のとおり `MERMAID_CSS` と `MERMAID_JS` を作り、`found_mermaid` のときだけ `render_html` が入れる。`<style>` は `CSS`、`LN_CSS` (行番号あり)、`MERMAID_CSS` の順
  - `mermaid.run` は reject を受け止めて `console.error` に出し、描けた図の処理を続ける
  - 先頭のコメント (コピー元との違い) に、この変更を足す
  - テストを直し、足す: `safe_mermaid_nonce_cdn` を新しい初期化に合わせる。`mermaid_css_only_with_mermaid` (図のある文書だけに `MERMAID_CSS` が入る。行番号ありでは `LN_CSS` の後) と、`mermaid_script_has_no_closing_tag` (`MERMAID_JS` に `</script` と `<!--` が無い) を足す
- 完了条件: `cargo test -p rviewer-core preview::` が全件 PASS。`css_matches_xviewer` と `csp_directives` は変更なしで通る。`make lint` が通る

### S3. 図の拡大表示 (C)  [x] 完了
- 担当: general-purpose
- 依存: S2
- 対象: `crates/rviewer-core/src/preview.rs`
- 作業:
  - 「方式」の C の表のとおり、`MERMAID_JS` と `MERMAID_CSS` に足す。要素は `createElement` で作り、`innerHTML` と、文書の id や name に頼る参照は使わない
  - 開ける図に `tabindex="0"`、`role="group"`、`aria-label="図 (Enter で拡大表示)"` と、`cursor: zoom-in` を付ける
  - 閉じたら `<dialog>` を取り除き、フォーカスを元の図に戻す。ダークのときは背景を本文の背景と同じ色にする
  - テストを足す: `mermaid_viewer_in_all_modes` (text / safe / raw のどれでも拡大表示の script が入り、`<script` は 2 つ、text と safe では両方に nonce が付く)
- 完了条件: S2 と同じコマンドが通る

### S4. ブラウザでの確認  [x] 完了
- 担当: メイン
- 依存: S3
- 作業:
  - 横長、小さい、縦長、リストの中、構文エラーの図と、リンク (`click A href`) のある図を含む Markdown を作業用フォルダに作り、`render_html` で HTML にする (一時的なテストかプログラムで出力し、コミットしない)
  - Chrome (CDP) で、行番号の有無 × text / safe / raw を、窓の幅 1920 / 1200 / 800px で確かめる: 縮小率、横スクロールの有無、番号と図の重なり、CSP の違反が無いこと、C の表のすべての操作
  - ダーク、印刷 (PDF)、mermaid.js を読めないときの原文の表示も確かめる
- ⏸ 利用者確認: 例に挙げた文書を Chrome と Firefox で開き、見やすさと操作 (特に Firefox とタッチパッド) を確かめてもらう
- 完了条件: 上の全項目の結果を進捗ログに書いた。問題があれば S2 か S3 に戻る

### S5. テスト全件  [x] 完了
- 担当: メイン
- 依存: S4
- 作業: `make lint`、`make test`、`make check-windows`
- 完了条件: すべて成功

### S6. レビュー  [x] 完了
- 担当: メイン (`/code-review`)
- 依存: S5
- 作業: `main` との差分をレビューし、指摘を直すか、採らない理由を書く。script が増えるので、CSP と nonce の決まりを保っているかを特に見る
- 完了条件: 未対応の指摘が無い。直したら S5 をやり直し、表示と操作に関わるなら S4 の該当部分もやり直す

### S7. ドキュメント  [x] 完了
- 担当: メイン (小さな変更なので自分で行った)
- 依存: S6
- 対象: `README.md`、`CLAUDE.md`
- 作業:
  - `README.md`: 「Markdown の HTML の扱い」の Mermaid の説明に、図の広がり方と拡大表示の操作を書く。「xviewer との違い」にも 1 項目足す
  - `CLAUDE.md`: 「守ること」の「(mermaid.js と初期化) だけ」を「(mermaid.js と、初期化と図の拡大表示) だけ」にする。rmemo からコピーしたコードの表の `preview.rs` の行に、変えた点を足す
  - `PRIVACY.md` と `STORE.md` は直さない (保存するもの、通信先、外部に渡すものが変わらない)
- 完了条件: 記載が実装と一致している

### S8. PR 発行  [x] 完了
- 担当: メイン
- 依存: S7
- 作業: コミットを整理し、push して PR を作り、Ubuntu、Windows、`msix` の CI を確かめる。結果と完了の記録を、マージの前に同じブランチに push する
- ⏸ 利用者確認: コミットの一覧と PR の本文案を示し、push (完了の記録を含む) と PR 作成の承認を得る
- 完了条件: CI が通り、PR の URL を記録した

### S9. 後始末  [ ] PR の作成の後に行う (結果は利用者に伝え、ここには記録しない)
- 担当: メイン
- 依存: S8
- 作業: 非スコープの項目と、作業中に見つけた別件を起票するか確認する
- ⏸ 利用者確認: 起票する項目
- 完了条件: 結果を利用者に伝えた

## リスクと未決事項

未決事項: なし。次の 3 点は利用者が決めた (2026-12-23)。

1. **方式**: A + C。
2. **CLAUDE.md の決まりの変更**: 実行してよい script に「図の拡大表示」を足す (S7)。
3. **行番号の位置**: 広げた図の番号は、図の左端に付いて動く。ほかの番号の列から外れてよい。

リスク:

- Firefox は未確認。S4 で確かめる。
- 利用者が `mermaid.min.js` を置いているときは、11.4.1 以外の版で動くことがある。`mermaid.run` の無い古い版 (10 より前) では図が描けなくなるので、S2 で、`mermaid.run` が無ければ今の `startOnLoad: true` に任せる。

## 進捗ログ

- 2026-12-23 S1: 最新の `main` (`6a76d08`) から `feature/issue27-mermaid-size` を作った。
- 2026-12-23 S2: 完了。`preview::` の 83 件と `make lint` が通った。初期化の script の先頭を見ていた既存のテスト 5 件と、図のある文書でも出力全体に `xv-ln` が無いことを見ていた `line_numbers_off_is_unchanged` は、新しい script と CSS に合わせて直した (後者は本文だけを見る)。`mermaid.run` の無い古い版では、図は描くが、広げず、拡大表示も付けない。
- 2026-12-23 S3: 完了。`preview::` の 84 件と `make lint` が通った。複製の中のリンクは `href` を外して無効にした。印刷では拡大表示を出さない。
- 2026-12-23 S4 (自動の確認): `render_html` の出力を headless の Chrome と Firefox 162 (snap) に本物の入力を送って確かめた。行番号の有無 × text / safe / raw × 窓の幅 1920 / 1200 / 800px の 18 通りで、横スクロールと、番号と図の重なりは無し。幅 3260px の図は、1920px の窓で 56% (行番号ありは 53%)、1200px で 34% (31%)、800px で 22% (Chrome 20%、Firefox 21%)。小さい図と縦長の図は 100%。開く (クリック、Enter)、ホイール、ドラッグ、`+` / `-` / `0`、Esc、閉じるボタン、フォーカスとスクロール位置の復元、リンクでは開かないことは、1920px の 6 通りで両方とも期待どおり。Chrome では、CSP の違反が無いこと、ダーク、印刷 (広がらない。拡大表示を開いたままでもページ数は同じ)、mermaid.js を読めないときの原文の表示も確かめた。利用者の確認が残っている。
- 2026-12-23 S5: 完了。利用者の確認を待つ間に先に行った。初回は `opener::tests::markdown_options_reach_html` が失敗した (図の CSS が `xv-ln-on` を含むため。実装の不具合ではない)。`<body>` を見る形に直し、`make lint`、全件 (398 + 73 件。`snapshots` だけ ignored)、`make check-windows` が通った。
- 2026-12-23 S4: 完了。利用者が実際の文書で見やすさと操作を確かめ、OK とした。
- 2026-12-23 S6: 完了。`/code-review` high の指摘は 5 件で、すべて直した。(1) タッチ画面の 2 本指のピンチで拡大縮小できる。(2) タッチパッドのピンチの係数を大きくし、マウスの Ctrl+ホイールで跳ばないよう 1 回の量を抑えた。(3) 読み上げで図の中の文字とリンクが読めるよう、`role` を `button` から `group` にした。(4) Enter の押し続けで開いてすぐ閉じるのを止めた。(5) 窓の大きさが変わったら位置を合わせ直す。Chrome で 5 件の動き ((3) を除く) と全操作、Firefox で全操作を確かめ直した。ピンチは模擬の入力で確かめた。`make lint`、`make check-windows`、テスト全件 (398 + 73 件) が通った。途中で 1 回 `reconnect_gives_up_when_server_gone` が失敗したが、#21 の既知のもので、単独の 3 回はすべて通った。
- 2026-12-23 S7: 完了。`README.md` と `CLAUDE.md` を直した。
- 2026-12-23 S8: 完了。https://github.com/cbtks/rviewer/pull/28 を作り、CI がすべて通った。

## 改訂履歴

- 2026-12-23 初版
- 2026-12-23 承認。未決事項 3 点を推奨どおりに決定
- 2026-12-23 レビューの指摘により、C の操作にピンチを足し、図の `role` を `group` に変えた
