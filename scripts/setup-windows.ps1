# Use a dedicated Windows account and a reviewed checkout of RiboTran.
# The local ZIP is optional. Its digest is checked before extraction either way.
[CmdletBinding()]
param(
    [string]$RunnerArchive,
    [SecureString]$RegistrationToken,
    [switch]$PrepareOnly
)

$ErrorActionPreference = 'Stop'
$repo = 'codephage2020/RiboTran'
$url = "https://github.com/$repo"
$name = 'ribotran-windows'
$base = Join-Path $env:LOCALAPPDATA 'RiboTran-CI'
$runner = Join-Path $base 'runner'
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
if (([Security.Principal.WindowsPrincipal]$identity).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Run setup from a non-elevated terminal.'
}
if ($env:PROCESSOR_ARCHITECTURE -ne 'AMD64') { throw 'Use 64-bit Windows x64.' }
foreach ($tool in 'git','rustup','cargo') {
    Get-Command $tool -CommandType Application -ErrorAction Stop | Out-Null
}
$toolchain = 'stable-x86_64-pc-windows-msvc'
$installed = rustup toolchain list
if ($LASTEXITCODE -ne 0 -or !($installed -match "^$toolchain\b")) {
    throw "Install the x64 MSVC toolchain with rustup toolchain install $toolchain --profile minimal"
}
$components = rustup component list --toolchain $toolchain --installed
if ($LASTEXITCODE -ne 0) { throw 'Cannot inspect the installed Rust components.' }
if (!($components -match '^rustfmt-') -or !($components -match '^clippy-')) {
    rustup component add --toolchain $toolchain rustfmt clippy
    if ($LASTEXITCODE -ne 0) { throw 'Install rustfmt and clippy with rustup.' }
}
New-Item -ItemType Directory -Path $base -Force | Out-Null
if (!(Test-Path -LiteralPath $runner)) {
    $version = '2.339.1'
    $digest = 'f9db00513c1fd98332b2a58c3a4ddc9598074e90f729f465c71a3057048ec54d'
    $stage = New-Item -ItemType Directory -Path (Join-Path $base ([guid]::NewGuid()))
    try {
        if (!$RunnerArchive) {
            $file = "actions-runner-win-x64-$version.zip"
            $RunnerArchive = Join-Path $stage.FullName $file
            Invoke-WebRequest -UseBasicParsing -Uri "https://github.com/actions/runner/releases/download/v$version/$file" -OutFile $RunnerArchive
        }
        if ((Get-FileHash -LiteralPath $RunnerArchive -Algorithm SHA256).Hash -ne $digest) {
            throw 'Invalid GitHub Actions runner archive.'
        }
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $archive = (Resolve-Path -LiteralPath $RunnerArchive).Path
        $extracted = Join-Path $stage.FullName 'runner'
        [IO.Compression.ZipFile]::ExtractToDirectory($archive, $extracted)
        Move-Item -LiteralPath $extracted -Destination $runner
    } finally {
        Remove-Item -LiteralPath $stage.FullName -Recurse -Force
    }
}
$listener = Join-Path $runner 'bin\Runner.Listener.exe'
& $listener --version
if ($LASTEXITCODE -ne 0) { throw 'Cannot start GitHub Actions runner.' }
if ($PrepareOnly) { return }

$guard = Join-Path $PSScriptRoot 'runner-guard.cjs'
if (!(Test-Path -LiteralPath $guard) -or !(Test-Path -LiteralPath (Join-Path $PSScriptRoot '..\.github\workflows\release.yml'))) {
    throw 'Run setup from the reviewed repository checkout.'
}
if (Get-Process -Name Runner.Listener -ErrorAction SilentlyContinue | Where-Object Path -eq $listener) {
    throw 'Wait for this runner to be idle, stop its run.cmd window and retry.'
}
$settings = Join-Path $runner '.runner'
if (!(Test-Path -LiteralPath $settings)) {
    if (!$RegistrationToken) {
        Write-Host "Get a temporary registration token at $url/settings/actions/runners/new"
        $RegistrationToken = Read-Host 'Registration token' -AsSecureString
    }
    if ($RegistrationToken.Length -eq 0) { throw 'Missing registration token.' }
    # The official runner reads secret inputs from the environment and masks them.
    # Keep the token out of process arguments and remove it before starting jobs.
    try {
        $env:ACTIONS_RUNNER_INPUT_TOKEN = [Net.NetworkCredential]::new('', $RegistrationToken).Password
        & "$runner\config.cmd" --unattended --url $url --name $name --labels $name --work _work
        if ($LASTEXITCODE -ne 0) { throw 'Runner registration failed.' }
    } finally {
        Remove-Item Env:ACTIONS_RUNNER_INPUT_TOKEN -ErrorAction SilentlyContinue
    }
}
$registered = Get-Content -LiteralPath $settings -Raw | ConvertFrom-Json
if ($registered.agentName -ne $name -or $registered.gitHubUrl -ne $url) {
    throw 'This runner belongs to another repository or has a different name.'
}
& (Join-Path $runner 'externals\node24\bin\node.exe') $guard --install-local
if ($LASTEXITCODE -ne 0) { throw 'Local runner policy setup failed.' }

# Start the official launcher at sign-in, with this user's ordinary permissions.
$launcher = Join-Path $runner 'run.cmd'
$linkPath = Join-Path ([Environment]::GetFolderPath('Startup')) 'RiboTran GitHub Runner.lnk'
$shortcut = (New-Object -ComObject WScript.Shell).CreateShortcut($linkPath)
if ((Test-Path -LiteralPath $linkPath) -and $shortcut.TargetPath -ne $launcher) {
    throw "A different program already uses $linkPath"
}
$shortcut.TargetPath = $launcher
$shortcut.Arguments = ''
$shortcut.WorkingDirectory = $runner
$shortcut.WindowStyle = 7
$shortcut.Description = "GitHub Actions runner for $repo"
$shortcut.Save()
if (!(Get-Process -Name Runner.Listener -ErrorAction SilentlyContinue | Where-Object Path -eq $listener)) {
    Start-Process -FilePath $launcher -WorkingDirectory $runner -WindowStyle Minimized
}
Write-Host "Check $name at $url/settings/actions/runners"
