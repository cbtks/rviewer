# issue #19: ウィンドウの位置を終了時に保存し、次の起動で復元する

- 状態: 実行中 <!-- レビュー待ち | 承認済み (YYYY-MM-DD) | 実行中 | 完了 (YYYY-MM-DD) | 中止 -->
- issue: https://github.com/cbtks/rviewer/issues/19
- ブランチ: `feature/issue19-window-position`
- 作成: 2026-12-20

## 背景と目的

rviewer は、終了時にウィンドウの大きさと左右の分割の位置を保存して戻すが、ウィンドウの位置は戻さない。位置も保存して復元する。ただし、前回の終了時とディスプレイの数や解像度が変わっていたら、保存した位置を破棄して、適切な位置で起動する。

完了条件:

1. Windows と X11 で、動かしたウィンドウが、次の起動で同じ位置に出る。違う位置に出てから動く「ちらつき」が無い。X11 は、Wayland の上の XWayland で確かめられる範囲とする (X11 のセッションは評価できる環境が無い)
2. ディスプレイの数か解像度が変わっていたら、保存した位置を使わない。どの場合も、ウィンドウが画面の外に出たまま起動しない
3. Wayland では、今と同じ動き (大きさだけ) のままで、エラーにならない

## 現状の調査結果

### rviewer

- 復元: `Shell::install` が `cfg.geometry` (`WxH`、論理 px) を読み、`set_size` する (`crates/rviewer/src/shell.rs:245`、`:287`)。位置は指定しないので、OS に任せている。
- 保存: `Shell::quit` が大きさと分割の位置を `Input::Quit` で渡し (`shell.rs:725`)、`App::quit` が `Config` に入れて保存する (`crates/rviewer-core/src/model/app.rs:541`)。`geometry` が空なら、前の値を残す。
- `normalize_geometry` は `WxH+X+Y` の位置を捨てる (`crates/rviewer-core/src/config.rs:38`)。位置を保存しないのは #1 の U4 の決定で、Wayland で扱えないことと、両方の OS の動きをそろえることが理由だった。
- 最大化したまま終了すると、最大化したときの大きさが保存され、次は最大化していない大きな窓で開く (コードを読んだ結果。実機では確かめていない)。位置を戻すと、はみ出しの原因になる。
- xviewer は知らない項目を無視し、自分が保存するときに消す (`xviewer/config.py` の `load` と `save`)。`geometry` に位置があると、ディスプレイを確かめずにそのまま使う (`app.py:180`)。

### Slint 1.19.1 と winit 0.30.13

- 窓はイベント ループが回り出してから作られる。作る前の `Window::set_position` は、作るときの属性として覚えられ (`winitwindowadapter.rs:2104`)、窓は見えないまま作られて位置が決まり、その後に表示される。**作る前に位置を渡せば、ちらつかない見込み。**
- ディスプレイの一覧 (`available_monitors`) は、窓かイベント ループからしか取れない。`BackendSelector::with_winit_custom_application_handler` で渡すハンドラの `resumed` は、**窓を作る直前**に `ActiveEventLoop` 付きで呼ばれる (`event_loop.rs:111`)。ここで一覧を調べて `set_position` を呼べる。
- `BackendSelector` は `SLINT_BACKEND` に従う (`api.rs:290`)。ただし、使えない名前のときは今と違ってエラーになる。今は警告して既定の方式で起動する。
- X11 では、作るときの位置が「利用者の指定」としてウィンドウ マネージャーに渡る (`x11/window.rs:444`)。従うかはウィンドウ マネージャーによる。
- Wayland では、位置の取得はエラー、設定は何もしない。`slint::Window::position()` はエラーを (0, 0) にしてしまうので、使えない。winit の `outer_position()` を直接見る。
- ディスプレイごとに、左上の座標、大きさ (物理 px)、拡大率が取れる。タスク バーを除いた範囲は取れない。

### 確かめられる環境

- 開発機は、ディスプレイ 1 台 (1920x1080、拡大率 100%)。複数のディスプレイと、違う拡大率の組み合わせは、ここでは試せない。
- ディスプレイの構成の変化は、`config.json` に保存した構成を書き換えれば、実際に解像度を変えずに試せる。
- 利用者の Ubuntu は 26 で、Wayland のセッションしか使えない。Wayland の確認は利用者にお願いする。X11 のコードは、`env -u WAYLAND_DISPLAY` で XWayland の窓として起動すれば動かせる (`CLAUDE.md` にある方法)。ただし、ウィンドウ マネージャーは Wayland と同じ GNOME なので、X11 のセッションの確認の代わりにはならない。CI のテストは画面なしなので、判定の関数と保存の形だけを確かめる。

