# Microsoft Store の掲載文と提出の控え

Partner Center での提出に使う文と手順の控え。機能を変えたら、ここと `PRIVACY.md` も見直す。

文字数などの制限は、Microsoft の文書 ([掲載情報](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/add-and-edit-store-listing-info)、[画像](https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/screenshots-and-images)) を 2026-12-15 に見たもの。変わりうるので、提出時に確認する。

## 基本の情報

| 項目 | 値 |
|---|---|
| 製品名 | rviewer |
| Store の URL | `https://apps.microsoft.com/detail/9N96Q387TCT6` |
| カテゴリ | 開発者ツール (Developer tools)。下位のカテゴリは提出時に選ぶ (候補は Utilities) |
| 価格 | 無料 |
| 掲載の言語 | 日本語、英語 (英語はパッケージに無い言語なので、Partner Center の「追加の掲載言語」で足す) |
| プライバシー ポリシーの URL | `https://github.com/cbtks/rviewer/blob/main/PRIVACY.md` (`main` に入ってから有効) |
| Web サイト | `https://github.com/cbtks/rviewer` |
| サポートの連絡先 | `https://github.com/cbtks/rviewer/issues` |
| アーキテクチャ | x64 |

## 日本語の掲載

### 短い説明 (270 文字まで推奨)

```
ローカルのフォルダ、SSH 先のフォルダ、git リポジトリを、ひとつの一覧で管理してツリーで見るファイルビューアです。リポジトリの作業ツリーを作らずに、ブランチを選んで中身を確かめられます。
```

### 説明 (10,000 文字まで)

```
rviewer は、ローカルのフォルダ、SSH で接続するリモートのフォルダ、git リポジトリを、ひとつの一覧にまとめて見るためのファイルビューアです。

見たい場所を登録すると、左に一覧、右にファイルのツリーが出ます。git リポジトリは、ブランチを選ぶだけで中身を見られます。最後に見ていたフォルダを登録した場所ごとに覚えるので、続きからすぐに見られます。

ファイルはダブルクリックで開きます。Markdown は HTML に変換して既定のブラウザで、テキストは設定したコマンド (見つからなければメモ帳) で、そのほかのファイルは関連付けられたアプリで開きます。

「MCP」を登録すると、このコンピューターや SSH 先の Claude Code に頼んで、ファイルを画面に開けます。登録すると、rviewer が Claude Code が動くコンピューターに、コマンド rv、その設定、Claude Code 向けの説明 (SKILL) を置きます。そのコンピューターには Python 3.9 以上が必要です。

rviewer は閲覧用で、rviewer が表示するファイルを変更することはありません。SSH や git のファイルは、手元に写しを取り寄せて開きます。ただし、SSH のテキストは、対応した版の xmemo (別のアプリ) があれば、サーバーのファイルを xmemo で直接開いて編集できます。

■ 必要なもの
・git リポジトリを見るには、git コマンド (Git for Windows など) を別に入れてください。
・SSH は、アプリに組み込まれた機能で接続します。接続先は Linux などの POSIX 環境を想定しています。SSH の設定で ProxyCommand を使うときだけ、ssh コマンドが必要です。

■ ご注意
・画面の言語は日本語だけです。
・Mermaid の図や外部の画像を含む Markdown を開くと、ブラウザが外部から読み込むことがあります。
・アンインストールすると、登録した内容とキャッシュも消えます。

オープンソース (MIT License) です。利用状況の送信や広告はありません。
```

### このバージョンの最新情報

1.1.1 の文。Store で公開した前の版 (1.0.0) からの変更を書いてある。版を出すたびに、英語の "What's new in this version" と一緒に書き直す。文字数の制限は提出時に確認する。

```
・ウィンドウの位置を終了時に保存し、次の起動で戻すようにしました。
・Markdown の大きな Mermaid の図を窓の幅まで広げ、クリックで拡大表示できるようにしました。
・テキストを開くコマンドの既定を xmemo に変えました。以前の版で保存した設定は変わりません。
・設定の保存、git リポジトリの取得、画面の表示の不具合を直しました。
```

### 機能 (1 つ 200 文字、20 個まで)

- ローカル、SSH、git リポジトリを、ひとつの一覧で管理
- git リポジトリのブランチを選んで、ツリーで閲覧 (作業ツリーは作りません)
- SSH の鍵、ssh-agent、パスワードでの認証と、踏み台 (ProxyJump) に対応
- 未知の SSH ホスト鍵は、指紋を表示して確認
- Markdown をブラウザで表示 (行番号、Mermaid の図に対応)
- 大きな Mermaid の図を、クリックで拡大表示
- テキストを開くコマンドを変更可能
- 最後に見ていたフォルダを、登録した場所ごとに記憶
- キーボードだけでツリーを操作
- ライトとダークの外観 (Windows の設定に追従)

### キーワード (個数と文字数の制限は提出時に確認)

- ファイルビューア
- SSH
- SFTP
- git
- リポジトリ
- Markdown
- 開発

