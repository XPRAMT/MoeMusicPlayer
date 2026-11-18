# -Fast: for everyday small changes. Opt-level 1, 256 codegen units and incremental compilation in its own target
# folder (targetast, so it never disturbs the full build's cache), and no update zip. The full optimized build is
# the default and is what gets uploaded.
# -SkipFrontendBuild: the frontend (dist/) is already built, so Tauri's build.beforeBuildCommand (npm run build) is
# turned off for this build with a --config override. build-all builds the frontend once before the Windows and
# Android builds start, so the two builds never rewrite dist/ under each other. Without it, the build packs the
# frontend itself as before.
param([switch]$Fast, [switch]$SkipFrontendBuild)
$ErrorActionPreference = 'Stop'

function Get-Sha256Hex([string]$Path) {
    $stream = [System.IO.File]::OpenRead($Path)
    try {
        $sha256 = [System.Security.Cryptography.SHA256]::Create()
        try {
            $hashBytes = $sha256.ComputeHash($stream)
            return [System.BitConverter]::ToString($hashBytes).Replace('-', '')
        }
        finally {
            $sha256.Dispose()
        }
    }
    finally {
        $stream.Dispose()
    }
}

$scriptDirectory = (Resolve-Path -LiteralPath $PSScriptRoot).ProviderPath
$repoRoot = [System.IO.Path]::GetFullPath((Join-Path $scriptDirectory '..'))
$targetRoot = [System.IO.Path]::GetFullPath((Join-Path $repoRoot 'target'))
if ($Fast) { $targetRoot = Join-Path $targetRoot 'fast' }
$fastOverrides = @{ CARGO_PROFILE_RELEASE_OPT_LEVEL = '1'; CARGO_PROFILE_RELEASE_CODEGEN_UNITS = '256'; CARGO_PROFILE_RELEASE_INCREMENTAL = 'true' }
$hadCargoTargetDir = $null -ne (Get-Item -LiteralPath 'Env:CARGO_TARGET_DIR' -ErrorAction SilentlyContinue)
$previousCargoTargetDir = if ($hadCargoTargetDir) { $env:CARGO_TARGET_DIR } else { $null }
$previousBuildTimestamp = $env:MOE_BUILD_TIMESTAMP_UTC
$stagingExe = $null
$backupExe = $null
$frontendConfigPath = $null
$locationPushed = $false

