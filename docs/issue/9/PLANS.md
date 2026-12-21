# issue #9: CI で MSIX を作り、Store に提出する

- 状態: 完了 (2026-12-22) <!-- レビュー待ち | 承認済み (YYYY-MM-DD) | 実行中 | 完了 (YYYY-MM-DD) | 中止 -->
- issue: https://github.com/cbtks/rviewer/issues/9
- ブランチ: `feature/issue9-ci-msix`
- 作成: 2026-12-21

## 背景と目的

今は手元の PC で `package.ps1` を実行して MSIX を作り、Partner Center で手で提出している。MSIX の作成を GitHub Actions に移し、Store への提出の自動化を検討する。

完了条件:

1. PR と `main` の CI で、`package.ps1` による MSIX (x64、署名なし) ができ、成果物としてダウンロードできる
2. Store への提出を自動化するかを、使えるかを確かめたうえで利用者が決め、結果を記録した。(決定: 自動化しない)
3. 提出の手順 (`packaging/msix/STORE.md`) が、新しい流れに合っている

## 現状の調査結果

### rviewer

- `package.ps1` は、リリース ビルド、ライセンスの一覧の作成、`target\dist\rviewer_<版>.0_x64.msix` の作成までを行う。要る道具は winapp CLI 0.8.0 と cargo-about 0.9.3。署名は Store が行うので、証明書は要らない。
- `ci.yml` は Ubuntu と Windows の `check` だけで、Windows では最後に `cargo build --release` をする。今の Windows のジョブは 3 分弱。
- 同じ作者の rmemo の CI に、`package.ps1` を実行して成果物を残す `msix` ジョブの実例がある。
- rviewer は Store で公開済み (製品 ID `9N96Q387TCT6`、版 1.0.0)。公開の後に #12、#4、#19、#16 の修正が `main` に入ったが、版は 1.0.0 のまま。次に出すには版を上げる必要がある。
- リポジトリは公開で、secret と environment はまだ無い。

### 道具

- winapp CLI: `microsoft/setup-WinAppCli` v0.3.0 で入れられる。版と SHA-256 を指定できる。
- cargo-about 0.9.3: GitHub の Release に Windows 用の実行ファイルがある。`cargo install` でのコンパイルを省ける見込み。
- `msstore` CLI の最新は 0.4.5。`msstore publish <.msix> -id <製品 ID> --noCommit` で、パッケージだけを差し替えた提出を下書きのまま作れる。掲載文などは前の提出から引き継ぐ。
- **`msstore publish` は、作りかけの提出があると削除してから新しく作る** (0.4.5 のソースで確認)。Partner Center で編集中の下書きが消える。
- `msstore` は利用データを送る。`msstore settings --enableTelemetry false` で止められる。

### Store への自動提出に要るもの

- Microsoft Entra ID のテナントを Partner Center のアカウントに関連付け、Entra のアプリを「マネージャー」の役割で追加し、テナント ID、クライアント ID、シークレット、販売者 ID を GitHub に登録する。
- **個人の開発者アカウントでは、テナントを関連付けられないおそれがある。** 個人の Microsoft アカウントで登録した発行者が、関連付けも新しいテナントの作成もできないと、2026-09-14 に Microsoft Q&A に書いている (回答なし)。利用者 1 人の報告で、公式の説明は見つかっていない。
- マネージャーの役割のシークレットが漏れると、Store のアプリを書き換えられる。

