# rviewer

[![CI](https://github.com/cbtks/rviewer/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/cbtks/rviewer/actions/workflows/ci.yml)

ローカル ディレクトリ、リモート ディレクトリ (SSH)、git リポジトリ (GitHub / GitLab ほか、https / ssh) を
ひとつの一覧で管理し、ツリーで中身を見るためのビューアです。
[xviewer](https://github.com/cbtks/xviewer) (Python + tkinter) を、Rust と [Slint](https://slint.dev/) で作り直したものです。
Ubuntu (Wayland / X11) と Windows 11 で動きます。
SSH 先などの Claude Code に頼んで、ファイルを手元の画面に開くこともできます (「Claude Code から頼んで開く」)。そのためのリソースを追加すると、Claude Code が動くコンピューターにコマンド `rv` などを置きます。

## 必要なもの

Windows で Microsoft Store 版を使うときは、Rust などのビルドの道具は要りません (git のリポジトリを見るなら git コマンドは要ります。Claude Code から頼んで開くなら、Claude Code が動くコンピューターに Python が要ります)。

| もの | 用途 | 必須か |
|---|---|---|
| Rust (stable。Slint 1.19 が 1.95 以降を求める) | ビルド | 必須 |
| Ubuntu のビルド用パッケージ | ビルド (下の「Ubuntu」) | Ubuntu でビルドするなら必須 |
| git コマンド | git リポジトリの参照 | git を使うなら必須 (Windows は Git for Windows) |
| ssh コマンド (OpenSSH) | SSH の `ssh` コマンド版 | 任意。SSH の既定はライブラリ版 (russh) で、`ssh` コマンドは要らない。`~/.ssh/config` に ProxyCommand があるホストと、`RVIEWER_SSH=openssh` のときだけ使う |
| xmemo ([rmemo](https://github.com/cbtks/rmemo)) | テキスト ファイルを開くエディタ | 任意。Windows の Microsoft Store 版の xmemo は 1.1.0 から使える。SSH のファイルをサーバー上で編集するには、引数の `/ssh:` に対応した版 (1.1.0 より後) が要る。無ければ Windows はメモ帳、Ubuntu は関連付けられたアプリ |
| Python 3.9 以上 | Claude Code から頼んで開く (コマンド `rv` と、その準備) | 任意。Claude Code が動くコンピューターに要る。コマンド名は、Linux と SSH 先が `python3`、Windows の手元が `python` |
| xdg-desktop-portal | 「参照...」のフォルダ選択 (Ubuntu) | 任意。GNOME なら入っている。無くても、フォルダは入力欄に直接書ける |
| mingw-w64 (`gcc-mingw-w64-x86-64`) | Linux から Windows 向けにクロス ビルドするときと、`make check-windows` | 任意。リソース (アイコンとバージョン情報) の埋め込みに使う `windres` は、一緒に入る binutils にある |

Markdown の変換 (comrak) と SSH (russh) は、ビルドに組み込まれます。別に入れるものはありません。

## ビルドと起動

### Ubuntu

Ubuntu 26.04 LTS (Wayland) で確かめています。

1. ビルドに必要なパッケージを入れる。

   ```
   sudo apt install build-essential pkg-config libfontconfig1-dev libfreetype-dev
   ```

   rviewer のビルドでは、これで足りました。[rmemo](https://github.com/cbtks/rmemo) の README にある `libxkbcommon-dev`、`libwayland-dev`、`libx11-xcb-dev`、`libxcb1-dev`、`libgl1-mesa-dev`、`libegl1-mesa-dev` は、この環境では入れずにビルドできました (実行時に読み込まれます)。ビルドが足りないと言われたら入れてください。
2. Rust の toolchain を [rustup](https://rustup.rs/) で入れる。

3. ソースを取得して、導入する。

   ```
   git clone https://github.com/cbtks/rviewer.git
   cd rviewer
   make install      # 例: make install PREFIX=/opt/local
   ```

既定では `~/.local` に導入するので、sudo は不要です。`~/.local/bin` が `PATH` に入っていない場合は、追加してください。

導入するもの:

- `$(PREFIX)/bin/rviewer`: 実行ファイル (リリース ビルド)
- `$(PREFIX)/share/applications/io.github.cbtks.Rviewer.desktop`: アプリ一覧用の起動ファイル
- `$(PREFIX)/share/icons/hicolor/` の下のアイコン (16〜256 px の PNG と SVG)

アプリ一覧から起動し、ドックのアイコンを右クリックして「お気に入りに追加」でピン止めできます (一覧に出ないときはログインし直してください)。
`make uninstall` で、入れたものをまとめて削除します (設定、キャッシュ、データは残ります)。

導入せずに、リポジトリで次のようにも起動できます。

```
make build        # cargo build --workspace
make run          # cargo run -p rviewer --
```

### コマンド ライン

```
rviewer [-h | --help] [-V | --version]
```

- `-h` / `--help`: 使い方を出します。設定ファイルとエラー ログのパスも出ます。
- `-V` / `--version`: バージョンを出します。
- 先頭の引数だけを見ます。それ以外の引数は無視して、通常どおり起動します。

### Windows

Windows 11 (x64) で確かめています。

#### Microsoft Store から入れる

[Microsoft Store](https://apps.microsoft.com/detail/9N96Q387TCT6) から入れられます。

- スタート メニューから起動します。更新は Microsoft Store が行います。
- git のリポジトリを見るときは、[Git for Windows](https://gitforwindows.org/) を別に入れてください。
- アンインストールは「設定」→「アプリ」→「インストールされているアプリ」から行います。**設定、キャッシュ、データも一緒に消えます。** 残したいときは、先に `config.json` を別の場所にコピーしてください (場所は「設定とキャッシュの場所」)。
- `rviewer` コマンドは `PATH` に入らないので、`-h` / `-V` は使えません。バージョンは「ヘルプ」→「バージョン情報」で確かめます。

#### 自分でビルドする

1. [Git for Windows](https://gitforwindows.org/) を入れる (git のリポジトリを見るとき)。
2. [rustup](https://rustup.rs/) で Rust の toolchain (stable、MSVC) を入れる。途中で案内される Visual Studio Build Tools (「C++ によるデスクトップ開発」) も入れる。
3. PowerShell で、ソースを取得してビルドする。

   ```
   git clone https://github.com/cbtks/rviewer.git
   cd rviewer
   cargo build --release
   ```

4. できた `target\release\rviewer.exe` を、好きな場所に置いて起動する。

コンソールの窓は出ません。`-h` / `-V` は、cmd や PowerShell から実行すると、その窓に出力します。
Visual C++ のランタイムは exe に含めるので、ほかの PC にコピーしても別に入れる必要はありません (環境変数 `RUSTFLAGS` を設定してビルドすると含まれません)。
自分でビルドした版をやめるときは、`rviewer.exe` を削除します。`%APPDATA%\rviewer` と `%LOCALAPPDATA%\rviewer` は残るので、消したいときはこのフォルダも削除してください。

#### SSH (Store 版と自分でビルドした版で共通)

SSH は、ライブラリ版 (既定) なら OpenSSH の `ssh` コマンドは要りません。ssh-agent は、Windows の OpenSSH の名前付きパイプ (OpenSSH Authentication Agent サービス) を使います。ProxyCommand があるホストを使うときだけ、OpenSSH クライアントが要ります。

#### Linux からのクロス ビルド

Linux から Windows 向けの exe を作ることもできます (動作は実機でしか確かめられません)。

```
rustup target add x86_64-pc-windows-gnu
sudo apt install gcc-mingw-w64-x86-64    # exe のリソースに使う windres (binutils) も入る
cargo build --release --target x86_64-pc-windows-gnu
# 出力: target/x86_64-pc-windows-gnu/release/rviewer.exe
make check-windows        # ビルドせずに、check と clippy だけを行う
```

## 使い方

### リソースの追加

メニュー「ファイル」→「リソースを追加...」(Ctrl+N)、左の「追加」ボタン、リソースの一覧の空いた所のダブルクリックで、リソースを登録します。
種別を選び、入力欄に書いて OK を押します (Enter で OK、Esc でキャンセルです)。

- ローカル ディレクトリ: フォルダ。「参照...」で OS のフォルダ選択を開けます。フォルダが無いときは「このまま登録しますか?」と確かめます。
- リモート ディレクトリ (SSH): 接続先 (`user@host` や `~/.ssh/config` の Host 名)、ポート (1 から 65535。空なら `~/.ssh/config` の `Port`、無ければ 22)、フォルダ (空なら `~`)。
- git リポジトリ: URL (`https://github.com/owner/repo.git`、`git@gitlab.com:group/repo.git` など)。入力すると、`判定: GitHub / https / github.com` のように、サービス、プロトコル、ホストを下に出します。
- MCP (Claude Code から開く): 待ち受ける場所と、開いてよいフォルダ。OK を押すと、Claude Code が動くコンピューターに `rv` などを置きます。「Claude Code から頼んで開く」を見てください。
- 表示名: 空にすると自動で決めます。ローカルはフォルダ名、SSH は `ホスト:フォルダ名` (フォルダが空なら `ホスト:~`)、git はリポジトリ名、MCP は `MCP (ローカル)` か `MCP (接続先)` です。

入力に誤りがあるときは、ダイアログの中に赤字で出ます。
「リソースを編集...」(左の「編集」) で変更、「リソースを削除」(左の「削除」) で削除 (確認が出ます。ファイルそのものは削除しません)、「↑」「↓」で並べ替えます。
編集で接続先 (種別、ホスト、ポート、URL) を変えると、記憶した場所と、SSH の接続とパスワードを捨てます。

### ツリーの操作

- ローカル / SSH のリソースを選ぶと、右にフォルダのツリーが出ます。フォルダは開いたときに読み込みます。
- git リポジトリを選ぶとブランチの一覧が出ます。ブランチを選ぶと右にツリーが出ます。main と master は先頭に並びます。
  - ブランチの一覧は、リポジトリの行で ← / Enter / Space を押すか、開閉の印 (▾) をクリックすると閉じます。ブランチの行からは ← を 2 回押します (1 回目でリポジトリの行へ移ります)。
  - 閉じた一覧は、開閉の印 (▸) のクリックか → / Enter で開きます。
  - リポジトリの行を右クリック →「ブランチ一覧を更新」で、ブランチの一覧を取り直します。右の表示はそのままです。
  - 表示中のブランチがリモートで消えていたときは、前回の内容を表示したまま、一覧の行に「(リモートにありません)」が付きます。
- 最後に選んでいたフォルダ (git はブランチも) をリソースごとに記憶し、次に選んだときにそこまで開きます。起動し直しても戻ります。
- F5 で再読み込みします (git は表示中のブランチの最新を取得し直します)。「表示」→「隠しファイルを表示」で、隠しファイルの表示を切り替えます。

キー操作 (リソースの一覧とファイルのツリーで共通です。クリックしたほうに入力が向きます)。

| キー | 動作 |
|---|---|
| ↑ / ↓ | 前 / 次の行を選ぶ (何も選んでいないときは、↑ で最後の行、↓ で最初の行) |
| ← | 開いているフォルダ (ブランチ一覧) なら閉じる。閉じている (または子が無い) ときは親の行へ移る |
| → | 閉じていて子があるときだけ開く |
| Home / End | 最初 / 最後の行を選ぶ |
| PageUp / PageDown | 1 ページ分、上 / 下へ移る |
| Space | 開閉する |
| Enter | リソースの一覧: 開閉する。ファイルのツリー: ファイルを開く (フォルダは開閉する) |
| F5 | 再読み込み (MCP のリソースを選んでいるときは「再接続」) |
| Ctrl+N | リソースを追加 |
| Ctrl+Q | 終了 |

マウスでは、行のクリックで選択、開閉の印のクリックで開閉、ファイルのダブルクリックで開きます。ダイアログが開いている間は、下のツリーやメニューにキーもクリックも渡しません。

### 右クリックのメニュー

- git のリポジトリの行: 「ブランチ一覧を更新」
- ファイルの行: 「開く」「パスをコピー」(リソースのルートからの相対パスをクリップボードに入れます)

### ファイルの開き方

ファイルはダブルクリック (または Enter) で開きます。ステータス バーに、何で開いたかが出ます。

- Markdown (`.md`、`.markdown`、`.mdown`、`.mkd`、`.mkdn`): HTML に変換して、既定のブラウザで開きます。
  - 元の Markdown の行番号を、各ブロック (コードは各行) の左に出します。「表示」→「Markdown に行番号を付ける」で切り替えます (既定はオン、設定に保存。次に開いたときから反映)。
  - 相対パスの画像とリンクは、文書のフォルダが基準です (リモートのファイルはキャッシュに取り寄せたフォルダが基準)。
  - `mermaid` のコード ブロックは Mermaid の図として描きます。詳しくは「Markdown の HTML の扱い」を見てください。
- その他のテキスト: `xmemo` に渡します。「設定」→「テキストを開くコマンド...」で変えられます (`{file}` がファイルのパスに置き換わり、無ければ末尾に付けます。既定は `xmemo`)。コマンドが見つからないときは、Windows はメモ帳、Ubuntu は関連付けられたアプリ (`xdg-open`) で開きます。
  - 以前の版の既定は `memo` でした。以前の版で設定を保存した環境では、更新しても `memo` のまま変わりません。xmemo で開くには、「テキストを開くコマンド...」で `xmemo` に変えてください。
  - テキストかどうかは、拡張子とファイル名で決め、分からないときは先頭を読んで判断します (BOM があればテキスト、NUL があればテキストでなく、UTF-8 / Shift_JIS (cp932) / EUC-JP で読めればテキスト)。
- テキスト以外: 拡張子に関連付けられたアプリで開きます (Windows は ShellExecute、Ubuntu は `xdg-open`)。

SSH や git のファイルは、手元のキャッシュに元の名前で取り寄せてから開きます。開いた先で編集しても元には反映されません (閲覧用です)。ただし、SSH のテキストを xmemo で開くときは、次のとおりサーバーのファイルを直接開きます。また、「MCP」のリソースを追加したときなどは、`rv` などのファイルを置きます (「Claude Code から頼んで開く」の「始め方」)。

#### SSH のテキストを xmemo で編集する

「テキストを開くコマンド」が xmemo で、引数の `/ssh:` に対応した版 (1.1.0 より後) なら、SSH のリソースのテキストは、取り寄せずに `/ssh:ホスト名:/path` の形で xmemo に渡します。xmemo は remote-ssh のファイルとして開くので、**保存するとサーバーのファイルが変わります** (前の版の rviewer では、手元の複製が変わるだけでした)。サーバーのファイルを開いたときは、ステータス バーに「a.txt を xmemo で開きました (サーバーのファイル)」と出ます。複製を開いたときは「(サーバーのファイル)」が付きません。

- 拡張子や名前でテキストか分からないファイルは、先頭の 8 KB だけを読んで判断します。Markdown とテキスト以外のファイルは、今までどおり取り寄せて開きます。
- 次のときは、取り寄せた複製を開きます。編集しても、サーバーには反映されません。
  - xmemo 以外のコマンドを設定しているときと、xmemo が対応していない版のとき。
  - `ssh` コマンド版で見ているとき (`~/.ssh/config` に ProxyCommand があるホストと、`RVIEWER_SSH=openssh`)。
  - xmemo の表記で表せない接続先 (ゾーン ID の付いた IPv6 アドレスなど) と、リソースのフォルダに `..` を含むとき。
- xmemo が対応しているかは、rviewer の起動時に 1 回だけ調べます。コマンドを xmemo に変えたときと、xmemo を入れ直したときは、rviewer を起動し直してください。新しい xmemo を入れたときは、動いている古い xmemo も起動し直してください (古いままだと、開けないというエラーになります)。
- xmemo は、rviewer とは別に自分で接続します。パスワードが要る接続先では、改めて尋ねられます。ホスト鍵は `~/.ssh/known_hosts` で確かめ、rviewer で確認したホストでも、そこに無ければ改めて尋ねられます (承認すると、xmemo が `~/.ssh/known_hosts` に書き足します)。
- xmemo がリモートから読めるのは 20 MB までです。接続できない、ファイルが無いなどのエラーは、xmemo のタブに出ます。

### 外観とメニュー

メニューは「ファイル」「表示」「設定」「ヘルプ」です。キーはラベルに併記しています。チェックは `✓`、ラジオは `●` (選んでいない項目は `○`) で表します。

| メニュー | 項目 |
|---|---|
| ファイル | リソースを追加... (Ctrl+N) / リソースを編集... / リソースを削除 / 終了 (Ctrl+Q) |
| 表示 | 再読み込み (F5) / 隠しファイルを表示 / Markdown に行番号を付ける / Markdown の HTML タグ (テキスト表示、安全なタグのみHTML表示、全てのタグをHTML表示(危険)) / 外観 (システムに合わせる、ライト、ダーク) |
| 設定 | テキストを開くコマンド... |
| ヘルプ | rviewer について / バージョン情報 |

- 「外観」は、「システムに合わせる」(既定)、「ライト」、「ダーク」です。選ぶとすぐ切り替わり、次回以降も保たれます。
  - 「システムに合わせる」は OS の設定に従い、起動中に OS 側を切り替えても 2 秒ほどで追従します。Windows は「アプリのモード」(設定 → 個人用設定 → 色)。Ubuntu は環境変数 `GTK_THEME`、GNOME の `color-scheme`、GTK テーマ名 (`dark` を含むか) の順に調べます。判定できないときは、今の外観を保ちます (起動時はライトです)。
  - Windows では、タイトル バーとメニュー バー、プルダウン メニューも外観に合わせます。Ubuntu のタイトル バーは、ウィンドウ マネージャーの設定に従います。
  - Markdown のプレビュー (ブラウザ) は、外観の設定に関係なく、ブラウザ側の設定に従います。
- 「rviewer について」は、機能の説明、使い方、TIPS を出します。
  - ↑ / ↓、PageUp / PageDown / Space、Home / End でスクロールし、Enter / Esc / OK で閉じます。
- 「バージョン情報」は、バージョンとライセンスを出します (Slint の表示を含みます)。
- ウィンドウの大きさと位置、左右の分割の位置は、終了時に保存して、次の起動で戻します。
  - 前回の終了時からディスプレイの数、解像度、並べ方のどれかが変わっていたら、位置は戻さず、OS に任せます。ウィンドウの上端が画面の外に出る位置も戻しません。
  - 最大化、最小化、全画面のまま終了したときは、その前に保存した大きさと位置が残ります。最大化した状態は戻しません。
  - Wayland では、アプリがウィンドウの位置を扱えないので、位置は戻りません (大きさは戻ります)。

## Claude Code から頼んで開く (MCP と rv)

Claude Code に「README.md を rviewer で表示して」と頼むと、そのファイルが手元の画面で開きます。rviewer の「MCP」のリソースが 127.0.0.1 のポートで待ち受け、Claude Code が動くコンピューターに置くコマンド `rv` が、そこに開くよう頼みます。開くだけで、ファイルの中身は Claude Code に返りません。

### 始め方

Claude Code が動くコンピューターに、Python 3.9 以上が必要です (Linux と SSH 先は `python3`、Windows の手元は `python` で実行できること)。`rv` を前もって置く必要はありません。

1. rviewer で、リソースを追加します。種別は「MCP (Claude Code から開く)」です。
   - Claude Code が SSH 先の Linux で動くなら、場所は「リモート (SSH)」にして、接続先とポート (SSH のポート) を SSH のリソースと同じ書き方で入れます。
   - rviewer と同じコンピューターで動くなら、場所は「ローカル」にします。
   - フォルダは開いてよいフォルダ (初期値は `~`) で、この下のファイルだけを開きます。
2. OK を押すと、rviewer が `rv` を置いて初期化します。リソースを選ぶと、右に状態が出ます。「準備中」の後、「待ち受け中」になれば使えます。
3. Claude Code に「〇〇 を rviewer で表示して」と頼みます。端末から `rv <ファイル>...` を実行しても開きます (Windows の PowerShell では `python "$HOME\.local\bin\rv" <ファイル>...`)。

#### 準備で行うこと

次のときに、rviewer は Claude Code が動くコンピューターで Python を実行して、下のファイルを置きます (SSH では、SSH でコマンドを実行します)。確認のダイアログは出ません。起動時には行いません。

- MCP のリソースを追加したとき。
- 編集で、接続先、ポート、待ち受ける場所を変えたときと、種別を MCP に変えたとき (名前やフォルダだけの変更では行いません)。
- 「準備待ち」のときか、準備に失敗した後に、「再接続」(F5) を押したとき。

| 置くもの | 場所 | すでにあるとき |
|---|---|---|
| コマンド `rv` | `~/.local/bin/rv` (Windows は `%USERPROFILE%\.local\bin\rv`) | この `rv` なら、rviewer が持つものに置き換えます (版は比べないので、古い rviewer で準備すると古い `rv` に戻ります)。この `rv` へのシンボリック リンクは、変えずに使います。別の `rv` は変えません (準備は失敗します) |
| 設定 `rv.json` | 「rv の設定」のとおり | ポート、トークン、拡張子は変えません (ほかの利用者が読める権限は 0600 に直します) |
| Claude Code の SKILL | `~/.claude/skills/rv/SKILL.md` (`CLAUDE_CONFIG_DIR` があれば、その下の `skills/rv/`) | 内容が違うものは残します (準備は失敗と出ます) |

rviewer を新しくしても、置いた `rv` は自動では更新されません。更新するには、MCP のリソースを削除して、追加し直します。

#### うまくいかないとき

準備に失敗すると、理由が右側とステータス バーに出ます。`rv.json` が前からあれば、失敗しても待ち受けます。原因を直して「再接続」を押すと、もう一度準備します。

- **Python が無い、古い**: Python 3.9 以上を入れてください。SSH 先の `python3` は、対話しないシェルの `PATH` で探すので、pyenv などで入れたものは見つからないことがあります。
- **別の `rv` がある**: `~/.local/bin/rv` を別の名前に移してから、「再接続」を押します。
- **内容の違う SKILL がある**: 書き換えた SKILL、前の版の SKILL、Windows で別の場所の `rv` から置いた SKILL などです。新しいものにするなら、SKILL を別の名前に移してから「再接続」を押します。
- **端末や Claude Code で `rv` が見つからない**: `~/.local/bin` が無かった環境では、作った直後は `PATH` に入っていません。ログインし直すか、`PATH` に足してください (rviewer は `PATH` を変えません)。
- **SSH 先でコマンドを実行できない** (`ForceCommand` で制限しているなど): 下の「手で置く」を行ってください。
- **「準備待ち」のまま**: 画面に出る場所と、`rv --init` が表示する場所が同じかを確かめてください (`RVIEWER_DIR` を使うときは、rviewer、`rv`、Claude Code で同じ値にします。SSH 先では使わないでください)。Windows で Microsoft Store 版の Python を使うと、`rv.json` が rviewer から見えない場所にできる可能性があります (確かめていません)。python.org などの Python を試してください。

#### 手で置く

準備が使えないときは、Claude Code が動くコンピューターで、次のように置きます。

1. `rv` を置きます。リポジトリがあれば `make install-rv` (`~/.local/bin/rv`。削除は `make uninstall-rv`)、無ければ [`tools/rv/rv`](tools/rv/rv) の 1 ファイルを `PATH` の通った場所にコピーして、`chmod +x` します。`python3 rv --install` なら、`~/.local/bin` に置いて、次の手順も行います (SKILL は尋ねずに置きます)。
2. `rv --init` を実行します。設定 (`rv.json`) を作り、Claude Code の SKILL を置くかを尋ねます。「準備待ち」の rviewer は、`rv.json` ができると自動で待ち受けます。

Windows では `make` を使わず、`rv` をコピーして `python <rv の場所> --install` か `--init` を実行します。

#### 消し方

リソースを削除しても、rviewer をアンインストールしても、`rv`、`rv.json`、SKILL は残ります。要らなければ、次のものを削除してください。

- `~/.local/bin/rv`
- `rv.json` (場所は「rv の設定」。同じフォルダにはほかの設定もあるので、このファイルだけを削除します)
- `~/.claude/skills/rv/` (`CLAUDE_CONFIG_DIR` があれば、その下)

### 待ち受けと状態

MCP のリソースは、rviewer の起動と同時に待ち受けを始めます (選んでいなくても構いません)。開いた結果と断った理由は、ステータス バーにも出ます。

- 追加できるのは、ローカルが 1 つ、SSH は接続先ごとに 1 つです。
- パスワードや未知のホスト鍵の確認が要るときは、rviewer にダイアログが出ます。ファイルを開く途中で出たときは、答えた後に、もう一度頼んでください。

状態は次のとおりです。「再接続」(F5) で、始め直せます。

| 状態 | 意味 |
|---|---|
| 準備中 | `rv` を置いて、`rv --init` を実行しています |
| 接続中 | 開始か、接続し直しの途中 |
| 準備待ち | `rv.json` がありません。「再接続」を押すと、`rv` を置き直して初期化します。手で `rv --init` を実行しても、自動で待ち受けます |
| 待ち受け中 | 使えます |
| 切断 | 通信の失敗、ポートが使用中など。1 秒から 60 秒まで間隔を延ばしながら、自動で接続し直します |
| 操作待ち | パスワードか未知のホスト鍵の確認が要ります。取り消したときは「再接続」で尋ね直します |
| エラー | 認証の失敗、ホスト鍵の不一致、ProxyCommand など。原因を直してから「再接続」を押します |

### rv の設定 (`rv.json`)

場所は、Ubuntu などは `~/.config/rviewer/rv.json` (`XDG_CONFIG_HOME` は見ません)、Windows は `%APPDATA%\rviewer\rv.json` (Store 版の rviewer もここを読みます) です。`RVIEWER_DIR` があれば、その直下です。SSH の MCP では、rviewer は接続先の `~/.config/rviewer/rv.json` を読むので、接続先では `RVIEWER_DIR` を使わないでください。

| 項目 | 内容 |
|---|---|
| `port` | 待ち受けるポート (既定 `8765`。`rv --init --port <番号>` で変えられます) |
| `token` | 要求を確かめるトークン。`rv --init` が作ります (作り直しは `rv --init --new-token`) |
| `extensions` | 関連付けられたアプリで開いてよい拡張子 |

`port` か `token` を変えたら、rviewer で「再接続」を押してください。`extensions` の変更は、次の `rv` から効きます。

トークンは `rv.json` にだけ残ります (Ubuntu などでは権限 0600)。rviewer はメモリの上にだけ持ち、保存も記録もしません。

### 開くファイルと開き方

開き方は窓の操作と同じです (Markdown はブラウザ、テキストは「テキストを開くコマンド」、ほかは関連付けられたアプリ)。

- Markdown とテキストは、`extensions` に関係なく開きます。`.bat`、`.sh`、`.py`、`.html` などもテキストとして開くので、実行されません。「テキストを開くコマンド」が見つからないとき、Ubuntu では開きません (Windows はメモ帳で開きます)。
- ほかの種類は、`extensions` にあるものだけを関連付けられたアプリで開きます。初期値は PDF、Office (`.xlsx` `.docx` `.pptx`、`.xls` `.doc` `.ppt`、`.odt` `.ods` `.odp`)、画像、音声、動画です。`.zip` などは、足せば開けます。
- `.xls` `.doc` `.ppt` と ODF (`.ods` など) は、マクロを含んでいても拡張子では分かりません。Windows で SSH 先のものを開くときは、複製に「インターネットから」の印を付けるので、Office は「保護ビュー」で開くことがあり、既定ではマクロを止めます (止めるかどうかは Office の設定によります)。「ローカル」のファイルには印を付けません。
- 実行される種類 (`.exe`、`.msi`、`.lnk`、`.url`、`.reg`、`.chm`、`.jar`、`.appimage`、`.deb`、`.rpm` など)、マクロ付きの Office (`.xlsm`、`.docm`、`.pptm` など)、ディスク イメージ、証明書などは、`extensions` に足しても断ります (表は [`policy.rs`](crates/rviewer-core/src/mcp/policy.rs))。中身がプログラムのファイルと、拡張子の無いバイナリも断ります。
- 開いてよいフォルダの外のファイルは開きません。フォルダの中のシンボリック リンクでも、指す先が外なら断ります。
- Markdown の HTML の扱いを「全てのタグをHTML表示(危険)」にしていても、「安全なタグのみHTML表示」で開きます。SSH 先の Markdown では、画像は `http(s)` と `data:` のものだけが出ます。

SSH 先のファイルは、手元に取り寄せた複製を開きます (編集しても元には反映されません)。関連付けられたアプリで開くものは、中身が変わると `売上 (2).xlsx` のような別の名前で置くので、前の複製を開いたままでも新しい内容が開きます。7 日より古い複製は、次に同じファイルを開くときに消します。ただし、テキストを `/ssh:` に対応した xmemo で開くときは、サーバーのファイルを直接開くので、保存するとサーバーのファイルが変わります。

### Claude Code の設定

`rv` は Claude Code の設定を書き換えません。

- 許可を尋ねられないようにするには、設定の `permissions.allow` に `Skill(rv)` と `Bash(rv *)` を足します。Windows では、足すものが違います。端末で `python "$HOME\.local\bin\rv" --init` を実行すると表示されます (設定は変わりません。手で `rv` を別の場所に置いたときは、その場所を指定します)。
- Claude Code のサンドボックスを有効にしていると、Linux では `rv` が 127.0.0.1 に届きません。`sandbox.excludedCommands` に `rv *` を足してください。

### 制限と注意

- 接続先の ProxyCommand には対応していません (ProxyJump は使えます)。`RVIEWER_SSH=openssh` でも、MCP はライブラリ版の SSH で接続します。
- サーバーが `AllowTcpForwarding no` だと、リモートは使えません。
- サーバーが `GatewayPorts yes` だと、サーバーの外からもポートに届きます。トークンが無い要求は断りますが、この経路の通信は暗号化されません。
- 1 つのサーバーの同じ利用者には、同時に 1 つの rviewer だけがつなげます (同じポートを使うため)。
- rviewer が待ち受けていない間に、同じサーバーのほかの利用者がそのポートを使うと、`rv` は相手にトークンを送ります。相手はそのトークンで、開いてよいフォルダの中のファイルを、あなたの画面で開かせられます。心当たりがあれば `rv --init --new-token` を実行して「再接続」を押してください。開いてよいフォルダを狭くしておくと、影響を小さくできます。
- 同時に処理するのは 4 件までで、超えた分は断ります。SSH では、大きいファイルを取り寄せている間、次のファイルは待たされます。50 秒を超えると、`rv` は「取り寄せを続けています」と出して先に終わります。
- Claude Code が動くコンピューターで、同じ利用者として動くプログラムは、トークンを読めます。開ける範囲は、開いてよいフォルダと上の種類の確認で決まります。
- MCP に対応していない版の rviewer に戻して設定を保存すると、MCP のリソースの登録は消えます。

## SSH について

- 既定はライブラリ版 (russh) です。`ssh` コマンドは使いません。接続は使い回します。`~/.ssh/config` の `HostName`、`User`、`Port`、`IdentityFile`、`ProxyJump` を使います。
  - 認証は、ssh-agent (Ubuntu は `SSH_AUTH_SOCK` のソケット、Windows は OpenSSH の名前付きパイプ) → 鍵ファイル (`IdentityFile`、無ければ `~/.ssh/` の `id_ed25519`、`id_ecdsa`、`id_rsa`、`id_dsa`) → パスワードの順に試します。
  - パスワードが要るときはダイアログで尋ねます (メモリ上にだけ保持し、保存しません)。パスフレーズ付きの鍵は、パスフレーズを尋ねずに飛ばします (ssh-agent に入れておいてください)。
  - ProxyJump (多段を含む) はライブラリ版で扱います。
  - 未登録のホスト鍵は、指紋と種類を表示して確認し、「はい」と答えたときだけ、rviewer 専用の `known_hosts` (設定のフォルダ) に記録します。`~/.ssh/known_hosts` も参照しますが、そちらには書き込みません (Windows は `%USERPROFILE%\.ssh\known_hosts`)。
  - 接続は 15 秒、認証は 20 秒、各操作は 30 秒で時間切れにします。
- 次のときは `ssh` コマンド版を使います。このときはパスワードを入力できないので、鍵認証で繋がる必要があります。
  - `~/.ssh/config` で、接続先 (または ProxyJump の途中のホスト) に ProxyCommand があるとき。
  - 環境変数 `RVIEWER_SSH=openssh` を設定したとき。
- リモートは POSIX の環境 (Linux など) を想定しています。

## git について

キャッシュに作業ツリーなしの clone (`git clone --bare --filter=blob:none`) を作り、ファイルの中身は開いたものだけ取り寄せます。
認証は git に任せます (ssh は鍵 / ssh-agent、https は credential helper。Windows は Git Credential Manager)。
GUI から呼ぶため、端末での入力は無効にしています (`GIT_TERMINAL_PROMPT=0`、`GCM_INTERACTIVE=never`、ssh は `BatchMode=yes`)。パスワードを尋ねられる設定のリポジトリは、先に credential helper などで認証を済ませておいてください。
URL にパスワードやトークンを書かないでください。URL は `config.json` と、キャッシュの clone にそのまま保存されます。

## 設定とキャッシュの場所

Windows の列は、自分でビルドした版の場所です。`rv` の設定 (`rv.json`) の場所は「rv の設定」を見てください。

| | Ubuntu | Windows |
|---|---|---|
| 設定 (`config.json`、`known_hosts`) | `${XDG_CONFIG_HOME:-~/.config}/rviewer/` | `%APPDATA%\rviewer\` |
| キャッシュ (git の clone、取り寄せたファイル、HTML) | `${XDG_CACHE_HOME:-~/.cache}/rviewer/` | `%LOCALAPPDATA%\rviewer\cache\` |
| データ (`mermaid.min.js`、`error.log`) | `${XDG_DATA_HOME:-~/.local/share}/rviewer/` | `%LOCALAPPDATA%\rviewer\` |

キャッシュの中は、`git/` (bare の clone)、`files/` (取り寄せたファイル)、`html/` (Markdown から作った HTML) です。キャッシュは消しても構いません。
Windows では、取り寄せ先のパスが長すぎるとき、フォルダの部分を `.rviewer-long\<ハッシュ>` に縮めます (ファイル名は変わりません)。

`git/` の中のフォルダ名は `<リポジトリ名の先頭 48 文字>-<ハッシュ>` です。次の点に注意してください。

- 名前が 49 文字以上のリポジトリは、版 1.0.0 からの更新の後に初めて開くとき、clone し直します。前のフォルダは `git/` に残ります。消して構いません。
- Windows では、キャッシュの場所のパスがとても長いとき (利用者のフォルダ名が長い、`RVIEWER_DIR` が深い場所にあるなど)、git が `Filename too long` で clone に失敗することがあります。SHA-256 形式のリポジトリでは、より起きやすくなります。環境変数 `RVIEWER_DIR` を短い場所 (例: `C:\rv`) にすると避けられます。このときは設定の場所も変わるので、使い続ける `config.json` と `known_hosts` をコピーしてください。

### Microsoft Store 版 (パッケージ版) の場所

Store 版 (MSIX のパッケージとして動く版) は、`%LOCALAPPDATA%\Packages\cbtks.rviewer_z197jy3cq298p\LocalCache\` の下を使います。

| | `LocalCache` の下の場所 |
|---|---|
| 設定 (`config.json`、`known_hosts`) | `Roaming\rviewer\` |
| キャッシュ | `Local\rviewer\cache\` |
| データ (`mermaid.min.js`、`error.log`) | `Local\rviewer\` |

アンインストールすると、すべて消えます (MCP の準備で置いた `rv`、`rv.json`、SKILL は残ります)。環境変数 `RVIEWER_DIR` があれば、どちらの版もそちらを優先します (その場所のものは、アンインストールしても残ります)。

自分でビルドした版の設定は引き継ぎません。使いたいときは、Store 版を 1 回起動して終了し、PowerShell で `config.json` をコピーします (Store 版の設定は上書きされます)。

```
$dst = "$env:LOCALAPPDATA\Packages\cbtks.rviewer_z197jy3cq298p\LocalCache\Roaming\rviewer"
New-Item -ItemType Directory -Force $dst
Copy-Item "$env:APPDATA\rviewer\config.json" $dst
```

### 環境変数

| 名前 | 内容 |
|---|---|
| `RVIEWER_DIR` | 設定がこの直下、キャッシュが `$RVIEWER_DIR/cache`、データが `$RVIEWER_DIR/data` になります (テストや、実際の設定に触れずに試すとき用) |
| `RVIEWER_SSH` | `openssh` にすると、SSH を `ssh` コマンド版にします |
| `RVIEWER_DEBUG` | `1` にすると、起動の段階などの詳しい記録も `error.log` に書きます |
| `SLINT_BACKEND` | `winit-software` にすると、OpenGL を使わずに描きます (窓の中が黒い、白いとき用。画面の部品 Slint の環境変数なので、Slint を使うほかのアプリにも効きます) |

### 設定ファイル (`config.json`)

形式は xviewer と同じです。xviewer の `config.json` を `rviewer` の設定の場所にコピーすれば、そのまま使えます (rviewer は xviewer の設定を読み書きしません)。書き込みは一時ファイルに書いてから置き換えます。主な項目は次のとおりです。

| 項目 | 内容 |
|---|---|
| `resources` | リソースの一覧。各要素は `type` (`local` / `ssh` / `git` / `mcp`)、`name`、`path`、`host`、`port`、`url`、`id`。`mcp` は `mcp_place` (`local` / `ssh`) も |
| `locations` | リソースの `id` ごとの最後の場所 (`path`、git は `branch` も) |
| `show_hidden` | 隠しファイルを表示するか (既定 `false`) |
| `markdown_line_numbers` | Markdown に行番号を付けるか (既定 `true`) |
| `markdown_html` | `text` / `safe` / `raw` (既定 `safe`) |
| `memo_command` | テキストを開くコマンド (既定 `xmemo`。`{file}` がファイルのパス) |
| `appearance` | `system` / `light` / `dark` (既定 `system`) |
| `geometry` | ウィンドウの大きさ `幅x高さ` (論理 px。xviewer の `幅x高さ+X+Y` の位置は使わない) |
| `window_position` | ウィンドウの位置 (`x`、`y`) と、そのときのディスプレイの位置と解像度 (`displays`)。どれも物理 px。xviewer には無い項目 |
| `sash` | 左右の分割の位置 |

メニューの操作で書き換わるので、手で編集するときは rviewer を終了してからにしてください。

### エラー ログ

エラーとパニックは、標準エラー出力 (あれば) と、データの場所の `error.log` (Ubuntu は `~/.local/share/rviewer/error.log`、Windows は `%LOCALAPPDATA%\rviewer\error.log`、Store 版は「Microsoft Store 版の場所」の表) に追記します。Windows の GUI には標準エラー出力が無いので、不具合の調査はこのファイルを見ます。200 KB を超えると、後ろの 100 KB だけ残して縮めます。
`RVIEWER_DEBUG=1` で起動すると、起動の段階、操作、仕事、外観の判定、描画の方式 (GPU の名前とドライバーの版) なども書きます。`rviewer -h` で、実際のパスを確かめられます (Store 版では使えません)。

### 窓の中が黒い、白いとき

Windows で、画面が消えている間に起動すると、画面が点いた後も窓の中が白いままになることがありました。今は、画面が点いたときに描き直します。それでも窓の中が黒い、または白いままのときは、次を試してください。

1. 窓の大きさを変えるか、最小化して戻します。描き直すと直ることがあります。
2. 直らなければ rviewer を閉じて、OpenGL を使わない描画で起動します。PowerShell では次のようにします (その PowerShell から起動したものだけに効きます)。

   ```powershell
   $env:SLINT_BACKEND = "winit-software"
   .\rviewer.exe
   ```

   Store 版は、Windows の「環境変数を編集」でユーザー環境変数 `SLINT_BACKEND` に `winit-software` を設定し、サインインし直してから起動します。元に戻すときは、この変数を消します。

不具合として知らせるときは、次のことも書いてもらえると、原因を絞れます。

- メニュー バーのメニューが開くか、窓の見出しに「(応答なし)」と出るか
- 画面が消えた後やロックの解除の後に起きたか、OpenGL を使わない描画で直るか
- `error.log` の中身。起動から 10 秒ほどたっても描かれないか、応答しないときは、「起動の監視」で始まる行が残ります。何も残らないこともあります。ファイルのパスや接続先の名前が入ることがあるので、送る前に確かめてください

## Markdown の HTML の扱い

Markdown を開くと、HTML にして `cache` の下の `html/` に書き、ブラウザで開きます。文書の中に書いた HTML タグの扱いを、「表示」→「Markdown の HTML タグ」で 3 つから選びます (既定は「安全なタグのみHTML表示」、設定に保存。次に開いたときから反映)。

- 「テキスト表示」(`text`): HTML タグをすべて文字として表示します。
- 「安全なタグのみHTML表示」(`safe`、既定): `<details>`、`<br>`、`<img width="...">` などは HTML として描きます。`<script>`、`onerror` などのイベント属性、`javascript:` の URL、`<iframe>` / `<object>`、フォームの送信は、ブラウザに止めさせます (CSP の `script-src` を、rviewer が head に置く nonce 付きの script だけに絞っています)。外部の画像 (`<img src="https://...">`) は読み込むので、そのとき外部と通信します。
- 「全てのタグをHTML表示(危険)」(`raw`): HTML タグをすべてそのまま描きます。CSP も置きません。`<script>` やイベント属性も実行されるので、信頼できる文書にだけ使ってください。選ぶときに確認は出ません。他人のリポジトリやリモートの文書を開く前に、元の設定へ戻してください。
- 「テキスト表示」と「安全なタグのみHTML表示」では、文書の中の `<meta` / `<base` を、タグとして働かせず文字として表示します (meta refresh で移動しません)。
- どの設定でも、Markdown の記法で書いたリンクの `javascript:` などは無効になります。Mermaid の図と行番号は動きます。

Mermaid の図 (言語名 `mermaid` のコード ブロック。大文字小文字は問いません) は、次のように表示します。

- 本文の幅より大きい図は、図の本来の大きさか窓の幅の、小さいほうまで広げます。行番号は図の左端に付きます。リストや引用、`<details>` などの中の図は広げません。印刷でも広げません。
- 図をクリックするか、図にフォーカスして Enter か Space を押すと、窓全体に拡大表示します。図の中のリンクは、クリックするとリンク先を開きます。

  | 操作 | 動き |
  |---|---|
  | ホイール、ピンチ、`+` / `-` | 拡大縮小 |
  | ドラッグ | 移動 |
  | `0` | 開いたときの大きさに戻す |
  | Esc、「閉じる」 | 閉じる |

- 広げるのと拡大表示は、`mermaid` のコード ブロックの図が対象です。`<div class="mermaid">` のように HTML で書いた図には効きません。HTML で書いた図は、同じ文書に `mermaid` のコード ブロックがあるときだけ描きます (「テキスト表示」では描きません)。
- 手元に置いた `mermaid.min.js` が 10 より前の版のときは、図は描きますが、広げず、拡大表示もできません。

`mermaid.js` は、次の順で選びます。

- データの場所の `mermaid.min.js` (Ubuntu は `${XDG_DATA_HOME:-~/.local/share}/rviewer/`、Windows は `%LOCALAPPDATA%\rviewer\`、Store 版は「Microsoft Store 版の場所」の表) があれば、それを使います。
- 無ければ CDN (jsDelivr、版は 11.4.1 に固定し SRI で検証) から読みます。CDN から読むのは Mermaid を含む文書を開くときだけで、そのときは外部と通信します。
- オフラインで使うときは、先に置いておきます。
  - Ubuntu: `mkdir -p ~/.local/share/rviewer && curl -L -o ~/.local/share/rviewer/mermaid.min.js https://cdn.jsdelivr.net/npm/mermaid@11.4.1/dist/mermaid.min.js`
  - Windows (PowerShell): `New-Item -ItemType Directory -Force "$env:LOCALAPPDATA\rviewer"; curl.exe -L -o "$env:LOCALAPPDATA\rviewer\mermaid.min.js" https://cdn.jsdelivr.net/npm/mermaid@11.4.1/dist/mermaid.min.js`
  - Store 版: 上の Windows のコマンドの `$env:LOCALAPPDATA\rviewer` を、2 か所とも `$env:LOCALAPPDATA\Packages\cbtks.rviewer_z197jy3cq298p\LocalCache\Local\rviewer` に変えます。
- `make uninstall` は入れたファイルだけを消すので、`mermaid.min.js` は残ります。
- mermaid.js を読めないとき (オフラインなど) は、図にならず原文が表示されます。
- 図の配色は、開いたときのブラウザの明暗に合わせます (開き直すと反映されます)。

## xviewer との違い

利用者に見える違いです。

- Claude Code などから頼まれたファイルを開く「MCP」のリソースと、コマンド `rv` を足しました。
- Markdown の中の大きな Mermaid の図を、窓の幅まで広げます。クリックで拡大表示もできます。
- ウィンドウの位置は、ディスプレイの構成が前回の終了時と同じときだけ戻します。Wayland では戻しません。xviewer の `config.json` をコピーしたときは、大きさだけを引き継ぎます。
- テキストを開くコマンドの既定は、`memo` でなく `xmemo` です。xviewer の `config.json` をコピーしたときは、書かれているコマンド (変えていなければ `memo`) をそのまま使います。
- メニューのチェックとラジオは、OS の印ではなく、ラベルの `✓` / `●` で表します。
- 入力エラーは、別のダイアログでなく、追加・編集のダイアログの中に赤字で出ます。「rviewer について」と「バージョン情報」も、別の窓でなく窓の中に出ます。
- SSH のテキストを、対応した xmemo で開くときは、複製でなくサーバーのファイルを開きます (xviewer は、いつも複製を開きます)。
- SSH のポートは、1 から 65535 の数字だけを受け付けます。
- ステータス バーは、処理が終わると「準備完了」に戻ります。
- ツリーのキー操作に、Home / End / PageUp / PageDown を足しました。何も選んでいないときの ↑ / ↓ は端の行を選びます。リソースの行のダブルクリックは何もしません (空いた所のダブルクリックで追加します)。「...」と「(読めません)」の行は選べません。→ は、閉じていて子があるときだけ開きます。
- SSH は、ProxyJump をライブラリ版で扱います (xviewer は `ssh` コマンドに回します)。パスフレーズ付きの鍵では、パスフレーズを尋ねません。
- リソースを削除したときも、SSH の接続とパスワードを捨てます。
- Markdown の出力は、行番号の位置と番号は xviewer と同じですが、細かな違いがあります。取り消し線が `<s>` でなく `<del>` になること、項目の先頭が生 HTML か Mermaid のときに改行が 1 つ入ること、`javascript:` のリンクは文字だけが残ること、「テキスト表示」で HTML に見える行が前後の行と別の段落になる場合があること。
- ファイル名が UTF-8 でないときは、置き換えた文字で表示し、開けません。
- 外部コマンドの失敗は、`<コマンド> が失敗しました (終了コード N): ...` の形で出します。
- Windows のメニュー バーとプルダウン メニューも、ダークに合わせます。
- エラー ログ (`error.log`) と、`RVIEWER_DEBUG` を足しました。

## 開発

```
make build          # cargo build --workspace
make test           # cargo test --workspace と rv のテスト (Python)。画面は開かない
make lint           # cargo fmt --check と cargo clippy -D warnings
make check-windows  # Linux 上で Windows 向けの check と clippy (mingw-w64 が要る)
```

テストは `RVIEWER_DIR` を一時ディレクトリにして、実際の設定、`~/.ssh`、ネットワークに触れません。開発の手順と設計は [CLAUDE.md](CLAUDE.md) を見てください。構成は 2 つの crate です。

```
crates/rviewer-core/  GUI に依存しないロジック (設定、外観、View、git、SSH、Markdown、ファイルを開く、状態機械 model)
crates/rviewer/       Slint の画面と実行ファイル
packaging/msix/       Microsoft Store 向けのパッケージ (MSIX) のマニフェスト、画像、作成のスクリプト
tools/rv/             コマンド rv (Python の 1 ファイル) とそのテスト
```

### MSIX の作成 (Windows)

Microsoft Store に出す MSIX は、CI (`.github/workflows/ci.yml` の `msix` ジョブ) が PR と `main` で作り、成果物 `rviewer-msix` として 30 日残します。提出の手順は [STORE.md](packaging/msix/STORE.md) にあります。

手元でも、同じスクリプトで作れます。パッケージにするのは [winapp CLI](https://github.com/microsoft/winappCli) です (0.8.0 で確かめています)。「自分でビルドする」の道具のほかに、winapp CLI と、依存ライブラリのライセンスの一覧を作る [cargo-about](https://github.com/EmbarkStudios/cargo-about) (`cargo install cargo-about --locked --features cli`。0.9.3 で確かめています) を入れます。

```
winget install --id Microsoft.WinAppCli -e
powershell -ExecutionPolicy Bypass -File packaging\msix\package.ps1
```

`target\dist\rviewer_<版>.0_x64.msix` (版が 1.0.0 なら `rviewer_1.0.0.0_x64.msix`) ができます。署名はしていない (Store が署名する) ので、このファイルを直接入れることはできません。winapp は初回に、NuGet から `Microsoft.Windows.SDK.BuildTools` を取得します。

手元で試すときは `-Run` を付けます。`.msix` は作らず、パッケージとして登録して起動します。Windows の開発者モードが要ります。

```
powershell -ExecutionPolicy Bypass -File packaging\msix\package.ps1 -Run
winapp unregister --manifest target\msix\Package.appxmanifest --output-appx-directory target\msix\AppX    # 登録を外す
```

登録を外すと、パッケージ版の設定とキャッシュも消えます。

### アイコンの作り直し

`crates/rviewer/assets/icons/rviewer.ico` は、同じ場所の PNG から作ったもので、Windows の exe に埋め込みます。PNG を変えたら、PowerShell で次のように作り直します。MSIX の画像の作り直しは、`packaging/msix/Package.appxmanifest` の先頭のコメントを見てください。

```
$env:RVIEWER_UPDATE_ICO=1; cargo test -p rviewer ico_; Remove-Item Env:RVIEWER_UPDATE_ICO
```

## プライバシー

rviewer が扱う情報、通信先、手元に残るものは [PRIVACY.md](PRIVACY.md) を見てください。

## ライセンス

rviewer は MIT License です。詳細は [LICENSE](LICENSE) を参照。

- UI には [Slint](https://slint.dev/) を、[Slint Royalty-free License](https://slint.dev/legal/royalty-free/) (Royalty-free 2.0) の条件で使っています。ヘルプメニューの「バージョン情報」(About) に、条件で求められる `AboutSlint` を表示しています。
- SSH、`~/.ssh/config` の解析、Markdown の HTML 化、外観や起動まわりの一部は、同じ作者の [rmemo](https://github.com/cbtks/rmemo) (MIT) のコードをコピーして、rviewer 用に直したものです。コピー元は [CLAUDE.md](CLAUDE.md) に書いてあります。
- `third_party/crossfont` は、crossfont 0.9.0 (Apache-2.0) を取り込んだものです。Wayland で窓の見出しの日本語が化けるのを防ぐために使う `sctk-adwaita` が crossfont 0.8 を求めますが、これは Slint の fontique と `fontconfig-sys` の版が合わず同時に使えません。そこで `[patch.crates-io]` で 0.9.0 に差し替えています。winit が crossfont 0.9 に対応したら外します。
- ほかの依存ライブラリの著作権表示とライセンスは、MSIX に `THIRD-PARTY-NOTICES.txt` と `COPYRIGHT-library.html` (Rust の標準ライブラリ) として入れています。自分でビルドした exe には付きません。