Push-Location -LiteralPath $repoRoot
$locationPushed = $true
try {
    # Pin the build output directory so the source EXE is deterministic even when the caller
    # has an external or relative CARGO_TARGET_DIR. Restore the caller's process environment below.
    $env:CARGO_TARGET_DIR = $targetRoot
    if ($Fast) { foreach ($name in $fastOverrides.Keys) { [Environment]::SetEnvironmentVariable($name, $fastOverrides[$name]) } }
    $env:MOE_BUILD_TIMESTAMP_UTC = [DateTimeOffset]::UtcNow.ToString("yyyy-MM-dd'T'HH:mm:ss.fff'Z'")
    $npmCommands = @(Get-Command 'npm.cmd' -CommandType Application -ErrorAction Stop)
    if ($npmCommands.Count -eq 0) {
        throw "npm.cmd was not found on PATH. Existing release executable was left unchanged."
    }
    $npmPath = $npmCommands[0].Source
    $buildArguments = @('run', 'tauri', '--', 'build', '--no-bundle', '--ci')
    if ($SkipFrontendBuild) {
        # Tauri skips a hook whose script is an empty string (helpers::run_hook in tauri-cli).
        $frontendConfigPath = Join-Path ([System.IO.Path]::GetTempPath()) ('moe-windows-config-' + [Guid]::NewGuid().ToString('N') + '.json')
        [System.IO.File]::WriteAllText($frontendConfigPath, '{"build":{"beforeBuildCommand":""}}', [System.Text.UTF8Encoding]::new($false))
        $buildArguments += @('--config', $frontendConfigPath)
        Write-Output 'Frontend already built: beforeBuildCommand is off for this build.'
    }
    & $npmPath @buildArguments
    $buildExitCode = $LASTEXITCODE
    if ($buildExitCode -ne 0) {
        throw "Tauri Release build failed with exit code $buildExitCode. Existing release executable was left unchanged."
    }

    $releaseDirectory = Join-Path $targetRoot 'release'
    if (-not [string]::IsNullOrWhiteSpace($env:CARGO_BUILD_TARGET)) {
        $releaseDirectory = Join-Path (Join-Path $targetRoot $env:CARGO_BUILD_TARGET) 'release'
    }
    $sourceExe = Join-Path $releaseDirectory 'moemusicplayer.exe'
    if (-not (Test-Path -LiteralPath $sourceExe -PathType Leaf)) {
        throw "Tauri build succeeded but source executable was not found at '$sourceExe'. Existing release executable was left unchanged."
    }

    $sourceInfo = Get-Item -LiteralPath $sourceExe
    if ($sourceInfo.Length -le 0) {
        throw "Source executable is empty: '$sourceExe'. Existing release executable was left unchanged."
    }

    $outputDirectory = Join-Path $repoRoot 'release'
    if (-not (Test-Path -LiteralPath $outputDirectory -PathType Container)) {
        New-Item -Path $outputDirectory -ItemType Directory | Out-Null
    }
    $outputExe = Join-Path $outputDirectory 'moemusicplayer.exe'
    $stagingExe = Join-Path $outputDirectory ('.moemusicplayer.' + [Guid]::NewGuid().ToString('N') + '.tmp')
    $hadOutputMain = Test-Path -LiteralPath $outputExe -PathType Leaf

    [System.IO.File]::Copy($sourceExe, $stagingExe, $false)
    $stagingInfo = Get-Item -LiteralPath $stagingExe
    if ($stagingInfo.Length -ne $sourceInfo.Length) {
        throw "Staged executable size does not match the successful build output. Existing release executable was left unchanged."
    }
    $sourceHash = Get-Sha256Hex -Path $sourceExe
    $stagingHash = Get-Sha256Hex -Path $stagingExe
    if ($stagingHash -ne $sourceHash) {
        throw "Staged executable hash does not match the successful build output. Existing release executable was left unchanged."
    }

    if (Test-Path -LiteralPath $outputExe -PathType Leaf) {
        $backupExe = Join-Path $outputDirectory ('.moemusicplayer.previous.' + [Guid]::NewGuid().ToString('N') + '.bak')
        try {
            [System.IO.File]::Replace($stagingExe, $outputExe, $backupExe)
        }
        catch [System.IO.IOException] {
            # A running Windows process can keep the image mapped. Rename the old path first so
            # the new build can be published without stopping that process; restore on failure.
            [System.IO.File]::Move($outputExe, $backupExe)
            try {
                [System.IO.File]::Move($stagingExe, $outputExe)
            }
            catch {
                if (-not (Test-Path -LiteralPath $outputExe -PathType Leaf) -and (Test-Path -LiteralPath $backupExe -PathType Leaf)) {
                    [System.IO.File]::Move($backupExe, $outputExe)
                }
                throw
            }
        }
    }
    else {
        [System.IO.File]::Move($stagingExe, $outputExe)
    }
    $stagingExe = $null

    $outputInfo = Get-Item -LiteralPath $outputExe
    if ($outputInfo.Length -ne $sourceInfo.Length) {
        throw "Updated executable size does not match the build output: '$outputExe'."
    }
    $outputHash = Get-Sha256Hex -Path $outputExe
    if ($outputHash -ne $sourceHash) {
        throw "Updated executable hash does not match the build output: '$outputExe'."
    }
    if ($null -ne $backupExe -and (Test-Path -LiteralPath $backupExe -PathType Leaf)) {
        try {
            Remove-Item -LiteralPath $backupExe -Force -ErrorAction Stop
            $backupExe = $null
        }
        catch {
            $cleanupException = $_.Exception
            $fileAccessException = $null
            while ($null -ne $cleanupException) {
                if ($cleanupException -is [System.IO.IOException] -or $cleanupException -is [System.UnauthorizedAccessException]) {
                    $fileAccessException = $cleanupException
                    break
                }
                $cleanupException = $cleanupException.InnerException
            }
            if ($null -eq $fileAccessException) {
                throw
            }
            Write-Warning "Previous executable backup is still in use or cannot be removed; the verified release was updated. Keeping backup: '$backupExe'."
        }
    }
    Write-Output "Updated: $outputExe"
    Write-Output "SHA256:  $outputHash"
    if (-not $Fast) { & (Join-Path $scriptDirectory 'package-windows-update.ps1') -Executable $outputExe }
}
finally {
    foreach ($name in $fastOverrides.Keys) { [Environment]::SetEnvironmentVariable($name, $null) }
    if ($null -ne $previousBuildTimestamp) {
        $env:MOE_BUILD_TIMESTAMP_UTC = $previousBuildTimestamp
    }
    else {
        Remove-Item -LiteralPath 'Env:MOE_BUILD_TIMESTAMP_UTC' -ErrorAction SilentlyContinue
    }
    if ($null -ne $stagingExe -and (Test-Path -LiteralPath $stagingExe -PathType Leaf)) {
        Remove-Item -LiteralPath $stagingExe -Force -ErrorAction SilentlyContinue
    }
    if ($null -ne $frontendConfigPath -and (Test-Path -LiteralPath $frontendConfigPath -PathType Leaf)) {
        Remove-Item -LiteralPath $frontendConfigPath -Force -ErrorAction SilentlyContinue
    }
    if ($hadCargoTargetDir) {
        $env:CARGO_TARGET_DIR = $previousCargoTargetDir
    }
    else {
        Remove-Item -LiteralPath 'Env:CARGO_TARGET_DIR' -ErrorAction SilentlyContinue
    }
    if ($locationPushed) {
        Pop-Location
    }
}
