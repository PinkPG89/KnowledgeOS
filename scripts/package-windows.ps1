[CmdletBinding()]
param(
    [string]$Target = "x86_64-pc-windows-msvc",
    [switch]$SkipBackend
)

$ErrorActionPreference = "Stop"

if (-not $IsWindows -and $env:OS -ne "Windows_NT") {
    throw "Run scripts/package-windows.ps1 on Windows."
}

$repo = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$appSrc = Join-Path $repo "apps/desktop"
$backendSrc = Join-Path $repo "backend"
$cargo = if ($env:CARGO) { $env:CARGO } else { "cargo" }
$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $appSrc "target" }

$pkgId = & $cargo pkgid --locked --manifest-path (Join-Path $appSrc "Cargo.toml")
if ($LASTEXITCODE -ne 0) { throw "cargo pkgid failed" }
$version = ($pkgId -split "@")[-1].Trim()

Write-Host "Building knowledgeos-desktop $version ($Target)..."
& $cargo build --locked --release `
    --manifest-path (Join-Path $appSrc "Cargo.toml") `
    --target $Target `
    --target-dir $targetDir
if ($LASTEXITCODE -ne 0) { throw "Desktop release build failed" }

$desktopExe = Join-Path $targetDir "$Target/release/knowledgeos-desktop.exe"
if (-not (Test-Path $desktopExe)) {
    throw "Expected desktop binary not found: $desktopExe"
}

$backendExe = $null
if (-not $SkipBackend) {
    $backendTargetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $backendSrc "target" }
    Write-Host "Building knowledgeos-backend ($Target)..."
    & $cargo build --locked --release `
        --manifest-path (Join-Path $backendSrc "Cargo.toml") `
        --target $Target `
        --target-dir $backendTargetDir
    if ($LASTEXITCODE -ne 0) { throw "Backend release build failed" }
    $backendExe = Join-Path $backendTargetDir "$Target/release/knowledgeos-backend.exe"
    if (-not (Test-Path $backendExe)) {
        throw "Expected backend binary not found: $backendExe"
    }
}

$distRoot = Join-Path $targetDir "windows"
$bundleName = "KnowledgeOS-$version-windows-x86_64"
$bundleDir = Join-Path $distRoot $bundleName
$zipPath = Join-Path $distRoot "$bundleName.zip"

if (Test-Path $bundleDir) { Remove-Item -Recurse -Force $bundleDir }
if (Test-Path $zipPath) { Remove-Item -Force $zipPath }
New-Item -ItemType Directory -Force -Path $bundleDir | Out-Null

Copy-Item $desktopExe (Join-Path $bundleDir "KnowledgeOS.exe")
if ($backendExe) {
    Copy-Item $backendExe (Join-Path $bundleDir "knowledgeos-backend.exe")
}

@"
@echo off
start "" "%~dp0KnowledgeOS.exe" --demo
"@ | Set-Content -Encoding ASCII (Join-Path $bundleDir "Start-KnowledgeOS-Demo.cmd")

@'
@echo off
setlocal
set "logdir=%LOCALAPPDATA%\KnowledgeOS\logs"
if not defined LOCALAPPDATA set "logdir=%TEMP%\KnowledgeOS\logs"
if not exist "%logdir%" mkdir "%logdir%"
if not exist "%logdir%" set "logdir=%TEMP%"
set "log=%logdir%\KnowledgeOS-launcher.log"
> "%log%" echo %DATE% %TIME% starting KnowledgeOS.exe
if exist "%~dp0knowledgeos-backend.exe" (
    >> "%log%" echo backend present
) else (
    >> "%log%" echo backend missing
)
start "" /wait "%~dp0KnowledgeOS.exe"
set "code=%ERRORLEVEL%"
>> "%log%" echo %DATE% %TIME% exit=%code%
type "%log%"
echo Launcher log: "%log%"
echo Desktop log: "%LOCALAPPDATA%\KnowledgeOS\logs\desktop.log"
echo Fallback: "%TEMP%\KnowledgeOS\logs\desktop.log"
pause
exit /b %code%
'@ | Set-Content -Encoding ASCII (Join-Path $bundleDir "Diagnose-KnowledgeOS.cmd")

