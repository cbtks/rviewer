# rviewer の MSIX (Microsoft Store 向け、x64、署名なし) を作る。署名は Store が行う。
#
#   powershell -ExecutionPolicy Bypass -File packaging\msix\package.ps1
#       target\dist\rviewer_<版>.0_x64.msix を作る
#   powershell -ExecutionPolicy Bypass -File packaging\msix\package.ps1 -Run
#       .msix は作らず、パッケージとして登録して起動する (手元の確認用。開発者モードが要る)
#       外すときは winapp unregister --manifest target\msix\Package.appxmanifest --output-appx-directory target\msix\AppX
#
# 依存ライブラリのライセンスの一覧を cargo-about で作って入れる (設定は about.toml と about.hbs)。
# winapp CLI 0.8.0 と cargo-about 0.9.3 で確かめた。Windows PowerShell 5.1 で読めるよう、BOM 付きの UTF-8 で保存する。

[CmdletBinding()]
param(
    [switch]$Run
)

$ErrorActionPreference = 'Stop'

# 外部コマンドを実行し、失敗したら例外にする。
# 5.1 では、呼び出し側が標準エラーをリダイレクトすると、cargo の進捗が 'Stop' で例外になる。
# ここだけ 'Continue' にして、成否は終了コードで決める。
function Invoke-External {
    param([string]$Command, [string[]]$Arguments)
    $ErrorActionPreference = 'Continue'
    & $Command @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "$Command $($Arguments[0]) が失敗しました (終了コード $LASTEXITCODE)。"
    }
}

# rviewer の版 (例: 1.0.0) を返す。
# cargo の JSON は UTF-8 で、日本語の説明を含む。コンソールの文字コードで読むと壊れるので、
# 文字コードを指定して受け取る。
function Get-CrateVersion {
    param([string]$Root)
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = (Get-Command cargo -CommandType Application | Select-Object -First 1).Source
    $info.Arguments = 'metadata --no-deps --format-version 1'
    $info.WorkingDirectory = $Root
    $info.UseShellExecute = $false
    $info.RedirectStandardOutput = $true
    $info.StandardOutputEncoding = [System.Text.Encoding]::UTF8
    $process = [System.Diagnostics.Process]::Start($info)
    $json = $process.StandardOutput.ReadToEnd()
    $process.WaitForExit()
    if ($process.ExitCode -ne 0) {
        throw "cargo metadata が失敗しました (終了コード $($process.ExitCode))。"
    }
    $package = ($json | ConvertFrom-Json).packages | Where-Object { $_.name -eq 'rviewer' }
    if (-not $package) {
        throw 'cargo metadata に rviewer がありません。'
    }
    if ($package.version -notmatch '^\d+\.\d+\.\d+$') {
        throw "版 $($package.version) は MSIX の版にできません (数字 3 つだけにしてください)。"
    }
    $package.version
}

