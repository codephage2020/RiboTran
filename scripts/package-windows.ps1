# Run from Windows PowerShell or pwsh. Public builds require a signing certificate.
param([ValidateSet('local','public')][string]$Mode = 'local')
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')
if ($Mode -eq 'public') {
    if ($env:RIBOTRAN_RELEASE_REPO -cne 'codephage2020/RiboTran') { throw 'Check the Windows update repository.' }
    . "$PSScriptRoot\windows-signing.ps1"
    $signing = Get-RiboTranSigningConfig
}
function Invoke-RiboTranCargo {
    # PATH can contain both rustup's shim and a standalone toolchain.
    $cargo = (Get-Command cargo -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
    # Windows PowerShell 5.1 can turn redirected progress on stderr into
    # NativeCommandError. Keep this preference local and check Cargo's exit code.
    $ErrorActionPreference = 'Continue'
    if ($args[0] -eq 'build') {
        & $privacy cargo $cargo @args
    } else {
        & $cargo @args
    }
    if ($LASTEXITCODE -ne 0) { throw "cargo $($args[0]) failed (exit $LASTEXITCODE)" }
}
function Test-PackagePrivacy([string]$File) {
    & $privacy check $File
    if ($LASTEXITCODE -ne 0) { throw 'Executable privacy check failed.' }
}
$work = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid()))
try {
    $privacy = Join-Path $work.FullName 'package-privacy.exe'
    & rustc --edition=2024 -O scripts/package-privacy.rs -o $privacy
    if ($LASTEXITCODE -ne 0) { throw 'Failed to build the package privacy check.' }
    $previousPage = $env:RIBOTRAN_RELEASE_PAGE
    try {
        if ($Mode -eq 'public') { $env:RIBOTRAN_RELEASE_PAGE = 'github-pages' }
        Invoke-RiboTranCargo test --workspace --locked
        Invoke-RiboTranCargo build --release --locked -p ribotran
    } finally {
        $env:RIBOTRAN_RELEASE_PAGE = $previousPage
    }
    $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
    $binary = (Resolve-Path (Join-Path $target 'release/ribotran.exe')).Path
    $versionText = & $binary --version
    if ($LASTEXITCODE -or $versionText -notmatch '^ribotran (\d+\.\d+\.\d+)$') { throw 'Version check failed' }
    $version = $Matches[1]
    $stage = New-Item -ItemType Directory -Path (Join-Path $work.FullName 'app')
    Copy-Item -Path $binary,LICENSE,NOTICE -Destination $stage.FullName
    # The repository README references images and guides outside the ZIP.
    Copy-Item -LiteralPath 'packaging/windows/README.md' -Destination $stage.FullName
    $exe = Join-Path $stage.FullName ribotran.exe
    Test-PackagePrivacy $exe
    $suffix = '-local'
    if ($Mode -eq 'public') {
        & $signing.Tool sign /sha1 $signing.Thumbprint /fd SHA256 /tr $signing.Timestamp /td SHA256 $exe
        if ($LASTEXITCODE -ne 0) { throw 'Windows signing or timestamp request failed.' }
        Test-RiboTranSignature $exe $signing
        Test-PackagePrivacy $exe
        $suffix = ''
    }
    $dist = New-Item -ItemType Directory -Force build/dist
    $zip = "RiboTran-$version-Windows-x64$suffix.zip"
    $path = Join-Path $dist.FullName $zip
    Compress-Archive -Path "$($stage.FullName)/*" -DestinationPath $path -Force
    Expand-Archive -Path $path -DestinationPath "$($stage.FullName)/verify"
    if ((Get-FileHash $exe).Hash -ne (Get-FileHash "$($stage.FullName)/verify/ribotran.exe").Hash) {
        throw 'Archive verification failed'
    }
    Test-PackagePrivacy "$($stage.FullName)/verify/ribotran.exe"
    if ($Mode -eq 'public') { Test-RiboTranSignature "$($stage.FullName)/verify/ribotran.exe" $signing }
    # macOS shasum treats a CR in a Windows line ending as part of the filename.
    $checksum = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash
    [IO.File]::WriteAllText("$path.sha256", "$checksum  $zip`n", [Text.Encoding]::ASCII)
    Write-Output $path
} finally {
    Remove-Item -LiteralPath $work.FullName -Recurse -Force
}
