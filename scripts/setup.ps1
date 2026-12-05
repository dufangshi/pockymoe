# Native Windows bootstrap; GitHub Releases are authoritative, no Node/npm.
param(
    [string]$Relay,
    [string]$Token,
    [string]$Code,
    [string]$WebOrigin,
    [string]$AccountKey,
    [switch]$EnrollStdin,
    [switch]$ResetDatabase,
    [switch]$Local,
    [switch]$Lan,
    [switch]$NoLan,
    [ValidateRange(0, 65535)][int]$Port = 0
)
$ErrorActionPreference = 'Stop'
$Enroll = $env:POCKYMOE_ENROLL_SECRET
Remove-Item Env:POCKYMOE_ENROLL_SECRET -ErrorAction SilentlyContinue
if ($EnrollStdin) {
    if ($Enroll) { throw 'Choose stdin or POCKYMOE_ENROLL_SECRET.' }
    $Enroll = [Console]::ReadLine()
}
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
# Without relay credentials this installs Pockymoe for this computer (local mode).
if (-not $Relay -and -not $Token -and -not $Code) { $Local = $true }
if ($Local) {
    if ($Relay -or $Token -or $Code -or $AccountKey -or $Enroll) { throw 'A local install takes no relay, token, code or account key.' }
    Remove-Item Env:POCKYMOE_WEB_ORIGIN, Env:POCKYMOE_ACCOUNT_KEY -ErrorAction SilentlyContinue
} else {
    if (-not $Relay) { throw 'Copy a setup command from the Devices page.' }
    if (([bool]$Token) -eq ([bool]$Code)) { throw 'Provide exactly one device token or setup code.' }
    if (([bool]$AccountKey) -ne ([bool]$Enroll)) { throw 'Provide -AccountKey and enrollment through POCKYMOE_ENROLL_SECRET or -EnrollStdin.' }
}
if ($env:PROCESSOR_ARCHITECTURE -ne 'AMD64' -and $env:PROCESSOR_ARCHITEW6432 -ne 'AMD64') { throw 'The Windows runtime currently requires x64.' }
$repo = 'https://github.com/dufangshi/pockymoe'
$asset = 'remote-codex-win32-x64-msvc-cli.exe'
function Get-ChecksumEntries([string]$Version) {
    $sums = (Invoke-WebRequest -UseBasicParsing -Uri "$repo/releases/download/v$Version/SHA256SUMS" -TimeoutSec 30).Content
    # Callers wrap the result in @(): a single entry would otherwise be a string.
    $sums -split "`n" | Where-Object { $_ -match "^([0-9a-fA-F]{64})\s+\*?$([regex]::Escape($asset))\s*$" }
}
# A runtime release builds Windows only when asked to, so the latest one may
# have no Windows build: use the newest release that has one.
function Find-WindowsRelease([string]$Latest) {
    $ceiling = [version]$Latest
    for ($page = 1; $page -le 5; $page++) {
        try {
            $releases = Invoke-RestMethod -UseBasicParsing -Uri "https://api.github.com/repos/dufangshi/pockymoe/releases?per_page=20&page=$page" -Headers @{ Accept = 'application/vnd.github+json' } -TimeoutSec 30
        } catch {
            throw "Pockymoe $Latest has no Windows build, and GitHub's release list could not be read (often its hourly limit for this network). Try again later. $($_.Exception.Message)"
        }
        $found = $null
        $count = 0
        foreach ($release in $releases) {
            $count++
            if ($release.draft -or $release.prerelease) { continue }
            if (-not ([string]$release.tag_name -match '^v([0-9]+\.[0-9]+\.[0-9]+)$')) { continue }
            $candidate = [version]$Matches[1]
            $names = @($release.assets | ForEach-Object { [string]$_.name })
            if ($candidate -le $ceiling -and $names -contains $asset -and $names -contains 'SHA256SUMS' -and $names -contains 'remote-codex-web.zip' -and (-not $found -or $candidate -gt $found)) { $found = $candidate }
        }
        if ($found) { return $found.ToString() }
        if ($count -lt 20) { break }
    }
    throw "No Pockymoe release up to $Latest has a Windows build."
}
$stage = Join-Path ([IO.Path]::GetTempPath()) ('pockymoe-bootstrap-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $stage | Out-Null
try {
    Write-Host 'Checking the latest Pockymoe GitHub release...'
    $version = (Invoke-WebRequest -UseBasicParsing -Uri "$repo/releases/latest/download/runtime-version.txt" -TimeoutSec 30).Content.Trim()
    if ($version -notmatch '^[0-9]+\.[0-9]+\.[0-9]+$') { throw 'GitHub returned an invalid runtime version.' }
    $entries = @(Get-ChecksumEntries $version)
    if ($entries.Count -eq 0) {
        $latest = $version
        $version = Find-WindowsRelease $latest
        Write-Host "Pockymoe $latest has no Windows build; installing $version, the newest release that has one."
        $entries = @(Get-ChecksumEntries $version)
    }
    $base = "$repo/releases/download/v$version"
    if ($entries.Count -ne 1) { throw 'Missing or ambiguous native runtime checksum.' }
    $expected = ($entries[0] -split '\s+')[0].ToLowerInvariant()
    $binary = Join-Path $stage 'pockymoe.exe'
    Write-Host "Downloading Pockymoe $version (Windows/x64)..."
    Invoke-WebRequest -UseBasicParsing -Uri "$base/$asset" -OutFile $binary -TimeoutSec 300
    if ((Get-FileHash -Algorithm SHA256 -Path $binary).Hash.ToLowerInvariant() -ne $expected) { throw 'Runtime checksum verification failed. Nothing has been installed.' }
    $actual = & $binary version
    if ($LASTEXITCODE -ne 0 -or $actual.Trim() -ne $version) { throw 'Downloaded runtime version verification failed.' }
    if ($Local) {
        $arguments = @('setup', '--local')
        if ($Port -gt 0) { $arguments += @('--port', "$Port") }
        if ($Lan) { $arguments += '--lan' } elseif ($NoLan) { $arguments += '--no-lan' }
    } else {
        if ($Port -le 0) { $Port = 8787 }
        $arguments = @('setup', '--relay', $Relay, '--port', "$Port")
        if ($AccountKey) { $arguments += @('--account-key', $AccountKey) }
        if ($WebOrigin) { $arguments += @('--web-origin', $WebOrigin) }
        if ($Token) { $arguments += @('--token', $Token) } else { $arguments += @('--code', $Code) }
    }
    if ($ResetDatabase) { $arguments += '--reset-database' }
    if ($AccountKey) { $env:POCKYMOE_ENROLL_SECRET = $Enroll }
    & $binary @arguments
    if ($LASTEXITCODE -ne 0) { throw "Native setup failed (exit $LASTEXITCODE)." }
} finally {
    Remove-Item Env:POCKYMOE_ENROLL_SECRET -ErrorAction SilentlyContinue
    $Enroll = $null
    Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
}
