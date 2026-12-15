# issue #6: Windows 向けの配布物 (インストーラ、exe のアイコン) を作る

- 状態: 完了 (2026-12-16)
- issue: https://github.com/cbtks/rviewer/issues/6
- ブランチ: `feature/issue6-windows-dist`
- 作成: 2026-12-14

## 背景と目的

今の Windows 向けの配布は、`cargo build --release` でできた `rviewer.exe` を利用者が自分で置くだけ (README「ビルドと起動 / Windows」)。次の不足がある。

- exe にアイコンのリソースが無い。窓のアイコンは Slint の `Window.icon` で実行中だけ付く (`crates/rviewer/ui/app.slint:58-60`)。
- exe にバージョン情報 (VERSIONINFO) が無い。
- 導入、スタート メニューへの登録、アンインストールの手段が無い。

この issue では、**Microsoft Store での公開を前提に、winapp CLI (Windows App Development CLI) で MSIX パッケージを作る**。Store から入れれば、スタート メニューへの登録、アイコン、アンインストール (「設定 → アプリ」)、更新は Windows が受け持つ。

完了条件:

- MSIX を作る手順 (スクリプト) がリポジトリにあり、Store に出せるパッケージ (署名なし。署名は Store が行う) ができる。
- Windows 11 で、パッケージから rviewer を入れて起動でき、スタート メニューとタスク バーに rviewer のアイコンが出て、アンインストールできる。リモートのファイルや Markdown を、外部のアプリ (memo、メモ帳、ブラウザ) で開ける。
- Partner Center に提出し、認定を通る (公開の範囲は S2 で決める)。

## 現状の調査結果

- `crates/rviewer/build.rs`: `slint_build::compile_with_config` だけ。Windows のリソースは扱っていない。
- `crates/rviewer/assets/icons/`: `rviewer-{16,32,48,64,128,256}.png` と `rviewer.svg`。`.ico` は無い。
- 版は workspace の `0.1.0` (`Cargo.toml`)。MSIX の版は 4 つの数字で、Store に出すものは最後 (Revision) が `0` でなければならない。最初の数字は `0` にできないので、S7 の後に `1.0.0` に上げ、`1.0.0.0` にした。
- **保存の場所と MSIX の仮想化**: 設定は `%APPDATA%\rviewer`、キャッシュは `%LOCALAPPDATA%\rviewer\cache`、データは `%LOCALAPPDATA%\rviewer` (`crates/rviewer-core/src/osdep.rs:75-140`)。MSIX のアプリ (full trust のデスクトップ アプリ) が AppData に新しく書いたファイルは、パッケージ専用の場所 (`%LOCALAPPDATA%\Packages\<パッケージ ファミリ名>\LocalCache\...`) へ振り替えられ、**パッケージの外のプロセスからは元のパスでは見えない**。rviewer はキャッシュに取り寄せたファイルのパスを外部のアプリに渡す (`opener.rs:538-563` の Markdown の HTML、`backends.rs` のリモートのファイル → memo / メモ帳 / 関連付けアプリ / ブラウザ)。このままでは外部のアプリが開けない。対応は「方式」の C で決める。
- 開発機 (Windows 11) の道具:
  - winapp CLI 0.8.0 (`winget` の `Microsoft.WinAppCli`) が入っている。今回使うコマンド:
    - `winapp manifest generate <dir> --template packaged --package-name ... --publisher-name ... --version ... --description ... --entrypoint rviewer.exe --logo-path ...`: `Package.appxmanifest` と画像を作る。SDK は入れない (`winapp init` は Windows App SDK を取りに行くので使わない)。
    - `winapp manifest update-assets <画像>`: 画像 (400x400 以上。SVG 可) から各大きさの画像を作り直す。
    - `winapp package <レイアウトのフォルダ> --manifest <path> --no-sign --output <file>.msix`: MSIX を作る (Store に出すものは署名しない)。
    - `winapp run <レイアウトのフォルダ>`: レイアウトをパッケージとして登録して起動する (開発者モードが要る。管理者権限は要らない)。`winapp unregister` で外す。
    - `winapp cert generate` / `winapp sign`: 手元で .msix を入れるための自己署名。証明書を信頼させる `cert install` は管理者権限が要るので、この計画では使わない。
    - `winapp store`: Microsoft Store Developer CLI (`msstore`) を呼ぶ。
    - winapp は匿名の利用データを送る。スクリプトでは `WINAPP_CLI_TELEMETRY_OPTOUT=1` を設定する。
  - Rust は `stable-x86_64-pc-windows-msvc`。`make` は無い。Windows SDK (10.0.26100.0) はある。mingw の `windres` は無い。
