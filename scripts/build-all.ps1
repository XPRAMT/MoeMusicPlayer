<# One command: clean old build data, build the frontend once, Windows build/deploy/CDP restart, Android build/deploy.
-Fast runs the fast child builds instead of the full optimized ones. The frontend (npm run build ->
dist/) is built once before the two builds start and both builds run with
-SkipFrontendBuild (Tauri's beforeBuildCommand off): two builds rewriting dist/ at the same time made the Android
build compile the main crate twice and could embed a half-written frontend.
-InstallOnly: skip cleaning and both builds; install the existing APK on the Android devices.
-DryRun: like -InstallOnly, but only find each device and report which transport it would use (no install, no history). #>
param([switch]$SkipWindows, [switch]$SkipAndroid, [switch]$DeepClean, [switch]$InstallOnly, [switch]$DryRun, [switch]$Fast)
if ($DryRun) { $InstallOnly = $true }
if ($InstallOnly) { $SkipWindows = $true }
# -Fast selects the fast child builds (opt-level 1, no LTO, no AAB); npm run build:all:fast passes it, build:all does not.
$fast = $Fast.IsPresent
$fastWord = if ($fast) { ' fast' } else { '' }
$ErrorActionPreference = 'Stop'
# Builds and tests run below normal priority so the rest of the PC (the user's work, other sessions) keeps the CPU it
# needs; every process this script starts inherits the class. The player itself is started at normal priority.
try { (Get-Process -Id $PID).PriorityClass = 'BelowNormal' } catch { }
[Console]::OutputEncoding = [Text.Encoding]::UTF8
# Launched through npm.cmd, Windows PowerShell 5.1 inherits PowerShell 7 module paths, whose modules shadow the 5.1 ones
# and fail to load, so cmdlets such as Get-FileHash and Invoke-RestMethod become "not recognized". Keep the 5.1 paths only.
if ($PSVersionTable.PSVersion.Major -lt 6) {
    $windowsPowerShellPaths = @($env:PSModulePath -split ';' | Where-Object { $_ -match 'WindowsPowerShell' })
    if ($windowsPowerShellPaths.Count -eq 0) {
        $windowsPowerShellPaths = @((Join-Path $env:ProgramFiles 'WindowsPowerShell/Modules'), (Join-Path $env:SystemRoot 'system32/WindowsPowerShell/v1.0/Modules'))
    }
    $env:PSModulePath = $windowsPowerShellPaths -join ';'
}
$repoRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
# Retention (user decision): every run deletes older build data under target/ and keeps the newest 10 versions, so a
# build never starts cold just because the cache is old. exe backups and .bak files keep the rule from AGENTS.md.
$keepBuildDataVersions = 10
$keepExeBackups = 5
$keepPreviousExecutables = 3
$keepBuildLogs = 10
$results = New-Object 'System.Collections.Generic.List[object]'
$failed = $false
$apkTime = 'not built'
$runStarted = Get-Date
$buildWallSeconds = 0
$ramInfo = $null
$logDirectory = Join-Path $repoRoot ('.agent-scratch/build-all-' + (Get-Date -Format 'yyyyMMdd-HHmmss-fff'))
New-Item -ItemType Directory -Path $logDirectory -Force | Out-Null
$powershell = Join-Path $PSHOME 'powershell.exe'
# The player's WebView2 CDP port: this one when Windows has not reserved it and nothing else listens on it, otherwise
# the next usable port (Restart-Windows). The port actually used goes to the summary and to $cdpPortFile.
$cdpPreferredPort = 9222
$cdpPortFile = Join-Path $repoRoot '.agent-scratch/cdp-port.txt'
$cdpPort = 0
$restartStep = 'Windows restart + CDP'

function Invoke-Step([string]$Name, [scriptblock]$Action) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    Write-Host "`n=== $Name ==="
    try {
        & $Action
        $seconds = [math]::Round($timer.Elapsed.TotalSeconds, 1)
        $results.Add([pscustomobject]@{ Step = $Name; Result = 'OK'; Seconds = $seconds; Detail = '' })
        Write-Host ("--- {0} done in {1:N1} s ---" -f $Name, $seconds) -ForegroundColor Green
    }
    catch {
        $seconds = [math]::Round($timer.Elapsed.TotalSeconds, 1)
        $results.Add([pscustomobject]@{ Step = $Name; Result = 'FAILED'; Seconds = $seconds; Detail = $_.Exception.Message })
        Write-Host ("FAILED [{0}] after {1:N1} s: {2}" -f $Name, $seconds, $_.Exception.Message) -ForegroundColor Red
        throw
    }
}

# Builds the frontend (npm run build -> dist/) once for both builds. Output goes to files, not a pipeline.
function Invoke-FrontendBuild {
    $log = Join-Path $logDirectory 'frontend.log'
    $npm = (@(Get-Command 'npm.cmd' -CommandType Application -ErrorAction Stop))[0].Source
    Write-Host "Frontend build: npm run build; log $log"
    $build = Start-Process -FilePath $npm -ArgumentList 'run build' -WorkingDirectory $repoRoot -NoNewWindow -PassThru -RedirectStandardOutput $log -RedirectStandardError "$log.stderr.log"
    $null = $build.Handle # Cache the handle before exit (Windows PowerShell 5 ExitCode).
    $build.WaitForExit()
    if ($build.ExitCode -ne 0) {
        foreach ($file in @($log, "$log.stderr.log")) { Get-Content -LiteralPath $file -Encoding UTF8 | Select-Object -Last 35 | ForEach-Object { Write-Host $_ } }
        throw "npm run build exited $($build.ExitCode); see $log"
    }
}