### スクリーンショットの説明 (1 つ 200 文字まで)

1. 登録した場所の一覧と、git リポジトリのツリー
2. リソースの追加
3. ダークの外観
4. Markdown をブラウザで開いたところ

## 英語の掲載

画面は日本語だけなので、説明の先頭でそのことを書く。

### Short description

```
A file viewer that lets you manage local folders, folders on SSH hosts, and git repositories in one list and browse them as trees. The user interface is in Japanese only.
```

### Description

```
Note: The user interface of rviewer is in Japanese only.

rviewer is a file viewer that brings local folders, remote folders over SSH, and git repositories together in one list.

Register the places you want to look at. The list appears on the left, and the file tree appears on the right. For a git repository, just pick a branch to see its files. rviewer remembers the last folder you viewed in each place, so you can pick up where you left off.

Double-click a file to open it. Markdown files are converted to HTML and opened in your default browser. Text files are opened with the command you set (or Notepad if it is not found). Other files are opened with their associated apps.

If you register an "MCP" resource, you can ask Claude Code, on this computer or on an SSH host, to open a file on your screen. When you register it, rviewer places the rv command, its settings, and instructions for Claude Code (a skill) on the computer where Claude Code runs. Python 3.9 or later is required on that computer.

rviewer is for viewing and does not itself change the files you view. Files on SSH hosts and in git repositories are opened from a local copy. However, if you have a supported version of xmemo (a separate app), text files on SSH hosts are opened directly on the server, and you can edit them in xmemo.

Requirements
- To view git repositories, install the git command (for example, Git for Windows) separately.
- SSH support is built in. Remote hosts are expected to be POSIX systems such as Linux. The ssh command is needed only if your SSH settings use ProxyCommand.

Please note
- When you open a Markdown file that contains Mermaid diagrams or external images, your browser may load them from external servers.
- Uninstalling rviewer also removes what you registered and the cache.

rviewer is open source (MIT License). It has no usage reporting and no advertising.
```

### What's new in this version

1.1.1 の文。日本語の「このバージョンの最新情報」と同じ内容にする。

```
- The window position is now saved on exit and restored at the next start.
- Large Mermaid diagrams in Markdown now expand to the window width, and you can click them to enlarge.
- The default command for text files is now xmemo. Settings saved by earlier versions are not changed.
- Fixed problems with saving settings, fetching git repositories, and drawing the window.
```

### Features

- Manage local folders, SSH hosts, and git repositories in one list
- Pick a branch of a git repository and browse it as a tree, without creating a working tree
- SSH authentication with keys, ssh-agent, or passwords, and support for jump hosts (ProxyJump)
- Shows the fingerprint of unknown SSH host keys for confirmation
- View Markdown in your browser, with line numbers and Mermaid diagrams
- Click a large Mermaid diagram to enlarge it
- Choose the command that opens text files
- Remembers the last folder you viewed in each place
- Browse the trees with the keyboard alone
- Light and dark appearance that follows the Windows setting
- User interface in Japanese only

### Keywords

- file viewer
- SSH
- SFTP
- git
- repository
- Markdown
- developer

### Screenshot captions

1. The list of registered places and the tree of a git repository (Japanese user interface)
2. Adding a resource
3. Dark appearance
4. A Markdown file opened in the browser

## 制限付きの capability (`runFullTrust`) の理由

入力欄に収まるように短くしてある。約 250 文字の今の英文は、1.1.1 の提出で収まった。前の約 620 文字の英文は、424〜528 文字目のどこかで切れたので、上限は 500 文字と思われる (推定。文書では確かめていない)。

日本語 (控え):

```
rviewer は Win32 のデスクトップ アプリです。利用者が登録した任意のローカル フォルダを一覧にしてファイルを開き、利用者の git と ssh のコマンドを起動し、~/.ssh を読み、ssh-agent を使って SSH で接続し、ファイルをほかのアプリで開きます。管理者権限、サービス、ドライバーは使いません。
```

英語 (提出に使う):

```
rviewer is a Win32 desktop app. It lists and opens files in any local folder the user adds, runs the user's git and ssh commands, reads ~/.ssh and uses ssh-agent to connect over SSH, and opens files in other apps. No admin rights, services or drivers.
```

## 審査担当者向けの注記 (Notes for certification)

```
The user interface is in Japanese only. No account or sign-in is required.

A. Local folder (no additional software needed)
1. Press Ctrl+N (or menu "ファイル" (File) > "リソースを追加..." (Add resource)).
2. Keep "ローカル ディレクトリ" (Local directory) selected, click "参照..." (Browse), choose any folder, and click "OK".
3. Select the new item in the list on the left. The file tree appears on the right.
4. Double-click a text file. It opens in Notepad (unless a command named "xmemo" is installed).

B. git repository (needs Git for Windows: https://gitforwindows.org/ and an Internet connection)
1. Press Ctrl+N, select "git リポジトリ" (git repository), enter https://github.com/cbtks/rviewer.git as the URL, and click "OK". This is a public repository.
2. Select the new item, then select the branch "main". The file tree appears on the right. The first time takes a while because the repository is fetched.
3. Double-click README.md. It is converted to HTML and opens in the default browser.
Without git, an error message is shown in the app. This is expected.

C. SSH (optional)
This needs your own SSH server. The app asks for a password if one is needed, and keeps it only in memory.

To exit, press Ctrl+Q.
```