## プロジェクトの流儀

出典は `CLAUDE.md`。

- 開発機に `make` は無い。cargo を直接実行する。
- 静的確認: `cargo fmt --all --check` と `cargo clippy --workspace --all-targets -- -D warnings`。
- テスト: 全件は `cargo test --workspace`。部分は `cargo test --workspace <名前の一部>`。
- 実際の設定 (`%APPDATA%\rviewer`、`~/.config/rviewer`) に触れない。起動は必ず `RVIEWER_DIR` を一時フォルダに向ける。
- ロジックは GUI に依存しない `rviewer-core` に置き、画面なしでテストする。`rviewer` は薄い層。文言とコメントは日本語。
- 保存するものを変えたら、`PRIVACY.md` (日本語と英語) も直す。
- コミットは日本語の要約 + `(#19)`。2 行目は空行。PR は題に `(#19)`、本文は `## 概要` / `## 変更内容` / `## テスト` と `Closes #19`。計画が `docs/issue/19/PLANS.md` にあると書く。
- push、PR の作成、issue への投稿の前に、利用者の承認を得る。

## 方式

### 復元の時機

| 案 | 内容 | 利点 | 欠点 |
|---|---|---|---|
| **A (推奨)** | winit のハンドラの `resumed` で、窓を作る直前にディスプレイを調べて位置を渡す | ちらつかない。Windows と X11 で同じコード。`unsafe` が要らない | 起動の最初に `BackendSelector` を使う |
| B | 窓ができた後に動かす | 変更が少ない | 違う位置に一瞬出てから動く |
| C | 起動の前に OS の API で調べる | ちらつかない | OS ごとに別のコードと `unsafe` が要る |

A では、`BackendSelector` の `select` が失敗したら (使えない `SLINT_BACKEND` など)、記録して、位置を復元せずに今と同じ起動を続ける。

### 決めること

決定: 1〜4 とも推奨どおり (2026-12-21、利用者)。

1. **Wayland での扱い** — 推奨: 今のまま大きさだけを戻す。Windows と X11 だけで位置を戻す。`CLAUDE.md` の「動きの OS 差は作らない」の例外になる。
2. **変わったとみなす条件** — 推奨: ディスプレイの数と解像度に加えて、並べ方 (それぞれの左上の座標) が違うときも破棄する。座標の意味が変わるため。拡大率だけの変化では破棄しない。
3. **破棄したときの「適切な位置」** — 推奨: 今と同じく OS に任せる (初めての起動と同じ)。別の案は、主ディスプレイの中央。X11 では主ディスプレイが分からないことがある。
4. **最大化、最小化のまま終了したとき** — 推奨: 大きさも位置も、前に保存した値を残す。最大化の状態そのものは戻さない。今は最大化の大きさが保存されるので、動きが変わる。

### 保存の形

`config.json` に項目 `window_position` を足す。`geometry` は `WxH` のまま変えない。

```json
"window_position": {
  "x": 120,
  "y": 80,
  "displays": [{ "x": 0, "y": 0, "width": 1920, "height": 1080 }]
}
```

- 値は物理 px。`x`、`y` は枠を含む窓の左上。`displays` は左上の座標の順に並べる。
- 位置が無いときは項目を書かない。形が違うときは、ほかの項目と同じく無いものとして扱う。
- `geometry` を `WxH+X+Y` にしないのは、同じファイルを xviewer に写したときに、ディスプレイを確かめずに使われるため。xviewer から写した `WxH+X+Y` の位置は、構成が分からないので、今と同じく捨てる。

### 復元の判定 (`rviewer-core` の純粋な関数)

次をすべて満たすときだけ、保存した位置を返す。

1. 今のディスプレイの一覧が空でなく、保存したものと同じ (順序は問わない)
2. 窓の上端の帯 (幅は窓の幅、高さ 32 px) が、どれか 1 つのディスプレイと、幅 100 px 以上、高さ 16 px 以上重なる。つかんで動かせる部分が見えていることを確かめるため

## スコープ

### 対象

- 位置とディスプレイの構成の保存、復元、破棄の判定とそのテスト
- 最大化、最小化のまま終了したときに保存する値
- README、CLAUDE.md、PRIVACY.md

### 非スコープ

