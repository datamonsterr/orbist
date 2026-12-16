#Requires -Version 5.1
param(
    [ValidateSet('stable', 'alpha')][string]$Channel = 'stable',
    [string]$Version,
    [switch]$Headless,
    [string]$TrustedHome,
    [string]$EnrollHome,
    [string]$Pin,
    [string]$Prefix = "$env:LOCALAPPDATA\Orbist",
    [string]$BaseUrl = 'https://github.com/datamonsterr/orbist/releases',
    [switch]$DryRun,
    [switch]$Yes,
    [switch]$Help
)
$ErrorActionPreference = 'Stop'
if ([bool]$EnrollHome -xor [bool]$Pin) { throw 'Supply -EnrollHome and -Pin together' }
if ($Help) {
    Write-Output @'
Usage: install.ps1 [-Channel stable|alpha] [-Version vX.Y.Z] [-Headless]
                   [-Prefix DIR] [-BaseUrl URL] [-DryRun] [-Yes] [-Help]
                   [-TrustedHome REPO] [-EnrollHome ADDRESS -Pin FINGERPRINT]
-TrustedHome authorizes account inheritance, executable hooks and coding tool installs.
Installs DIR\bin\orbist.exe under %LOCALAPPDATA%\Orbist by default.
Alpha requires -Version vX.Y.Z or vX.Y.Z-alpha.N. -Yes skips confirmation. Use a releases base URL
or set ORBIST_MANIFEST_URL to a trusted manifest.
'@
    return
}
$Channel = $Channel.ToLowerInvariant()
if ($Channel -eq 'alpha' -and !$Version) { throw 'Alpha requires -Version vX.Y.Z' }
$release = 'latest/download'
$pattern = '^v[0-9]+\.[0-9]+\.[0-9]+'
if ($Channel -eq 'alpha') { $pattern += '(-alpha\.[0-9]+)?' }
$pattern += '\z'
if ($Version) {
    if ($Version -cnotmatch $pattern) { throw 'Expected -Version vX.Y.Z' }
    $release = "download/$Version"
}
$cpu = $env:ORBIST_INSTALL_ARCH
if (!$cpu) { $cpu = $env:PROCESSOR_ARCHITEW6432 }
if (!$cpu) { $cpu = $env:PROCESSOR_ARCHITECTURE }
$arch = switch ($cpu) {
    'AMD64' { 'x86_64' }
    'ARM64' { 'arm64' }
    default { throw 'Requires Windows x64 or arm64' }
}
$manifest = $env:ORBIST_MANIFEST_URL
if (!$manifest) { $manifest = "$($BaseUrl.TrimEnd('/'))/$release/update-manifest.json" }
$bin = Join-Path $Prefix 'bin'
$target = Join-Path $bin 'orbist.exe'
Write-Output "Orbist $Channel windows/$arch headless=$Headless" "Manifest: $manifest" "Install to: $target"
if ($DryRun) {
    Write-Output 'Dry run. Would download, verify SHA256 and install.'
    return
}
if (!$Yes -and (Read-Host 'Install or replace Orbist? [y/N]') -notin 'y', 'yes') { throw 'Cancelled' }

function Get-ReleaseFile([uri]$Url, [string]$Destination) {
    if ($Url.Scheme -eq 'file' -and $manifest -like 'file://*' -and !$Url.IsUnc) {
        [IO.File]::Copy($Url.LocalPath, $Destination)
    } elseif ($Url.Scheme -eq 'https') {
        Invoke-WebRequest -UseBasicParsing -Uri $Url -OutFile $Destination
    } else {
        throw 'Use HTTPS or file:// for offline testing.'
    }
}

