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
        }
        if (!$Process.WaitForExit(5000)) { throw 'Could not stop the test process.' }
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
    # This legacy profile omits recognize_service. Keep its native preference
    # and verify that an explicit Rapid override reads both sides of the card.
    $selected = @($services.ocr | Where-Object { $_.default })
    if ($selected.Count -ne 1 -or $selected[0].id -cne 'system') { throw 'Legacy OCR preference changed.' }
    $numbers = '(?<!\d)12345(?!\d).*(?<!\d)67890(?!\d)'
    $native = Invoke-TestCli $start @('--json', 'ocr', '--local-only', $png)
    if ([string]::IsNullOrWhiteSpace($native.text)) { throw 'Empty system OCR response.' }
    if (($native.text -replace '\s','') -notmatch $numbers) {
        Write-Warning 'System OCR missed one or both card numbers.' -WarningAction Continue
    }
    $ocr = Invoke-TestCli $start @('--json', 'ocr', '--local-only', '--service', 'rapid', $png)
    if (($ocr.text -replace '\s','') -notmatch $numbers) { throw 'Rapid OCR missed card numbers.' }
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
        public int Width { get { return Right - Left; } }
        public int Height { get { return Bottom - Top; } }
        public RECT(int x, int y, int width, int height) {
            Left = x; Top = y; Right = x + width; Bottom = y + height;
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct POINT { public int X, Y; }

    [DllImport("kernel32.dll")]
    private static extern uint GetCurrentThreadId();
    [DllImport("user32.dll")]
    private static extern IntPtr GetThreadDesktop(uint thread);
    [DllImport("user32.dll")]
    private static extern bool GetUserObjectInformationW(IntPtr desktop, int index, out int value, int size, IntPtr needed);
    [DllImport("user32.dll")]
    private static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    [DllImport("user32.dll")]
    private static extern uint GetDpiForWindow(IntPtr hwnd);
    [DllImport("user32.dll")]
    private static extern bool SystemParametersInfoW(uint action, uint param, out RECT rect, uint flags);
    [DllImport("user32.dll")]
    private static extern IntPtr WindowFromPoint(POINT point);
    [DllImport("user32.dll")]
    private static extern IntPtr GetAncestor(IntPtr hwnd, uint flags);
    [DllImport("dwmapi.dll", PreserveSig = false)]
    public static extern void DwmFlush();

    public static void RequireInputDesktop() {
        int active;
        IntPtr desktop = GetThreadDesktop(GetCurrentThreadId());
        if (desktop == IntPtr.Zero || !GetUserObjectInformationW(desktop, 6, out active, 4, IntPtr.Zero) || active == 0)
            throw new InvalidOperationException("Panel test requires an unlocked input desktop (UOI_IO).");
    }

    public static IntPtr SetDpi(IntPtr context) {
        IntPtr previous = SetThreadDpiAwarenessContext(context);
        if (previous == IntPtr.Zero) throw new InvalidOperationException("Cannot set the probe thread DPI context.");
        return previous;
    }

    public static RECT WorkArea() {
        RECT area;
        if (!SystemParametersInfoW(0x30, 0, out area, 0)) throw new InvalidOperationException("SPI_GETWORKAREA failed.");
        return area;
    }

    public static double Scale(IntPtr hwnd) {
        uint dpi = GetDpiForWindow(hwnd);
        if (dpi == 0) throw new InvalidOperationException("GetDpiForWindow failed.");
        return dpi / 96.0;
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
            double scale = GetDpiForWindow(hwnd) / 96.0;
            if (scale > 0 && width >= 240 * scale && width <= 1000 * scale &&
                height >= 50 * scale && height <= 900 * scale && area > bestArea) {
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

    private static bool At(IntPtr hwnd, int x, int y) {
        return GetAncestor(WindowFromPoint(new POINT { X = x, Y = y }), 2) == hwnd;
    }

    public static string CaptureIssue(IntPtr form, IntPtr panel, RECT expected, RECT backdrop,
                                      int inset, double scale, double panelScale) {
        RequireInputDesktop();
        if (Scale(form) != scale || Scale(panel) != panelScale) return "DPI changed";
        RECT now = Rect(panel), background = Rect(form);
        if (!now.Equals(expected) || !background.Equals(backdrop)) return "panel or backdrop moved or resized";
        int x = background.Left + inset, y = background.Top + inset;
        int r = background.Right - inset - 1, b = background.Bottom - inset - 1;
        if (x >= now.Left || y >= now.Top || r < now.Right || b < now.Bottom) return "backdrop too small";
        if (!At(form, x, y) || !At(form, r, y) || !At(form, x, b) || !At(form, r, b) ||
            !At(panel, now.Left + now.Width / 2, now.Top + now.Height / 2)) return "panel or backdrop obstructed";
        return null;
    }
}
'@
    }

    $form = $null
    $bitmap = $null
    $process = $null
    $previousDpi = $null
    try {
        [RiboTranPanelProbe]::RequireInputDesktop()
        # Match GetWindowRect, WinForms and CopyFromScreen in physical pixels.
        $previousDpi = [RiboTranPanelProbe]::SetDpi([IntPtr]::new(-4)) # PER_MONITOR_AWARE_V2
        $form = New-Object System.Windows.Forms.Form
        $form.AutoScaleMode = 'None'
        $form.FormBorderStyle = 'None'
        $form.StartPosition = 'Manual'
        $form.ShowInTaskbar = $false
        $form.TopMost = $true
        $form.BackColor = [Drawing.Color]::White
        # Limit the white backing window to the capture, never the whole screen.
        $form.Bounds = [Drawing.Rectangle]::new(0, 0, 1, 1)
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

        function Luma([int]$px, [int]$py) {
            $color = $bitmap.GetPixel($px, $py)
            return [double](0.2126 * $color.R + 0.7152 * $color.G + 0.0722 * $color.B)
        }

        # Retry only the capture setup. A valid frame gets one strict visual check.
        Start-Sleep -Milliseconds 1800
        $controlled = $false
        for ($attempt = 1; $attempt -le 5; $attempt++) {
            [RiboTranPanelProbe]::RequireInputDesktop()
            if ($process.HasExited) { throw 'RiboTran exited before panel capture.' }
            if ($null -ne $bitmap) { $bitmap.Dispose(); $bitmap = $null }
            $work = [RiboTranPanelProbe]::WorkArea()
            $scale = [RiboTranPanelProbe]::Scale($form.Handle)
            $panelScale = [RiboTranPanelProbe]::Scale($panel)
            $label = 'Panel capture {0}/5 at {1:0.##}%' -f $attempt, (100 * $scale)
            $panelSize = [RiboTranPanelProbe]::Rect($panel)
            [int]$spaceX = [Math]::Floor(($work.Width - $panelSize.Width) / 2)
            [int]$spaceY = [Math]::Floor(($work.Height - $panelSize.Height) / 2)
            if ([Math]::Min($spaceX, $spaceY) -lt [Math]::Ceiling(48 * $scale)) {
                throw "$label - insufficient room for 48 DIP on each side."
            }
            [int]$margin = [Math]::Round(72 * $scale)
            $marginX = [Math]::Min($margin, $spaceX)
            $marginY = [Math]::Min($margin, $spaceY)
            # Center, then top left, top right, bottom left and bottom right.
            [int]$x = $work.Left + $spaceX
            [int]$y = $work.Top + $spaceY
            if ($attempt -gt 1) {
                $x = if ($attempt -in 2,4) { $work.Left + $marginX } else { $work.Right - $panelSize.Width - $marginX }
                $y = if ($attempt -in 2,3) { $work.Top + $marginY } else { $work.Bottom - $panelSize.Height - $marginY }
            }
            [int]$captureX = $x - $marginX
            [int]$captureY = $y - $marginY
            [int]$captureWidth = $panelSize.Width + 2 * $marginX
            [int]$captureHeight = $panelSize.Height + 2 * $marginY
            [RiboTranPanelProbe]::MoveTopmost($panel, $x, $y)
            [RiboTranPanelProbe]::PlaceBelow($form.Handle, $panel, $captureX, $captureY, $captureWidth, $captureHeight)
            $form.Refresh()
            [Windows.Forms.Application]::DoEvents()
            Start-Sleep -Milliseconds 240
            [Windows.Forms.Application]::DoEvents()
            [RiboTranPanelProbe]::DwmFlush()

            [int]$inset = [Math]::Round(3 * $scale)
            $rect = [RiboTranPanelProbe+RECT]::new($x, $y, $panelSize.Width, $panelSize.Height)
            $back = [RiboTranPanelProbe+RECT]::new($captureX, $captureY, $captureWidth, $captureHeight)
            $reason = [RiboTranPanelProbe]::CaptureIssue($form.Handle, $panel, $rect, $back, $inset, $scale, $panelScale)
            if ($reason) { Write-Host "$label - $reason before capture."; continue }

            $bitmap = New-Object Drawing.Bitmap $captureWidth, $captureHeight
            $graphics = [Drawing.Graphics]::FromImage($bitmap)
            try {
                $graphics.CopyFromScreen($captureX, $captureY, 0, 0, $bitmap.Size)
            } finally {
                $graphics.Dispose()
            }
            $reason = [RiboTranPanelProbe]::CaptureIssue($form.Handle, $panel, $rect, $back, $inset, $scale, $panelScale)
            if ($reason) { Write-Host "$label - $reason during capture."; continue }

            $background = Luma $inset $inset
            $cornerLumas = @(
                $background
                Luma $inset ($captureHeight - 1 - $inset)
                Luma ($captureWidth - 1 - $inset) $inset
                Luma ($captureWidth - 1 - $inset) ($captureHeight - 1 - $inset)
            )
            if ($background -lt 245 -or @($cornerLumas | Where-Object { [Math]::Abs($_ - $background) -gt 3 }).Count) {
                $reason = 'white backdrop not visible or uniform'
                Write-Host "$label - $reason."
                continue
            }
            Write-Host "$label - controlled background verified."
            $controlled = $true
            break
        }
        if (!$controlled) { throw "$label - no controlled panel capture after five attempts ($reason)." }

        [int]$left = $rect.Left - $captureX
        [int]$top = $rect.Top - $captureY
        [int]$right = $rect.Right - $captureX
        [int]$bottom = $rect.Bottom - $captureY
        [int]$inner = [Math]::Round(2 * $scale)
        [int]$outer = [Math]::Round(4 * $scale)
        [int]$edge = [Math]::Round(10 * $scale)
        [int]$padding = [Math]::Round(6 * $scale)
        # Uniform white is also what a missing, invisible or crashed panel looks like.
        $visible = 0
        for ($py = $top + $padding; $py -lt $bottom - $padding -and $visible -lt 12; $py += $outer) {
            for ($px = $left + $padding; $px -lt $right - $padding -and $visible -lt 12; $px += $outer) {
                if ((Luma $px $py) -lt 190) { $visible += 1 }
            }
        }
        if ($process.HasExited -or $visible -lt 12) { throw 'The packaged panel has no visible content.' }
        $inside = @(
            [Drawing.Point]::new(($left + $inner), ($top + $inner)),
            [Drawing.Point]::new(($right - 1 - $inner), ($top + $inner)),
            [Drawing.Point]::new(($left + $inner), ($bottom - 1 - $inner)),
            [Drawing.Point]::new(($right - 1 - $inner), ($bottom - 1 - $inner))
        )
        $outside = @(
            [Drawing.Point]::new(($left - $outer), ($top - $outer)),
            [Drawing.Point]::new(($right - 1 + $outer), ($top - $outer)),
            [Drawing.Point]::new(($left - $outer), ($bottom - 1 + $outer)),
            [Drawing.Point]::new(($right - 1 + $outer), ($bottom - 1 + $outer))
        )
        $edges = @(
            [Drawing.Point]::new([Math]::Floor(($left + $right) / 2), ($top - $edge)),
            [Drawing.Point]::new([Math]::Floor(($left + $right) / 2), ($bottom - 1 + $edge)),
            [Drawing.Point]::new(($left - $edge), [Math]::Floor(($top + $bottom) / 2)),
            [Drawing.Point]::new(($right - 1 + $edge), [Math]::Floor(($top + $bottom) / 2))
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
            try {
                if ($null -ne $bitmap) { $bitmap.Dispose() }
                if ($null -ne $form) {
                    $form.Close()
                    $form.Dispose()
                }
            } finally {
                if ($null -ne $previousDpi) { [void][RiboTranPanelProbe]::SetDpi($previousDpi) }
            }
        }
    }
}

