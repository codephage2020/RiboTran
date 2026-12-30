# Windows SDK SignTool uses the key through the certificate's provider.
# A hardware token may ask its owner for a PIN on the Windows desktop.
function Get-RiboTranSigningConfig {
    $sdk = Get-ItemPropertyValue 'HKLM:\SOFTWARE\Microsoft\Windows Kits\Installed Roots' -Name KitsRoot10 -ErrorAction SilentlyContinue
    $tool = $null
    if ($sdk) {
        $tool = Get-ChildItem (Join-Path $sdk 'bin') -Directory |
            Where-Object Name -Match '^10\.0\.\d+\.\d+$' |
            Sort-Object { [version]$_.Name } -Descending |
            ForEach-Object { Join-Path $_.FullName 'x64\signtool.exe' } |
            Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
    }

    $now = Get-Date
    $certs = @(Get-ChildItem Cert:\CurrentUser\My -CodeSigningCert |
        Where-Object { $_.HasPrivateKey -and $_.Issuer -ne $_.Subject -and
            $_.NotBefore -le $now -and $now -lt $_.NotAfter })
    Write-Host "SDK SignTool available: $([bool]$tool). Current code signing identities: $($certs.Count)."
    $selected = $env:RIBOTRAN_CERT_THUMBPRINT -replace '\s', ''
    if ($selected) {
        if ($selected -notmatch '^[a-fA-F0-9]{40}$') { throw 'Invalid RIBOTRAN_CERT_THUMBPRINT.' }
        $certs = @($certs | Where-Object Thumbprint -EQ $selected)
    }
    $timestamp = $env:RIBOTRAN_TIMESTAMP_URL
    if (!$timestamp) { $timestamp = 'http://timestamp.digicert.com' }
    if (![uri]::IsWellFormedUriString($timestamp, [UriKind]::Absolute) -or
        ([uri]$timestamp).Scheme -notin 'http','https' -or ([uri]$timestamp).UserInfo) {
        throw 'Specify an RFC 3161 timestamp URL without credentials.'
    }
    if (!$tool) { throw 'Install the Windows SDK x64 signing tools.' }
    if ($certs.Count -ne 1) {
        throw 'Install a trusted code signing certificate with its key provider for the runner user. Set RIBOTRAN_CERT_THUMBPRINT for multiple certificates.'
    }
    if (!$certs[0].Verify()) { throw 'Windows could not validate the code signing certificate chain.' }
    [PSCustomObject]@{ Tool = $tool; Thumbprint = $certs[0].Thumbprint; Timestamp = $timestamp }
}

function Test-RiboTranSignature([string]$File, $Config) {
    & $Config.Tool verify /pa /all /tw $File
    if ($LASTEXITCODE -ne 0) { throw 'SignTool verification failed.' }
    $signature = Get-AuthenticodeSignature -LiteralPath $File
    if ($signature.Status -ne 'Valid' -or $signature.SignatureType -ne 'Authenticode' -or
        $signature.SignerCertificate.Thumbprint -ne $Config.Thumbprint -or !$signature.TimeStamperCertificate) {
        throw 'Expected a valid Authenticode signature from the selected identity and a timestamp.'
    }
}
