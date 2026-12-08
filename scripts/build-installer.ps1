param(
    [switch]$SkipCargoBuild,
    [string]$BundleLanguageServer = "",
    [string]$OutDir = ""
)

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

$repoRoot = Split-Path -Parent $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($OutDir)) {
    $OutDir = Join-Path $repoRoot "release-out"
}
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

if (-not $SkipCargoBuild) {
    Push-Location $repoRoot
    try {
        Write-Host "[1/4] Building antigravity-rust (release)..."
        cargo build --release
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed with $LASTEXITCODE" }
    } finally {
        Pop-Location
    }
}

$rustExe = Join-Path $repoRoot "target\release\antigravity-rust.exe"
$iconIco = Join-Path $repoRoot "assets\icon.ico"
if (-not (Test-Path $rustExe)) { throw "Missing $rustExe (run without -SkipCargoBuild)" }
if (-not (Test-Path $iconIco)) { throw "Missing $iconIco" }

$isFull = -not [string]::IsNullOrWhiteSpace($BundleLanguageServer)
if ($isFull -and -not (Test-Path $BundleLanguageServer)) {
    throw "BundleLanguageServer not found: $BundleLanguageServer"
}

$buildDir = Join-Path $repoRoot "installer_build"
$zipPath = Join-Path $buildDir "payload.zip"
if (Test-Path $zipPath) { Remove-Item $zipPath -Force }

Write-Host "[2/4] Packing SFX payload ($(if ($isFull) { 'FULL' } else { 'LITE - no proprietary binaries' }))..."
$zip = [System.IO.Compression.ZipFile]::Open($zipPath, [System.IO.Compression.ZipArchiveMode]::Create)
try {
    [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $rustExe, "antigravity-rust.exe", [System.IO.Compression.CompressionLevel]::Optimal) | Out-Null
    [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $iconIco, "icon.ico", [System.IO.Compression.CompressionLevel]::Optimal) | Out-Null
    if ($isFull) {
        [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $BundleLanguageServer, "resources/bin/language_server.exe", [System.IO.Compression.CompressionLevel]::Optimal) | Out-Null
    }
} finally {
    $zip.Dispose()
}

$zCheck = [System.IO.Compression.ZipFile]::OpenRead($zipPath)
try { $entryCount = $zCheck.Entries.Count } finally { $zCheck.Dispose() }

$rustBytes = (Get-Item $rustExe).Length
$rustSha = (Get-FileHash $rustExe -Algorithm SHA256).Hash.ToLowerInvariant()
if ($isFull) {
    $lsBytes = (Get-Item $BundleLanguageServer).Length
    $lsSha = (Get-FileHash $BundleLanguageServer -Algorithm SHA256).Hash.ToLowerInvariant()
} else {
    $lsBytes = 0
    $lsSha = ""
}

$gen = [System.IO.File]::ReadAllText((Join-Path $buildDir "Setup.cs"), [System.Text.Encoding]::UTF8)
$gen = $gen.Replace("__EXPECTED_RUST_BYTES__", "$rustBytes")
$gen = $gen.Replace("__EXPECTED_RUST_SHA256__", $rustSha)
$gen = $gen.Replace("__EXPECTED_LS_BYTES__", "$lsBytes")
$gen = $gen.Replace("__EXPECTED_LS_SHA256__", $lsSha)
$gen = $gen.Replace("__EXPECTED_ENTRY_COUNT__", "$entryCount")

$genPath = Join-Path $buildDir "Setup.gen.cs"
[System.IO.File]::WriteAllText($genPath, $gen, [System.Text.Encoding]::UTF8)

Write-Host "[3/4] Compiling SFX stub via csc.exe..."
$csc = "C:\Windows\Microsoft.NET\Framework64\v4.0.30319\csc.exe"
if (-not (Test-Path $csc)) { throw "Missing .NET Framework 4.x csc.exe at $csc" }
$stubExe = Join-Path $buildDir "SetupStub.exe"
& $csc /nologo /target:winexe /optimize+ "/out:$stubExe" `
    "/win32icon:$iconIco" `
    /r:System.Windows.Forms.dll /r:System.Drawing.dll /r:System.IO.Compression.dll /r:System.IO.Compression.FileSystem.dll `
    $genPath
if ($LASTEXITCODE -ne 0) { throw "csc failed with $LASTEXITCODE" }

$outName = if ($isFull) { "Antigravity_Rust_Setup_Full.exe" } else { "Antigravity_Rust_Setup.exe" }
$outExe = Join-Path $OutDir $outName

$stubBytes = [System.IO.File]::ReadAllBytes($stubExe)
$zipLen = (Get-Item $zipPath).Length
$offset = [int64]$stubBytes.Length
$magic = [System.Text.Encoding]::ASCII.GetBytes("AGYRUSTSFX01")

$fsOut = [System.IO.File]::Create($outExe)
try {
    $fsOut.Write($stubBytes, 0, $stubBytes.Length)
    $fsZip = [System.IO.File]::OpenRead($zipPath)
    try { $fsZip.CopyTo($fsOut) } finally { $fsZip.Dispose() }
    $fsOut.Write([BitConverter]::GetBytes($offset), 0, 8)
    $fsOut.Write([BitConverter]::GetBytes([int64]$zipLen), 0, 8)
    $fsOut.Write($magic, 0, $magic.Length)
} finally {
    $fsOut.Dispose()
}

Write-Host "[4/4] Running --self-test on $outExe..."
$psi = New-Object System.Diagnostics.ProcessStartInfo
$psi.FileName = $outExe
$psi.Arguments = "--self-test"
$psi.UseShellExecute = $false
$psi.RedirectStandardOutput = $true
$psi.RedirectStandardError = $true
$p = [System.Diagnostics.Process]::Start($psi)
$stdout = $p.StandardOutput.ReadToEnd()
$stderr = $p.StandardError.ReadToEnd()
$p.WaitForExit()
if ($stdout) { Write-Host $stdout.Trim() }
if ($stderr) { Write-Host $stderr.Trim() }
if ($p.ExitCode -ne 0) { throw "Installer self-test failed with exit code $($p.ExitCode)" }

Write-Host "DONE: $outExe ($([math]::Round((Get-Item $outExe).Length / 1MB, 2)) MB)"
