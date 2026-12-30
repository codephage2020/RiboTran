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

function Test-FloatingPanel([string]$Exe) {
    Add-Type -AssemblyName System.Drawing, System.Windows.Forms
    if (-not ('RiboTranPanelProbe' -as [type])) {
        Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;

public static class RiboTranPanelProbe {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT {
        public int Left;
        public int Top;
        public int Right;
        public int Bottom;
    }

    private delegate bool EnumWindowsProc(IntPtr hwnd, IntPtr value);

    [DllImport("user32.dll")]
    private static extern bool EnumWindows(EnumWindowsProc callback, IntPtr value);

    [DllImport("user32.dll")]
    private static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint processId);

    [DllImport("user32.dll")]
    private static extern bool IsWindowVisible(IntPtr hwnd);

    [DllImport("user32.dll", EntryPoint = "GetWindowLongPtrW")]
    private static extern IntPtr GetWindowLongPtr(IntPtr hwnd, int index);

    [DllImport("user32.dll")]
    private static extern bool GetWindowRect(IntPtr hwnd, out RECT rect);

    [DllImport("user32.dll")]
    private static extern bool SetWindowPos(
        IntPtr hwnd, IntPtr after, int x, int y, int width, int height, uint flags);

    public static RECT Rect(IntPtr hwnd) {
        RECT rect;
        if (!GetWindowRect(hwnd, out rect)) throw new InvalidOperationException("GetWindowRect failed.");
        return rect;
    }

    public static IntPtr FindPanel(int processId) {
        IntPtr best = IntPtr.Zero;
        long bestArea = 0;
        EnumWindows(delegate(IntPtr hwnd, IntPtr value) {
            uint owner;
            GetWindowThreadProcessId(hwnd, out owner);
            if (owner != processId || !IsWindowVisible(hwnd)) return true;
            long style = GetWindowLongPtr(hwnd, -20).ToInt64();
            if ((style & 0x80) == 0) return true;
            RECT rect;
            if (!GetWindowRect(hwnd, out rect)) return true;
            long width = rect.Right - rect.Left;
            long height = rect.Bottom - rect.Top;
            long area = width * height;
            if (width >= 240 && width <= 1000 && height >= 50 && height <= 900 && area > bestArea) {
                best = hwnd;
                bestArea = area;
            }
            return true;
        }, IntPtr.Zero);
        return best;
    }

    public static void MoveTopmost(IntPtr hwnd, int x, int y) {
        if (!SetWindowPos(hwnd, new IntPtr(-1), x, y, 0, 0, 0x001 | 0x010 | 0x040)) {
            throw new InvalidOperationException("SetWindowPos(TOPMOST) failed.");
        }
        if (!SetWindowPos(hwnd, IntPtr.Zero, x, y, 0, 0, 0x001 | 0x010 | 0x040)) {
            throw new InvalidOperationException("SetWindowPos(TOP) failed.");
        }
    }

    public static void PlaceBelow(IntPtr hwnd, IntPtr after, int x, int y, int width, int height) {
        if (!SetWindowPos(hwnd, after, x, y, width, height, 0x010 | 0x040)) {
            throw new InvalidOperationException("SetWindowPos(PlaceBelow) failed.");
        }
    }
}
'@
    }

    $temp = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid()))
    $form = $null
    $bitmap = $null
    $process = $null
    try {
        $configDir = Join-Path $temp.FullName 'config'
        New-Item -ItemType Directory -Path (Join-Path $configDir 'RiboTran') -Force | Out-Null
        $config = Join-Path $configDir 'RiboTran\config.json'
        $myLanguage = -join ([char[]](0x7B80, 0x4F53, 0x4E2D, 0x6587))
        $settings = @{
            translate_service = 'ecdict'
            my_language = $myLanguage
            foreign_language = 'English'
            selection_bar = $false
            clipboard_monitor = $false
            server_enabled = $false
            check_updates = $false
            launch_at_login = $false
            shortcut = $null
            capture_shortcut = $null
            layer_shortcut = $null
            improvement_shortcut = $null
        } | ConvertTo-Json
        [IO.File]::WriteAllText($config, $settings, (New-Object Text.UTF8Encoding($false)))

        $form = New-Object System.Windows.Forms.Form
        $form.FormBorderStyle = 'None'
        $form.StartPosition = 'Manual'
        $form.ShowInTaskbar = $false
        $form.TopMost = $true
        $form.BackColor = [Drawing.Color]::White
        $work = [Windows.Forms.Screen]::PrimaryScreen.WorkingArea
        $form.Bounds = $work
        $form.Show()
        $form.Refresh()
        [Windows.Forms.Application]::DoEvents()

        $start = New-Object Diagnostics.ProcessStartInfo
        $start.FileName = $Exe
        $start.WorkingDirectory = Split-Path -Parent $Exe
        $start.UseShellExecute = $false
        foreach ($name in @($start.EnvironmentVariables.Keys)) {
            if ($name -like 'RIBOTRAN_*') { $start.EnvironmentVariables.Remove($name) }
        }
        $start.EnvironmentVariables['RIBOTRAN_CONFIG_DIR'] = $configDir
        $start.EnvironmentVariables['RIBOTRAN_SUBMIT'] = 'apple'
        $process = [Diagnostics.Process]::Start($start)
        if ($null -eq $process) { throw 'Could not launch the packaged RiboTran UI.' }

        $panel = [IntPtr]::Zero
        $deadline = [DateTime]::UtcNow.AddSeconds(45)
        while ([DateTime]::UtcNow -lt $deadline -and $panel -eq [IntPtr]::Zero) {
            if ($process.HasExited) { throw 'RiboTran exited before opening the translation panel.' }
            $panel = [RiboTranPanelProbe]::FindPanel($process.Id)
            [Windows.Forms.Application]::DoEvents()
            if ($panel -eq [IntPtr]::Zero) { Start-Sleep -Milliseconds 100 }
        }
        if ($panel -eq [IntPtr]::Zero) { throw 'The packaged translation panel did not become visible.' }

        # Let the offline dictionary result settle, then center the panel over a pure-white
        # window. Pixels beyond the rounded panel must remain identical to that background.
        Start-Sleep -Milliseconds 1800
        [Windows.Forms.Application]::DoEvents()
        $rect = [RiboTranPanelProbe]::Rect($panel)
        [int]$panelLeft = $rect.Left
        [int]$panelTop = $rect.Top
        [int]$panelRight = $rect.Right
        [int]$panelBottom = $rect.Bottom
        [int]$panelWidth = $panelRight - $panelLeft
        [int]$panelHeight = $panelBottom - $panelTop
        [int]$workLeft = $work.Left
        [int]$workTop = $work.Top
        [int]$workRight = $work.Right
        [int]$workBottom = $work.Bottom
        [int]$workWidth = $work.Width
        [int]$workHeight = $work.Height
        [int]$x = $workLeft + [Math]::Max(32, [Math]::Floor(($workWidth - $panelWidth) / 2))
        [int]$y = $workTop + [Math]::Max(32, [Math]::Floor(($workHeight - $panelHeight) / 2))
        [RiboTranPanelProbe]::MoveTopmost($panel, $x, $y)
        [RiboTranPanelProbe]::PlaceBelow($form.Handle, $panel, $workLeft, $workTop, $workWidth, $workHeight)
        $form.Refresh()
        Start-Sleep -Milliseconds 800
        [Windows.Forms.Application]::DoEvents()
        $rect = [RiboTranPanelProbe]::Rect($panel)
        [int]$panelLeft = $rect.Left
        [int]$panelTop = $rect.Top
        [int]$panelRight = $rect.Right
        [int]$panelBottom = $rect.Bottom

        [int]$margin = 72
        [int]$captureX = [Math]::Max($workLeft, $panelLeft - $margin)
        [int]$captureY = [Math]::Max($workTop, $panelTop - $margin)
        [int]$right = [Math]::Min($workRight, $panelRight + $margin)
        [int]$bottom = [Math]::Min($workBottom, $panelBottom + $margin)
        [int]$captureWidth = $right - $captureX
        [int]$captureHeight = $bottom - $captureY
        if ($captureWidth -lt $panelWidth + 96 -or $captureHeight -lt $panelHeight + 96) {
            throw 'The panel is too close to the desktop edge for a controlled capture.'
        }
        $bitmap = New-Object Drawing.Bitmap $captureWidth, $captureHeight
        $graphics = [Drawing.Graphics]::FromImage($bitmap)
        $graphics.CopyFromScreen($captureX, $captureY, 0, 0, $bitmap.Size)
        $graphics.Dispose()

        function Luma([int]$px, [int]$py) {
            $color = $bitmap.GetPixel($px, $py)
            return [double](0.2126 * $color.R + 0.7152 * $color.G + 0.0722 * $color.B)
        }

        [double]$background = Luma 3 3
        $backgroundSamples = @(
            [Drawing.Point]::new(3, ($captureHeight - 4)),
            [Drawing.Point]::new(($captureWidth - 4), 3),
            [Drawing.Point]::new(($captureWidth - 4), ($captureHeight - 4))
        )
        $cornerLumas = @($background) + ($backgroundSamples | ForEach-Object { Luma $_.X $_.Y })
        foreach ($sampleLuma in $cornerLumas) {
            if ([Math]::Abs([double]$sampleLuma - $background) -gt 3) {
                $detail = ($cornerLumas | ForEach-Object { '{0:N1}' -f $_ }) -join ', '
                throw "The interactive desktop did not produce a uniform controlled background (corner lumas: $detail)."
            }
        }
        if ($background -lt 245) {
            $detail = ($cornerLumas | ForEach-Object { '{0:N1}' -f $_ }) -join ', '
            throw "The controlled white window was not visible in the desktop capture (corner lumas: $detail)."
        }

        [int]$left = $panelLeft - $captureX
        [int]$top = $panelTop - $captureY
        [int]$right = $panelRight - $captureX
        [int]$bottom = $panelBottom - $captureY
        $inside = @(
            [Drawing.Point]::new(($left + 2), ($top + 2)),
            [Drawing.Point]::new(($right - 3), ($top + 2)),
            [Drawing.Point]::new(($left + 2), ($bottom - 3)),
            [Drawing.Point]::new(($right - 3), ($bottom - 3))
        )
        $outside = @(
            [Drawing.Point]::new(($left - 4), ($top - 4)),
            [Drawing.Point]::new(($right + 3), ($top - 4)),
            [Drawing.Point]::new(($left - 4), ($bottom + 3)),
            [Drawing.Point]::new(($right + 3), ($bottom + 3))
        )
        $edges = @(
            [Drawing.Point]::new([Math]::Floor(($left + $right) / 2), ($top - 10)),
            [Drawing.Point]::new([Math]::Floor(($left + $right) / 2), ($bottom + 9)),
            [Drawing.Point]::new(($left - 10), [Math]::Floor(($top + $bottom) / 2)),
            [Drawing.Point]::new(($right + 9), [Math]::Floor(($top + $bottom) / 2))
        )

        function MaxDarkening([Drawing.Point[]]$Points) {
            [double]$maximum = 0
            foreach ($point in $Points) {
                [double]$delta = $background - [double](Luma $point.X $point.Y)
                if ($delta -gt $maximum) { $maximum = $delta }
            }
            return $maximum
        }

        [double]$insideDelta = MaxDarkening $inside
        [double]$cornerDelta = MaxDarkening $outside
        [double]$edgeDelta = MaxDarkening $edges

        # A rounded panel is transparent at the four pixels just inside its bounding
        # rectangle. A square native shadow darkens both those pixels and the outside
        # diagonal corners even though a normal rounded edge shadow fades there.
        if ($insideDelta -gt 12 -or ($cornerDelta -gt 18 -and $cornerDelta -ge $edgeDelta * 0.7)) {
            throw ("Square floating-panel shadow detected: inside corner {0:N1}, outer corner {1:N1}, edge {2:N1}." -f
                $insideDelta, $cornerDelta, $edgeDelta)
        }
        Write-Report ("Windows floating panel: rounded transparency passed (inside {0:N1}, outer corner {1:N1}, edge {2:N1})." -f
            $insideDelta, $cornerDelta, $edgeDelta)
    } finally {
        if ($null -ne $process -and !$process.HasExited) {
            Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
            $process.WaitForExit(5000) | Out-Null
        }
        if ($null -ne $bitmap) { $bitmap.Dispose() }
        if ($null -ne $form) {
            $form.Close()
            $form.Dispose()
        }
        Remove-Item -LiteralPath $temp.FullName -Recurse -Force -ErrorAction SilentlyContinue
    }
}