- 最大化の状態の復元: 要望に無い。要るなら別の issue にする。
- Wayland での位置の復元: アプリからは扱えない。
- 起動中にディスプレイを外したときの移動: OS とウィンドウ マネージャーの仕事。
- 複数の rviewer を開いたときに位置をずらすこと: 最後に閉じた窓の位置を使うので、続けて起動すると重なって出る。大きさの保存と同じ扱い。
- rmemo への反映: 別のリポジトリ。

## ステップ

### S1. 準備  [x] 完了
- 担当: メイン
- 依存: なし
- 作業: `main` を最新にして `feature/issue19-window-position` を作り、この計画をコミットする
- 完了条件: `git status` がクリーンで、作業ブランチ上にいる

### S2. 保存の形と判定 (rviewer-core)  [~] 実行中
- 担当: general-purpose
- 依存: S1
- 対象: `crates/rviewer-core/src/placement.rs` (新規)、`lib.rs`、`config.rs`、`model/app.rs`、`model/tests.rs`
- 作業:
  - `placement.rs` に `Display { x, y, width, height }`、`WindowPosition { x, y, displays }`、判定の関数 `restore(saved, now, width) -> Option<(i32, i32)>` を作る。`WindowPosition` を作る関数で `displays` を並べ替える。座標の足し算はあふれないよう `i64` で行う
  - `Config` に `window_position: Option<WindowPosition>` を足し、上の形で読み書きする。読むときは寛容にし、`displays` が空か、数値でない、負の大きさ、`i32` に入らない値があれば `None`。書くときは `None` なら項目を出さない
  - `Input::Quit` に `position: Option<WindowPosition>` を足す。`None` なら前に保存した値を残す
  - テスト (`placement`): 同じ構成で戻る、順序だけ違っても戻る、数が違う、解像度が違う、並べ方が違う、一覧が空、画面の外、上端だけ画面の外、端に少しはみ出すだけなら戻る、2 台目 (負の座標) で戻る、極端な値であふれない
  - テスト (`config`): 読み書きの往復、項目が無い、型が違う、`None` のとき項目を出さない、`geometry` の `+X+Y` は今と同じく捨てる
  - テスト (`model`): `Quit` で位置が保存される、`None` なら前の値が残る
- 完了条件: `cargo test --workspace placement`、`cargo test --workspace config::`、`cargo test --workspace model::` が PASS

### S3. 窓からの取得と復元 (rviewer)  [ ] 未着手
- 担当: general-purpose
- 依存: S2
- 対象: `crates/rviewer/src/placement.rs` (新規)、`main.rs`、`shell.rs`、`tests.rs`
- 作業:
  - `placement.rs` に winit の `CustomApplicationHandler` を作る。`resumed` の最初の 1 回だけ、`available_monitors` を `Display` に変え、`restore` が位置を返せば `set_position` (物理 px) を呼び、`EventResult::Propagate` を返す。Wayland では何も起きない
  - `main.rs` で、`MainWindow::new` の前に `BackendSelector` でハンドラを登録する。窓と保存した位置は後から渡す (`Rc<RefCell<..>>`)。`select` が失敗したら `errlog::write` に書いて続ける
  - 終了時の状態を取る関数を `Deps` に足し、テストで差し替える。返すのは「ふつう (位置があれば付ける)」か「最大化か最小化」。位置は winit の `outer_position()` が成功したときだけ付ける
  - `Shell::quit`: ふつうなら大きさと位置を渡す。最大化か最小化なら、大きさは空、位置は `None` を渡して前の値を残す
  - 復元したか、破棄した理由 (構成が違う、画面の外、保存なし) を `errlog::debug` に書く
  - テスト: 終了で位置と構成が保存される、位置が取れないとき (Wayland と同じ) は前の値が残る、最大化と最小化では大きさも位置も前の値が残る
- 完了条件: `cargo test --workspace` と clippy が通る。一時フォルダの `RVIEWER_DIR` で起動し、動かして閉じ、もう一度起動すると同じ位置に出る

### S4. ドキュメント  [ ] 未着手
- 担当: メイン
- 依存: S3
- 対象: `README.md`、`CLAUDE.md`、`PRIVACY.md`
- 作業:
  - `README.md`: 「位置は保存しません」(203 行目付近) を、位置も戻すこと、構成が変わったら戻さないこと、Wayland では戻せないことに直す。`config.json` の項目の表に `window_position` を足し、「xviewer との違い」の位置の項目を直す
  - `CLAUDE.md`: 2 つの `placement.rs` を表に足し、`config` と `session.rs` の説明、「動きの OS 差は作らない」の例外を書く
  - `PRIVACY.md`: `config.json` の行に、ウィンドウの位置とディスプレイの大きさと並びを足す (日本語と英語、更新日)
