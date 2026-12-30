# Windows PowerShell 5.1 on the dedicated x64 runner. Keep caches out of checkout.
param([Parameter(Mandatory)][ValidateSet('check','lint','package','verify','preflight','release')][string]$Stage)
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')
if ($env:PROCESSOR_ARCHITECTURE -ne 'AMD64' -or $env:OS -ne 'Windows_NT') {
    throw 'Expected 64-bit Windows x64.'
}
$base = Join-Path $env:LOCALAPPDATA 'RiboTran-CI'
$env:RUSTUP_TOOLCHAIN = 'stable-x86_64-pc-windows-msvc'
$env:CARGO_HOME = Join-Path $base 'cargo'
$env:CARGO_TARGET_DIR = Join-Path $base 'target'
$env:CARGO_BUILD_TARGET = $null
$env:CARGO_PROFILE_DEV_DEBUG = '0'
$env:CARGO_PROFILE_TEST_DEBUG = '0'
$env:CARGO_BUILD_JOBS = [Math]::Max(1, [Math]::Min(8, [Environment]::ProcessorCount - 2))
$env:RIBOTRAN_RELEASE_PAGE = $null
if ($env:RELEASE_MODE -notin 'check','preview','draft') { $env:RIBOTRAN_RELEASE_REPO = $null }

function Write-Report([string]$Line) {
    Write-Host $Line
    if ($env:GITHUB_STEP_SUMMARY) {
        [IO.File]::AppendAllText($env:GITHUB_STEP_SUMMARY, "$Line`n`n")
    }
}

function Test-PortableApp([string]$Zip, [string]$Version) {
    & "$PSScriptRoot\test-windows.ps1" -Zip $Zip
    Write-Report "ribotran $Version - portable ZIP, isolated local-only CLI, glossary, replies, files, card, OCR, speech and floating panel passed."
}

function Test-BuildDirectory([System.IO.DirectoryInfo]$Directory) {
    if ($Directory.Attributes -band [IO.FileAttributes]::ReparsePoint) { return $false }
    $files = @(Get-ChildItem -LiteralPath $Directory.FullName -Force | Sort-Object Name)
    if ($files.Count -ne 3 -or ($files | Where-Object { $_.PSIsContainer -or ($_.Attributes -band [IO.FileAttributes]::ReparsePoint) })) { return $false }
    return ($files[0].Name -eq 'commit.txt' -and
        $files[1].Name -match '^RiboTran-\d+\.\d+\.\d+-Windows-x64-local\.zip$' -and
        $files[2].Name -eq ($files[1].Name + '.sha256') -and
        (Get-Content $files[0].FullName -Raw).Trim() -cmatch '^[0-9a-f]{40}$')
}

function Save-VerifiedBuild([IO.FileInfo]$Zip, [switch]$Signed) {
    $revision = $env:GITHUB_SHA
    if ($revision -cnotmatch '^[0-9a-f]{40}$') { throw 'Missing GitHub commit SHA.' }
    $root = New-Item -ItemType Directory -Force -Path (Join-Path $base 'artifacts')
    $latest = Join-Path $root.FullName 'latest'
    $previous = Join-Path $root.FullName ('test-' + [guid]::NewGuid().ToString('N'))
    $staging = New-Item -ItemType Directory -Path (Join-Path $root.FullName ([guid]::NewGuid()))
    try {
        Copy-Item -LiteralPath $Zip.FullName,($Zip.FullName + '.sha256') -Destination $staging.FullName
        $saved = Join-Path $staging.FullName $Zip.Name
        $checksum = (Get-FileHash -LiteralPath $saved -Algorithm SHA256).Hash
        if ((Get-Content -LiteralPath "$saved.sha256" -Raw) -ne "$checksum  $($Zip.Name)`n") {
            throw 'ZIP checksum mismatch.'
        }
        Set-Content -Path (Join-Path $staging.FullName 'commit.txt') -Value $revision -Encoding Ascii
        $folder = if ($Signed) { "release-$($revision.Substring(0,8))-$($staging.Name)" } else { 'latest' }
        if ($Stage -eq 'release') {
            $files = @{}
            $files[$Zip.Name] = $checksum.ToLowerInvariant()
            $receipt = @{ sha = $revision; mode = $env:RELEASE_MODE; folder = $folder; files = $files }
            $json = ConvertTo-Json -InputObject $receipt -Compress
            Add-Content -LiteralPath $env:GITHUB_OUTPUT -Value "receipt=$json" -Encoding Ascii
        }
        if ($Signed) {
            $dest = Join-Path $root.FullName $folder
            [IO.Directory]::Move($staging.FullName, $dest)
            Write-Report "Verified signed Windows ZIP and timestamp for $revision / SHA-256 $checksum"
            return
        }
        if (Test-Path -LiteralPath $latest) {
            if (!(Test-BuildDirectory (Get-Item -LiteralPath $latest))) { throw 'Unexpected files in latest.' }
            [IO.Directory]::Move($latest, $previous)
        }
        try {
            [IO.Directory]::Move($staging.FullName, $latest)
        } catch {
            if (Test-Path -LiteralPath $previous) { [IO.Directory]::Move($previous, $latest) }
            throw
        }
    } finally {
        if (Test-Path -LiteralPath $staging.FullName) { Remove-Item -LiteralPath $staging.FullName -Recurse -Force }
    }
    # Retain the latest and two previous successful test builds, never signed releases.
    Get-ChildItem -LiteralPath $root.FullName -Directory |
        Where-Object { $_.Name -cmatch '^test-[a-f0-9]{32}$' -and (Test-BuildDirectory $_) } |
        Sort-Object LastWriteTimeUtc -Descending | Select-Object -Skip 2 |
        ForEach-Object { Remove-Item -LiteralPath $_.FullName -Recurse -Force -ErrorAction Continue }
    Write-Report "Saved $($Zip.Name) in %LOCALAPPDATA%\RiboTran-CI\artifacts\latest"
    Write-Report "Commit $revision / SHA-256 $checksum"
}