# What cargo did to the main crate in a build log (ANSI colour codes removed first): how many times it compiled it and,
# in order, every "Dirty moemusicplayer ...: <reason>" line (printed because the builds run with CARGO_TERM_VERBOSE).
# 1x is expected; more means something made a second cargo call (Gradle's android-studio-script) compile it again,
# and the reasons say what.
function Get-MainCrateBuildInfo($Build) {
    $count = 0
    $reasons = New-Object 'System.Collections.Generic.List[string]'
    foreach ($file in @($Build.Log, $Build.StdErr)) {
        if (-not (Test-Path -LiteralPath $file)) { continue }
        # A Gradle daemon started by the build can keep the log open for writing after the build exits, so share it.
        $stream = New-Object IO.FileStream($file, [IO.FileMode]::Open, [IO.FileAccess]::Read, ([IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete))
        try { $text = (New-Object IO.StreamReader($stream, [Text.Encoding]::UTF8)).ReadToEnd() } finally { $stream.Dispose() }
        $text = $text -replace '\x1b\[[0-9;?]*[A-Za-z]', ''
        $count += ([regex]::Matches($text, 'Compiling moemusicplayer v')).Count
        foreach ($match in [regex]::Matches($text, '(?m)Dirty moemusicplayer v\S+ \(.*?\): *(.+?)\s*$')) { $reasons.Add($match.Groups[1].Value) }
    }
    return [pscustomobject]@{ Count = $count; Reasons = @($reasons) }
}

# One step detail from Get-MainCrateBuildInfo: "main crate compiled 2x; dirty: (1) <reason>; (2) <reason>". Each reason
# and the whole text are cut to a readable length; the full lines stay in the build log.
function Format-MainCrateDetail($Info) {
    if ($null -eq $Info) { return 'main crate compiled ?x (log unreadable)' }
    $text = "main crate compiled $($Info.Count)x"
    if ($Info.Count -gt 1) { $text += ' (expected 1x)' }
    $reasons = @($Info.Reasons)
    if ($reasons.Count -gt 0) {
        $parts = @()
        for ($index = 0; $index -lt $reasons.Count; $index++) {
            $reason = $reasons[$index]
            if ($reason.Length -gt 200) { $reason = $reason.Substring(0, 197) + '...' }
            $parts += "($($index + 1)) $reason"
        }
        $text += '; dirty: ' + ($parts -join '; ')
    }
    if ($text.Length -gt 700) { $text = $text.Substring(0, 697) + '...' }
    return $text
}

# Reads the main crate info after a build and adds it to the step detail; prints a NOTE when it compiled more than once.
# Only reported, never a failure: the log must not stop the run.
function Add-MainCrateDetail([string]$Detail, $Build, [string]$Platform) {
    $info = $null
    try { $info = Get-MainCrateBuildInfo $Build } catch { Write-Host "  could not read main crate compiles: $($_.Exception.Message)" -ForegroundColor Yellow }
    if ($null -ne $info -and $info.Count -gt 1) {
        $reasons = @($info.Reasons)
        $second = if ($reasons.Count -ge 2) { $reasons[1] } else { 'no Dirty line for it in the log' }
        Write-Host ("  NOTE: the {0} build compiled the main crate {1} times (expected 1); second time because: {2}; see {3}" -f $Platform, $info.Count, $second, $Build.Log) -ForegroundColor Yellow
    }
    return $Detail + '; ' + (Format-MainCrateDetail $info)
}

# Starts a build without waiting, so Windows and Android can run at the same time. Output goes to files: no pipeline,
# because a Gradle daemon can retain pipe handles after the build exits.
function Start-Build([string]$Script, [string]$LogName) {
    $log = Join-Path $logDirectory $LogName
    $stderr = "$log.stderr.log"
    Write-Host "Build started: $Script; log $log"
    $fastArgument = if ($fast) { ' -Fast' } else { '' }
    $arguments = '-NoProfile -NonInteractive -ExecutionPolicy Bypass -File "' + (Join-Path $PSScriptRoot $Script) + '"' + $fastArgument + ' -SkipFrontendBuild'
    # CARGO_TERM_VERBOSE makes cargo print why it recompiles a crate ("Dirty <crate>: <reason>"); Gradle passes the
    # environment on to android-studio-script's cargo. Set only around the start of this child, then restored, so
    # neither this script's other commands nor the user's environment see it.
    $previousVerbose = [Environment]::GetEnvironmentVariable('CARGO_TERM_VERBOSE', 'Process')
    [Environment]::SetEnvironmentVariable('CARGO_TERM_VERBOSE', 'true', 'Process')
    try {
        $build = Start-Process -FilePath $powershell -ArgumentList $arguments -NoNewWindow -PassThru -RedirectStandardOutput $log -RedirectStandardError $stderr
    }
    finally { [Environment]::SetEnvironmentVariable('CARGO_TERM_VERBOSE', $previousVerbose, 'Process') }
    $null = $build.Handle # Cache the handle before exit (Windows PowerShell 5 ExitCode).
    return [pscustomobject]@{ Process = $build; Log = $log; StdErr = $stderr; Script = $Script; Started = Get-Date }
}

function Wait-Build($Build) {
    while (-not $Build.Process.WaitForExit(120000)) {
        Write-Host ("Build still running: {0}; elapsed {1:n0}s; log {2}" -f $Build.Script, ([DateTime]::Now - $Build.Started).TotalSeconds, $Build.Log)
    }
    $Build.Process.WaitForExit()
    $seconds = [math]::Round(((Get-Date) - $Build.Started).TotalSeconds, 1)
    Write-Host ("Build finished: {0} in {1:N1} s (exit {2}); log {3}" -f $Build.Script, $seconds, $Build.Process.ExitCode, $Build.Log)
    if ($Build.Process.ExitCode -ne 0) {
        foreach ($file in @($Build.Log, $Build.StdErr)) { Get-Content -LiteralPath $file -Encoding UTF8 | Select-Object -Last 35 | ForEach-Object { Write-Host $_ } }
        throw "Build exited $($Build.Process.ExitCode); see $($Build.Log) and $($Build.StdErr)"
    }
    return $seconds
}

# Samples RAM every 2 s in its own process while the builds run; the parent reads the peaks afterwards.
function Start-RamSampler {
    $sampler = Join-Path $logDirectory 'ram-sampler.ps1'
    $samples = Join-Path $logDirectory 'ram-samples.jsonl'
    $stop = Join-Path $logDirectory 'ram-sampler.stop'
    $body = @'
param([string]$OutPath, [string]$StopPath)
while (-not (Test-Path -LiteralPath $StopPath)) {
    try {
        $os = Get-CimInstance Win32_OperatingSystem -ErrorAction Stop
        $usedGb = [math]::Round(($os.TotalVisibleMemorySize - $os.FreePhysicalMemory) / 1MB, 2)
        $rustGb = [math]::Round([double]((Get-Process -Name cargo, rustc -ErrorAction SilentlyContinue | Measure-Object WorkingSet64 -Sum).Sum) / 1GB, 2)
        $otherGb = [math]::Round([double]((Get-Process -Name java, javaw, node -ErrorAction SilentlyContinue | Measure-Object WorkingSet64 -Sum).Sum) / 1GB, 2)
        [pscustomobject]@{ t = (Get-Date).ToString('HH:mm:ss'); usedGb = $usedGb; rustGb = $rustGb; javaNodeGb = $otherGb } |
            ConvertTo-Json -Compress | Add-Content -LiteralPath $OutPath -Encoding UTF8
    } catch { }
    Start-Sleep -Seconds 2
}
'@
    Set-Content -LiteralPath $sampler -Value $body -Encoding UTF8
    $process = Start-Process -FilePath $powershell -ArgumentList ('-NoProfile -NonInteractive -ExecutionPolicy Bypass -File "{0}" -OutPath "{1}" -StopPath "{2}"' -f $sampler, $samples, $stop) -NoNewWindow -PassThru -RedirectStandardOutput "$samples.out" -RedirectStandardError "$samples.err"
    $null = $process.Handle
    return [pscustomobject]@{ Process = $process; Samples = $samples; StopFile = $stop }
}

function Stop-RamSampler($Sampler) {
    Set-Content -LiteralPath $Sampler.StopFile -Value 'stop' -Encoding ASCII
    if (-not $Sampler.Process.WaitForExit(10000)) { Stop-Process -Id $Sampler.Process.Id -Force -ErrorAction SilentlyContinue }
    $rows = @()
    if (Test-Path -LiteralPath $Sampler.Samples) {
        $rows = Get-Content -LiteralPath $Sampler.Samples -Encoding UTF8 | Where-Object { $_.Trim() } | ForEach-Object { $_ | ConvertFrom-Json }
    }
    $totalGb = [math]::Round((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB, 1)
    $peakUsed = if ($rows) { [double](($rows | Measure-Object usedGb -Maximum).Maximum) } else { 0 }
    $peakRust = if ($rows) { [double](($rows | Measure-Object rustGb -Maximum).Maximum) } else { 0 }
    $peakOther = if ($rows) { [double](($rows | Measure-Object javaNodeGb -Maximum).Maximum) } else { 0 }
    Write-Host ("  RAM ({0} samples, machine has {1:N1} GB): peak used {2:N1} GB; rust compile {3:N1} GB; java/node {4:N1} GB" -f @($rows).Count, $totalGb, $peakUsed, $peakRust, $peakOther)
    return [pscustomobject]@{ samples = @($rows).Count; totalGb = $totalGb; peakUsedGb = $peakUsed; peakRustGb = $peakRust; peakJavaNodeGb = $peakOther }
}

function Get-BuildDataSizeGb([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return 0 }
    $sum = (Get-ChildItem -LiteralPath $Path -Recurse -File -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum
    if ($null -eq $sum) { return 0 }
    return [math]::Round($sum / 1GB, 2)
}

function Remove-BuildData([string]$Path, [string]$Why) {
    if (-not (Test-Path -LiteralPath $Path)) { return 0 }
    $gb = Get-BuildDataSizeGb $Path
    try {
        Remove-Item -LiteralPath $Path -Recurse -Force -ErrorAction Stop
        Write-Host ("  removed {0} - {1}; {2:N2} GB" -f $Path, $Why, $gb)
        return $gb
    }
    catch {
        Write-Host ("  SKIP {0} - {1}: {2}" -f $Path, $Why, $_.Exception.Message) -ForegroundColor Yellow
        return 0
    }
}

function Clear-OldBuildData {
    $targetRoot = Join-Path $repoRoot 'target'
    $freed = 0
    if (Test-Path -LiteralPath $targetRoot) {
        $versions = @(Get-ChildItem -LiteralPath $targetRoot -Directory -ErrorAction SilentlyContinue)
        if ($DeepClean) {
            foreach ($version in $versions) { $freed += Remove-BuildData $version.FullName 'deep clean requested' }
        }
        elseif ($versions.Count -gt $keepBuildDataVersions) {
            $old = $versions | Sort-Object LastWriteTime -Descending | Select-Object -Skip $keepBuildDataVersions
            foreach ($version in $old) { $freed += Remove-BuildData $version.FullName ('older build data, last written {0:N0} days ago' -f ((Get-Date) - $version.LastWriteTime).TotalDays) }
        }
        $kept = [math]::Min($versions.Count, $keepBuildDataVersions)
        Write-Host ("  build data: kept {0} of {1} versions under target/ (limit {2})" -f $kept, $versions.Count, $keepBuildDataVersions)
    }
    $releaseDirectory = Join-Path $repoRoot 'release'
    $backups = Join-Path $releaseDirectory 'backups'
    if (Test-Path -LiteralPath $backups) {
        $old = Get-ChildItem -LiteralPath $backups -Filter 'backup-*.exe' -File | Sort-Object Name -Descending | Select-Object -Skip $keepExeBackups
        foreach ($file in $old) { Remove-Item -LiteralPath $file.FullName -Force -ErrorAction SilentlyContinue }
    }
    $previous = Get-ChildItem -LiteralPath $releaseDirectory -Filter '.moemusicplayer.previous.*.bak' -File -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending | Select-Object -Skip $keepPreviousExecutables
    foreach ($file in $previous) { Remove-Item -LiteralPath $file.FullName -Force -ErrorAction SilentlyContinue }
    $scratch = Join-Path $repoRoot '.agent-scratch'
    if (Test-Path -LiteralPath $scratch) {
        $old = Get-ChildItem -LiteralPath $scratch -Directory -Filter 'build-all-*' | Sort-Object Name -Descending | Select-Object -Skip $keepBuildLogs
        foreach ($directory in $old) { Remove-Item -LiteralPath $directory.FullName -Recurse -Force -ErrorAction SilentlyContinue }
    }
    Write-Host ("Clean: freed {0:N2} GB; free space now {1:N1} GB" -f $freed, ((Get-PSDrive -Name ($repoRoot.Substring(0, 1))).Free / 1GB))
}

function Backup-Windows {
    $exe = Join-Path $repoRoot 'release/moemusicplayer.exe'
    if (-not (Test-Path -LiteralPath $exe)) { return }
    $directory = Join-Path $repoRoot 'release/backups'
    New-Item -ItemType Directory -Path $directory -Force | Out-Null
    $hash = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash.Substring(0, 8)
    $stamp = [TimeZoneInfo]::ConvertTimeBySystemTimeZoneId([DateTimeOffset]::UtcNow, 'Taipei Standard Time').ToString('yyyyMMdd-HHmmss')
    Copy-Item -LiteralPath $exe -Destination (Join-Path $directory "backup-$stamp-$hash.exe")
    Get-ChildItem -LiteralPath $directory -Filter 'backup-*.exe' -File | Sort-Object Name -Descending | Select-Object -Skip $keepExeBackups | Remove-Item -Force
}

# Pure (no system calls, so it can be tested with made-up input): the port the player's CDP should use. Starts at
# $StartPort and returns the first port that no Windows excluded range covers and that is not in $OccupiedPorts.
# $ExcludedRangeLines is the text `netsh int ipv4 show excludedportrange protocol=tcp` prints: only lines made of two
# numbers (start, end; a trailing * marks an administered exclusion) count, so headings in any language are ignored.
# An excluded range is stepped over in one move; an occupied port costs one of $MaxOccupiedSkips tries. Returns 0 when
# nothing is usable (that many candidates were occupied, or the ranges run to the last port).
function Select-CdpPort([string[]]$ExcludedRangeLines, [int]$StartPort, [int[]]$OccupiedPorts = @(), [int]$MaxOccupiedSkips = 50) {
    $ranges = New-Object 'System.Collections.Generic.List[int[]]'
    foreach ($line in $ExcludedRangeLines) {
        if ($line -match '^\s*(\d+)\s+(\d+)\s*\*?\s*$') { $ranges.Add([int[]]@([int]$Matches[1], [int]$Matches[2])) }
    }
    $port = $StartPort
    $skipped = 0
    while ($port -ge 1 -and $port -le 65535) {
        $covering = $null
        foreach ($range in $ranges) {
            if ($port -ge $range[0] -and $port -le $range[1]) { $covering = $range; break }
        }
        if ($covering) { $port = $covering[1] + 1; continue }
        if ($OccupiedPorts -notcontains $port) { return $port }
        $skipped++
        if ($skipped -ge $MaxOccupiedSkips) { return 0 }
        $port++
    }
    return 0
}

# The excluded ranges change from boot to boot (Hyper-V / WSL reserve them dynamically), so they are read on every
# restart. No output (netsh missing or failing) means no known range.
function Get-ExcludedPortRangeLines {
    try { return @(& netsh int ipv4 show excludedportrange protocol=tcp) } catch { return @() }
}

function Get-ListeningTcpPorts {
    try { return @([Net.NetworkInformation.IPGlobalProperties]::GetIPGlobalProperties().GetActiveTcpListeners() | ForEach-Object { $_.Port }) } catch { return @() }
}

# The port the running player was started with, for other tools: digits and one LF, UTF-8 without a BOM. 0 = the
# player runs without a debugging port, so the file is removed instead of keeping a port nothing listens on.
function Save-CdpPort([int]$Port) {
    try {
        if ($Port -le 0) { Remove-Item -LiteralPath $cdpPortFile -Force -ErrorAction SilentlyContinue; return }
        New-Item -ItemType Directory -Path (Split-Path -Parent $cdpPortFile) -Force | Out-Null
        [IO.File]::WriteAllText($cdpPortFile, "$Port`n", (New-Object Text.UTF8Encoding($false)))
    }
    catch { Write-Host "WARNING: could not update ${cdpPortFile}: $($_.Exception.Message)" -ForegroundColor Yellow }
}

# $CdpPort 0 = no debugging port (only when no port is usable; the player still has to start).
function New-PlayerStartInfo([string]$Exe, [int]$CdpPort = 0) {
    $info = New-Object Diagnostics.ProcessStartInfo
    $info.FileName = $Exe
    $info.WorkingDirectory = Split-Path -Parent $Exe
    $info.UseShellExecute = $false
    # Allow only ordinary Windows session variables, not caller-provided MOE/TAURI/test overrides.
    $info.EnvironmentVariables.Clear()
    foreach ($name in @('SystemRoot', 'WINDIR', 'SystemDrive', 'ComSpec', 'PATH', 'PATHEXT', 'TEMP', 'TMP', 'USERPROFILE', 'HOMEDRIVE', 'HOMEPATH', 'LOCALAPPDATA', 'APPDATA', 'PROGRAMDATA', 'ProgramFiles', 'ProgramFiles(x86)', 'CommonProgramFiles', 'CommonProgramFiles(x86)', 'USERNAME', 'USERDOMAIN', 'COMPUTERNAME', 'OS', 'PROCESSOR_ARCHITECTURE', 'NUMBER_OF_PROCESSORS', 'SESSIONNAME')) {
        $value = [Environment]::GetEnvironmentVariable($name)
        if ($null -ne $value) { $info.EnvironmentVariables[$name] = $value }
    }
    # Standing project mechanism: WebView2 CDP on localhost (the port Restart-Windows chose), not Chrome/Edge.
    if ($CdpPort -gt 0) { $info.EnvironmentVariables['WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS'] = "--remote-debugging-port=$CdpPort" }
    return $info
}

function Start-DetachedPlayer([Diagnostics.ProcessStartInfo]$Info) {
    # No inherited console or stdio handles: npm/build callers can exit while the GUI stays open.
    if (-not ('MoeBuild.NativeProcess' -as [type])) {
        Add-Type -TypeDefinition @"
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
namespace MoeBuild {
    public static class NativeProcess {
        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        struct StartupInfo {
            public int cb;
            public string reserved, desktop, title;
            public int x, y, xSize, ySize, xChars, yChars, fill, flags;
            public short show, reservedSize;
            public IntPtr reservedBytes, stdin, stdout, stderr;
        }
        [StructLayout(LayoutKind.Sequential)]
        struct ProcessInfo { public IntPtr process, thread; public int pid, tid; }
        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        static extern bool CreateProcess(string app, System.Text.StringBuilder command, IntPtr processAttributes,
            IntPtr threadAttributes, bool inheritHandles, int flags, IntPtr environment, string cwd,
            ref StartupInfo startup, out ProcessInfo process);
        [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);
        public static int Start(string exe, string cwd, string environment) {
            var startup = new StartupInfo(); startup.cb = Marshal.SizeOf(startup);
            ProcessInfo process;
            IntPtr block = Marshal.StringToHGlobalUni(environment);
            // CREATE_UNICODE_ENVIRONMENT | DETACHED_PROCESS, plus CREATE_BREAKAWAY_FROM_JOB so a calling shell's job
            // object does not keep the caller alive for as long as the player runs (build-all would never finish).
            const int flags = 0x01000428; // + NORMAL_PRIORITY_CLASS: not the script's below-normal class
            try {
                if (!CreateProcess(exe, new System.Text.StringBuilder("\"" + exe + "\""), IntPtr.Zero,
                    IntPtr.Zero, false, flags, block, cwd, ref startup, out process)) {
                    int error = Marshal.GetLastWin32Error();
                    if (error != 5) throw new Win32Exception(error); // 5 = the job forbids breakaway; retry without it
                    if (!CreateProcess(exe, new System.Text.StringBuilder("\"" + exe + "\""), IntPtr.Zero,
                        IntPtr.Zero, false, 0x00000428, block, cwd, ref startup, out process))
                        throw new Win32Exception(Marshal.GetLastWin32Error());
                }
                try { return process.pid; }
                finally { CloseHandle(process.thread); CloseHandle(process.process); }
            } finally { Marshal.FreeHGlobal(block); }
        }
    }
}
"@
    }
    $entries = @($Info.EnvironmentVariables.Keys | Sort-Object | ForEach-Object { $_ + '=' + $Info.EnvironmentVariables[$_] })
    $block = ($entries -join [char]0) + [char]0 + [char]0
    $id = [MoeBuild.NativeProcess]::Start($Info.FileName, $Info.WorkingDirectory, $block)
    return [Diagnostics.Process]::GetProcessById($id)
}

function Restart-Windows {
    $exe = Join-Path $repoRoot 'release/moemusicplayer.exe'
    if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) { throw "Missing executable: $exe" }
    # A restart must not change the user's state (ADR 0064): the player records play / pause in settings.json as they
    # change, so after a force-stop the new build plays on when the old one was playing and stays paused when it was
    # paused. Force-stop needs nothing from the old process (a normal close can be refused while library work runs);
    # the position comes back from the last session checkpoint. Nothing is paused first, and no playback arguments,
    # settings/DB edits, or play command are used.
    # Once the old player is stopped, nothing below may leave it stopped: the CDP port is therefore chosen first,
    # while the old player still runs, and a missing port never prevents the new player from starting.
    $excluded = @(Get-ExcludedPortRangeLines)
    $port = Select-CdpPort $excluded $cdpPreferredPort
    if ($port -ne $cdpPreferredPort) { Write-Host "CDP port $cdpPreferredPort is in a Windows excluded port range; first port outside the ranges: $port" }
    $old = @(Get-Process -Name moemusicplayer -ErrorAction SilentlyContinue)
    $stopError = $null
    try {
        foreach ($process in $old) {
            $null = $process.Handle
            Stop-Process -Id $process.Id -Force -ErrorAction Stop
            if (-not $process.WaitForExit(10000)) { throw "Old player PID $($process.Id) did not exit" }
        }
    }
    catch { $stopError = $_ }
    # A stop error with a player still running is the old failure (nothing was replaced). With none left running
    # (for example it exited on its own in between), the new player still has to start.
    if ($stopError -and @(Get-Process -Name moemusicplayer -ErrorAction SilentlyContinue).Count -gt 0) { throw $stopError }
    # "Already occupied" can only be judged now: until it exited, the old player held its own debugging port, and its
    # WebView2 processes may take a moment to let go of it.
    $occupied = @(Get-ListeningTcpPorts)
    if ($old.Count -gt 0 -and $port -gt 0) {
        $released = [DateTime]::UtcNow.AddSeconds(5)
        while (($occupied -contains $port) -and [DateTime]::UtcNow -lt $released) {
            Start-Sleep -Milliseconds 100
            $occupied = @(Get-ListeningTcpPorts)
        }
    }
    $free = Select-CdpPort $excluded $cdpPreferredPort $occupied
    if ($free -ne $port -and $free -gt 0) { Write-Host "CDP port $port is occupied by another program; using $free" }
    $port = $free
    if ($port -le 0) {
        $player = Start-DetachedPlayer (New-PlayerStartInfo $exe)
        Save-CdpPort 0
        throw "No usable CDP port from $cdpPreferredPort up (Windows excluded ranges and ports other programs occupy); player PID $($player.Id) was started without a debugging port"
    }
    $player = Start-DetachedPlayer (New-PlayerStartInfo $exe $port)
    $script:cdpPort = $port
    Save-CdpPort $port
    # Do not wait on the player's lifetime. Verify startup/CDP only, then continue Android.
    $deadline = [DateTime]::UtcNow.AddSeconds(45)
    do {
        Start-Sleep -Milliseconds 500
        if ($player.HasExited) { throw "Player exited during startup: $($player.ExitCode)" }
        try { $version = Invoke-RestMethod "http://127.0.0.1:$port/json/version" -TimeoutSec 2 } catch { $version = $null }
        if ($version.webSocketDebuggerUrl) {
            Write-Host "Player PID $($player.Id); CDP http://127.0.0.1:$port (port also in $cdpPortFile)"
            Get-ChildItem (Join-Path $repoRoot 'release') -Filter '.moemusicplayer.previous.*.bak' -File | Sort-Object LastWriteTime -Descending | Select-Object -Skip $keepPreviousExecutables | Remove-Item -Force -ErrorAction SilentlyContinue
            return
        }
    } while ([DateTime]::UtcNow -lt $deadline)
    throw "Player started, but CDP port $port did not become ready within 45 seconds"
}

function Find-Adb {
    $command = Get-Command adb.exe -CommandType Application -ErrorAction SilentlyContinue
    if ($command) { return $command.Source }
    foreach ($root in @($env:ANDROID_HOME, $env:ANDROID_SDK_ROOT, (Join-Path $env:LOCALAPPDATA 'Android/Sdk'))) {
        if ($root) {
            $candidate = Join-Path $root 'platform-tools/adb.exe'
            if (Test-Path -LiteralPath $candidate -PathType Leaf) { return $candidate }
        }
    }
    throw 'adb.exe not found on PATH or in Android SDK platform-tools'
}

# The adb server must be running before the device processes start, so their many parallel adb clients do not race to
# start it. Output goes to files: a server started from a piped client could keep the pipe open.
function Start-AdbServer([string]$Adb) {
    $out = Join-Path $logDirectory 'adb-start-server.log'
    $process = Start-Process -FilePath $Adb -ArgumentList 'start-server' -NoNewWindow -PassThru -RedirectStandardOutput $out -RedirectStandardError "$out.err"
    if (-not $process.WaitForExit(15000)) { Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue; throw 'adb start-server did not finish within 15 s' }
}

# One process per device (scripts/android-device-install.ps1): it tries every place the device can be in parallel
# (already-connected transports, every known address, mDNS), confirms the model, and installs on the first match.
function Start-DeviceInstall($Device, [string]$Apk, [string]$Adb) {
    $script = Join-Path $PSScriptRoot 'android-device-install.ps1'
    $result = Join-Path $logDirectory ("install-$($Device.Name).json")
    $log = Join-Path $logDirectory ("install-$($Device.Name).log")
    $addresses = $Device.Addresses -join ','
    $arguments = '-NoProfile -NonInteractive -ExecutionPolicy Bypass -File "{0}" -Name "{1}" -Model "{2}" -Addresses "{3}" -Apk "{4}" -AdbPath "{5}" -ResultPath "{6}"' -f $script, $Device.Name, $Device.Model, $addresses, $Apk, $Adb, $result
    if ($DryRun) { $arguments += ' -DryRun' }
    return Start-Process -FilePath $powershell -ArgumentList $arguments -NoNewWindow -PassThru -RedirectStandardOutput $log -RedirectStandardError "$log.err"
}

$planned = @()
$buildsFrontend = -not $InstallOnly -and -not ($SkipWindows -and $SkipAndroid)
if (-not $InstallOnly) { $planned += 'Clean old build data' }
if ($buildsFrontend) { $planned += 'Frontend build (once, shared)' }
if (-not $InstallOnly) { $planned += 'Builds: Windows + Android in parallel' }
if (-not $SkipWindows) { $planned += "Windows$fastWord build + verified deploy", $restartStep }
# A device is identified by its model (ro.product.model), never by an address alone: an address can be reused by
# another device. Addresses lists every place it is known to answer; add more as they appear.
$devices = @(
    @{ Name = 'G8142'; Model = 'G8142'; Addresses = @('192.168.1.35:5555') },
    @{ Name = 'NX809J'; Model = 'NX809J'; Addresses = @('192.168.1.10:5555', '100.70.68.65:5555') },
    @{ Name = 'liuqin'; Model = '23046RP50C'; Addresses = @('192.168.1.92:5555') }
)
$installStep = 'Android installs (3 devices, parallel)'
if ($DryRun) { $installStep = 'Android device discovery (dry run, parallel)' }
if (-not $SkipAndroid) {
    if (-not $InstallOnly) { $planned += "Android$fastWord build" }
    $planned += 'Android APK + adb preflight', $installStep
    foreach ($device in $devices) { $planned += "Android install $($device.Name) [model $($device.Model)]" }
}
Push-Location -LiteralPath $repoRoot
try {
    if (-not $InstallOnly) { Invoke-Step 'Clean old build data' { Clear-OldBuildData } }
    # The frontend is built once here; both builds below skip Tauri's beforeBuildCommand (-SkipFrontendBuild).
    if ($buildsFrontend) { Invoke-Step 'Frontend build (once, shared)' { Invoke-FrontendBuild } }
    # Windows and Android build at the same time (they use different target directories); the player restart happens as
    # soon as the Windows build is done, while the Android build keeps running.
    if (-not $InstallOnly) { Invoke-Step 'Builds: Windows + Android in parallel' {
        $phaseStarted = Get-Date
        $sampler = Start-RamSampler
        $script:windowsBuild = $null
        $script:androidBuild = $null
        try {
            if (-not $SkipWindows) { Backup-Windows; $script:windowsBuild = Start-Build 'release-windows.ps1' 'windows.log' }
            if (-not $SkipAndroid) { $script:androidBuild = Start-Build 'build-android-release.ps1' 'android.log' }
            if ($script:windowsBuild) {
                $seconds = Wait-Build $script:windowsBuild
                $detail = if ($SkipAndroid) { 'built alone' } else { 'built in parallel with Android' }
                $detail = Add-MainCrateDetail $detail $script:windowsBuild 'Windows'
                $results.Add([pscustomobject]@{ Step = "Windows$fastWord build + verified deploy"; Result = 'OK'; Seconds = $seconds; Detail = $detail })
                Write-Host ("--- Windows$fastWord build done in {0:N1} s ---" -f $seconds)
                $timer = [Diagnostics.Stopwatch]::StartNew()
                try { Restart-Windows }
                catch {
                    $restartSeconds = [math]::Round($timer.Elapsed.TotalSeconds, 1)
                    $results.Add([pscustomobject]@{ Step = $restartStep; Result = 'FAILED'; Seconds = $restartSeconds; Detail = $_.Exception.Message })
                    throw
                }
                $restartSeconds = [math]::Round($timer.Elapsed.TotalSeconds, 1)
                $results.Add([pscustomobject]@{ Step = $restartStep; Result = 'OK'; Seconds = $restartSeconds; Detail = "CDP port $($script:cdpPort); started while the Android build was running" })
                Write-Host ("--- Windows restart done in {0:N1} s; CDP port {1} ---" -f $restartSeconds, $script:cdpPort)
            }
            if ($script:androidBuild) {
                $seconds = Wait-Build $script:androidBuild
                $detail = if ($SkipWindows) { 'built alone' } else { 'built in parallel with Windows' }
                $detail = Add-MainCrateDetail $detail $script:androidBuild 'Android'
                $results.Add([pscustomobject]@{ Step = "Android$fastWord build"; Result = 'OK'; Seconds = $seconds; Detail = $detail })
                Write-Host ("--- Android$fastWord build done in {0:N1} s ---" -f $seconds)
            }
        }
        finally {
            $script:ramInfo = Stop-RamSampler $sampler
        }
        $script:buildWallSeconds = [math]::Round(((Get-Date) - $phaseStarted).TotalSeconds, 1)
        Write-Host ("  builds overlapped: wall {0:N1} s (Windows {1:N1} s + Android {2:N1} s counted from their own start)" -f $script:buildWallSeconds, [double](($results | Where-Object Step -like "Windows$fastWord build*" | Measure-Object Seconds -Sum).Sum), [double](($results | Where-Object Step -eq "Android$fastWord build" | Measure-Object Seconds -Sum).Sum))
    } }
    if (-not $SkipAndroid) {
        $apk = Join-Path $repoRoot 'src-tauri/gen/android/app/build/outputs/apk/universal/release/app-universal-release.apk'
        Invoke-Step 'Android APK + adb preflight' {
            if (-not $DryRun) {
                if (-not (Test-Path -LiteralPath $apk -PathType Leaf) -or (Get-Item -LiteralPath $apk).Length -le 0) { throw "Missing/empty APK: $apk" }
                $script:apkTime = [TimeZoneInfo]::ConvertTimeBySystemTimeZoneId((Get-Item -LiteralPath $apk).LastWriteTimeUtc, 'Taipei Standard Time').ToString('yyyy-MM-dd HH:mm:ss') + ' UTC+8 (Taipei)'
            }
            $script:adb = Find-Adb
            Start-AdbServer $script:adb
        }
        Invoke-Step $installStep {
            $processes = @{}
            foreach ($device in $devices) { $processes[$device.Name] = Start-DeviceInstall $device $apk $script:adb }
            $deadline = (Get-Date).AddSeconds(300)
            while (($processes.Values | Where-Object { -not $_.HasExited })) {
                if ((Get-Date) -gt $deadline) {
                    foreach ($process in $processes.Values) { if (-not $process.HasExited) { Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue } }
                    break
                }
                Start-Sleep -Milliseconds 400
            }
            $failedDevices = @()
            $absentDevices = @()
            foreach ($device in $devices) {
                $name = "Android install $($device.Name) [model $($device.Model)]"
                $path = Join-Path $logDirectory ("install-$($device.Name).json")
                $result = if (Test-Path -LiteralPath $path) { Get-Content -LiteralPath $path -Encoding UTF8 -Raw | ConvertFrom-Json } else { $null }
                $status = if ($result) { $result.result } else { 'FAILED' }
                $seconds = if ($result) { [double]$result.seconds } else { 0 }
                $detail = if ($result) { $result.detail } else { "no result file (timed out or crashed); log $logDirectory/install-$($device.Name).log" }
                $transport = if ($result) { $result.transport } else { $null }
                $results.Add([pscustomobject]@{ Step = $name; Result = $status; Seconds = $seconds; Detail = $detail; Transport = $transport })
                # A phone or tablet is a mobile device: being away from the network is normal, so only a device that
                # answered and then failed to install counts as a failure. FOUND is the dry-run success.
                if ($status -eq 'UNREACHABLE') { $absentDevices += $device.Name } elseif ($status -ne 'OK' -and $status -ne 'FOUND') { $failedDevices += $device.Name }
                Write-Host ("{0,-8} {1,-11} {2,6:N1} s  {3}" -f $device.Name, $status, $seconds, $detail)
                if ($result) {
                    Write-Host ("           {0}; {1}" -f $result.devicesList, $result.mdns)
                    foreach ($candidate in @($result.candidates)) {
                        Write-Host ("           {0,-22} {1,-6} {2,5:N2}-{3,5:N2} s  {4}  [{5}]" -f $candidate.address, $candidate.source, [double]$candidate.start, [double]$candidate.end, $candidate.outcome, $candidate.log)
                    }
                }
            }
            if ($absentDevices.Count -gt 0) { Write-Host ("  not on the network (normal for a mobile device): {0}" -f ($absentDevices -join ', ')) }
            if ($failedDevices.Count -gt 0) { throw "Install failed on: $($failedDevices -join ', ')" }
        }
    }
}
catch { $failed = $true }
finally {
    $totalSeconds = [math]::Round(((Get-Date) - $runStarted).TotalSeconds, 1)
    foreach ($name in $planned) {
        if (-not ($results | Where-Object Step -eq $name)) { $results.Add([pscustomobject]@{ Step = $name; Result = 'NOT RUN'; Seconds = 0; Detail = 'Stopped after an earlier failure' }) }
    }
    Write-Host "`n=== Final summary (total $totalSeconds s) ==="
    $results | Format-Table -AutoSize -Wrap | Out-Host
    if ($SkipWindows) { Write-Host 'Windows: SKIPPED' }
    if ($SkipAndroid) { Write-Host 'Android: SKIPPED' }
    Write-Host "APK timestamp: $apkTime"
    Write-Host "Logs: $logDirectory"
    $results | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $logDirectory 'summary.json') -Encoding UTF8
    # Per-run timing history: one JSON line per run, so step durations can be compared across runs.
    $timings = [pscustomobject]@{
        startedAt = $runStarted.ToString('yyyy-MM-ddTHH:mm:sszzz')
        totalSeconds = $totalSeconds
        failed = $failed
        windows = -not $SkipWindows
        android = -not $SkipAndroid
        buildWallSeconds = $script:buildWallSeconds
        ram = $script:ramInfo
        steps = @($results | ForEach-Object {
                $row = [pscustomobject]@{ step = $_.Step; result = $_.Result; seconds = $_.Seconds; detail = $_.Detail }
                if ($_.PSObject.Properties['Transport'] -and $_.Transport) { $row | Add-Member -NotePropertyName transport -NotePropertyValue $_.Transport }
                $row
            })
    }
    # A dry run builds and installs nothing, so it stays out of the timing history.
    if (-not $DryRun) {
        $historyDirectory = Join-Path $repoRoot 'release'
        if (-not (Test-Path -LiteralPath $historyDirectory)) { New-Item -ItemType Directory -Path $historyDirectory -Force | Out-Null }
        Add-Content -LiteralPath (Join-Path $historyDirectory 'build-all-timings.jsonl') -Value ($timings | ConvertTo-Json -Depth 5 -Compress) -Encoding UTF8
    }
    # Device rows repeat the time already counted by the parallel install step, so they stay out of the per-platform sums.
    $deviceRows = @($results | Where-Object { $_.Step -match '^Android install .+ \[' })
    $platformRows = @($results | Where-Object { $_.Step -notmatch '^Android install .+ \[' })
    $windowsSeconds = [double](($platformRows | Where-Object { $_.Step -like 'Windows*' } | Measure-Object Seconds -Sum).Sum)
    $androidSeconds = [double](($platformRows | Where-Object { $_.Step -like 'Android*' } | Measure-Object Seconds -Sum).Sum)
    Write-Host ("  Windows {0:N1} s; Android {1:N1} s (the two builds overlapped: wall {2:N1} s); total {3:N1} s; slowest device {4:N1} s" -f $windowsSeconds, $androidSeconds, [double]$script:buildWallSeconds, $totalSeconds, [double](($deviceRows | Measure-Object Seconds -Maximum).Maximum))
    if ($script:ramInfo) {
        Write-Host ("  RAM: peak used {0:N1} GB of {1:N1} GB; rust compile {2:N1} GB; java/node {3:N1} GB ({4} samples)" -f $script:ramInfo.peakUsedGb, $script:ramInfo.totalGb, $script:ramInfo.peakRustGb, $script:ramInfo.peakJavaNodeGb, $script:ramInfo.samples)
    }
    Pop-Location
}
if ($failed) { exit 1 }
exit 0