- Partner Center の製品 ID (S2 で利用者から受け取った。パッケージに入る公開の値): `Package/Identity/Name` は `cbtks.rviewer`、`Package/Identity/Publisher` は `CN=CE95FEA2-A640-47C9-94B3-E9834CF9B6B8`、`Package/Properties/PublisherDisplayName` は `cbtks`。
- CI は無い (#5)。関連 issue: #5 (CI)、#4 (Windows で窓が黒いまま固まる。別件)。

## プロジェクトの流儀

出典: `CLAUDE.md`、`README.md`、マージ済み PR #2 / #3、`git log`。

- ビルド: `cargo build --workspace`。リリース: `cargo build --release`。
- テスト全件: `cargo test --workspace`。部分実行: `cargo test -p rviewer <名前の一部>` / `cargo test -p rviewer-core <名前の一部>`。
- 静的確認: `cargo fmt --all --check` と `cargo clippy --workspace --all-targets -- -D warnings`。コミットの前に通す。
- この開発機には `make` が無いので、`make` の中身の cargo コマンドを直接実行する。`make check-windows` は Linux の機械で行う。
- 管理者権限 (sudo) の要るコマンドは使わない。標準入力を待つコマンドを残さない。
- 実際の設定に触れない。テストは `RVIEWER_DIR` / `osdep::Env` を一時ディレクトリに向ける。OS ごとの値は `osdep` に集め、`Os` と `Env` を引数に取って Linux 上でもテストできる形にする。
- コミットメッセージ: 日本語。1 行目は要約で末尾に `(#6)`、2 行目は空行、3 行目以降に必要なら詳細。
- PR: 題は日本語の要約に `(#6)`。本文は `## 概要` / `## 変更内容` / `## テスト` と末尾の `Closes #6`。計画が `docs/issue/6/PLANS.md` にあると書く。
- push、PR の作成、Store への提出と公開の前に、利用者の承認を得る。
- コメント、ドキュメント、画面の文言は日本語。

## 方式

### A. パッケージの形式と道具

決定: MSIX を winapp CLI で作り、Microsoft Store で配る (利用者の指示、2026-12-14)。

- マニフェストと画像は `packaging/msix/` に置いてコミットする。マニフェストの版はスクリプトがレイアウトへ写すときに書き換える (コミットしたものは `0.0.0.0` のままにせず、今の版に合わせておく)。
- Store に出す .msix は `--no-sign` で作る。Store が署名する。
- アーキテクチャは x64 だけ。

### B. exe へのリソースの埋め込み (アイコンとバージョン情報)

決定: 埋め込む (2026-12-14)。MSIX のアプリのスタート メニューとタスク バーはマニフェストの画像を使うので、Store 版には必須ではない。ただ、自分でビルドした exe (README の手順) のエクスプローラーでの見た目と、プロパティの「詳細」に効き、issue の作業の候補でもある。

- `embed-resource` (build-dependency) で `.rc` をリンクする。MSVC は `rc.exe`、GNU (クロス) は `windres`。判定は `CARGO_CFG_TARGET_OS == "windows"`。
- `.rc` は `build.rs` が `OUT_DIR` に作る (`ICON` と `VERSIONINFO`。版は `CARGO_PKG_VERSION`)。
- `.ico` は `assets/icons/rviewer.ico` としてコミットする。既存の 6 つの PNG をそのまま入れた ICO で、作るのも検証するのも Rust のテスト (`RVIEWER_UPDATE_ICO=1` のときに作り直す)。

### C. AppData の仮想化への対応

決定: C2 (2026-12-14)。

| 案 | 内容 | 利点 | 欠点 |
|---|---|---|---|
| C1. 仮想化を止める | マニフェストに `desktop6:FileSystemWriteVirtualization` を `disabled`、制限付きの capability `unvirtualizedResources` を書く | コードを変えない。保存の場所がパッケージなしの版と同じで、README の表のまま | Store の審査で、制限付きの capability の理由を書いて認めてもらう必要がある。Windows 10 2004 以降が要る。アンインストールしても設定とキャッシュが残る |
| C2. パッケージの実の場所を使う (推奨) | パッケージとして動いているとき (`GetCurrentPackageFamilyName` が成功したとき)、`osdep` の 3 つの場所を `%LOCALAPPDATA%\Packages\<ファミリ名>\LocalCache\{Roaming,Local}\rviewer` に置き換える。これは仮想化が振り替える先と同じなので、rviewer から見た中身は変わらず、外部のアプリにも実在のパスを渡せる | 制限付きの capability が要らず、Store の審査が素直。アンインストールで設定とキャッシュも消える (Store アプリの通例) | `osdep` と `main.rs` に手が入る。パッケージ版とパッケージなしの版で設定が別になる。`-h` とエラー ログのパスの説明を README に書き分ける |
| C3. 何もしない | — | 作業が無い | リモートのファイルと Markdown を外部のアプリで開けない。採れない |

C2 の作り: `osdep::Env` に「パッケージのファミリ名」を持たせる (`with_package_family(...)` のような設定)。`main.rs` が起動時に Windows API で取り、`Env` に入れる。判定と場所の組み立ては `osdep` の純粋な関数にして、Linux 上でテストする。`RVIEWER_DIR` があるときはそれを優先する (今と同じ)。

### D. Store 以外の配布

決定: この issue では Store だけにする (2026-12-14)。GitHub の Release に .msix (署名が要る) や zip を置くことは、要望が出たら別 issue にする。

### E. コマンド ラインからの起動 (`rviewer -V` など)

決定: 見送る (2026-12-14)。MSIX のアプリは `PATH` に入らない。要るなら `winapp manifest add-alias` で実行エイリアス (`rviewer.exe`) を足せる。

## スコープ

### 対象

- exe のアイコンとバージョン情報の埋め込み (B で埋め込むと決めた場合)
- `rviewer.ico` と、それを PNG から作り直し・検証するテスト
- AppData の仮想化への対応 (C で決めた方式)
- `packaging/msix/` のマニフェストと画像、MSIX を作るスクリプト
- パッケージとしての手元での動作確認
- Partner Center への提出 (ストアの説明、スクリーンショット、プライバシー ポリシー、年齢区分) と認定
- README と CLAUDE.md の更新

### 非スコープ

- Store 以外の配布 (GitHub の Release、zip、Inno Setup / MSI): D の推奨。要望が出たら別 issue。
- CI での MSIX の作成と Store への自動提出 (`msstore` CLI と Azure AD のアプリの登録が要る): CI (#5) がまだ無い。#5 の後に別 issue。
- ARM64: 実機が無く確かめられない。
- 実行エイリアス: E の推奨。
- winget への登録: Store のアプリは winget の `msstore` ソースから入れられるので要らない。
- #4 (窓が黒いまま固まる): 別件。
- Windows で以前から失敗しているテスト 19 件 (rviewer-core 17 件、rviewer 2 件。`main` でも同じ): `file://C:\...` の URL をキャッシュのフォルダ名に使えない (gitrepo、model の git のテスト)、`Os::Linux` を渡すテストが Windows の `\` 区切りのパスに合わない、など。配布物とは別件。扱いは S10 で利用者に確認する。
- 同じファイルへの同時の取り寄せが、Windows で「アクセスが拒否されました」になる (`backends.rs` の `test_store_concurrent_same_destination`): 上の 19 件の 1 つだが、製品でも起こりうる。以前からある別件。

## ステップ

### S1. 準備  [x] 完了
- 担当: メイン
- 依存: なし
- 作業:
  - `git switch main` → `git pull --ff-only` → `git switch -c feature/issue6-windows-dist`
  - `docs/issue/6/PLANS.md` をコミットする (`Windows の配布物 (MSIX) の計画を追加 (#6)`)
- 完了条件: `git status` がクリーンで、`feature/issue6-windows-dist` にいる

### S2. Partner Center の準備と方式の決定  [x] 完了
- 担当: メイン
- 依存: S1
- 作業:
  - 利用者に、Partner Center の開発者アカウントがあるか、無ければ作ってもらうよう依頼する。アプリ名 `rviewer` を予約してもらい、「製品の管理 → 製品 ID」の `Package/Identity/Name`、`Package/Identity/Publisher` (`CN=...`)、`Package/Properties/PublisherDisplayName` を教えてもらう。名前が取られていれば、別の名前を相談する。
  - 方式の B (exe のリソース)、C (仮想化)、D (Store 以外の配布)、E (実行エイリアス)、「未決事項」の 1〜3 を尋ねる。
  - 決定を「方式」節に `決定: ... (2026-MM-DD)` として書き、製品 ID の 3 つの値を「現状の調査結果」に書いてコミットする。
  - 開発者モード (設定 → システム → 開発者向け) を有効にしてもらう (S7 の `winapp run` に要る)。
- ⏸ 利用者確認: アカウントと名前の予約、製品 ID、方式の B〜E、未決事項の 1〜3
- 完了条件: 製品 ID と方式の決定が PLANS.md に書かれている

### S3. アイコンの ICO とテスト  [x] 完了 (B で埋め込まないと決めたら `[-] 省略`)
- 担当: general-purpose
- 依存: S2
- 対象: `crates/rviewer/src/icon_file.rs` (新規、`#[cfg(test)]` のみ)、`crates/rviewer/src/main.rs` (`mod` の宣言)、`crates/rviewer/assets/icons/rviewer.ico` (新規)
- 作業:
  - `icon_file.rs` に、PNG のバイト列 (16, 32, 48, 64, 128, 256) から ICO のバイト列を作る関数を書く。ICONDIR (reserved 0、type 1、count) と ICONDIRENTRY (幅と高さは 256 を 0 で表す、色数 0、planes 1、bitcount 32、大きさ、オフセット) の後に PNG をそのまま並べる。幅と高さは PNG の IHDR から読み、ファイル名の数字と一致することを確かめる。
  - テスト `ico_matches_pngs`: PNG から作った ICO が `rviewer.ico` と一致する。`RVIEWER_UPDATE_ICO=1` のときは書き出してから比べる。
  - テスト `ico_header`: 項目が 6 つで、大きさが昇順、オフセットが重ならない。
  - PowerShell で `$env:RVIEWER_UPDATE_ICO=1; cargo test -p rviewer ico_; Remove-Item Env:RVIEWER_UPDATE_ICO` を実行して `rviewer.ico` を作り、コミットする。
- 完了条件: 環境変数なしで `cargo test -p rviewer ico_` が PASS。エクスプローラーで `rviewer.ico` が rviewer のアイコンに見える (メインが目で確かめる)

### S4. exe へのリソースの埋め込み  [x] 完了 (B で埋め込まないと決めたら `[-] 省略`)
- 担当: general-purpose
- 依存: S3
- 対象: `crates/rviewer/build.rs`、`crates/rviewer/Cargo.toml` (`[build-dependencies]` に `embed-resource`)
- 作業:
  - `CARGO_CFG_TARGET_OS` が `windows` のときだけ、`OUT_DIR/rviewer.rc` を書いて `embed_resource::compile(..., embed_resource::NONE).manifest_required()` で失敗を build の失敗にする。
  - `.rc`: `1 ICON "<rviewer.ico の絶対パス (\ を / に)>"`、`VERSIONINFO` (FILEVERSION / PRODUCTVERSION は `CARGO_PKG_VERSION` の 3 つと 0。StringFileInfo `041104B0` に FileDescription `rviewer`、ProductName `rviewer`、FileVersion、ProductVersion、OriginalFilename `rviewer.exe`、InternalName `rviewer`、LegalCopyright は `LICENSE` の著作権表示。VarFileInfo の Translation `0x0411, 1200`)。
  - `cargo:rerun-if-changed` に `assets/icons/rviewer.ico` を足す。先頭のコメントに理由を書く。
- 完了条件:
  - `cargo build --release -p rviewer` と `cargo clippy --workspace --all-targets -- -D warnings` が通る。
  - `(Get-Item target\release\rviewer.exe).VersionInfo | Format-List ProductVersion,FileVersion,FileDescription,ProductName` が `0.1.0` と `rviewer` を返す。
  - エクスプローラーで `rviewer.exe` が rviewer のアイコンで出る (メインが目で確かめる)。

### S5. AppData の仮想化への対応  [x] 完了
- 担当: general-purpose
- 依存: S2
- C2 に決まった場合:
  - 対象: `crates/rviewer-core/src/osdep.rs`、`crates/rviewer/src/main.rs`、`crates/rviewer/Cargo.toml` (`windows-sys` の feature `Win32_Storage_Packaging_Appx`)
  - 作業:
    - `Env` に、パッケージのファミリ名 (`Option<String>`) を持たせる設定の関数を足す。`Os::Windows` でファミリ名があり、`RVIEWER_DIR` が無いとき、`config_dir` は `<LOCALAPPDATA>\Packages\<ファミリ名>\LocalCache\Roaming\rviewer`、`cache_dir` は `...\LocalCache\Local\rviewer\cache`、`data_dir` は `...\LocalCache\Local\rviewer` を返す。それ以外は今と同じ。
    - `main.rs` (Windows だけ) で `GetCurrentPackageFamilyName` を呼び、成功したら `Env` に入れる。`APPMODEL_ERROR_NO_PACKAGE` ならパッケージなしとして今と同じ。`errlog` の `debug` に結果を書く。`Env` を作る箇所が他にもあれば (`config_dir_here` など)、同じ値が渡るようにする。
    - `osdep` のテスト: ファミリ名あり / なし × `RVIEWER_DIR` あり / なし × Windows / Linux (Linux はファミリ名があっても無視する) で、3 つの場所を確かめる。
  - 完了条件: `cargo test -p rviewer-core osdep::` が PASS、`cargo clippy --workspace --all-targets -- -D warnings` が通る
- C1 に決まった場合: コードは変えない。S6 のマニフェストに `desktop6:FileSystemWriteVirtualization` (`disabled`) と `rescap:Capability Name="unvirtualizedResources"` を書き、`TargetDeviceFamily` の `MinVersion` を `10.0.19041.0` 以上にする。このステップは `[-] 省略` にして、理由を進捗ログに書く。

### S6. マニフェストと画像  [x] 完了
- 担当: general-purpose
- 依存: S2
- 対象: `packaging/msix/Package.appxmanifest`、`packaging/msix/Assets/` (新規)
- 作業:
  - `$env:WINAPP_CLI_TELEMETRY_OPTOUT=1` のうえで、`winapp manifest generate packaging/msix --template packaged --package-name <Identity/Name> --publisher-name "<Identity/Publisher>" --version 0.1.0.0 --description "ローカル / SSH / git リポジトリのファイルビューア" --entrypoint rviewer.exe --logo-path crates/rviewer/assets/icons/rviewer.svg` を実行する。SVG を受け付けなければ `rviewer-256.png` から 400x400 以上の PNG を作るのではなく、`update-assets` に SVG を渡して試し、だめなら利用者に相談する (画像を引き伸ばさない)。
  - できたマニフェストを、次のとおりに直す:
    - `Identity` の `Name` / `Publisher` / `Version`、`Properties` の `DisplayName` (`rviewer`)、`PublisherDisplayName` は S2 の製品 ID と一致させる。
    - `Resources` は `ja-JP` だけ (画面が日本語だけのため。S11 で `en-US` を外した)。
    - `TargetDeviceFamily Name="Windows.Desktop"`。`MinVersion` は `10.0.17763.0` (C1 なら `10.0.19041.0`)、`MaxVersionTested` は `10.0.26100.0`。
    - `Application` の `Executable="rviewer.exe"`、`EntryPoint="Windows.FullTrustApplication"`。`uap:VisualElements` の `DisplayName`、`Description`、`BackgroundColor="transparent"`。
    - `Capabilities` は `rescap:Capability Name="runFullTrust"` と `Capability Name="internetClient"` (SSH と git の通信のため。full trust では必須ではないが、Store の説明と合わせる)。C1 なら上の 2 つも。
    - Windows App SDK への依存 (`PackageDependency`) が入っていれば消す (rviewer は使わない)。
  - 画像は `Assets/` にコミットする。どの画像をどの大きさで作ったかを、マニフェストの先頭のコメントに書く (作り直しは `winapp manifest update-assets`)。
- 完了条件: `packaging/msix/` にマニフェストと画像があり、マニフェストの値が S2 の製品 ID と一致する。S7 のパッケージ作成が通る

### S7. MSIX を作るスクリプト  [x] 完了
- 担当: general-purpose
- 依存: S4 (省略なら S3 抜きで S2)、S5、S6
- 対象: `packaging/msix/package.ps1` (新規)
- 作業: 次を順に行うスクリプトを書く。`$ErrorActionPreference = 'Stop'` とし、外部コマンドの後に `$LASTEXITCODE` を確かめ、失敗したら日本語のメッセージで終了コード 1 にする。
  1. `$env:WINAPP_CLI_TELEMETRY_OPTOUT = '1'`
  2. `winapp` が無ければ、`winget install --id Microsoft.WinAppCli -e` で入れるよう案内して止まる
  3. `cargo build --release -p rviewer`
  4. 版を `cargo metadata --no-deps --format-version 1` の `rviewer` パッケージから読み、`<版>.0` にする
  5. `target/msix/layout/` を作り直し、`rviewer.exe`、`LICENSE`、`packaging/msix/Assets/`、版を書き換えた `Package.appxmanifest` (XML として `Identity@Version` を置き換える) を置く
  6. `winapp package target/msix/layout --manifest target/msix/layout/Package.appxmanifest --no-sign --output target/dist/rviewer_<版>_x64.msix`
  7. 引数 `-Run` を付けたときは、代わりに `winapp run target/msix/layout` でパッケージとして登録して起動する (手元の確認用)
- 完了条件: `powershell -ExecutionPolicy Bypass -File packaging\msix\package.ps1` が終了コード 0 で終わり、`target\dist\rviewer_0.1.0.0_x64.msix` ができる。`target/` は `.gitignore` で無視されている

### S8. パッケージとしての手動確認 (Windows 11)  [x] 完了
- 担当: メイン (利用者と一緒に)
- 依存: S7
- 作業: `package.ps1 -Run` で登録して、次を確かめ、結果を進捗ログに書く。パッケージ版は、C2 なら設定がパッケージの場所になるので、実際の `%APPDATA%\rviewer` には触れない (C1 なら触れるので、`RVIEWER_DIR` を付けて起動できるかを先に確かめ、できなければ利用者の了承を得る)。
  1. スタート メニューに rviewer が rviewer のアイコンで出て、起動できる
  2. タスク バーのアイコンが rviewer のもので、ピン留めしてから閉じて開き直しても、ボタンが 1 つにまとまる
  3. ローカルのフォルダ、`file://` の git リポジトリが見られる。設定が保存され、開き直しても残る
  4. リモート (SSH または git) のテキスト ファイルを memo / メモ帳で、Markdown をブラウザで開ける (仮想化の対応の確認)。git のキャッシュの clone ができる
  5. `-h` を付けて起動できないこと (E で見送った場合) と、エラー ログがパッケージの場所 (C2) に書かれること
  6. 外観 (system) の追従、Windows のメニュー バーのダーク化が、パッケージなしと同じ
  7. `winapp unregister` (または「設定 → アプリ」) で外すと、スタート メニューから消える。C2 なら設定とキャッシュも消える
  8. (利用者が望めば) Windows App Certification Kit (Windows SDK の `appcert.exe`。管理者権限が要るので利用者が実行) で .msix を検査し、結果を記録する
- ⏸ 利用者確認: 4 の SSH の確認先 (利用者の了承した接続先か、使わないか)、8 を行うか
- 完了条件: 1〜7 がすべて OK。NG があれば該当ステップに戻る (計画の改訂が要るときは利用者に相談する)

### S9. クロス ビルドの確認 (Linux)  [x] 完了 (S4 を省略したら `[-] 省略`)
- 担当: メイン (利用者に依頼)
- 依存: S5
- 作業: Ubuntu の開発機で `make lint`、`make test`、`make check-windows`、`cargo build --release --target x86_64-pc-windows-gnu` を実行してもらい、`windres` でリソースが埋め込まれること、C2 の `osdep` のテストが Linux でも通ることを確かめる
- ⏸ 利用者確認: Linux の機械での実行を依頼する。できない場合は省略し、リスクとして PR に書く
- 完了条件: 結果を進捗ログに書いた

### S10. テスト全件と静的確認  [x] 完了
- 担当: メイン
- 依存: S7
- 作業: `cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`
- 完了条件: fmt と clippy が通る。テストは、Windows で以前から失敗している 19 件 (`main` でも失敗する) のほかに失敗が無い。新しい失敗があれば原因を特定し、該当ステップに戻る

### S11. レビュー  [x] 完了
- 担当: メイン (`/code-review`)
- 依存: S10
- 作業: `main` との差分をレビューし、指摘を直すか、採らない理由を進捗ログに書く
- 完了条件: 未対応の指摘が無い。直した場合は S10 を再実行して通る

### S12. ドキュメントと Store の掲載文の用意  [x] 完了
- 担当: general-purpose
- 依存: S11
- 対象: `README.md`、`CLAUDE.md`、`PRIVACY.md` (新規)、`packaging/msix/STORE.md` (新規)
- 作業:
  - README「ビルドと起動 / Windows」: Microsoft Store からの導入を先に書き (Store の URL は S14 の後に足す)、自分でビルドする手順を後にする。「インストーラは用意していない」の文を消す。
  - README「設定とキャッシュの場所」: パッケージ版の場所 (C2 なら `%LOCALAPPDATA%\Packages\<ファミリ名>\LocalCache\...`) と、アンインストールで消えるかを書く。エラー ログの場所も。
  - README「開発」: MSIX の作り方 (`package.ps1`、`-Run`、開発者モード、winapp CLI の入れ方と版)、`rviewer.ico` の作り直し。
  - `PRIVACY.md`: rviewer は利用データを集めず、外へ送らないこと。通信は利用者が登録した SSH の接続先と git のリモートだけで、パスワードは保存しないこと。Store の「プライバシー ポリシーの URL」にはこのファイルの GitHub の URL を使う。
  - `packaging/msix/STORE.md`: Store の掲載に使う文 (日本語と英語の説明、短い説明、機能の一覧、キーワード、カテゴリの案、`runFullTrust` (C1 なら `unvirtualizedResources` も) を使う理由の説明文)。スクリーンショットの撮り方 (`RVIEWER_DIR` を一時ディレクトリにして、公開してよい内容だけを映す)。
  - CLAUDE.md: 「コマンド」に MSIX の作成とアイコンの作り直しを足す。crate の表の `build.rs`、`assets/icons/rviewer.ico`、`src/icon_file.rs` を足す。`osdep` の説明にパッケージ版の場所を足す (C2)。`packaging/msix/` の説明と、「製品 ID (`Identity`) は Partner Center の値と一致させ、変えない」「Store に出す版は Revision を 0 にし、出すたびに上げる」を流儀に足す。
- 完了条件: 記載が実装と一致している (メインが読み合わせる)

### S12b. 依存ライブラリのライセンスの一覧  [x] 完了
- 担当: メイン
- 依存: S12
- 対象: `packaging/msix/about.toml`、`about.hbs` (新規)、`package.ps1`、README、CLAUDE.md
- 作業: 静的にリンクした依存ライブラリの著作権表示とライセンスの一覧を cargo-about で作り、Rust の標準ライブラリのものと一緒に MSIX に入れる
- 完了条件: .msix に `THIRD-PARTY-NOTICES.txt` と `COPYRIGHT-library.html` が入り、exe に入る依存がすべて載っている

### S13. PR 発行  [x] 完了
- 担当: メイン
- 依存: S12 (S8、S9 の結果を含む)
- 作業:
  - コミットを整理する (書式は「プロジェクトの流儀」)
  - `git push -u origin feature/issue6-windows-dist` して `gh pr create` する。本文は `## 概要` / `## 変更内容` / `## テスト` と `Refs #6` (Store への提出が終わるまで issue を閉じない)。計画が `docs/issue/6/PLANS.md` にあると書く。Store への提出はマージの後に行うと書く。
- ⏸ 利用者確認: push と PR の作成の前に、コミットの一覧と PR の本文の案を示して承認を得る
- 完了条件: PR の URL を進捗ログに書いた

### S14. Store への提出  [x] 完了
- 担当: メイン (Partner Center での操作は利用者)
- 依存: S13 のマージ後
- 作業:
  - `main` で `package.ps1` を実行し、`target\dist\rviewer_<版>_x64.msix` を作る。
  - 利用者が Partner Center で提出を作る: パッケージのアップロード、価格 (無料)、公開の範囲 (未決事項 2)、年齢区分の質問票、ストアの掲載 (`STORE.md` の文、スクリーンショット、プライバシー ポリシーの URL)、制限付きの capability の理由 (`STORE.md`)。メインは入力の内容を一緒に確かめる。
  - 認定の結果を進捗ログに書く。不合格なら理由を記録し、直す作業を計画に足して (利用者に相談) S10 からやり直す。
  - 認定の後、Store から入れて S8 の 1、2、4、7 を確かめる。
- ⏸ 利用者確認: 提出の内容と、公開 (公開の範囲を広げる) の操作。どちらも外部への公開なので、実行の直前に確認する
- 完了条件: 認定を通り、Store から入れた rviewer で上の確認が OK。Store の URL を進捗ログと README に書いた (README の変更は小さな PR にするか、利用者に相談する)

### S15. 後始末  [x] 完了
- 担当: メイン
- 依存: S14
- 作業: 非スコープの項目 (特に「CI での MSIX の作成と Store への自動提出」「Store 以外の配布」) と、作業中に見つけた別件について、issue にするかを利用者に確認し、承認されたものを起票する
- ⏸ 利用者確認: 起票する項目
- 完了条件: 起票した issue の番号を進捗ログに書いた

## リスクと未決事項

1. **パッケージ版の設定の引き継ぎ** (C2 のとき): パッケージなしで使っていた `%APPDATA%\rviewer\config.json` を、パッケージ版は読まない。決定: 引き継がない (2026-12-14。README に、手で写す方法を書く)。初回の起動で写す機能は、要望が出たら別 issue。
2. **最初の公開の範囲**: 決定 (2026-12-14): 最初の提出を「非公開の対象ユーザー」(Partner Center の private audience。指定したアカウントだけが入れられる) で出し、Store から入れて確かめてから一般に公開する。
3. **掲載の言語とカテゴリ**: 決定 (2026-12-14): 日本語と英語の掲載、カテゴリは「開発者ツール」。
4. **Store の審査**: 外部のコマンド (git、ssh、memo) を起動すること、`runFullTrust` を使うことは、デスクトップ アプリでは通例で認められる。C1 の `unvirtualizedResources` は理由の説明が要り、却下されうる。不合格のときは S14 の手順で直す。
5. **winapp CLI は 0.x (プレビュー)**: コマンドや引数が変わりうる。README に確かめた版 (0.8.0) を書き、`package.ps1` の外部コマンドの呼び方を 1 か所にまとめる。マニフェストの生成は最初の 1 回だけで、以後はコミットしたマニフェストを使うので、影響は `package` と `run` に限られる。
6. **仮想化の挙動**: AppData への書き込みが振り替えられる範囲 (子のプロセスとして起動した git の書き込みを含む) と、C2 の場所が実際に振り替え先と一致するかは、S8 の 3〜5 で確かめる。食い違えば計画を改訂する。
7. **Slint のライセンス**: Royalty-free 2.0 はデスクトップ アプリの配布を認め、「rviewer について」に `AboutSlint` を出している。Store での配布にも別の条件が無いかを、S12 で Slint の条件を読み直して確かめる。
8. **GNU ターゲットのリソース** (B で埋め込むとき): `embed-resource` は `x86_64-w64-mingw32-windres` を使う。`cargo check` でも build.rs は動くので、`make check-windows` にも windres が要るようになる。この開発機では確かめられない (S9)。
9. **PNG の ICO** (B で埋め込むとき): 16〜48 の項目も PNG で入れる。Windows 10 / 11 は読めるが、古い道具では読めないことがある。問題が出たら小さい大きさだけ BMP にする。

## 進捗ログ

- 2026-12-14 S1: `main` から `feature/issue6-windows-dist` を作り、計画をコミットした。
- 2026-12-14 S2: 方式の B〜E と未決事項の 1〜3 は、すべて推奨どおりに決まった (C は C2)。製品 ID を受け取った。開発者モードはまだ有効でない (`AppModelUnlock` に値が無い)。S8 の前に利用者に依頼する。
- 2026-12-14 開発者モードが有効になった (`AllowDevelopmentWithoutDevLicense = 1`)。
- 2026-12-14 S6: `packaging/msix/` にマニフェストと画像 (83 個) を作った。`manifest generate` の `--entrypoint` には実在する exe が要る。明るいテーマ用の画像は `update-assets --light-image` にも同じ SVG を渡さないと仮の画像が残る。`ProcessorArchitecture="x64"` を足した。`winapp package` は初回に NuGet の `Microsoft.Windows.SDK.BuildTools` (76 MB) を `~/.nuget/packages` に取得する。`Package.appxmanifest` をレイアウトに置くと余分なファイルとして .msix に入るので、S7 では外に置いて `--manifest` で渡す。`Application` の `Id` は `cbtks.rviewer` (公開の後は変えない)。表示倍率ごとの画像は S8 で確かめる。
- 2026-12-14 S3, S4: `rviewer.ico` とテスト 2 件、exe のアイコンとバージョン情報を入れた。exe の `VersionInfo` は 0.1.0 / rviewer。取り出したアイコンは 6 つの大きさとも正しい。.NET の `System.Drawing.Icon` は 48px の項目を読めない (リスク 9)。Windows API では読める。
- 2026-12-14 S5: C2 を実装した。`Env::from_process()` が core と `errlog` の各所から呼ばれるので、ファミリ名は `main.rs` ではなく `osdep` の中で取る形にした (`crates/rviewer` は変えていない。`errlog` への記録も入れていない)。`osdep::` の 14 件は PASS。全件では 19 件が失敗するが、`main` でも同じテストが失敗する。キャッシュのパスが 60 文字ほど長くなるので、深い階層のファイルを S8 で確かめる。
- 2026-12-14 S7: `package.ps1` で `target/dist/rviewer_0.1.0.0_x64.msix` (約 10 MB) ができた。登録を外すコマンドは `winapp unregister --manifest target\msix\Package.appxmanifest --output-appx-directory target\msix\AppX`。Microsoft の文書では Store に出す MSIX の版の最初の数字は 0 にできないので、0.1.0.0 のままでは提出できないおそれがある。版をどうするかを利用者に確認する。
- 2026-12-14 S8 (途中): `package.ps1 -Run` で登録して起動できた (ファミリ名 `cbtks.rviewer_z197jy3cq298p`)。窓を閉じると、設定は `LocalCache\Roaming\rviewer\config.json` に書かれ、実際の `%APPDATA%\rviewer\config.json` は変わらなかった。スタート メニューの一覧にも載った。見た目と、外部のアプリで開く操作は利用者の確認待ち。
- 2026-12-14 S8: 利用者の確認で 1〜6 はすべて OK (スタート メニューとタスク バーのアイコン、ピン留め、git のリソース、Markdown をブラウザで、テキストを memo / メモ帳で開く、深い階層のファイル、外観の追従)。SSH の接続先でも問題なし。`winapp unregister` でスタート メニューから消え、パッケージの設定とキャッシュも消えた。実際の `%APPDATA%\rviewer\config.json` は変わらなかった。8 (Windows App Certification Kit) は行っていない。
- 2026-12-14 版を `1.0.0` に上げた (`Cargo.toml`、マニフェスト)。
- 2026-12-14 S10: fmt と clippy は通った。テストの失敗は `main` と同じ 19 件だけ (rviewer 55 件、core 329 件が PASS)。
- 2026-12-14 S11: `/code-review` (high) の指摘 6 件をすべて直した。(1) MSVC の exe が `VCRUNTIME140.dll` を要求していた → `.cargo/config.toml` で `crt-static` にし、`package.ps1` は要求する exe を包まずに止まる。(2) リポジトリの場所が日本語を含むと `rc.exe` が失敗する → ICO を `OUT_DIR` に写して名前で参照する (日本語のフォルダでビルドできることを確かめた)。(3) パッケージ版でキャッシュのパスが 259 文字を超えうる → Windows で長すぎるときだけ、フォルダの部分をハッシュにする (`backends::cache_path`)。(4) `package.ps1` は `--target x86_64-pc-windows-msvc` を付けてビルドした exe だけを包む。(5) 別のパッケージから引き継いだファミリ名は使わない。(6) マニフェストの言語を `ja-JP` だけにした。英語の掲載文を Partner Center で足せるかは S14 で確かめる。直した版をパッケージとして起動し直し、テストの失敗が `main` と同じ 19 件だけであることを確かめた。
- 2026-12-15 S12: README、CLAUDE.md、`PRIVACY.md` (日本語と英語)、`packaging/msix/STORE.md` を書いた。Slint の Royalty-free 2.0 に、アプリ ストアでの配布を禁じる記述は見当たらない (条件の場所は https://slint.dev/legal/royalty-free/ に移った)。Microsoft の文書では、パッケージに無い言語の掲載も足せる。一度一般に公開すると、後から非公開には戻せない。未決: 静的にリンクした依存ライブラリのライセンスの表示を MSIX に入れるか (利用者に確認する)。
- 2026-12-15 S9: 利用者の Ubuntu で、GNU ターゲットのリリース ビルドの exe に `.rsrc` (0x1538 バイト) があった。ICO (4,317 バイト) とバージョン情報の大きさと合う。`make lint` / `make test` / `make check-windows` の結果は受け取っていない。
- 2026-12-15 S12b: `package.ps1` が cargo-about 0.9.3 で一覧を作って .msix に入れるようにした。`cargo tree` と比べて、載っていない依存は、rviewer 自身、Slint (ひな形に直接書いた)、コンパイルのときだけ使うもの (rayon、snafu など) だけ。
- 2026-12-15 S13: PR を作った: https://github.com/cbtks/rviewer/pull/7
- 2026-12-15 S14 (途中): PR #7 がマージされた。`main` (bcf0ad0) で `rviewer_1.0.0.0_x64.msix` を作り (SHA-256 は 1f9ebc18 で始まる)、同じ中身をパッケージとして登録して起動できることを確かめた (確認の後に登録を外した)。プライバシー ポリシーなどの URL は開ける。Partner Center での提出は利用者が行う。この後の記録は `docs/issue6-store` ブランチに置く。
- 2026-12-16 S14 (途中): 認定を通り、Store で公開された: https://apps.microsoft.com/detail/9N96Q387TCT6 。サインインなしでページを開け、winget の `msstore` からも見える。README の URL を足した。英語 (`hl=en-us`) のページの短い説明は日本語のまま。Store から入れての確認はまだ。
- 2026-12-16 S14: 利用者が Store から入れて確かめ、すべて OK (スタート メニューのアイコンと起動、ピン留め、外部のアプリで開く操作、アンインストール)。
- 2026-12-16 S15: 利用者の承認を得て起票した: #8 (Windows で失敗するテスト 19 件)、#9 (CI での MSIX の作成と Store への提出)。git の URL のトークンの警告と、Store 以外の配布は起票していない。

## 改訂履歴

- 2026-12-14 初版 (Inno Setup のインストーラと zip)
- 2026-12-14 第 2 版: 利用者の指示により、Microsoft Store での公開を前提に、winapp CLI で MSIX を作る計画に書き直した。Inno Setup / zip / GitHub の Release への添付は非スコープにした。AppData の仮想化への対応 (方式 C)、Partner Center の準備 (S2)、パッケージとしての確認 (S8)、Store への提出 (S14)、プライバシー ポリシーと掲載文 (S12) を足した。exe のリソースの埋め込みは、自分でビルドした exe のために残した (方式 B)。
- 2026-12-14 第 2 版を利用者が承認した。方式の B〜E と未決事項の 1〜3 は、S2 で確認して決める。
- 2026-12-14 利用者の決定: rviewer の版を 1.0.0 に上げる (Store の MSIX の版は最初の数字を 0 にできないため)。S10 の完了条件を「新しい失敗が無い」に変え、以前からの 19 件の失敗は別の issue にする (S15 で起票)。
- 2026-12-15 利用者の決定: 依存ライブラリのライセンスの一覧を MSIX に入れる (S12b を足した)。PR は `Closes` ではなく `Refs #6` にする。
