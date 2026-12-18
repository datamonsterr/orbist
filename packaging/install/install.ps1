#Requires -Version 5.1
param(
    [ValidateSet('stable', 'nightly', 'alpha')][string]$Channel = 'stable',
    [string]$Version,
    [switch]$Headless,
    [string]$TrustedHome,
    [string]$Profile,
    [switch]$NoInstallTools,
    [string]$EnrollHome,
    [string]$Pin,
    [string]$Prefix = "$env:LOCALAPPDATA\Orbist",
    [string]$BaseUrl,
    [switch]$DryRun,
    [switch]$Yes,
    [switch]$Help
)
$ErrorActionPreference = 'Stop'
if ([bool]$EnrollHome -xor [bool]$Pin) { throw 'Supply -EnrollHome and -Pin together' }
if ($Help) {
    Write-Output @'
Usage: install.ps1 [-Channel stable|nightly] [-Version vX.Y.Z] [-Headless]
                   [-Prefix DIR] [-BaseUrl URL] [-DryRun] [-Yes] [-Help]
                   [-TrustedHome REPO] [-Profile PROFILE] [-NoInstallTools]
                   [-EnrollHome ADDRESS -Pin FINGERPRINT]
-TrustedHome reconciles the selected profile and authorizes coding tool installs
unless -NoInstallTools is set or dependencies are declined interactively.
Installs DIR\bin\orbist.exe under %LOCALAPPDATA%\Orbist by default.
Asks for a channel unless -Channel, -Version or -Yes is given. The default is stable.
Nightly also accepts stable releases. Pin a tag with -Version. -Yes skips confirmation.
Use a mirror base URL
or set ORBIST_MANIFEST_URL to a trusted manifest.
'@
    return
}
$channelGiven = $PSBoundParameters -and $PSBoundParameters.ContainsKey('Channel')
if (!$channelGiven -and !$Yes -and !$DryRun -and !$Version -and !$env:ORBIST_MANIFEST_URL) {
    Write-Output 'Choose a channel:' '  1) stable   regular releases' '  2) nightly  newest builds'
    $Channel = switch (Read-Host 'Channel [1]') {
        { $_ -in '', '1', 'stable' } { 'stable'; break }
        { $_ -in '2', 'nightly' } { 'nightly'; break }
        default { throw 'Expected 1, 2, stable or nightly' }
    }
}
$Channel = $Channel.ToLowerInvariant()
if ($Channel -eq 'alpha') { $Channel = 'nightly' }
$stable = '^v[0-9]+\.[0-9]+\.[0-9]+'
$prerelease = '(-nightly\.[0-9]{8}\.[0-9]+|-alpha\.[0-9]+)'
if ($Version) {
    $pattern = $stable
    if ($Channel -eq 'nightly') { $pattern += "${prerelease}?" }
    if ($Version -cnotmatch ($pattern + '\z')) { throw "Invalid version for $Channel" }
    if (!$BaseUrl) { $BaseUrl = 'https://github.com/orbister/orbist/releases' }
    $release = "download/$Version"
} else {
    if (!$BaseUrl) { $BaseUrl = 'https://orbister.github.io/orbist' }
    $release = "updates/$Channel"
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
$installTools = !$NoInstallTools
if (!$Yes -and $TrustedHome -and $installTools) {
    if ((Read-Host "Install approved dependencies from $TrustedHome? [y/N]") -notin 'y', 'yes') {
        $installTools = $false
    }
}

function Get-ReleaseFile([uri]$Url, [string]$Destination) {
    if ($Url.Scheme -eq 'file' -and $manifest -like 'file://*' -and !$Url.IsUnc) {
        [IO.File]::Copy($Url.LocalPath, $Destination)
    } elseif ($Url.Scheme -eq 'https') {
        Invoke-WebRequest -UseBasicParsing -Uri $Url -OutFile $Destination
    } else {
        throw 'Use HTTPS or file:// for offline testing.'
    }
}

function Confirm-Signature([string]$Url, [string]$Path) {
    if (!$env:ORBIST_UPDATE_KEY) { return }
    try { Get-ReleaseFile "$Url.minisig" "$Path.minisig" } catch { throw "Verification failed: signature unavailable. $_" }
    & minisign -Vm $Path -P $env:ORBIST_UPDATE_KEY
    if ($LASTEXITCODE) { throw 'Verification failed: Signature verification failed' }
}

$guidance = 'Foundation has no published binary yet. Run git clone https://github.com/orbister/orbist.git then cd orbist and cargo build --workspace to build the Rust libraries.'
$work = Join-Path ([IO.Path]::GetTempPath()) ([IO.Path]::GetRandomFileName())
$null = New-Item -ItemType Directory -Path $work
$json = Join-Path $work 'manifest.json'
$archive = Join-Path $work 'orbist.zip'
$stage = $null
$protocol = [Net.ServicePointManager]::SecurityProtocol
try {
    [Net.ServicePointManager]::SecurityProtocol = $protocol -bor [Net.SecurityProtocolType]::Tls12
    try { Get-ReleaseFile $manifest $json } catch { throw "Manifest unavailable for the $Channel channel. If no stable release exists yet, choose nightly. $guidance $_" }
    Confirm-Signature $manifest $json
    $data = Get-Content -LiteralPath $json -Raw -Encoding UTF8 | ConvertFrom-Json
    $pattern = $stable
    if ($Channel -eq 'nightly' -and $data.channel -cin 'nightly', 'alpha') {
        $pattern += $prerelease
    } elseif ($data.channel -cne 'stable') {
        throw 'Unexpected manifest schema, channel or version'
    }
    if (($data.schemaVersion -isnot [int] -and $data.schemaVersion -isnot [long]) -or
        $data.schemaVersion -ne 1 -or $data.channel -isnot [string] -or
        $data.version -isnot [string] -or $data.version -cnotmatch ($pattern + '\z') -or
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
        throw 'Verification failed: SHA256 mismatch. Refusing to extract.'
    }

    Confirm-Signature $item.url $archive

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
        $enrollOut = & $target --headless enroll --home $EnrollHome "--pin=$Pin"
        if ($enrollOut) { $enrollOut | ForEach-Object { Write-Output $_ } }
        if ($LASTEXITCODE) { throw 'Verification failed: Enrollment failed' }
        if (($enrollOut -join "`n") -match '"status"\s*:\s*"pending"') {
            Write-Output 'Pending approval: enrollment request submitted; approve this device on the home computer.'
        }
    }
    if ($TrustedHome) {
        $applyArgs = @('--headless', 'config', 'apply', '--repo', $TrustedHome, '--trust', '--inherit')
        if ($Profile) { $applyArgs += @('--profile', $Profile) }
        if ($installTools) {
            $applyArgs += '--install-tools'
            & $target @applyArgs
            if ($LASTEXITCODE) { throw 'Orbist home setup failed' }
        } else {
            $applyErr = Join-Path $work 'apply.err'
            $prevEap = $ErrorActionPreference
            $ErrorActionPreference = 'Continue'
            try {
                & $target @applyArgs 2> $applyErr
                $applyCode = $LASTEXITCODE
            } finally {
                $ErrorActionPreference = $prevEap
            }
            $errText = if ([IO.File]::Exists($applyErr)) { Get-Content -LiteralPath $applyErr -Raw } else { '' }
            if ($errText) { [Console]::Error.Write($errText) }
            $profileHint = if ($Profile) { " --profile $Profile" } else { '' }
            if ($applyCode -eq 0 -or $errText -match 'required coding tools|--install-tools') {
                Write-Output "Pending approval: dependencies declined; Orbist remains installed. Run $target --headless config apply --repo $TrustedHome --trust --inherit$profileHint --install-tools to provision approved dependencies."
            } else {
                throw 'Orbist home setup failed'
            }
        }
    }
    if (!$EnrollHome -and $Headless) { $quoted = $target.Replace("'", "''"); Write-Output "Start the coordinator with & '$quoted' --headless coordinator" "Start a worker with & '$quoted' --headless worker --join-file <PAIRING_TOKEN_FILE>" "Pair separately after startup." }
} finally {
    [Net.ServicePointManager]::SecurityProtocol = $protocol
    if ($stage) { [IO.File]::Delete($stage) }
    Remove-Item -LiteralPath $work -Recurse -Force
}