$guidance = 'Foundation has no published binary yet. Run git clone https://github.com/datamonsterr/orbist.git then cd orbist and cargo build --workspace to build the Rust libraries.'
$work = Join-Path ([IO.Path]::GetTempPath()) ([IO.Path]::GetRandomFileName())
$null = New-Item -ItemType Directory -Path $work
$json = Join-Path $work 'manifest.json'
$archive = Join-Path $work 'orbist.zip'
$stage = $null
$protocol = [Net.ServicePointManager]::SecurityProtocol
try {
    [Net.ServicePointManager]::SecurityProtocol = $protocol -bor [Net.SecurityProtocolType]::Tls12
    try { Get-ReleaseFile $manifest $json } catch { throw "Manifest unavailable. $guidance $_" }
    $data = Get-Content -LiteralPath $json -Raw -Encoding UTF8 | ConvertFrom-Json
    if (($data.schemaVersion -isnot [int] -and $data.schemaVersion -isnot [long]) -or
        $data.schemaVersion -ne 1 -or $data.channel -isnot [string] -or $data.channel -cne $Channel -or
        $data.version -isnot [string] -or $data.version -cnotmatch $pattern -or
        ($Version -and $data.version -cne $Version) -or $data.artifacts -isnot [array]) {
        throw 'Unexpected manifest schema, channel or version'
    }
    $items = @($data.artifacts | Where-Object {
        $_.os -is [string] -and $_.os -ceq 'windows' -and $_.arch -is [string] -and $_.arch -ceq $arch
    })
    if ($items.Count -ne 1) { throw "Expected exactly one matching artifact. $guidance" }
    $item = $items[0]
    if ($item.sha256 -isnot [string] -or $item.sha256 -notmatch '^[0-9a-f]{64}\z' -or
        $item.url -isnot [string] -or !$item.url) { throw 'Invalid SHA256 or URL' }
    try { Get-ReleaseFile $item.url $archive } catch { throw "Artifact unavailable. $guidance $_" }
    $sha256 = [Security.Cryptography.SHA256]::Create()
    try {
        $stream = [IO.File]::OpenRead($archive)
        try {
            $hash = [BitConverter]::ToString($sha256.ComputeHash($stream)).Replace('-', '').ToLowerInvariant()
        } finally {
            $stream.Dispose()
        }
    } finally {
        $sha256.Dispose()
    }
    if ($hash -ne $item.sha256) {
        throw 'SHA256 mismatch. Refusing to extract.'
    }

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [IO.Compression.ZipFile]::OpenRead($archive)
    try {
        $entries = $zip.Entries
        if ($entries.Count -ne 1 -or $entries[0].FullName -cne 'orbist.exe' -or !$entries[0].Length) { throw 'Expected one nonempty orbist.exe' }
        $dir = [IO.Directory]::CreateDirectory($ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($bin))
        $stage = Join-Path $dir.FullName ([IO.Path]::GetRandomFileName())
        [IO.Compression.ZipFileExtensions]::ExtractToFile($entries[0], $stage)
    } finally {
        $zip.Dispose()
    }
    $target = Join-Path $dir.FullName 'orbist.exe'
    # Serialize only the commit, including first installs through different path aliases.
    $commit = [Threading.Mutex]::new($false, 'Global\OrbistInstallerCommit')
    try {
        try {
            if (!$commit.WaitOne(30000)) { throw 'Timed out waiting for another Orbist installer' }
        } catch [Threading.AbandonedMutexException] {
            # WaitOne granted ownership after the previous installer exited.
        }
        try {
            if ([IO.File]::Exists($target)) {
                [IO.File]::Replace($stage, $target, [NullString]::Value)
            } else {
                [IO.File]::Move($stage, $target)
            }
        } finally {
            $commit.ReleaseMutex()
        }
    } finally {
        $commit.Dispose()
    }
    Write-Output "Installed $target"
    Write-Output "Add $($dir.FullName) to PATH to run orbist from your shell."
    if ($EnrollHome) {
        & $target --headless enroll --home $EnrollHome "--pin=$Pin"
        if ($LASTEXITCODE) { throw 'Enrollment failed' }
    }
    if ($TrustedHome) {
        & $target --headless config apply --repo $TrustedHome --trust --inherit --install-tools
        if ($LASTEXITCODE) { throw 'Orbist home setup failed' }
    }
    if (!$EnrollHome -and $Headless) { $quoted = $target.Replace("'", "''"); Write-Output "Start the coordinator with & '$quoted' --headless coordinator" "Start a worker with & '$quoted' --headless worker --join-file <PAIRING_TOKEN_FILE>" "Pair separately after startup." }
} finally {
    [Net.ServicePointManager]::SecurityProtocol = $protocol
    if ($stage) { [IO.File]::Delete($stage) }
    Remove-Item -LiteralPath $work -Recurse -Force
}