- 完了条件: 「位置は保存しない」という古い記述が残っていない (`docs/issue/1/` の記録はそのまま残す)

### S5. テスト全件とレビュー、Windows の実機  [ ] 未着手
- 担当: メイン (`/code-review`)
- 依存: S4
- 作業:
  - fmt、clippy、`cargo test --workspace`、`cargo build --release` を通す
  - `/code-review` を `high main...feature/issue19-window-position` で実行し、指摘を直すか、採らない理由を書く
  - リリース ビルドで次を確かめる。スクリプトはリポジトリの外に置き、止めるのは自分が起動したプロセスだけにする

    | 確認 | 期待 |
    |---|---|
    | 動かして終了し、起動し直す | 同じ位置と大きさ。最初に見えた時点で、すでにその位置 |
    | 動かさずに 5 回、起動と終了を繰り返す | 位置も大きさもずれていかない |
    | 保存した構成の数、解像度、並べ方をそれぞれ書き換える | 戻さず、画面の中に出る |
    | 保存した位置を画面の外に書き換える | 戻さず、画面の中に出る |
    | 最大化、最小化のまま終了する | 前の位置と大きさが残る |
    | `SLINT_BACKEND=winit-software` と、使えない名前 | どちらも起動する |
    | 消灯中の起動 (#4) の処理 | `RVIEWER_DEBUG=1` の記録で、登録が今と同じに動く (画面は消さない) |

- 完了条件: 全件 PASS、未対応の指摘が無い。表のすべてが期待どおり

### S6. PR の作成と CI、Ubuntu の実機  [ ] 未着手
- 担当: メイン
- 依存: S5
- 作業:
  - push して PR を作成し、両方の OS の CI を確かめる
  - 利用者に、Ubuntu の Wayland で、動かして終了して起動し直す確認をお願いする。大きさが戻り、エラーが出なければよい。手順 (一時フォルダの `RVIEWER_DIR` を使うコマンド) を書いて渡す
  - 同じときに、`env -u WAYLAND_DISPLAY` を付けて XWayland でも試してもらう。位置が戻るか、2 回続けて起動し直してもずれないかを見る。XWayland が無くて起動しなければ省く。戻らないかずれるときは、結果を示して、X11 で位置を戻すかを利用者に決めてもらう
  - X11 のセッションでは確かめていないことを、PR の本文に書く
  - 結果と完了の記録を、マージの前に同じブランチに push する
- ⏸ 利用者確認: コミットの一覧と PR の本文案を示し、push (CI を通すための修正と完了の記録を含む) と PR 作成の承認を得る
- ⏸ 利用者確認: Ubuntu の実機の確認 (Wayland と、できれば XWayland)
- 完了条件: CI が通り、Ubuntu の結果と PR の URL を記録した

### S7. 後始末  [ ] 未着手
- 担当: メイン
- 依存: S6 のマージ
- 作業: `main` の CI を確かめる。作業中に見つけた別件と、最大化の状態の復元を起票するかを確認する
- ⏸ 利用者確認: 起票する項目
- 完了条件: 結果を利用者に伝えた

## リスクと未決事項

未決事項: なし。「方式」の「決めること」の 1〜4 は、推奨どおりに決めた。

リスク:

- **拡大率の違う複数のディスプレイ (Windows)**: 窓は主ディスプレイで作られてから移るので、大きさがずれる可能性がある。開発機では試せない。メニューバーの分の高さの調整 (`fit_frame_to_menu`) との順序も関わる。
- **X11**: 位置に従うかはウィンドウ マネージャーによる。枠の大きさの分だけ、起動のたびにずれる可能性がある。S6 の XWayland で、2 回続けて起動し直して確かめる。X11 のセッションと、GNOME 以外のウィンドウ マネージャーでは確かめられない。
- **タスク バー**: 範囲が取れないので、タスク バーに隠れる位置でも戻すことがある。窓を動かした時点で同じ場所にあったものなので、許す。
- **`unstable-winit-030`**: Slint の不安定な API をもう 1 つ使う。Slint を上げるときに確かめるものが増える。

## 進捗ログ

- 2026-12-21 S1: 最新の `main` (`8345bcc`) から `feature/issue19-window-position` を作った。

## 改訂履歴

- 2026-12-20 初版
- 2026-12-21 利用者が承認。決めること 1〜4 は推奨どおり。X11 のセッションを評価できる環境が無いので、Ubuntu の確認を Wayland と XWayland にした