switch ($Stage) {
    { $_ -in 'preflight','release' } {
        if ($env:GITHUB_EVENT_NAME -cne 'workflow_dispatch' -or $env:GITHUB_REF -cne 'refs/heads/main' -or
            $env:GITHUB_REPOSITORY -cne 'codephage2020/RiboTran' -or
            $env:RIBOTRAN_RELEASE_REPO -cne $env:GITHUB_REPOSITORY -or
            $env:RELEASE_MODE -cnotin 'check','preview','draft') {
            throw 'Use RiboTran CI and Release on main.'
        }
    }
    'preflight' {
        . "$PSScriptRoot\windows-signing.ps1"
        try {
            $null = Get-RiboTranSigningConfig
            Write-Report 'Windows signing prerequisites available. Hardware devices may request a PIN during signing.'
        } catch {
            Write-Report "Windows signing setup incomplete. $($_.Exception.Message)"
            if ($env:RELEASE_MODE -eq 'draft') { throw }
        }
    }
    'release' {
        $signed = $env:RELEASE_MODE -eq 'draft'
        if (!$signed -and $env:RELEASE_MODE -ne 'preview') { throw 'Choose preview or draft.' }
        $mode = if ($signed) { 'public' } else { 'local' }
        $suffix = if ($signed) { '' } else { '-local' }
        $env:RIBOTRAN_RELEASE_PAGE = 'github-pages'
        & "$PSScriptRoot\package-windows.ps1" $mode
        $zips = @(Get-ChildItem build/dist -File -Filter "RiboTran-*-Windows-x64$suffix.zip")
        if ($zips.Count -ne 1 -or $zips[0].Name -cnotmatch "^RiboTran-(\d+\.\d+\.\d+)-Windows-x64$suffix\.zip$") {
            throw 'Expected exactly one Windows release ZIP.'
        }
        Test-PortableApp $zips[0].FullName $Matches[1]
        Save-VerifiedBuild $zips[0] -Signed:$signed
    }
    'check' {
        $rust = rustc -vV
        if ($LASTEXITCODE -ne 0 -or !($rust -match '^host: x86_64-pc-windows-msvc$')) { throw 'Expected Rust x64 MSVC.' }
        Write-Report "Windows $([Environment]::OSVersion.Version) x64 / $($rust[0])"
        git --version
        if ($LASTEXITCODE -ne 0) { throw 'Git unavailable.' }
        cargo --version
        if ($LASTEXITCODE -ne 0) { throw 'Cargo unavailable.' }
    }
    'lint' {
        cargo fmt --all -- --check
        if ($LASTEXITCODE -ne 0) { throw 'Rust formatting failed.' }
        cargo clippy --locked --workspace --all-targets '--' -D warnings
        if ($LASTEXITCODE -ne 0) { throw 'Clippy failed.' }
    }
    'package' {
        & "$PSScriptRoot\package-windows.ps1" local
    }
    'verify' {
        $zips = @(Get-ChildItem build/dist -File -Filter 'RiboTran-*-Windows-x64-local.zip')
        if ($zips.Count -ne 1 -or $zips[0].Name -notmatch '^RiboTran-(\d+\.\d+\.\d+)-Windows-x64-local\.zip$') {
            throw 'Expected one Windows x64 test ZIP from this build.'
        }
        Test-PortableApp $zips[0].FullName $Matches[1]
        $layout = @(cargo test --locked -p ribotran-windows --lib '--' --ignored --exact ocr::tests::public_winrt_layout --nocapture --test-threads=1)
        $layoutExit = $LASTEXITCODE
        $layout | ForEach-Object { Write-Host $_ }
        if ($layoutExit -ne 0 -or $layout -cnotcontains 'Verified public WinRT layout bounds') {
            throw 'Windows OCR layout test failed or did not run.'
        }
        Save-VerifiedBuild $zips[0]
    }
}