@"
[CmdletBinding()]
param(
    [string]`$VaultRoot = "",
    [int]`$Port = 3000
)

`$ErrorActionPreference = "Stop"
`$here = Split-Path -Parent `$MyInvocation.MyCommand.Path
`$backend = Join-Path `$here "knowledgeos-backend.exe"
if (-not (Test-Path `$backend)) {
    throw "knowledgeos-backend.exe not found next to this script."
}

`$workDir = if (`$VaultRoot) {
    `$VaultRoot
} else {
    Join-Path `$env:LOCALAPPDATA "KnowledgeOS\local-demo"
}
`$vault = Join-Path `$workDir "vault"
`$state = Join-Path `$workDir "state"
New-Item -ItemType Directory -Force -Path (Join-Path `$vault "team\notes"), (Join-Path `$vault "team\private"), `$state | Out-Null

if (-not (Test-Path (Join-Path `$vault "team\notes\sample.md"))) {
    "# 공유 문서`n합성검색`n" | Set-Content -Encoding UTF8 (Join-Path `$vault "team\notes\sample.md")
}
if (-not (Test-Path (Join-Path `$vault "team\private\secret.md"))) {
    "# 비공개 문서`n합성검색`n" | Set-Content -Encoding UTF8 (Join-Path `$vault "team\private\secret.md")
}

`$accountsFile = Join-Path `$workDir "accounts.json"
if (-not (Test-Path `$accountsFile)) {
    `$rng = [System.Security.Cryptography.RandomNumberGenerator]::Create()
    `$sha = [System.Security.Cryptography.SHA256]::Create()
    `$accounts = @()
    foreach (`$role in @("reader", "editor")) {
        `$bytes = New-Object byte[] 32
        `$rng.GetBytes(`$bytes)
        `$key = ([System.BitConverter]::ToString(`$bytes) -replace "-", "").ToLowerInvariant()
        `$key | Set-Content -Encoding ASCII -NoNewline (Join-Path `$workDir "`$role.key")
        `$hashBytes = `$sha.ComputeHash([System.Text.Encoding]::ASCII.GetBytes(`$key))
        `$hashHex = ([System.BitConverter]::ToString(`$hashBytes) -replace "-", "").ToLowerInvariant()
        `$accounts += [ordered]@{
            id = `$role
            role = `$role
            root = "team/notes"
            login_token_sha256 = `$hashHex
        }
    }
    (`$accounts | ConvertTo-Json -Depth 4) | Set-Content -Encoding UTF8 `$accountsFile
}

`$env:KNOWLEDGEOS_BIND_ADDRESS = "127.0.0.1:`$Port"
`$env:KNOWLEDGEOS_KNOWLEDGE_ROOT = `$vault
`$env:KNOWLEDGEOS_STATE_ROOT = `$state
`$env:KNOWLEDGEOS_WEB_ACCOUNTS_FILE = `$accountsFile
`$env:KNOWLEDGEOS_TRUSTED_ORIGIN = "http://127.0.0.1:`$Port"

Write-Host "Starting KnowledgeOS backend on http://127.0.0.1:`$Port"
Write-Host "Login keys saved in: `$workDir (reader.key / editor.key)"
& `$backend
"@ | Set-Content -Encoding UTF8 (Join-Path $bundleDir "Start-Local-Backend.ps1")

Compress-Archive -Path (Join-Path $bundleDir "*") -DestinationPath $zipPath -CompressionLevel Optimal
Add-Type -AssemblyName System.IO.Compression.FileSystem
$archive = [System.IO.Compression.ZipFile]::OpenRead($zipPath)
try {
    $required = @("KnowledgeOS.exe", "Diagnose-KnowledgeOS.cmd")
    if (-not $SkipBackend) { $required += "knowledgeos-backend.exe" }
    foreach ($name in $required) {
        $entry = $archive.GetEntry($name)
        if ($null -eq $entry -or $entry.Length -eq 0) {
            throw "Missing or empty ZIP entry: $name"
        }
    }
} finally {
    $archive.Dispose()
}
Write-Output $zipPath