出典: [msstore と GitHub Actions](https://learn.microsoft.com/en-us/windows/apps/publish/msstore-dev-cli/github-actions)、[提出の API の前提](https://learn.microsoft.com/en-us/windows/uwp/monetize/create-and-manage-submissions-using-windows-store-services)、[個人アカウントの報告](https://learn.microsoft.com/en-us/answers/questions/6002797/personal-account-windows-publisher-cant-associate)、[msstore-cli](https://github.com/microsoft/msstore-cli)

## プロジェクトの流儀

出典は `CLAUDE.md`。

- 開発機に `make` は無い。`cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` を直接実行する。
- CI では `RUSTFLAGS` を設定しない (`crt-static` が効かなくなる)。action はコミットで指定し、版をコメントに書く。workflow のコメントとステップの名前は日本語。
- `Identity` と `PublisherDisplayName` は変えない。Store に出す版は毎回上げ、`Cargo.toml` とマニフェストの `Version` を合わせる。
- コミットは日本語の要約 + `(#9)`。PR の本文は `## 概要` / `## 変更内容` / `## テスト` と `Closes #9`。計画の場所も書く。
- push、PR の作成、Store への提出と公開の前に、利用者の承認を得る。
- シークレットの値は、会話、コミット、記録に書かない。GitHub への登録は利用者が行う。

## 方式

### 1. MSIX を作る場所 (決定 2026-12-21、利用者: `ci.yml` に `msix` ジョブを足す)

- PR と `main` の両方で作る。依存の追加でライセンスの一覧が作れなくなったときなどに、マージの前に分かる。
- `check` にある Windows のリリース ビルドは、`msix` ジョブが同じことをするので外す。
- 成果物は `rviewer-msix` の名前で 30 日残す。公開リポジトリなので、GitHub にサインインした人なら誰でもダウンロードできる。署名が無いので、そのままではインストールできない。
- 採らない案: タグを付けたときだけ作る。提出の直前まで失敗に気付けない。

### 2. Store への提出 (決定 2026-12-21、利用者: 案 A)

- **案 A: 作るのは CI、提出は手。** CI の成果物をダウンロードし、Partner Center で今までどおり提出する。シークレットが要らず、個人アカウントでもできる。
- **案 B: 手で起動する workflow で下書きまで作り、提出のボタンは利用者が押す。** ダウンロードとアップロードの手間が省ける。Entra の設定、シークレットの保管と期限ごとの更新が要る。
- **案 C: 提出まで自動。** 手間は最も少ないが、確認しないまま認定に回り、公開される。`CLAUDE.md` の「提出の前に承認を得る」とも合わない。

案 A の理由: 提出の回数が少ないうちは、案 B で省ける手間より、シークレットの管理の負担のほうが大きい。個人アカウントで案 B が使えるかも分からない。

## スコープ

### 対象

- `.github/workflows/ci.yml` の `msix` ジョブ
- `STORE.md`、`README.md`、`CLAUDE.md`

### 非スコープ

- 掲載文とスクリーンショットの自動更新: 変えることが少なく、手で確かめるほうが確実。
- `msstore` による提出の自動化 (案 B、C): 上の理由で見送る。提出が増えて手間になったら、改めて検討する。
- Store 以外の配布 (GitHub の Release など): 署名の証明書が別に要る。
- 次の版の番号と公開: 版を上げる変更は別の PR にする。S9 で時期を確認する。
- rmemo への反映: 別のリポジトリ。

## ステップ

### S1. 準備  [x] 完了
- 担当: メイン
- 依存: なし
- 作業: `main` を最新にして `feature/issue9-ci-msix` を作り、この計画をコミットする
- 完了条件: 作業ブランチ上で `git status` がクリーン

### S2. `msix` ジョブの追加  [x] 完了
- 担当: メイン
- 依存: S1
- 対象: `.github/workflows/ci.yml`
- 作業:
  - `msix` ジョブを足す (`windows-latest`、45 分まで)。取得、Rust、キャッシュは `check` と同じ書き方にする
  - `microsoft/setup-WinAppCli@9288bd0729bd3f71e2ed1b9eb247dc91470b824e` (v0.3.0) に、`version: v0.8.0` と `sha256: 67a8e1d39421a5ef5309c7017327c6a70ea6215a0e56e47ec22a7e9ec3b914e6` を渡す
  - cargo-about 0.9.3 の `cargo-about-0.9.3-x86_64-pc-windows-msvc.tar.gz` を GitHub の Release から取り、SHA-256 が `9e2942533ef1c592c4a70bdb384cae1550a3f5fc9ae40379b6662e3d2f16fe02` と一致しなければ失敗させ、`PATH` に足す。`cargo about --version` が動かなければ、`cargo install cargo-about --version 0.9.3 --locked --features cli` に替える
  - Windows PowerShell 5.1 で `package.ps1` を実行する
  - `actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9` (v7.0.2) で `target/dist/*.msix` を残す (`if-no-files-found: error`、30 日)
  - `check` の「リリース ビルド (Windows)」を外す
- 完了条件: 手元の `package.ps1` が成功し、`ci.yml` が YAML として読める。CI での動きは S8 で確かめる

### S3. 提出の前提の確認  [-] 省略 (案 A に決めたので要らない)

### S4. 案 B の試し  [-] 省略 (同上)

### S5. 提出の方式の決定  [x] 完了
- 計画のレビューで、利用者が案 A に決めた (2026-12-21)

### S6. `store.yml` の作成  [-] 省略 (案 B のときだけの作業)

### S7. ドキュメント、テスト全件、レビュー  [x] 完了
- 担当: メイン (`/code-review`)
- 依存: S2
- 作業:
  - `STORE.md` の「提出の手順」: 手順 2 を、`main` の CI の成果物を使う形にする。入手の方法 (Actions の画面と `gh run download`)、期限の 30 日、出すコミットの CI のものかの確かめ方を書く。手元で `package.ps1` を実行する方法も残す
  - `README.md` の「MSIX の作成」: CI でも作ることを足す
  - `CLAUDE.md`: CI の説明を直し、winapp と cargo-about の版を上げるときは workflow の SHA-256 も直すと書く
  - fmt、clippy、`cargo test --workspace` を通し、`/code-review high main...feature/issue9-ci-msix` の指摘に対応する
- 完了条件: 全件 PASS、未対応の指摘が無い。文書が workflow と一致している

### S8. PR 発行と CI の確認  [x] 完了
- 担当: メイン
- 依存: S7
- 作業:
  - push して PR を作り、`check` と `msix` の成功を確かめる
  - 成果物をダウンロードし、ファイル名の版、`Identity`、中身のファイルの一覧を、手元で作ったものと比べる
  - 結果と完了の記録を、マージの前に同じブランチに push する
- ⏸ 利用者確認: コミットの一覧と PR の本文案を示し、push (CI の修正と完了の記録を含む) と PR 作成の承認を得る
- 完了条件: CI が通り、成果物の中身が手元と同じ構成で、PR の URL と `msix` の時間を記録した

### S9. 後始末  [ ] マージの後に行う (結果は利用者に伝え、ここには記録しない)
- 担当: メイン
- 依存: S8 のマージ
- 作業:
  - `main` の CI と成果物を確かめる
  - 次の版を出す時期と番号を確認する
  - 作業中に見つけた別件を起票するか確認する
- ⏸ 利用者確認: 次の版、起票する項目
- 完了条件: 結果を利用者に伝えた

## リスクと未決事項

未決事項: なし (2026-12-21 に決定)。

リスク:

- **CI の時間**: `msix` は `check` と並んで動くが、待ち時間が数分延びることがある (利用者が了承)。
- **道具の変化**: winapp は 0.x なので、版を固定する。

## 進捗ログ

- 2026-12-21 S1: 最新の `main` (`e96af10`) から `feature/issue9-ci-msix` を作った。
- 2026-12-21 S2: `msix` ジョブを足した。cargo-about は Release の実行ファイルが手元で動いたので、コンパイルは要らない。手元の `package.ps1` が成功し、`ci.yml` は YAML として読めた。CI での動きは S8 で確かめる。
- 2026-12-21 S7: 完了。fmt、clippy、テスト全件 (369 + 72 件。`snapshots` だけ ignored) が Windows で通った。`/code-review` high の指摘は無し。GitHub の実行のやり直しも 30 日までなので、成果物が消えた後は手元で作ると `STORE.md` に書いた。
- 2026-12-22 S8: 完了。PR #24 の CI は `check` (Ubuntu 1 分 11 秒、Windows 2 分 37 秒) と `msix` (7 分 48 秒。キャッシュの無い初回) が 1 回目で成功。成果物の MSIX は、手元で作ったものと `Identity` とファイルの構成 (96 個) が同じで、中身の違いは exe と、それを記録する `AppxBlockMap.xml` だけ。exe は `VCRUNTIME140.dll` を要求しない。取り出した exe に `-V` を付けると、終了コード 0 で終わった (出力はパイプでは受け取れず、見ていない)。画面の起動と、パッケージとしてのインストールは試していない。PR: https://github.com/cbtks/rviewer/pull/24

## 改訂履歴

- 2026-12-21 初版
- 2026-12-21 利用者が承認。MSIX は PR と `main` の両方で作り、Store への提出は案 A (手で提出) に決定。S3、S4、S6 を省略にした
