# issue #5: CI (GitHub Actions) で Ubuntu のテストと Windows のビルドを確かめる

- 状態: 完了 (2026-12-20)
- issue: https://github.com/cbtks/rviewer/issues/5
- ブランチ: `feature/issue5-ci`
- 作成: 2026-12-20

## 背景と目的

今は、fmt、clippy、テストを手元で確かめている。開発機が Windows のときは、Ubuntu での確認を PR のたびに利用者が手で行っている (#8、#12)。GitHub Actions で、両方の OS を自動で確かめる。

完了条件:

- PR と `main` への push で、Ubuntu と Windows のジョブが走り、通る。
- Ubuntu: fmt、clippy (`-D warnings`)、`cargo test --workspace`。
- Windows: `cargo test --workspace`、`cargo build --release`。

## 現状の調査結果

### リポジトリ

- `.github` は無い。公開リポジトリなので、標準のランナーは無料で使える。Actions は有効で、トークンの既定の権限は読み取りだけ。`main` に保護の設定は無い。
- **オブジェクト形式が SHA-256** (コミット ID が 64 桁)。rmemo も同じで、rmemo の CI は `actions/checkout` を使わず手で取得している。`actions/checkout` は今は対応済みで、v7.0.1 のソースに SHA-256 のリポジトリを判定して `--object-format=sha256` で作る処理がある。実際に動くかは S5 で確かめる。
- Windows のテストは #8 と #12 で全件が通るようになった (`main` の `f6555b4` で rviewer-core 354 件、rviewer 57 件)。Ubuntu は 380 件と 58 件。
- `.gitattributes` は無い。リポジトリの中のテキスト 93 ファイルはすべて LF だが、`core.autocrlf=true` (Git for Windows の既定) で取り出すと、93 ファイルすべてが CRLF になる。開発機は `input` なので、CRLF でのテストはしたことが無い。

### ランナー (2026-12-20 に確認)

- `ubuntu-latest` は Ubuntu 26.04 (README で確かめている版と同じ)、`windows-latest` は Windows Server 2025。どちらにも Rust 1.100.1、rustup 1.29.3、Git 2.56.1 が入っている。Windows SDK (`rc.exe`) もある。
- Ubuntu のビルドに要るパッケージは `build-essential pkg-config libfontconfig1-dev libfreetype-dev` (README)。
- Windows の一時フォルダは短い名前 (`C:\Users\RUNNER~1\...`) になる。開発機で、同じような短い名前の一時フォルダ、空の git の設定、4 スレッドで走らせ、全件が通ることを確かめた。

### 不安定なテスト

rmemo の CI で、次の 2 件がポートの再利用で時々失敗し、rmemo のコミット `09d022bc58` で直された。rviewer は同じコードを写しているが、この修正はまだ入っていない。

- `remote::tests::reconnect_gives_up_when_server_gone` (`crates/rviewer-core/src/remote/tests.rs:1140`): 繋がらないはずのポートを、並行する別のテストのサーバーが取ることがある。
- `remote::testkit::tests::testkit_env_isolated_and_stops` (`crates/rviewer-core/src/remote/testkit.rs:1495`): 止めたサーバーのポートを、別のテストのサーバーが取ることがある。

### rmemo の CI の実績

1 つのジョブで fmt、clippy、テスト、リリース ビルドを順に行い、Ubuntu と Windows で同じものを走らせている (`Swatinem/rust-cache` を使用)。

| | clippy | テスト | リリース ビルド | ジョブ全体 |
|---|---|---|---|---|
| Ubuntu (キャッシュが効かない) | 130 秒 | 206 秒 | 356 秒 | 約 13 分 |
| Windows (キャッシュが効かない) | 211 秒 | 324 秒 | 472 秒 | 約 17 分 |
| Ubuntu (キャッシュが効く) | 24 秒 | 73 秒 | 79 秒 | — |
| Windows (キャッシュが効く) | 67 秒 | 61 秒 | 35 秒 | — |

- `push` と `pull_request` の両方で全ブランチを走らせるので、PR のコミットごとに 2 回走っている。
- キャッシュが約 10 GB になっている。GitHub の既定の上限 (リポジトリごとに 10 GB) に近く、超えると古いものから消える。

### 関連

- #9 (CI での MSIX の作成と Store への提出): この issue の後に行う。rmemo の CI に MSIX のジョブの実例がある。
- #4 (窓が黒いまま固まる): 画面なしのテストでは確かめられない。別件。

## プロジェクトの流儀

出典: `CLAUDE.md`、マージ済み PR #11 / #14、`git log`。

- 開発機 (Windows) には `make` が無い。cargo コマンドを直接実行する。
- テスト全件: `cargo test --workspace`。速く確かめるときは `cargo test --workspace --no-run` でビルドし、表示された 2 つの実行ファイルを、それぞれ `crates/rviewer-core` と `crates/rviewer` を作業フォルダにして同時に走らせる。
- 静的確認: `cargo fmt --all --check` と `cargo clippy --workspace --all-targets -- -D warnings`。コミットの前に通す。
- 実際の設定に触れない。`RVIEWER_DIR` を一時ディレクトリに向ける。手元では sudo の要るコマンドを使わない (CI の使い捨てのランナーでの `apt-get` は別)。
- rmemo からコピーしたコードを取り込み直したら、`CLAUDE.md` の表とファイルの先頭のコメントを合わせる。
- コメントとドキュメントは日本語。
- コミットメッセージ: 日本語の要約の末尾に `(#5)`。2 行目は空行、3 行目以降に必要なら詳細。
- PR: 題は日本語の要約に `(#5)`。本文は `## 概要` / `## 変更内容` / `## テスト` と末尾の `Closes #5`。計画が `docs/issue/5/PLANS.md` にあると書く。
- push と PR の作成の前に、利用者の承認を得る。

## 方式

決定: A1、B1、C1、D1 (利用者の承認、2026-12-20)。

### A. ジョブの分け方

| 案 | 内容 | 利点 | 欠点 |
|---|---|---|---|
| **A1. OS ごとに 1 つ (推奨)** | `check` を Ubuntu と Windows で走らせる。clippy とテストは両方、fmt は Ubuntu だけ、リリース ビルドは Windows だけ | rmemo と同じ形で分かりやすい。Windows だけのコードも clippy で確かめられる。キャッシュが 2 つで済む | Windows は順に行うので時間がかかる。上の実績からは、初回で 17 分前後、キャッシュが効けば数分の見込み |
| A2. Windows のリリース ビルドを別のジョブにする | テストとリリース ビルドを同時に走らせる | 初回の待ち時間が短くなる | キャッシュが 3 つになり、上限に近づきやすい |

issue には Windows の clippy は無いが、`winos.rs` など Windows だけのコードは Ubuntu の clippy では見られないので足す。

### B. 走らせるきっかけ

| 案 | 内容 | 利点 | 欠点 |
|---|---|---|---|
| **B1. PR と `main` への push (推奨)** | `pull_request` と、`push` の `main` だけ | issue の完了条件のとおり。同じコミットで 2 回走らない | PR を作る前のブランチでは走らない |
| B2. すべての push と PR (rmemo と同じ) | — | PR の前でも確かめられる | PR のたびに 2 回走る |

同じ PR に続けて push したら、古い実行は止める。キャッシュは `main` の実行だけが保存し、PR は読むだけにする (上限を超えないため)。

### C. 使う action と Rust の版

| 案 | 内容 | 利点 | 欠点 |
|---|---|---|---|
| **C1. 最小限にして、コミットで固定 (推奨)** | `actions/checkout` (v7.0.1) と `Swatinem/rust-cache` (v2.9.3) だけを、コミットの ID で指定する。Rust は、ランナーの `rustup` で stable を入れる | 使う action の中身が後から変わらない。外部の action が 1 つ減る | 更新は手で行う |
| C2. rmemo と同じ | `dtolnay/rust-toolchain@stable` なども使い、タグで指定する | rmemo と揃う | タグの中身は後から変わりうる |

Rust は README と同じ「stable」にする。新しい stable で clippy の警告が増えると、コードを変えていなくても CI が失敗することがある。

### D. Windows での改行

| 案 | 内容 | 利点 | 欠点 |
|---|---|---|---|
| **D1. `.gitattributes` を足す (推奨)** | `* text=auto eol=lf` | CI でも、ほかの PC でも、開発機と同じ LF で取り出せる。今のファイルの中身は変わらない | ファイルが 1 つ増える |
| D2. CI だけで設定する | 取得の前に `git config --global core.autocrlf false` | リポジトリの設定が増えない | Windows で clone した人の手元は CRLF のまま |

## スコープ

### 対象

- `.github/workflows/ci.yml`、`.gitattributes`
- `crates/rviewer-core/src/remote/tests.rs` と `testkit.rs` の不安定なテスト 2 件
- `README.md`、`CLAUDE.md`

### 非スコープ

- MSIX の作成と Store への提出: #9 で扱う。
- `make check-windows` (Linux からのクロス ビルドの確認): Windows のジョブが実際にビルドとテストをするので、確かめる意味が薄い。
- `make install` の確認 (rmemo の CI にはある): Ubuntu でもリリース ビルドが要り、時間が延びる。issue の完了条件にも無い。
- CI が通らないとマージできないようにする設定 (`main` の保護): リポジトリの運用の決まりなので、利用者が決める。S7 で確認する。
- 依存ライブラリと action の自動更新 (Dependabot): 要望が無い。
- キャッシュのフォルダ名が長くなりすぎること: 調査中に見つけた製品の別件。パスの無い URL (`file://C:\...` など) では、フォルダ名が URL 全体になる。深い場所で試すと、git が `Filename too long` で clone に失敗した。#8 で名前に使えない文字は直したが、長さは扱っていない。CI のランナーのパスは短く、影響しない。S7 で起票を確認する。

## ステップ

### S1. 準備  [x] 完了
- 担当: メイン
- 依存: なし
- 作業:
  - `main` を最新にし、`feature/issue5-ci` を作る
  - `docs/issue/5/PLANS.md` をコミットする (`issue #5 の計画を追加 (#5)`)
- 完了条件: `git status` がクリーンで、作業ブランチ上にいる

### S2. 不安定なテストの修正  [x] 完了
- 担当: general-purpose
- 依存: S1
- 対象: `crates/rviewer-core/src/remote/tests.rs`、`crates/rviewer-core/src/remote/testkit.rs`
- 作業: rmemo のコミット `09d022bc58` と同じ直し方にする (`gh api repos/cbtks/rmemo/commits/09d022bc58ed56f963824531eae3190f6386bfe94e986547fe31e725d408af55` で差分を読む)
  - `reconnect_gives_up_when_server_gone`: 繋がらないポートを手放さず、listen しない `tokio::net::TcpSocket` を `127.0.0.1:0` に bind して、テストの終わりまで持ち続ける
  - `testkit_env_isolated_and_stops`: 止めた後に繋がってしまったときは、100 ミリ秒待ってから、そのサーバーの接続数 (`knobs().connections`) が増えていないことを確かめる
  - 理由のコメントも写し、2 つのファイルの先頭のコメントに、このコミットの修正を取り込んだことを書く
- 完了条件: 2 件のテストを 20 回繰り返して、すべて PASS。`remote::` のテストが全件 PASS

### S3. ワークフローの追加  [x] 完了
- 担当: メイン (ファイルが小さく、S5 で直しながら確かめるため)
- 依存: S2
- 対象: `.gitattributes`、`.github/workflows/ci.yml`
- 作業:
  - `.gitattributes` に `* text=auto eol=lf` を書く。`git add --renormalize .` をしても、ほかのファイルに差分が出ないことを確かめる
  - `ci.yml` を次の内容で作る (コメントは日本語)

    ```yaml
    name: CI

    on:
      push:
        branches: [main]
      pull_request:

    permissions:
      contents: read

    # 同じ PR に続けて push したら、古い実行を止める (main の実行は止めない)
    concurrency:
      group: ${{ github.workflow }}-${{ github.ref }}
      cancel-in-progress: ${{ github.event_name == 'pull_request' }}

    env:
      CARGO_TERM_COLOR: always

    jobs:
      check:
        strategy:
          fail-fast: false
          matrix:
            os: [ubuntu-latest, windows-latest]
        runs-on: ${{ matrix.os }}
        timeout-minutes: 45
        steps:
          - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1
            with:
              persist-credentials: false
          - name: ビルドに要るパッケージを入れる (Ubuntu)
            if: runner.os == 'Linux'
            run: |
              sudo apt-get update
              sudo apt-get install -y build-essential pkg-config libfontconfig1-dev libfreetype-dev
          - name: Rust (stable) を入れる
            run: |
              rustup toolchain install stable --profile minimal --component rustfmt,clippy
              rustup default stable
          - uses: Swatinem/rust-cache@d1527c8f67ef9af357290475d4af4b0fab8f12e0 # v2.9.3
            with:
              # 上限 (10 GB) を超えないよう、保存は main だけ。PR は main のキャッシュを読む
              save-if: ${{ github.ref == 'refs/heads/main' }}
          - name: fmt
            if: runner.os == 'Linux'
            run: cargo fmt --all --check
          - name: clippy
            run: cargo clippy --workspace --all-targets -- -D warnings
          - name: テスト
            run: cargo test --workspace
          - name: リリース ビルド (Windows)
            if: runner.os == 'Windows'
            run: cargo build --release
    ```

  - `RUSTFLAGS` は設定しない (設定すると `.cargo/config.toml` の `crt-static` が効かない)。理由をコメントに書く
  - 開発機で fmt、clippy、`cargo test --workspace`、`cargo build --release` を実行し、コミットする
- 完了条件: 開発機で 4 つのコマンドがすべて通る。ワークフロー自体は push しないと動かせないので、S5 で確かめる

### S4. レビューとドキュメント  [x] 完了
- 担当: メイン (`/code-review`)
- 依存: S3
- 作業:
  - `main` との差分をレビューし、指摘を直すか、採らない理由を進捗ログに書く
  - `README.md`: CI の状態のバッジを題の下に足す
  - `CLAUDE.md`: 「コマンド」に、CI が PR と `main` で確かめること (内容と OS) と、`RUSTFLAGS` を設定しないことを書く。「rmemo からコピーしたコード」の `remote/` の行に、`09d022bc58` の修正を取り込んだことを書く
- 完了条件: 未対応の指摘が無く、記述が `ci.yml` と一致している

### S5. PR の作成と CI の確認  [x] 完了
- 担当: メイン
- 依存: S4
- 作業:
  - push して PR を作る (書式は「プロジェクトの流儀」)
  - CI の結果を見る。失敗したら記録 (`gh run view --log-failed`) から原因を調べ、直して同じブランチに push する。テストを飛ばしたり弱めたりして通さない。製品の動きや方式を変える必要があるときは、利用者に確認する
  - 通ったら、記録で次を確かめる: 両方の OS でテストが全件走っている (件数を手元と比べる)、`snapshots` のほかに飛ばされたテストが無い、各手順の時間
  - 結果と時間を PR の「テスト」に書く
- ⏸ 利用者確認: push と PR 作成の前に、コミットの一覧と PR の本文案を示して承認を得る。CI を通すための修正と、S6 の記録を同じブランチに push してよいかも、あわせて尋ねる
- 完了条件: PR の CI で、Ubuntu と Windows のジョブが両方とも成功した

### S6. 記録とマージの依頼  [x] 完了
- 担当: メイン
- 依存: S5
- 作業: PR の URL、CI の結果と時間を計画に書き、状態を「完了」にして、マージの前に push する。その push の CI も通ったら、マージしてよいことを利用者に伝える
- 完了条件: 完了の記録が PR に含まれ、最後のコミットの CI が通っている

### S7. 後始末  [ ] マージの後に行う (結果は利用者に伝え、ここには記録しない)
- 担当: メイン
- 依存: S6 (利用者によるマージの後)
- 作業:
  - `main` への push で CI が走って通り、キャッシュが保存されたことを確かめる。結果は利用者に伝える (計画の記録だけのための PR は作らない)
  - 失敗したら原因を調べ、直し方を利用者に示す
- ⏸ 利用者確認: キャッシュのフォルダ名の長さの件を起票するか。`main` の保護 (CI が通らないとマージできない設定) を入れるか
- 完了条件: `main` の CI が通っている

## リスクと未決事項

- 未決事項は無い。方式は A1、B1、C1、D1、不安定なテスト 2 件の修正は対象、`make install` の確認は対象外に決まった (2026-12-20)。
- リスク: ワークフローは push するまで試せない。最初の数回は失敗して直すことがありうるので、その push の承認も S5 でまとめて得る。
- リスク: `actions/checkout` が SHA-256 のリポジトリで動かないときは、rmemo と同じ手での取得に変える。
- リスク: ランナーは開発機より遅いので、時間に頼るテスト (SSH のタイムアウトなど) が新しく不安定になることがありうる。待ち時間を延ばすだけで済ませず、原因を見て直す。
- リスク: Ubuntu のランナーのフォントは開発機と違う。画面のテストが文字の幅に頼っていれば失敗しうる (同じ作りの rmemo では通っている)。

## 進捗ログ

<!-- plans-exec が追記する。YYYY-MM-DD S<番号>: <結果・判明したこと> -->

- 2026-12-20 S1: `main` (`f6555b4`) から作業ブランチを作り、計画をコミットした。
- 2026-12-20 S2: rmemo の `09d022bc58` の修正を取り込んだ。2 件とも 20 回の繰り返しで PASS、`remote::` の 91 件も PASS。元の失敗は再現させていない (ポートの取り合いは偶然に左右されるため)。
- 2026-12-20 S3: `.gitattributes` と `ci.yml` を作った。`.gitattributes` でほかのファイルに差分は出ない。開発機で fmt、clippy、全件のテスト、リリース ビルドが通った。
- 2026-12-20 S4: `/code-review` (high) の指摘は 0 件。README に CI のバッジ、`CLAUDE.md` に CI の説明と、取り込んだ rmemo のコミットを書いた。
- 2026-12-20 S5: 利用者の承認を得て push し、PR を作成した: https://github.com/cbtks/rviewer/pull/15 。CI は 1 回目で両方の OS が通った。`actions/checkout` は SHA-256 のリポジトリを取得できた。件数は手元と同じ (Ubuntu 380 件と 58 件、Windows 354 件と 57 件) で、飛ばされたのは `snapshots` だけ。キャッシュの無い時間は、Ubuntu が 242 秒 (clippy 121 秒、テスト 106 秒)、Windows が 795 秒 (clippy 194 秒、テスト 136 秒、リリース ビルド 443 秒)。
- 2026-12-20 S6: 完了の記録を、マージの前に PR #15 へ入れた。`main` の CI とキャッシュの確認 (S7) は、マージの後に行う。

## 改訂履歴

- 2026-12-20 初版
- 2026-12-20 利用者の承認を受け、方式 (A1、B1、C1、D1) とスコープを決定として記録
