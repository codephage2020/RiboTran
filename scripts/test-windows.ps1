# Exercise a locally built ZIP on Windows PowerShell 5.1 or PowerShell 7.
# Run in a logged-in, unlocked x64 session. Only the last check opens a window.
param([Parameter(Mandatory)][string]$Zip)
$ErrorActionPreference = 'Stop'
if ($env:OS -ne 'Windows_NT' -or $env:PROCESSOR_ARCHITECTURE -ne 'AMD64' -or
    ![Environment]::UserInteractive) {
    throw 'Use an interactive Windows x64 desktop.'
}

function New-TestProfile([string]$Directory) {
    $config = Join-Path $Directory 'RiboTran'
    New-Item -ItemType Directory -Path $config -Force | Out-Null
    $myLanguage = -join ([char[]](0x7B80, 0x4F53, 0x4E2D, 0x6587))
    $term = -join ([char[]](0x6D4B, 0x8BD5, 0x4E91, 0x96C0))
    $settings = @{
        my_language = $myLanguage
        foreign_language = 'English'
        model = @{ auth = 'none' }
        translate_service = 'qwen3-small'
        dictionary_service = 'ecdict'
        glossary = @(@{ source = 'CloudLark'; translation = $term; to = 'zh' })
        local_only = $true
        selection_bar = $false
        clipboard_monitor = $false
        server_enabled = $false
        check_updates = $false
        launch_at_login = $false
        shortcut = $null
        capture_shortcut = $null
        layer_shortcut = $null
        improvement_shortcut = $null
    } | ConvertTo-Json -Depth 5
    [IO.File]::WriteAllText((Join-Path $config 'config.json'), $settings, [Text.UTF8Encoding]::new($false))
    return $term
}

function New-TestStartInfo([string]$Exe, [string]$ProfileDir) {
    $start = [Diagnostics.ProcessStartInfo]::new()
    $start.FileName = $Exe
    $start.WorkingDirectory = Split-Path -Parent $Exe
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    foreach ($name in @($start.EnvironmentVariables.Keys)) {
        if ($name -like 'RIBOTRAN_*') { $start.EnvironmentVariables.Remove($name) }
    }
    $start.EnvironmentVariables['RIBOTRAN_CONFIG_DIR'] = $ProfileDir
    $start.EnvironmentVariables['TEMP'] = $ProfileDir
    $start.EnvironmentVariables['TMP'] = $ProfileDir
    return $start
}

function Stop-TestProcess([Diagnostics.Process]$Process) {
    if ($null -eq $Process) { return }
    try {
        if (!$Process.HasExited) {
            # Keep the live process handle while terminating any helper it launched (e.g. SAPI).
            if ($PSVersionTable.PSVersion.Major -ge 7) {
                $Process.Kill($true)
            } else {
                & "$env:SystemRoot\System32\taskkill.exe" /PID $Process.Id /T /F | Out-Null
                if (!$Process.HasExited) { $Process.Kill() }
            }
            if (!$Process.WaitForExit(5000)) { throw 'Could not stop the test process.' }
        }
    } finally {
        $Process.Dispose()
    }
}