function Test-PortableApp([string]$Zip, [string]$Version) {
    $dir = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid()))
    try {
        Expand-Archive -LiteralPath $Zip -DestinationPath $dir.FullName
        $files = (Get-ChildItem -LiteralPath $dir.FullName -Force | Sort-Object Name).Name
        if (($files -join ',') -ne 'LICENSE,NOTICE,README.md,ribotran.exe') { throw 'Unexpected ZIP contents.' }
        foreach ($name in 'LICENSE','NOTICE','README.md') {
            $source = if ($name -eq 'README.md') { 'packaging/windows/README.md' } else { $name }
            if ((Get-FileHash -LiteralPath (Join-Path $dir.FullName $name)).Hash -ne (Get-FileHash -LiteralPath $source).Hash) {
                throw "Incorrect $name in Windows ZIP."
            }
        }
        $exe = Join-Path $dir.FullName 'ribotran.exe'
        $actual = & $exe --version
        if ($LASTEXITCODE -ne 0 -or $actual -ne "ribotran $Version") { throw 'Incorrect packaged version.' }

        # Render a private sample and feed that exact PNG to the system OCR engine.
        # These CLI commands leave the user's preferences, hotkeys and clipboard alone.
        $png = Join-Path $dir.FullName 'sample.png'
        $result = & $exe --json card --source 'Windows translation 12345' --result 'Hello world 67890' --out $png
        if ($LASTEXITCODE -ne 0) { throw "Card rendering failed: $result" }
        $card = $result | Out-String | ConvertFrom-Json
        if ($card.width -le 0 -or $card.height -le 0 -or $card.png_bytes -ne (Get-Item -LiteralPath $png).Length) {
            throw 'Invalid card dimensions or byte count.'
        }
        $result = & $exe --json ocr $png
        if ($LASTEXITCODE -ne 0) { throw "Windows OCR failed. Check the installed OCR language packs. $result" }
        $ocr = $result | Out-String | ConvertFrom-Json
        if (($ocr.text -replace '\s','') -notmatch '12345|67890') { throw 'Windows OCR did not recognize the card.' }
        try {
            Test-FloatingPanel $exe
        } catch {
            $line = $_.InvocationInfo.ScriptLineNumber
            throw "Floating-panel verification failed at script line ${line}: $($_.Exception.Message)"
        }
        Write-Report "$actual - portable EXE, PNG card, Windows OCR and floating panel passed."
    } finally {
        Remove-Item -LiteralPath $dir.FullName -Recurse -Force
    }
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
        Save-VerifiedBuild $zips[0]
    }
}
