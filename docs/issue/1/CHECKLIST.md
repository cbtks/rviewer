# issue #1 S16: 手動確認の一覧

計画 (`PLANS.md`) の S16 で使う一覧です。各項目の結果を「結果」の列に書きます (OK / NG と気づいたこと)。

## 準備

- Ubuntu
  - 実際の設定に触れないよう、一時ディレクトリで起動する:
    `cd /home/chiba/git/rviewer && RVIEWER_DIR=$(mktemp -d) make run`
  - 起動し直す確認 (U4、U9、U10) では、同じ `RVIEWER_DIR` を使う。例: `export RVIEWER_DIR=$(mktemp -d)` のあと `make run` を繰り返す。
- Windows 11
  - Linux でクロス ビルドした exe: `target/x86_64-pc-windows-gnu/release/rviewer.exe` (DLL は Windows に標準のものだけ)。または Windows で `cargo build --release`。
  - 実際の設定 (`%APPDATA%\rviewer`) を使ってよいか、`set RVIEWER_DIR=<一時フォルダ>` で隔離するかは確かめる人が決める。
  - git の確認には Git for Windows、SSH の確認には SSH サーバーが要る。

## Ubuntu

| # | 操作 | 期待する結果 | 結果 |
|---|---|---|---|
| U1 | 「追加」→ ローカル → 「参照...」でフォルダを選ぶ | OS のフォルダ選択が出て、選んだパスが入力欄に入る。OK で一覧に出る | OK |
| U2 | ローカル リソースを選ぶ。フォルダを → / クリックの印 / ダブルクリックで開閉する。↑↓←→ Enter Space、Home / End / PageUp / PageDown | ツリーが開閉し、選択が動く。選んだ行が見える位置までスクロールする | OK |
| U3 | テキスト、Markdown、画像などのファイルをダブルクリック / Enter | テキストは memo (無ければ関連付けアプリ)、Markdown はブラウザ (行番号、Mermaid)、その他は関連付けアプリで開く。ステータスに「<名前> を … で開きました」 | OK |
| U4 | フォルダの奥を選んだまま終了し、起動し直す | 同じリソースの同じ場所まで開いて選ばれる | OK |
| U5 | ファイル行を右クリック →「パスをコピー」→ どこかに貼る | 相対パスが貼られる | OK |
| U6 | 「追加」→ git → `https://github.com/cbtks/rviewer.git` などの公開リポジトリ | 判定が出る。選ぶとブランチ一覧が開き、ブランチを選ぶとツリーが出る。ファイルを開ける | OK |
| U7 | git の行を右クリック →「ブランチ一覧を更新」、ブランチ表示中に F5 | 一覧が取り直され、表示と選択は変わらない。F5 は中身を取り直す | OK |
| U8 | git の行で ← / Enter / Space / 開閉の印 | ブランチ一覧が閉じ、閉じたままになる | OK |
| U9 | 「表示」→ 外観で ダーク / ライト / システムに合わせる。システムのとき GNOME の設定で明暗を切り替える | すぐ切り替わる。システムのときは 2 秒ほどで追従し、操作は止まらない | OK |
| U10 | 窓の大きさと分割の位置を変え、Ctrl+Q / メニューの終了 / 窓の閉じるボタンで終わる | 起動し直すと大きさと分割が戻る (位置は戻らない) | NG<br>=> [Caps Lock] に CTRL を割り当てているが、[Caps Lock+Q]では終了できない<br>   実際の Ctrl+Qでは終了できる。メニューや閉じるボタンでの終了や大きさの保存は問題なし |
| U11 | 「表示」の隠しファイル、Markdown の行番号、HTML タグの扱い | ラベルの ✓ / ● が切り替わり、表示や Markdown の出力に反映される | OK |
| U12 | 「設定」→ テキストを開くコマンド (例: `gedit {file}`) | 以後のテキストがそのコマンドで開く | OK |
| U13 | 「編集」で接続先を変える、「削除」(確認が出る)、↑ / ↓ で並べ替え | 反映され、起動し直しても残る | OK |
| U14 | SSH リソースを追加して開く (鍵認証のホスト。可能ならパスワード認証のホストと、未登録のホスト鍵のホストも) | 一覧と取得ができる。パスワードの問い合わせ、ホスト鍵の確認 (指紋) が出て、答えると続く。ホスト鍵の確認に「はい」と答えたときだけ、`RVIEWER_DIR` の known_hosts に書かれる (`~/.ssh/known_hosts` に載っているホストは確認が出ず、何も書かれない) | OK (1 回目は NG と記入したが、期待する結果の書き方の誤りだった。動きは想定どおり) |
| U15 | 「ヘルプ」→ rviewer について | バージョンと Slint の表示 | OK |
| U16 | `make install` のあと、アプリ一覧から起動してドックにピン止めする (任意) | アイコンが出て、ピン止めした項目から起動できる | OK |
| U17 | 窓の見出し (Wayland) とメニューの日本語 | 化けない | OK |