function Invoke-TestCli([Diagnostics.ProcessStartInfo]$Start, [string[]]$Arguments, [int]$Expected = 0) {
    # Only literal fixture arguments and full file names, never shell input.
    $quoted = foreach ($arg in $Arguments) {
        if ($arg.Contains('"') -or $arg.EndsWith('\')) { throw 'Unsupported test argument.' }
        '"' + $arg + '"'
    }
    $Start.Arguments = $quoted -join ' '
    $Start.RedirectStandardInput = $true
    $Start.RedirectStandardOutput = $true
    $Start.RedirectStandardError = $true
    $Start.StandardOutputEncoding = [Text.Encoding]::UTF8
    $process = [Diagnostics.Process]::Start($Start)
    try {
        $process.StandardInput.Close()
        $output = $process.StandardOutput.ReadToEndAsync()
        $errors = $process.StandardError.ReadToEndAsync()
        $label = $Arguments[0..([Math]::Min(1, $Arguments.Count - 1))] -join ' '
        if (!$process.WaitForExit(45000) -or !$output.Wait(5000) -or !$errors.Wait(5000)) {
            throw "$label timed out."
        }
        if ($process.ExitCode -ne $Expected) {
            throw "$label returned $($process.ExitCode), expected $Expected. Check the installed OCR and speech language packs for media tests."
        }
        if ($Arguments[0] -eq '--json') { return ($output.Result | ConvertFrom-Json) }
        return $output.Result.Trim()
    } finally {
        Stop-TestProcess $process
    }
}

function Test-PortableCli([string]$Exe, [string]$ProfileDir, [string]$Version) {
    $term = New-TestProfile $ProfileDir
    $start = New-TestStartInfo $Exe $ProfileDir
    $actual = Invoke-TestCli $start @('--version')
    if ($actual -cne "ribotran $Version") { throw 'Incorrect packaged version.' }
    $services = Invoke-TestCli $start @('--json', 'services')
    if (!$services.local_only -or $services.lookup_default -ne 'ecdict' -or $services.can_collect -or
        (($services | ConvertTo-Json -Depth 10) -match 'CloudLark')) {
        throw 'Expected local-only service discovery with private glossary entries hidden.'
    }
    $check = Invoke-TestCli $start @('--json', 'check') 69
    if ($check.ok -ne $false -or $check.elapsed_ms -ne 0 -or
        (Test-Path -LiteralPath (Join-Path $ProfileDir 'RiboTran/check.json'))) {
        throw 'Local-only mode failed to block model validation.'
    }
    $lookup = Invoke-TestCli $start @('--json', 'lookup', '--to', 'zh', 'code review')
    $expected = -join ([char[]](0x4EE3, 0x7801, 0x5BA1, 0x67E5))
    if ($lookup.service -ne 'ecdict' -or $lookup.text -notmatch $expected) {
        throw 'Offline workplace dictionary failed.'
    }
    $personal = Invoke-TestCli $start @('--json', 'lookup', '--to', 'zh', 'CloudLark')
    if ($personal.service -ne 'glossary' -or $personal.text -cne $term) {
        throw 'Personal terminology failed.'
    }
    $reply = Invoke-TestCli $start @('--json', 'reply', 'accept', '--source', 'Can you join us on Friday at noon?', '--to', 'en', '--local-only')
    if ($reply.service -ne 'preset' -or $reply.text -notmatch 'join') { throw 'Offline reply failed.' }

    # Unicode paths with spaces, CRLF and inline code exercise the packaged document path.
    $source = Join-Path $ProfileDir "$term input.md"
    $translated = Join-Path $ProfileDir "$term output.md"
    $newline = [Environment]::NewLine
    $suffix = $newline + $newline + '`CloudLark`' + $newline
    [IO.File]::WriteAllText($source, ('# CloudLark' + $suffix), [Text.UTF8Encoding]::new($false))
    $original = (Get-FileHash -LiteralPath $source).Hash
    $command = @('--json', 'document', $source, '--to', 'zh', '--local-only', '--out', $translated)
    $export = Invoke-TestCli $start $command
    if ($export.segments -ne 1 -or [IO.File]::ReadAllText($translated) -cne ('# ' + $term + $suffix)) {
        throw 'Markdown glossary, code or line endings changed.'
    }
    $first = (Get-FileHash -LiteralPath $translated).Hash
    $collision = Invoke-TestCli $start $command 74
    if (!$collision.error -or (Get-FileHash -LiteralPath $source).Hash -ne $original -or
        (Get-FileHash -LiteralPath $translated).Hash -ne $first) {
        throw 'Document overwrite protection failed.'
    }

    $png = Join-Path $ProfileDir 'sample.png'
    $card = Invoke-TestCli $start @('--json', 'card', '--source', 'Windows translation 12345', '--result', 'Hello world 67890', '--out', $png)
    if ($card.width -le 0 -or $card.height -le 0 -or $card.png_bytes -ne (Get-Item -LiteralPath $png).Length) {
        throw 'Invalid card dimensions or byte count.'
    }
    $ocr = Invoke-TestCli $start @('--json', 'ocr', '--local-only', '--service', 'system', $png)
    if (($ocr.text -replace '\s','') -notmatch '12345|67890') { throw 'System OCR did not recognize the card.' }
    $wav = Join-Path $ProfileDir 'speech.wav'
    $speech = Invoke-TestCli $start @('--json', 'tts', 'Hello world.', '--service', 'system', '--lang', 'en', '--local-only', '--out', $wav)
    $audio = [IO.File]::ReadAllBytes($wav)
    if ($audio.Length -le 44 -or [Text.Encoding]::ASCII.GetString($audio, 0, 4) -cne 'RIFF' -or
        [Text.Encoding]::ASCII.GetString($audio, 8, 4) -cne 'WAVE' -or $speech.bytes -ne $audio.Length) {
        throw 'Invalid system speech output.'
    }
    Write-Host "$actual - isolated defaults, local policy, glossary, lookup, reply, protected Markdown export, PNG, OCR and WAV passed."
}

function Test-FloatingPanel([string]$Exe, [string]$ProfileDir) {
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

    $form = $null
    $bitmap = $null
    $process = $null
    try {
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

        $start = New-TestStartInfo $Exe $ProfileDir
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
        try {
            $graphics.CopyFromScreen($captureX, $captureY, 0, 0, $bitmap.Size)
        } finally {
            $graphics.Dispose()
        }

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
        # Uniform white is also what a missing, invisible or crashed panel looks like.
        $visible = 0
        for ($py = $top + 6; $py -lt $bottom - 6 -and $visible -lt 12; $py += 4) {
            for ($px = $left + 6; $px -lt $right - 6 -and $visible -lt 12; $px += 4) {
                if ((Luma $px $py) -lt 190) { $visible += 1 }
            }
        }
        if ($process.HasExited -or $visible -lt 12) { throw 'The packaged panel has no visible content.' }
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
        Write-Host ("Windows floating panel: rounded transparency passed (inside {0:N1}, outer corner {1:N1}, edge {2:N1})." -f
            $insideDelta, $cornerDelta, $edgeDelta)
    } finally {
        try {
            Stop-TestProcess $process
        } finally {
            if ($null -ne $bitmap) { $bitmap.Dispose() }
            if ($null -ne $form) {
                $form.Close()
                $form.Dispose()
            }
        }
    }
}

function Test-PortableApp([string]$Path) {
    $root = Split-Path -Parent $PSScriptRoot
    $file = Get-Item -LiteralPath $Path -ErrorAction Stop
    if ($file.Name -cnotmatch '^RiboTran-(\d+\.\d+\.\d+)-Windows-x64(-local)?\.zip$') {
        throw 'Expected a RiboTran Windows x64 ZIP.'
    }
    $version = $Matches[1]
    $signed = !$Matches[2]
    $manifest = [IO.File]::ReadAllText((Join-Path $root 'Cargo.toml'))
    if ($manifest -cnotmatch '(?m)^version = "(\d+\.\d+\.\d+)"\s*$' -or $Matches[1] -cne $version) {
        throw 'The Windows ZIP version must match the workspace.'
    }
    $digest = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash
    $sidecar = [IO.File]::ReadAllText($file.FullName + '.sha256')
    if ($sidecar -ne ($digest + '  ' + $file.Name + [char]10)) { throw 'ZIP checksum mismatch.' }

    # Validate the exact member list before extracting the archive.
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $archive = [IO.Compression.ZipFile]::OpenRead($file.FullName)
    try {
        $names = @($archive.Entries | ForEach-Object { $_.FullName } | Sort-Object)
        if (($names -join ',') -cne 'LICENSE,NOTICE,README.md,ribotran.exe') {
            throw 'Unexpected ZIP contents.'
        }
    } finally {
        $archive.Dispose()
    }
    $dir = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid()))
    try {
        [IO.Compression.ZipFile]::ExtractToDirectory($file.FullName, $dir.FullName)
        foreach ($name in 'LICENSE','NOTICE','README.md') {
            $source = if ($name -eq 'README.md') { 'packaging/windows/README.md' } else { $name }
            $actual = Get-FileHash -LiteralPath (Join-Path $dir.FullName $name)
            if ($actual.Hash -ne (Get-FileHash -LiteralPath (Join-Path $root $source)).Hash) {
                throw "Incorrect $name in Windows ZIP."
            }
        }
        $exe = Join-Path $dir.FullName 'ribotran.exe'
        if ($signed) {
            $signature = Get-AuthenticodeSignature -LiteralPath $exe
            if ($signature.Status -ne 'Valid' -or $signature.SignatureType -ne 'Authenticode' -or
                !$signature.TimeStamperCertificate) {
                throw 'Expected a trusted, timestamped Windows executable.'
            }
        }
        $profileDir = Join-Path $dir.FullName 'test profile'
        Test-PortableCli $exe $profileDir $version
        Test-FloatingPanel $exe $profileDir
    } finally {
        Remove-Item -LiteralPath $dir.FullName -Recurse -Force
    }
}

Test-PortableApp $Zip