function Remove-TestDirectory([IO.DirectoryInfo]$Directory, [guid]$Id) {
    $path = [IO.Path]::GetFullPath([IO.Path]::Combine([IO.Path]::GetTempPath(), $Id.ToString()))
    if ($Id -eq [guid]::Empty -or $Directory.FullName -ine $path) {
        throw 'Refusing to remove an unexpected test directory.'
    }
    # Windows can briefly retain the executable after the process handle closes.
    for ($attempt = 0; $attempt -le 20; $attempt++) {
        try {
            try { $attributes = [IO.File]::GetAttributes($path) }
            catch [IO.FileNotFoundException], [IO.DirectoryNotFoundException] { return }
            if ($attributes -band [IO.FileAttributes]::ReparsePoint) {
                throw 'Refusing to remove a redirected test directory.'
            }
            # Directory.Delete does not traverse child junctions or symbolic links.
            [IO.Directory]::Delete($path, $true)
            if (![IO.Directory]::Exists($path)) { return }
        } catch [IO.IOException], [UnauthorizedAccessException] {
            # Retry only filesystem failures, rechecking the root each time.
        }
        if ($attempt -lt 20) { Start-Sleep -Milliseconds 500 }
    }
    throw 'Could not remove the temporary Windows test directory after 10 seconds of retries.'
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
    $id = [guid]::NewGuid()
    $dir = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) $id)
    $passed = $false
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
        # Windows PowerShell 5.1 can query WinRT even when the parent is pwsh.
        # Report only the two capabilities relevant to the public test pages.
        $probe = {
            $ErrorActionPreference = 'Stop'
            $tags = @([Windows.Media.Ocr.OcrEngine,Windows.Foundation,ContentType=WindowsRuntime]::AvailableRecognizerLanguages |
                ForEach-Object { $_.LanguageTag })
            Write-Output ('System OCR packs zh={0} en={1}' -f [bool]($tags -match '^zh(-|$)'), [bool]($tags -match '^en(-|$)'))
        }
        if ($PSVersionTable.PSEdition -eq 'Desktop') {
            & $probe
        } else {
            $windowsPowerShell = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
            $script = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($probe.ToString()))
            & $windowsPowerShell -NoProfile -NonInteractive -EncodedCommand $script
            if ($LASTEXITCODE -ne 0) { throw 'Cannot query Windows OCR languages.' }
        }
        Test-PortableCli $exe $profileDir $version
        # The self-hosted runner supplies Node 24 outside PATH. Local checks can use node.exe on PATH.
        $node = Join-Path $env:LOCALAPPDATA 'RiboTran-CI\runner\externals\node24\bin\node.exe'
        if (!(Test-Path -LiteralPath $node -PathType Leaf)) {
            $node = (Get-Command node.exe -CommandType Application -ErrorAction Stop).Source
        }
        $reports = Join-Path $dir.FullName 'ocr results'
        & $node (Join-Path $PSScriptRoot 'ocr-benchmark.cjs') --app $exe --compare --diagnostics --output $reports
        $ocrExit = $LASTEXITCODE
        if ($ocrExit -ne 0) { throw "Windows OCR benchmark failed with exit code $ocrExit." }
        $expected = @(Get-ChildItem -LiteralPath (Join-Path $root 'tests\ocr') -File -Filter '*.json' |
            Select-Object -ExpandProperty BaseName | Sort-Object)
        foreach ($service in 'default', 'system') {
            $summary = Get-Content -LiteralPath (Join-Path $reports "$service\summary.json") -Raw -Encoding UTF8 | ConvertFrom-Json
            $ids = @($summary.results | ForEach-Object { $_.id } | Sort-Object)
            $failed = @($summary.results | Where-Object { $_.status -ceq 'FAIL' }).Count
            if ($summary.platform -cne 'win32' -or $summary.failed -ne $failed -or $summary.measured -ne 0 -or
                ($summary.failed -isnot [int] -and $summary.failed -isnot [long]) -or
                ($summary.measured -isnot [int] -and $summary.measured -isnot [long]) -or
                $summary.service -cne $service -or $expected.Count -lt 19 -or $ids.Count -ne $expected.Count -or
                ($ids -join ',') -cne ($expected -join ',') -or
                ($service -ceq 'default' -and $failed -gt 0) -or
                @($summary.results | Where-Object { $_.status -cnotin 'PASS', 'FAIL' }).Count) {
                throw "Incomplete Windows $service OCR acceptance results."
            }
        }
        Test-FloatingPanel $exe $profileDir
        $passed = $true
    } finally {
        try { Remove-TestDirectory $dir $id }
        catch {
            if ($passed) { throw }
            Write-Warning 'Temporary directory cleanup also failed. Preserving the original test failure.' -WarningAction Continue
        }
    }
}

Test-PortableApp $Zip
