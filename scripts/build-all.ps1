<# One command: clean old build data, fast Windows build/deploy/CDP restart, fast Android build/deploy. #>
param([switch]$SkipWindows, [switch]$SkipAndroid, [switch]$DeepClean)
$ErrorActionPreference = 'Stop'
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

# Starts a build without waiting, so Windows and Android can run at the same time. Output goes to files: no pipeline,
# because a Gradle daemon can retain pipe handles after the build exits.
function Start-Build([string]$Script, [string]$LogName) {
    $log = Join-Path $logDirectory $LogName
    $stderr = "$log.stderr.log"
    Write-Host "Build started: $Script; log $log"
    $arguments = '-NoProfile -NonInteractive -ExecutionPolicy Bypass -File "' + (Join-Path $PSScriptRoot $Script) + '" -Fast'
    $build = Start-Process -FilePath $powershell -ArgumentList $arguments -NoNewWindow -PassThru -RedirectStandardOutput $log -RedirectStandardError $stderr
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

function New-PlayerStartInfo([string]$Exe) {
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
    # Standing project mechanism: WebView2 CDP on localhost:9222, not Chrome/Edge.
    $info.EnvironmentVariables['WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS'] = '--remote-debugging-port=9222'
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
            const int flags = 0x01000408;
            try {
                if (!CreateProcess(exe, new System.Text.StringBuilder("\"" + exe + "\""), IntPtr.Zero,
                    IntPtr.Zero, false, flags, block, cwd, ref startup, out process)) {
                    int error = Marshal.GetLastWin32Error();
                    if (error != 5) throw new Win32Exception(error); // 5 = the job forbids breakaway; retry without it
                    if (!CreateProcess(exe, new System.Text.StringBuilder("\"" + exe + "\""), IntPtr.Zero,
                        IntPtr.Zero, false, 0x00000408, block, cwd, ref startup, out process))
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
    # Force-stop avoids the normal close path marking the current track for auto-resume.
    # No playback arguments, settings/DB edits, or auto-play command are used.
    Get-Process -Name moemusicplayer -ErrorAction SilentlyContinue | ForEach-Object {
        $null = $_.Handle
        Stop-Process -Id $_.Id -Force -ErrorAction Stop
        if (-not $_.WaitForExit(10000)) { throw "Old player PID $($_.Id) did not exit" }
    }
    $excluded = & netsh int ipv4 show excludedportrange protocol=tcp
    foreach ($line in $excluded) {
        if ($line -match '^\s*(\d+)\s+(\d+)\s*\*?\s*$' -and 9222 -ge [int]$Matches[1] -and 9222 -le [int]$Matches[2]) {
            throw 'CDP port 9222 is in a Windows excluded port range'
        }
    }
    $listener = [Net.NetworkInformation.IPGlobalProperties]::GetIPGlobalProperties().GetActiveTcpListeners() | Where-Object Port -eq 9222
    if ($listener) { throw 'CDP port 9222 is already occupied; refusing to attach to another app' }
    $player = Start-DetachedPlayer (New-PlayerStartInfo $exe)
    # Do not wait on the player's lifetime. Verify startup/CDP only, then continue Android.
    $deadline = [DateTime]::UtcNow.AddSeconds(45)
    do {
        Start-Sleep -Milliseconds 500
        if ($player.HasExited) { throw "Player exited during startup: $($player.ExitCode)" }
        try { $version = Invoke-RestMethod 'http://127.0.0.1:9222/json/version' -TimeoutSec 2 } catch { $version = $null }
        if ($version.webSocketDebuggerUrl) {
            Write-Host "Player PID $($player.Id); CDP http://127.0.0.1:9222"
            Get-ChildItem (Join-Path $repoRoot 'release') -Filter '.moemusicplayer.previous.*.bak' -File | Sort-Object LastWriteTime -Descending | Select-Object -Skip $keepPreviousExecutables | Remove-Item -Force -ErrorAction SilentlyContinue
            return
        }
    } while ([DateTime]::UtcNow -lt $deadline)
    throw 'Player started, but CDP port 9222 did not become ready within 45 seconds'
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

# Per-device installer script started as its own process: up to 3 connect tries, waiting 2/4 s between them, then it
# gives up and writes a JSON result the parent collects. Each `adb connect` is capped at 5 s, because an unreachable
# host makes adb sit on its own TCP timeout (21 s measured) and the waits would no longer be what bounds the run.
function Start-DeviceInstall([string]$Name, [string]$Address, [string]$Apk, [string]$Adb) {
    $script = Join-Path $logDirectory ("install-$Name.ps1")
    $result = Join-Path $logDirectory ("install-$Name.json")
    $log = Join-Path $logDirectory ("install-$Name.log")
    $body = @'
param([string]$Name, [string]$Address, [string]$Apk, [string]$AdbPath, [string]$ResultPath)
$started = Get-Date
$waits = @(2, 4)
$connectTimeoutSeconds = 2
$tries = New-Object 'System.Collections.Generic.List[string]'
function Invoke-ConnectCapped([string]$AdbExe, [string]$Target, [int]$TimeoutSeconds) {
    $id = [Guid]::NewGuid().ToString('N')
    $stdout = Join-Path $env:TEMP "adb-connect-$id.out"
    $stderr = Join-Path $env:TEMP "adb-connect-$id.err"
    $process = Start-Process -FilePath $AdbExe -ArgumentList ('connect "' + $Target + '"') -NoNewWindow -PassThru -RedirectStandardOutput $stdout -RedirectStandardError $stderr
    $null = $process.Handle
    $finished = $process.WaitForExit($TimeoutSeconds * 1000)
    if (-not $finished) {
        Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
        $null = $process.WaitForExit(3000)
    }
    $text = (@((Get-Content -LiteralPath $stdout -Raw -ErrorAction SilentlyContinue), (Get-Content -LiteralPath $stderr -Raw -ErrorAction SilentlyContinue)) -join ' ').Trim()
    Remove-Item -LiteralPath $stdout, $stderr -Force -ErrorAction SilentlyContinue
    if (-not $finished) { $text = "(no answer within ${TimeoutSeconds}s) " + $text }
    return $text
}
$connected = $null
for ($i = 0; $i -le $waits.Count; $i++) {
    $out = Invoke-ConnectCapped $AdbPath $Address $connectTimeoutSeconds
    $tries.Add(("try {0}: {1}" -f ($i + 1), $out))
    if ($out -match '(already connected to|connected to)') { $connected = $Address; break }
    if ($i -lt $waits.Count) { Start-Sleep -Seconds $waits[$i] }
}
$seconds = [math]::Round(((Get-Date) - $started).TotalSeconds, 1)
if (-not $connected) {
    [pscustomobject]@{ device = $Name; result = 'UNREACHABLE'; seconds = $seconds; detail = ($tries -join ' | ') } |
        ConvertTo-Json -Compress | Set-Content -LiteralPath $ResultPath -Encoding UTF8
    exit 0
}
$install = ((& $AdbPath -s $connected install -r $Apk 2>&1) | Out-String).Trim()
$seconds = [math]::Round(((Get-Date) - $started).TotalSeconds, 1)
$ok = $install -match '(?m)^Success\s*$'
[pscustomobject]@{
    device = $Name
    result = $(if ($ok) { 'OK' } else { 'FAILED' })
    seconds = $seconds
    detail = (($install -split "`n" | Where-Object { $_.Trim() } | Select-Object -Last 1) + ' | ' + ($tries -join ' | '))
} | ConvertTo-Json -Compress | Set-Content -LiteralPath $ResultPath -Encoding UTF8
exit 0
'@
    Set-Content -LiteralPath $script -Value $body -Encoding UTF8
    $arguments = '-NoProfile -NonInteractive -ExecutionPolicy Bypass -File "{0}" -Name "{1}" -Address "{2}" -Apk "{3}" -AdbPath "{4}" -ResultPath "{5}"' -f $script, $Name, $Address, $Apk, $Adb, $result
    return Start-Process -FilePath $powershell -ArgumentList $arguments -NoNewWindow -PassThru -RedirectStandardOutput $log -RedirectStandardError "$log.err"
}

$planned = @('Clean old build data', 'Builds: Windows + Android in parallel')
if (-not $SkipWindows) { $planned += 'Windows fast build + verified deploy', 'Windows restart + CDP 9222' }
$devices = @(
    @{ Name = 'G8142'; Address = '192.168.1.35:5555' },
    @{ Name = 'NX809J'; Address = '192.168.1.10:5555' },
    @{ Name = 'liuqin'; Address = '192.168.1.92:5555' }
)
if (-not $SkipAndroid) {
    $planned += 'Android fast build', 'Android APK + adb preflight', 'Android installs (3 devices, parallel)'
    foreach ($device in $devices) { $planned += "Android install $($device.Name) [$($device.Address)]" }
}
Push-Location -LiteralPath $repoRoot
try {
    Invoke-Step 'Clean old build data' { Clear-OldBuildData }
    # Windows and Android build at the same time (they use different target directories); the player restart happens as
    # soon as the Windows build is done, while the Android build keeps running.
    Invoke-Step 'Builds: Windows + Android in parallel' {
        $phaseStarted = Get-Date
        $sampler = Start-RamSampler
        $script:windowsBuild = $null
        $script:androidBuild = $null
        try {
            if (-not $SkipWindows) { Backup-Windows; $script:windowsBuild = Start-Build 'release-windows.ps1' 'windows.log' }
            if (-not $SkipAndroid) { $script:androidBuild = Start-Build 'build-android-release.ps1' 'android.log' }
            if ($script:windowsBuild) {
                $seconds = Wait-Build $script:windowsBuild
                $results.Add([pscustomobject]@{ Step = 'Windows fast build + verified deploy'; Result = 'OK'; Seconds = $seconds; Detail = 'built in parallel with Android' })
                Write-Host ("--- Windows fast build done in {0:N1} s ---" -f $seconds)
                $timer = [Diagnostics.Stopwatch]::StartNew()
                Restart-Windows
                $restartSeconds = [math]::Round($timer.Elapsed.TotalSeconds, 1)
                $results.Add([pscustomobject]@{ Step = 'Windows restart + CDP 9222'; Result = 'OK'; Seconds = $restartSeconds; Detail = 'started while the Android build was running' })
                Write-Host ("--- Windows restart done in {0:N1} s ---" -f $restartSeconds)
            }
            if ($script:androidBuild) {
                $seconds = Wait-Build $script:androidBuild
                $results.Add([pscustomobject]@{ Step = 'Android fast build'; Result = 'OK'; Seconds = $seconds; Detail = 'built in parallel with Windows' })
                Write-Host ("--- Android fast build done in {0:N1} s ---" -f $seconds)
            }
        }
        finally {
            $script:ramInfo = Stop-RamSampler $sampler
        }
        $script:buildWallSeconds = [math]::Round(((Get-Date) - $phaseStarted).TotalSeconds, 1)
        Write-Host ("  builds overlapped: wall {0:N1} s (Windows {1:N1} s + Android {2:N1} s counted from their own start)" -f $script:buildWallSeconds, [double](($results | Where-Object Step -like 'Windows fast build*' | Measure-Object Seconds -Sum).Sum), [double](($results | Where-Object Step -eq 'Android fast build' | Measure-Object Seconds -Sum).Sum))
    }
    if (-not $SkipAndroid) {
        $apk = Join-Path $repoRoot 'src-tauri/gen/android/app/build/outputs/apk/universal/release/app-universal-release.apk'
        Invoke-Step 'Android APK + adb preflight' {
            if (-not (Test-Path -LiteralPath $apk -PathType Leaf) -or (Get-Item -LiteralPath $apk).Length -le 0) { throw "Missing/empty APK: $apk" }
            $script:apkTime = [TimeZoneInfo]::ConvertTimeBySystemTimeZoneId((Get-Item -LiteralPath $apk).LastWriteTimeUtc, 'Taipei Standard Time').ToString('yyyy-MM-dd HH:mm:ss') + ' UTC+8 (Taipei)'
            $script:adb = Find-Adb
        }
        Invoke-Step 'Android installs (3 devices, parallel)' {
            $processes = @{}
            foreach ($device in $devices) { $processes[$device.Name] = Start-DeviceInstall $device.Name $device.Address $apk $script:adb }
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
                $name = "Android install $($device.Name) [$($device.Address)]"
                $path = Join-Path $logDirectory ("install-$($device.Name).json")
                $result = if (Test-Path -LiteralPath $path) { Get-Content -LiteralPath $path -Encoding UTF8 -Raw | ConvertFrom-Json } else { $null }
                $status = if ($result) { $result.result } else { 'FAILED' }
                $seconds = if ($result) { [double]$result.seconds } else { 0 }
                $detail = if ($result) { $result.detail } else { "no result file (timed out or crashed); log $logDirectory/install-$($device.Name).log" }
                $results.Add([pscustomobject]@{ Step = $name; Result = $status; Seconds = $seconds; Detail = $detail })
                # A phone or tablet is a mobile device: being away from the network is normal, so only a device that
                # answered and then failed to install counts as a failure.
                if ($status -eq 'UNREACHABLE') { $absentDevices += $device.Name } elseif ($status -ne 'OK') { $failedDevices += $device.Name }
                Write-Host ("{0,-8} {1,-11} {2,6:N1} s  {3}" -f $device.Name, $status, $seconds, $detail)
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
        steps = @($results | ForEach-Object { [pscustomobject]@{ step = $_.Step; result = $_.Result; seconds = $_.Seconds; detail = $_.Detail } })
    }
    $historyDirectory = Join-Path $repoRoot 'release'
    if (-not (Test-Path -LiteralPath $historyDirectory)) { New-Item -ItemType Directory -Path $historyDirectory -Force | Out-Null }
    Add-Content -LiteralPath (Join-Path $historyDirectory 'build-all-timings.jsonl') -Value ($timings | ConvertTo-Json -Depth 5 -Compress) -Encoding UTF8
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