$pushed = $false
try {
    $env:WINAPP_CLI_TELEMETRY_OPTOUT = '1'

    if (-not (Get-Command winapp -CommandType Application -ErrorAction SilentlyContinue)) {
        throw 'winapp が見つかりません。winget install --id Microsoft.WinAppCli -e で入れてください。'
    }
    if (-not (Get-Command cargo -CommandType Application -ErrorAction SilentlyContinue)) {
        throw 'cargo が見つかりません。Rust (https://rustup.rs) を入れてください。'
    }

    if (-not (Get-Command cargo-about -CommandType Application -ErrorAction SilentlyContinue)) {
        throw 'cargo-about が見つかりません。cargo install cargo-about --locked --features cli で入れてください。'
    }

    $root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\..')).ProviderPath
    $target = Join-Path $root 'target'
    $work = Join-Path $target 'msix'
    $layout = Join-Path $work 'layout'
    $manifest = Join-Path $work 'Package.appxmanifest'
    $dist = Join-Path $target 'dist'

    Push-Location -LiteralPath $root
    $pushed = $true

    # CARGO_TARGET_DIR や cargo の既定のターゲットの設定があっても、必ずここに x64 の exe を作る
    $triple = 'x86_64-pc-windows-msvc'
    Invoke-External cargo @('build', '--release', '-p', 'rviewer', '--target', $triple, '--target-dir', $target)
    $exe = Join-Path $target "$triple\release\rviewer.exe"
    # 環境変数 RUSTFLAGS があると .cargo/config.toml の crt-static が効かない。
    # VCRUNTIME140.dll の要る exe は、それが無い PC で起動できないので、包まない
    $text = [System.Text.Encoding]::GetEncoding(28591).GetString([System.IO.File]::ReadAllBytes($exe))
    if ($text -match 'VCRUNTIME\d+') {
        throw "rviewer.exe が $($Matches[0]).dll を必要としています。環境変数 RUSTFLAGS を外してください。"
    }
    $version = "$(Get-CrateVersion $root).0"

    # レイアウトを作り直す
    if (Test-Path -LiteralPath $layout) {
        Remove-Item -LiteralPath $layout -Recurse -Force
    }
    $assets = Join-Path $layout 'Assets'
    New-Item -ItemType Directory -Force -Path $assets | Out-Null
    Copy-Item -LiteralPath $exe -Destination $layout
    Copy-Item -LiteralPath (Join-Path $root 'LICENSE') -Destination $layout
    # exe に含まれる第三者のソフトウェアの、著作権表示とライセンス
    Invoke-External cargo @('about', 'generate', '--locked', '--fail',
        '-m', (Join-Path $root 'crates\rviewer\Cargo.toml'),
        '-c', (Join-Path $PSScriptRoot 'about.toml'),
        '-o', (Join-Path $layout 'THIRD-PARTY-NOTICES.txt'),
        (Join-Path $PSScriptRoot 'about.hbs'))
    $sysroot = & rustc --print sysroot
    Copy-Item -LiteralPath (Join-Path $sysroot 'share\doc\rust\COPYRIGHT-library.html') -Destination $layout
    # app.ico はマニフェストから参照していない
    Get-ChildItem -LiteralPath (Join-Path $PSScriptRoot 'Assets') -File |
        Where-Object { $_.Name -ne 'app.ico' } |
        Copy-Item -Destination $assets

    # 版を書き換えたマニフェスト。レイアウトに置くと余分なファイルとして .msix に入るので、外に置く
    $xml = New-Object System.Xml.XmlDocument
    $xml.PreserveWhitespace = $true
    $xml.Load((Join-Path $PSScriptRoot 'Package.appxmanifest'))
    $xml.DocumentElement['Identity'].SetAttribute('Version', $version)
    $xml.Save($manifest)

    if ($Run) {
        # 登録する場所をレイアウトの外にして、レイアウトの作り直しで登録を壊さない
        Invoke-External winapp @('run', $layout, '--manifest', $manifest,
            '--output-appx-directory', (Join-Path $work 'AppX'), '--detach')
        Write-Host "パッケージ (版 $version) を登録して起動しました。"
    }
    else {
        if (Test-Path -LiteralPath $dist) {
            Remove-Item -LiteralPath $dist -Recurse -Force
        }
        New-Item -ItemType Directory -Force -Path $dist | Out-Null
        $msix = Join-Path $dist "rviewer_${version}_x64.msix"
        Invoke-External winapp @('package', $layout, '--manifest', $manifest, '--no-sign', '--output', $msix)
        if (-not (Test-Path -LiteralPath $msix)) {
            throw "$msix ができていません。"
        }
        Write-Host "作成しました: $msix"
    }
}
catch {
    [Console]::Error.WriteLine("エラー: $($_.Exception.Message)")
    exit 1
}
finally {
    if ($pushed) {
        Pop-Location
    }
}
exit 0