## スクリーンショットの撮り方

デスクトップ用は 1366x768 以上の PNG で、1 枚以上 (4 枚以上が推奨、10 枚まで)。画像は掲載の言語ごとにアップロードする。

1. 実際の設定に触れないよう、一時ディレクトリを使って起動する。パッケージ版は環境変数を付けて起動しにくいので、自分でビルドした exe を使う (画面は同じ)。

   ```
   cargo build --release
   $env:RVIEWER_DIR = "$env:TEMP\rviewer-shots"; .\target\release\rviewer.exe; Remove-Item Env:RVIEWER_DIR
   ```

2. 公開してよいものだけを登録する。例: `https://github.com/cbtks/rviewer.git` と、ユーザー名を含まない場所 (`C:\demo` など) に置いたサンプルのフォルダ。SSH の例は、実在の接続先を登録せず、追加のダイアログに `user@example.com` と入れた状態を撮る。
3. 窓を 1366x768 以上に広げ、Windows の「Snipping Tool」などで窓だけを撮る。
4. ブラウザの画面を撮るときは、アドレス欄に出るキャッシュのパス、ブックマーク、アカウントの画像が入らないように切り取る。切り取った後も 1366x768 以上にする。
5. 出す前に、ユーザー名、ホスト名、ほかの窓、通知が映っていないことを確かめる。
6. 終わったら、`RVIEWER_DIR` に使ったフォルダ (`%TEMP%\rviewer-shots`) を削除する。

## 提出の手順

提出と公開は外部への公開なので、操作の直前に利用者が確認する。

1. `main` で、`Cargo.toml` の版と `Package.appxmanifest` の `Version` を確かめる。2 回目からは、前に出したものより上げる。Revision は 0。
2. 提出する MSIX (`rviewer_<版>.0_x64.msix`) を、CI (`.github/workflows/ci.yml` の `msix` ジョブ) の成果物から取る。
   - `main` の、出すコミットの CI を使う。PR の成果物は、マージする前のものなので使わない。
   - 画面で取るとき: GitHub の「Actions」→「CI」で、そのコミットの `main` の実行を開き、「Artifacts」の `rviewer-msix` をダウンロードして展開する (サインインが要る)。
   - `gh` で取るとき (PowerShell。今の `main` のもの。`target\store` に展開される):

     ```
     git switch main; git pull --ff-only
     $sha = git rev-parse HEAD
     $run = gh run list --workflow ci.yml --branch main --event push --commit $sha --status success --limit 1 --json databaseId --jq '.[0].databaseId'
     if ($run) { gh run download $run --name rviewer-msix --dir "target\store\$sha" } else { '成功した CI がありません。' }
     ```

   - 成果物は 30 日で消える。GitHub の実行のやり直しも 30 日までなので、消えていたら、手元で `package.ps1` を実行して `target\dist` に作る。
   - ファイル名の版が、手順 1 で確かめた版と同じことを見る。
3. (任意) Windows App Certification Kit で検査する。管理者権限が要る。
4. Partner Center で rviewer の提出を作り、次を入れる。
   - 価格と使用可能状況: 無料。公開の範囲は、最初は「プライベート ユーザー」(Private audience)。入れてもらう人のグループ (既知のユーザー グループ) を作って選ぶ。グループには個人用の Microsoft アカウントのメール アドレスを登録する (職場や学校のアカウントは使えない)。**一度「パブリック ユーザー」で出すと、後の提出で「プライベート ユーザー」に戻せない。**
   - プロパティ: カテゴリ、プライバシー ポリシーの URL、Web サイト、サポートの連絡先。
   - 年齢区分: 質問票に、実際の機能のとおりに答える。
   - パッケージ: 手順 2 の `.msix`。
   - 掲載: 日本語と、追加の言語として英語。上の文とスクリーンショット。「このバージョンの最新情報」は、出す版の内容に書き直してから入れる。
   - 提出のオプション: `runFullTrust` の理由と、審査担当者向けの注記。
5. 認定を通ったら、プライベート ユーザー用のリンクから入れて確かめる: スタート メニューのアイコンと起動、ピン留め、リモートのファイルと Markdown を外部のアプリで開くこと、アンインストール。手元で `package.ps1 -Run` の登録が残っていれば、先に外す。
6. 問題が無ければ、公開の範囲を「パブリック ユーザー」に変えた提出を作る。もう一度認定を受けることがある。
7. 掲載の言語ごとに Store のページを開き、説明がその言語で出ることを確かめる。