## Windows 11

| # | 操作 | 期待する結果 | 結果 |
|---|---|---|---|
| W1 | exe をダブルクリックで起動する | コンソール窓が出ない。メニューバーの下に黒い帯が出ない | NG<br>黒い窓が出るだけで何も操作できない<br>クロスコンパイル物件およびWindowsでビルドした物件どちらも同一 |
| W2 | 外観を ダーク / ライト / システムに合わせる。システムのとき Windows の設定で切り替える | タイトル バー、メニューバー、ポップアップのメニューも追従する | |
| W3 | ローカル リソース (「参照...」を含む)、ファイルを開く (テキストは memo が無ければメモ帳、その他は関連付けアプリ、Markdown はブラウザ) | 開ける | |
| W4 | git リソース (Git for Windows) | ブランチ一覧とツリー。コンソール窓が一瞬も出ない | |
| W5 | SSH リソース (OpenSSH のエージェント、鍵、パスワード) | 一覧と取得ができる | |
| W6 | cmd や PowerShell から `rviewer.exe -h` / `-V` | 使い方 (設定ファイルのパス) とバージョンが出る | |
| W7 | 大きさと分割の保存と復元、日本語の表示 | U10、U17 と同じ | |
| W8 | 名前に `\` や `:` を含むファイルがある SSH / git のリソース (用意できれば) | 開こうとすると「不正なパスです」になり、キャッシュの外に書かれない | |


  1. exe を作り直したので、/home/chiba/git/rviewer/target/x86_64-pc-windows-gnu/release/rviewer.exe をもう一度
     Windows に写す。
  2. PowerShell で、次の 2 つを設定してから .\rviewer.exe で起動する。
  $env:RVIEWER_DIR = "$env:TEMP\rviewer-try"
  $env:RVIEWER_DEBUG = "1"
  3. 10 秒ほど待ってから窓を閉じる。閉じられなければタスク マネージャーで終了する。

  可能なら、$env:SLINT_BACKEND = "winit-software"
  も設定してもう一度起動し、窓が正しく描かれるかを教えてください。


どれが効いたかを切り分けるため、次の 2 通りで起動して、それぞれ描画されるか教えてください。

A. RVIEWER_DEBUG を外す
新しい PowerShell で、次のように起動します。
$env:RVIEWER_DIR = "$env:TEMP\rviewer-try"
.\rviewer.exe

B. RVIEWER_DIR を付けず、前回と同じ設定で起動する
$env:RVIEWER_DEBUG = "1"
.\rviewer.exe
- この起動では、普段の設定 (%APPDATA%\rviewer\config.json) を読み、エラーログを %LOCALAPPDATA%\rviewer\data\error.log に書きます。
- 黒くなった場合は、次の 2 つを送ってください。
  - この error.log の中身
  - config.json の中身 (SSH のホスト名などで見せたくない部分は伏せてかまいません)


/tmp/claude-1000/s/101604924707/scratchpad/win/rviewer-old.exe

