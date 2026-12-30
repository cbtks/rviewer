# rviewer のプライバシー ポリシー

[English](#privacy-policy-of-rviewer)

最終更新: 2026-12-30

rviewer は、ローカルのフォルダ、SSH の接続先、git リポジトリのファイルを見るためのアプリです。このポリシーは、Windows 版 (Microsoft Store 版を含む) と Ubuntu 版に当てはまります。

## 要約

- 作者は、rviewer を通じて利用者の情報を集めません。利用状況の送信、広告、アカウントの登録はありません。作者のサーバーもありません。
- 通信は、利用者が登録した SSH の接続先と git のリモートを読むためのものです。このほか、Markdown をブラウザで開いたときに、ブラウザが外部と通信することがあります (下の「Markdown とブラウザ」)。「MCP」のリソースを登録したときは、Claude Code が動くコンピューター (このコンピューターか SSH の接続先) にコマンド `rv` などを置き、ファイルを開く要求を受け付けます (下の「Claude Code などから開く (MCP)」)。
- 入力された SSH のパスワードは、保存しません。

## 扱う情報と使い道

rviewer は、次の情報を、ファイルの一覧と中身を見せるためだけに使います。

- 登録した内容: 表示名、フォルダのパス、SSH の接続先 (ユーザー名を含むことがあります) とポート、git の URL。
- 開いたフォルダの一覧と、開いたファイルの中身。
- SSH の設定と鍵: `~/.ssh/config`、`~/.ssh/known_hosts`、鍵ファイルを読み、ssh-agent があれば使います。rviewer 自身がこれらを書き換えることはありません。秘密鍵は認証の署名に使うだけで、外へ送りません。
- SSH のパスワード: 必要なときに尋ね、接続先の認証に使います。踏み台 (ProxyJump) を通るときは、踏み台の認証にも同じパスワードを使うことがあります。rviewer を終了するか、そのリソースを削除するか、接続先を変えるまで、メモリの上にだけ持ちます。

## 通信

- SSH: 登録した接続先と、`~/.ssh/config` で指定した踏み台に、暗号化した SSH で接続します。`~/.ssh/config` に ProxyCommand があるときなどは、`ssh` コマンドを使います。
- git: `git` コマンドで、登録した URL のリポジトリからブランチの一覧とファイルを取得します。認証は git とその設定 (credential helper など) が行います。暗号化されるかは URL の種類によります (`http://` や `git://` は暗号化されません)。

接続先のサーバーには、IP アドレス、ユーザー名、開いたファイルのパスなど、その接続に必要な情報が伝わります。接続先での扱いは、それぞれの運営者の方針によります。

## Claude Code などから開く (MCP)

利用者が「MCP」のリソースを登録したときだけ、rviewer はファイルを開く要求を待ち受けます ([README](README.md#claude-code-から頼んで開く-mcp-と-rv))。

- 準備: リソースを追加したとき、接続先、ポート、待ち受ける場所を変えたとき、種別を MCP に変えたとき、「準備待ち」か準備の失敗の後に「再接続」を押したときに、コマンド `rv` (`~/.local/bin/rv`)、その設定 `rv.json`、Claude Code 向けの使い方の説明 `SKILL.md` を、このコンピューターか SSH の接続先に置きます。そのために、そこの Python を実行します (SSH の接続先では、SSH でコマンドを実行します)。`rv` は rviewer に含まれているもので、外部からはダウンロードしません。すでにある別の `rv` と、内容の違う `SKILL.md` は、上書きしません。
- 待ち受け: このコンピューターの 127.0.0.1 のポートか、SSH の接続先の 127.0.0.1 のポート (暗号化した SSH で手元に転送します) です。トークンが合わない要求は断ります。接続先のサーバーの設定 (`GatewayPorts yes`) によっては、サーバーの外からもポートに届き、その経路は暗号化されません。
- 読むもの: ポートとトークンを得るために、`rv` の設定 `rv.json` を読みます。SSH では、接続先のファイルを読みます。
- 受け取るもの: 開くファイルのパスと、関連付けられたアプリで開いてよい拡張子です。
- 返すもの: ファイル名と開いたアプリ、または開けなかった理由です。理由の文には、頼まれたパス、開いてよいフォルダのパス、このコンピューターのパスが入ることがあります。ファイルの中身は返しません。
- 頼んだプログラム (Claude Code など) が、この返事をどう扱うかは、そのプログラムによります。

## Markdown とブラウザ

Markdown のファイルは、手元で HTML に変換して、既定のブラウザで開きます。文書の中身を変換のために外へ送ることはありません。ただし、開いたブラウザは次の通信をすることがあります。

- 外部の画像: 文書が外部の画像 (`https://...`) を参照していれば、ブラウザが読み込みます。
- Mermaid の図: 文書に Mermaid の図があり、手元に `mermaid.min.js` を置いていなければ、CDN (jsDelivr、`cdn.jsdelivr.net`) から `mermaid.js` を読み込みます。図の元の文は送りません。`mermaid.min.js` を先に置くと、この通信は起きません (方法は [README](README.md#markdown-の-html-の扱い))。
- 「全てのタグをHTML表示(危険)」を選んだとき: 文書に書かれたスクリプトなども働くので、文書の内容によっては、ほかの通信も起こります。既定では選ばれていません。
- 文書の中のリンクを開いたとき。

このとき、相手のサーバーには、IP アドレスやブラウザの種類などが伝わります。

## 外部のアプリに渡すもの

ファイルを開くと、そのファイルのパスを、テキストは設定したコマンド (既定は `xmemo`。無ければ、Windows はメモ帳、Ubuntu は関連付けられたアプリ)、Markdown はブラウザ、それ以外は関連付けられたアプリに渡します。渡した後の扱いは、それぞれのアプリによります。

SSH のテキストを、引数の `/ssh:` に対応した `xmemo` で開くときは、ファイルを取り寄せず、SSH の接続先 (ユーザー名とポートを含むことがあります) とサーバー上のパスを渡します。その後は、`xmemo` が自分でサーバーに接続し、ファイルを読み書きします。rviewer に入力されたパスワードは渡しません。

「パスをコピー」は、ファイルの相対パスを OS のクリップボードに入れます。

## 手元に残るもの

次のものを、利用者のコンピューター (SSH の接続先を含みます) の中にだけ保存します。暗号化はしません。

| もの | 内容 |
|---|---|
| `config.json` | 登録した内容、最後に見ていたフォルダとブランチ、表示の設定、ウィンドウの大きさと位置、ディスプレイの配置と解像度 (位置を戻してよいかを確かめるため) |
| `known_hosts` | 利用者が確認して登録した SSH の接続先の、ホスト名とホスト鍵 |
| キャッシュ | git リポジトリの clone (URL を含みます)、SSH と git から取り寄せたファイルの写し (MCP から開いた SSH 先のファイルを含みます)、Markdown から作った HTML (ローカルの文書の内容も含みます) |
| `rv` | 「MCP」の準備か手作業で置く、コマンドのプログラム (`~/.local/bin/rv`)。利用者の情報は入りません |
| `rv.json` | Claude Code が動くコンピューター (SSH の接続先を含みます) の、ポート、トークン、開いてよい拡張子。rviewer はトークンを保存しません |
| `SKILL.md` | Claude Code への使い方の説明 (`~/.claude/skills/rv/`)。「MCP」の準備か `rv --init` で置きます |
| `error.log` | 起動の失敗、プログラムの異常 (パニック)、一部の表示のエラーの記録。ファイルのパス (Windows のユーザー名を含むことがあります) や接続先の名前が入ることがあります。環境変数 `RVIEWER_DEBUG=1` のときは、起動の段階、操作の種類、GPU の名前とドライバーの版なども書きます。入力した文字やパスワードを書く処理はありません。200 KB を超えると縮めます |

git の URL にパスワードやトークンを書くと、`config.json` とキャッシュにそのまま残ります。URL には書かず、git の credential helper を使ってください。

`error.log` は自動では送信されません。不具合の報告に添えるときは、知られたくない内容が無いかを先に確かめてください。

## 確認と削除

- 場所は [README の「設定とキャッシュの場所」](README.md#設定とキャッシュの場所)にあります。どれも、rviewer を終了してから、利用者が見たり消したりできます。
- rviewer でリソースを削除すると、登録した内容とパスワードは消えますが、キャッシュと `known_hosts` の行は残ります。消したいときは、フォルダやファイルを削除してください。
- Microsoft Store 版は、アンインストールすると、`rv`、`rv.json`、`SKILL.md` を除く上のものがすべて消えます (環境変数 `RVIEWER_DIR` で場所を変えたものは残ります)。自分でビルドした版では残るので、フォルダを削除してください。
- `rv`、`rv.json`、`SKILL.md` は、リソースを削除しても、rviewer をアンインストールしても残ります。要らなければ削除してください (場所は [README](README.md#claude-code-から頼んで開く-mcp-と-rv))。

## Microsoft Store

Microsoft Store からの入手と更新、Windows の診断データは、[Microsoft のプライバシー ステートメント](https://privacy.microsoft.com/privacystatement)に従って Microsoft が扱います。利用者の Windows の設定によっては、Microsoft がインストール数や異常終了などの統計を作者に提供することがあります。これは rviewer が送るものではありません。

## 変更と問い合わせ

このポリシーを変えるときは、このファイルを更新します。変更の履歴は GitHub で見られます。

問い合わせは [GitHub の issue](https://github.com/cbtks/rviewer/issues) へお願いします。issue は公開されるので、個人の情報やパスワードを書かないでください。

---

# Privacy Policy of rviewer

[日本語](#rviewer-のプライバシー-ポリシー)

Last updated: 2026-12-30

rviewer is an app for viewing files in local folders, on SSH hosts, and in git repositories. This policy applies to the Windows version (including the Microsoft Store version) and the Ubuntu version.

## Summary

- The author does not collect any information about you through rviewer. There is no usage reporting, no advertising, and no account. The author does not run any server for rviewer.
- rviewer uses the network to read the SSH hosts and git remotes that you register. In addition, when you open a Markdown file in your browser, the browser may contact external servers (see "Markdown and the browser"). If you register an "MCP" resource, rviewer places the `rv` command and related files on the computer where Claude Code runs (this computer or your SSH host) and accepts requests to open files (see "Opening files from Claude Code and other programs (MCP)").
- SSH passwords that you enter are not saved.

## Information rviewer uses, and why

rviewer uses the following only to show you lists of files and their contents.

- What you register: display names, folder paths, SSH destinations (which may include a user name) and ports, and git URLs.
- Listings of the folders you open, and the contents of the files you open.
- SSH settings and keys: rviewer reads `~/.ssh/config`, `~/.ssh/known_hosts` and your key files, and uses ssh-agent if it is available. rviewer itself does not change them. Private keys are used only to sign authentication requests and are never sent.
- SSH passwords: rviewer asks for a password when one is needed and uses it to authenticate to the host. When the connection goes through a jump host (ProxyJump), the same password may also be used to authenticate to the jump host. The password is kept only in memory, until you quit rviewer, delete the resource, or change its destination.

## Network connections

- SSH: rviewer connects over encrypted SSH to the hosts you register and to the jump hosts specified in `~/.ssh/config`. In some cases, such as when `~/.ssh/config` has a ProxyCommand, it uses the `ssh` command.
- git: rviewer runs the `git` command to get branches and files from the URLs you register. Authentication is handled by git and its settings (such as a credential helper). Whether the connection is encrypted depends on the URL (`http://` and `git://` are not encrypted).

The servers you connect to receive what the connection requires, such as your IP address, your user name, and the paths of the files you open. How they handle it is up to their operators.

## Opening files from Claude Code and other programs (MCP)

rviewer listens for requests to open files only when you register an "MCP" resource (see the [README](README.md#claude-code-から頼んで開く-mcp-と-rv), in Japanese).

- Setup: when you add the resource, change its destination, port, or listening place, change the type of a resource to MCP, or press "再接続" (Reconnect) while it is waiting for setup or after a failed setup, rviewer places the `rv` command (`~/.local/bin/rv`), its settings `rv.json`, and `SKILL.md` (instructions for Claude Code) on this computer or on your SSH host. To do this, it runs Python there (on an SSH host, it executes a command over SSH). `rv` is included in rviewer; nothing is downloaded from external servers. A different `rv` or a `SKILL.md` with different contents that already exists is not overwritten.
- Listening: on a port of 127.0.0.1 on this computer, or on a port of 127.0.0.1 on your SSH host (forwarded to your computer over encrypted SSH). Requests without the correct token are refused. Depending on the server settings (`GatewayPorts yes`), the port can also be reached from outside the server, and that path is not encrypted.
- What rviewer reads: to get the port and the token, it reads `rv.json`, the settings of the `rv` command. For SSH, it reads the file on the host.
- What rviewer receives: the path of the file to open, and the extensions that may be opened with associated apps.
- What rviewer returns: the file name and the app that opened it, or the reason why it was not opened. The reason may include the requested path, the path of the allowed folder, and paths on your computer. The contents of the file are not returned.
- How the requesting program (such as Claude Code) handles this reply is up to that program.

## Markdown and the browser

rviewer converts Markdown files to HTML on your computer and opens the result in your default browser. The document is not sent anywhere for conversion. However, the browser may make the following connections.

- External images: if the document refers to external images (`https://...`), the browser loads them.
- Mermaid diagrams: if the document contains Mermaid diagrams and you have not placed `mermaid.min.js` on your computer, the browser loads `mermaid.js` from a CDN (jsDelivr, `cdn.jsdelivr.net`). The source text of the diagrams is not sent. If you place `mermaid.min.js` beforehand, this connection is not made (see the [README](README.md#markdown-の-html-の扱い), in Japanese).
- If you choose "全てのタグをHTML表示(危険)" (show all HTML tags, unsafe): scripts in the document also run, so other connections may occur depending on the document. This is not the default.
- When you open a link in the document.

In these cases, the server receives information such as your IP address and the type of your browser.

## What is passed to other apps

When you open a file, rviewer passes its path to another app: text files go to the command you set (`xmemo` by default; if it is not found, Notepad on Windows or the associated app on Ubuntu), Markdown files go to the browser, and other files go to the associated app. What happens after that is up to each app.

When a text file on an SSH host is opened with a version of `xmemo` that supports `/ssh:` arguments, rviewer does not fetch the file. Instead, it passes the SSH destination (which may include a user name and port) and the path on the server. `xmemo` then connects to the server by itself, and reads and writes the file. The password that you entered in rviewer is not passed.

"パスをコピー" (Copy path) puts the relative path of the file on the system clipboard.

## What is stored on your computer

The following are stored only on your computers (including your SSH hosts). They are not encrypted.

| Item | Contents |
|---|---|
| `config.json` | What you registered, the last folder and branch you viewed, display settings, the window size and position, and the arrangement and resolution of your displays (used to check whether the position can be restored) |
| `known_hosts` | Host names and host keys of the SSH hosts that you confirmed |
| Cache | Clones of git repositories (including their URLs), copies of files fetched over SSH and git (including files on SSH hosts opened through MCP), and HTML made from Markdown (including the contents of local documents) |
| `rv` | The command program (`~/.local/bin/rv`), placed by the MCP setup or by you. It contains no information about you |
| `rv.json` | On the computer where Claude Code runs (which may be your SSH host): the port, the token, and the allowed extensions. rviewer does not save the token |
| `SKILL.md` | Instructions for Claude Code (`~/.claude/skills/rv/`), placed by the MCP setup or by `rv --init` |
| `error.log` | Records of startup failures, program faults (panics), and some display errors. It may contain file paths (which may include your Windows user name) and host names. When the environment variable `RVIEWER_DEBUG=1` is set, startup stages, the kinds of operations, and the GPU name and driver version are also written. rviewer has no code that writes the text or passwords you type. The file is shortened when it exceeds 200 KB |

If you put a password or token in a git URL, it remains as is in `config.json` and in the cache. Use a git credential helper instead.

`error.log` is never sent automatically. Before you attach it to a bug report, check that it contains nothing you want to keep private.

## Viewing and deleting your data

- The locations are listed in the [README](README.md#設定とキャッシュの場所) (in Japanese). You can view or delete any of these files after you quit rviewer.
- Deleting a resource in rviewer removes what you registered and its password, but the cache and the `known_hosts` entries remain. To remove them, delete the folder or file.
- Uninstalling the Microsoft Store version removes all of the above except `rv`, `rv.json`, and `SKILL.md` (and except files in a location you set with the environment variable `RVIEWER_DIR`). If you built rviewer yourself, they remain, so delete the folders.
- `rv`, `rv.json`, and `SKILL.md` remain even if you delete the resource or uninstall rviewer. Delete them if you no longer need them (for the locations, see the [README](README.md#claude-code-から頼んで開く-mcp-と-rv), in Japanese).

## Microsoft Store

Microsoft handles downloads and updates from the Microsoft Store, and Windows diagnostic data, under the [Microsoft Privacy Statement](https://privacy.microsoft.com/privacystatement). Depending on your Windows settings, Microsoft may provide the author with statistics such as the number of installs and crashes. rviewer itself does not send them.

## Changes and contact

When this policy changes, this file is updated. The history is available on GitHub.

For questions, please open an [issue on GitHub](https://github.com/cbtks/rviewer/issues). Issues are public, so do not include personal information or passwords.
