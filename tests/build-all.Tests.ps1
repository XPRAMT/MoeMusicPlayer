# PowerShell 5 integration tests; fake builds/adb run only in a unique temp fixture.
$ErrorActionPreference = 'Stop'
$repo = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$source = Join-Path $repo 'scripts/build-all.ps1'
$tokens = $null; $errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile($source, [ref]$tokens, [ref]$errors)
if ($errors.Count) { throw "Parse errors: $errors" }
$function = $ast.FindAll({ param($node) $node -is [Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -in @('New-PlayerStartInfo', 'Start-DetachedPlayer', 'Select-CdpPort') }, $true)
foreach ($definition in $function) { . ([scriptblock]::Create($definition.Extent.Text)) }
# CDP port choice (pure function, made-up netsh output; no netsh, no player). The real output of this PC is a fixture:
# Chinese headings and administered (*) exclusions.
function Assert-CdpPort([string]$Case, [int]$Expected, [string[]]$Lines, [int[]]$Occupied = @()) {
    $actual = Select-CdpPort $Lines 9222 $Occupied
    if ($actual -ne $Expected) { throw "CDP port [$Case]: got $actual, expected $Expected" }
}
$realNetsh = [IO.File]::ReadAllLines((Join-Path $PSScriptRoot 'fixtures/netsh-excluded-port-ranges-zh-tw.txt'), [Text.Encoding]::UTF8)
if (-not ($realNetsh -match '^\s*50000\s+50059\s+\*\s*$') -or -not ($realNetsh -match '[^\x00-\x7F]')) { throw 'The netsh fixture lost its administered rows or its Chinese headings' }
Assert-CdpPort 'no netsh output' 9222 @()
Assert-CdpPort '9222 not excluded' 9222 @('      2390        2489', '      5357        5357', '     50000       50059     *')
Assert-CdpPort '9128-9227 excluded' 9228 @('      9128        9227')
Assert-CdpPort 'two adjacent ranges' 9328 @('      9128        9227', '      9228        9327')
Assert-CdpPort 'ranges listed out of order' 9328 @('      9228        9327', '      9128        9227')
Assert-CdpPort 'one-port range' 9223 @('      9222        9222')
Assert-CdpPort 'administered (*) range' 9300 @('      9200        9299     *')
Assert-CdpPort 'real output of this PC' 9228 $realNetsh
Assert-CdpPort 'real output, 9228 occupied' 9229 $realNetsh @(9228)
Assert-CdpPort 'preferred port occupied' 9224 @() @(9222, 9223)
Assert-CdpPort 'occupied port in front of a range' 9328 @('      9223        9327') @(9222)
Assert-CdpPort 'nothing free within 50 tries' 0 @() @(9222..9271)
Assert-CdpPort '49 occupied, the 50th is free' 9271 @() @(9222..9270)
Assert-CdpPort 'ranges run to the last port' 0 @('      9000       65535')
Write-Host 'PASS: CDP port choice (excluded ranges, occupied ports, real netsh output)'
# Restart-Windows stops the real player, so it is never run here; its order is checked on the source instead: the port
# is chosen from the excluded ranges before the old player is stopped (a reserved port must not leave the player
# closed), and "occupied" is judged only after the stop (until then the old player holds its own port).
$restart = $ast.Find({ param($node) $node -is [Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq 'Restart-Windows' }, $true)
$restartCommands = @($restart.FindAll({ param($node) $node -is [Management.Automation.Language.CommandAst] }, $true))
$order = foreach ($name in @('Get-ExcludedPortRangeLines', 'Select-CdpPort', 'Stop-Process', 'Get-ListeningTcpPorts', 'Start-DetachedPlayer')) {
    $first = @($restartCommands | Where-Object { $_.GetCommandName() -eq $name } | Sort-Object { $_.Extent.StartOffset })[0]
    if (-not $first) { throw "Restart-Windows no longer calls $name" }
    $first.Extent.StartOffset
}
if ((@($order | Sort-Object) -join ',') -ne ($order -join ',')) { throw "Restart-Windows order changed (offsets $($order -join ', ')): choose the CDP port before stopping the old player, check occupied ports after" }
if ($restart.Extent.Text -match '9222') { throw 'Restart-Windows must use the chosen port, not a fixed 9222' }
Write-Host 'PASS: Restart-Windows chooses the CDP port before it stops the old player'
$env:MOE_TEST_OVERRIDE = 'must-not-inherit'
$oldWebview = $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = '--old-debug-flag'
try {
    $info = New-PlayerStartInfo 'C:\fixture\release\moemusicplayer.exe' 9228
    if ($info.UseShellExecute -or $info.Arguments -or $info.EnvironmentVariables.ContainsKey('MOE_TEST_OVERRIDE')) { throw 'Unsafe player launch environment/arguments' }
    if ($info.EnvironmentVariables['WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS'] -ne '--remote-debugging-port=9228') { throw 'Missing CDP argument for the chosen port' }
    # No usable port: the player still starts, with no debugging argument at all (never the caller's own).
    $withoutCdp = New-PlayerStartInfo 'C:\fixture\release\moemusicplayer.exe'
    if ($withoutCdp.UseShellExecute -or $withoutCdp.Arguments -or $withoutCdp.EnvironmentVariables.ContainsKey('WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS')) { throw 'A player started without a CDP port must carry no debugging argument' }
    Write-Host 'PASS: clean player environment, CDP on the chosen port and no playback arguments'
} finally {
    $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = $oldWebview
    Remove-Item Env:MOE_TEST_OVERRIDE
}
$fixture = Join-Path ([IO.Path]::GetTempPath()) ('moe-build-all-tests-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path (Join-Path $fixture 'scripts') -Force | Out-Null
$fakeAdb = Join-Path $fixture 'adb.exe'
$code = @"
using System;
using System.IO;
public class FakeAdb {
  static string Env(string name) { return Environment.GetEnvironmentVariable(name) ?? ""; }
  static string ModelOf(string serial) {
    if (serial == "USBSER123") return "G8142";
    if (serial.StartsWith("192.168.1.35:")) return Env("FAKE_ADB_REUSE") == "1" ? "NX809J" : "G8142";
    if (serial.StartsWith("192.168.1.10:") || serial.StartsWith("100.70.68.65:")) return "NX809J";
    if (serial.StartsWith("192.168.1.92:")) return "23046RP50C";
    return "unknown";
  }
  public static int Main(string[] args) {
    if (args.Length == 0) { System.Threading.Thread.Sleep(1000); return 0; }
    if (args[0] == "start-server") return 0;
    if (args[0] == "devices") {
      Console.WriteLine("List of devices attached");
      if (Env("FAKE_ADB_USB") == "1") Console.WriteLine("USBSER123              device usb:1-1 product:x model:G8142 device:x transport_id:9");
      return 0;
    }
    if (args[0] == "mdns") { Console.WriteLine("List of discovered mdns services"); return 0; }
    if (args[0] == "connect") { Console.WriteLine("connected to " + args[1]); return 0; }
    if (args[0] == "-s" && args.Length > 2) {
      string model = ModelOf(args[1]);
      if (args[2] == "shell") { Console.WriteLine(model); return 0; }
      if (args[2] == "install") {
        // The three device processes install at the same moment: serialize the append, or one of them can hit a
        // sharing violation, crash and leave no result file (a flaky "no result file" in the success scenario).
        using (var gate = new System.Threading.Mutex(false, "MoeBuildAllTestsFakeAdbCalls")) {
          gate.WaitOne();
          try { File.AppendAllText(Env("FAKE_ADB_CALLS"), model + "@" + args[1] + "\n"); } finally { gate.ReleaseMutex(); }
        }
        if (Env("FAKE_ADB_FAIL") == "1" && model == "NX809J") { Console.WriteLine("Failure [TEST]"); return 1; }
        Console.WriteLine("Success"); return 0;
      }
    }
    return 1;
  }
}
"@
Add-Type -TypeDefinition $code -OutputAssembly $fakeAdb -OutputType ConsoleApplication
$detached = Start-DetachedPlayer (New-PlayerStartInfo $fakeAdb)
if (-not $detached.WaitForExit(10000)) { Stop-Process -Id $detached.Id -Force; throw "Detached fixture failed to exit" }
Write-Host "PASS: detached native launch with clean environment and no inherited handles"
$script = [IO.File]::ReadAllText($source).Replace('$script:adb = Find-Adb', ('$script:adb = ''' + $fakeAdb + ''''))
[IO.File]::WriteAllText((Join-Path $fixture 'scripts/build-all.ps1'), $script, [Text.UTF8Encoding]::new($true))
Copy-Item -LiteralPath (Join-Path $repo 'scripts/android-device-install.ps1') -Destination (Join-Path $fixture 'scripts/android-device-install.ps1')
# build-all builds the frontend once (npm run build in the repo root) before the builds; the fixture's build script
# leaves a marker, or fails when FAKE_FRONTEND_FAIL=1.
$frontendScript = 'node -e "if (process.env.FAKE_FRONTEND_FAIL === ''1'') process.exit(3); require(''fs'').writeFileSync(''frontend-built.txt'', process.env.CARGO_TERM_VERBOSE || ''unset'')"'
$packageJson = [pscustomobject]@{ name = 'moe-build-all-fixture'; private = $true; scripts = [pscustomobject]@{ build = $frontendScript } } | ConvertTo-Json -Depth 4
[IO.File]::WriteAllText((Join-Path $fixture 'package.json'), $packageJson, [Text.UTF8Encoding]::new($false))
$fakeBuild = @(
    'param([switch]$Fast, [switch]$SkipFrontendBuild)',
    'if ($env:FAKE_EXPECT_FAST -eq "1" -and -not $Fast) { throw "Expected -Fast" }',
    'if ($env:FAKE_EXPECT_FAST -eq "0" -and $Fast) { throw "Expected no -Fast" }',
    'if (-not $SkipFrontendBuild) { throw "Expected -SkipFrontendBuild: build-all builds the frontend once" }',
    'if (-not (Test-Path (Join-Path $PSScriptRoot "../frontend-built.txt"))) { throw "The frontend was not built before the build started" }',
    '[IO.File]::WriteAllText((Join-Path $PSScriptRoot "../android-build-ran.txt"), "x")',
    'if ($env:CARGO_TERM_VERBOSE -ne "true") { throw "Expected CARGO_TERM_VERBOSE=true from build-all" }',
    # A cargo-like log: coloured (ANSI) like the real one, a Dirty line before each compile of the main crate.
    'Write-Output ((''{0}[1m{0}[32m       Dirty{0}[0m moemusicplayer v0.1.0 (C:\fixture\src-tauri): the file `src-tauri\build-version.txt` has changed (1 -> 2)'') -f [char]27)',
    'Write-Output ((''{0}[1m{0}[32m   Compiling{0}[0m moemusicplayer v0.1.0 (C:\fixture\src-tauri)'') -f [char]27)',
    'if ($env:FAKE_MAIN_COMPILES -eq "2") {',
    '    Write-Output ((''{0}[1m{0}[32m       Dirty{0}[0m moemusicplayer v0.1.0 (C:\fixture\src-tauri): the file `dist\index.html` has changed (3 -> 4)'') -f [char]27)',
    '    Write-Output ((''{0}[1m{0}[32m   Compiling{0}[0m moemusicplayer v0.1.0 (C:\fixture\src-tauri)'') -f [char]27)',
    '}',
    'if ($env:FAKE_BUILD_FAIL -eq "1") { exit 7 }',
    '$apk = Join-Path $PSScriptRoot "../src-tauri/gen/android/app/build/outputs/apk/universal/release/app-universal-release.apk"',
    'New-Item -ItemType Directory -Path (Split-Path $apk) -Force | Out-Null',
    '[IO.File]::WriteAllText($apk, "fixture APK, never installed on a real device")'
) -join "`n"
[IO.File]::WriteAllText((Join-Path $fixture 'scripts/build-android-release.ps1'), $fakeBuild, [Text.UTF8Encoding]::new($true))
$env:FAKE_ADB_CALLS = Join-Path $fixture 'calls.txt'
# build-all sets CARGO_TERM_VERBOSE for its build children only; start without it so leaks show.
$oldCargoVerbose = $env:CARGO_TERM_VERBOSE
Remove-Item Env:CARGO_TERM_VERBOSE -ErrorAction SilentlyContinue
try {
    # Each device installs exactly once, on a transport whose model is that device's model.
    $expect = @{
        'success' = @{ Exit = 0; Models = '23046RP50C,G8142,NX809J'; Args = @() }
        'full-success' = @{ Exit = 0; Models = '23046RP50C,G8142,NX809J'; Args = @() }
        'recompile' = @{ Exit = 0; Models = '23046RP50C,G8142,NX809J'; Args = @() }
        'usb-transport' = @{ Exit = 0; Models = '23046RP50C,G8142,NX809J'; Args = @('-InstallOnly') }
        'address-reused' = @{ Exit = 0; Models = '23046RP50C,NX809J'; Args = @('-InstallOnly') }
        'dry-run' = @{ Exit = 0; Models = ''; Args = @('-DryRun') }
        'install-failure' = @{ Exit = 1; Models = '23046RP50C,G8142,NX809J'; Args = @('-InstallOnly') }
        'build-failure' = @{ Exit = 1; Models = ''; Args = @() }
        'frontend-failure' = @{ Exit = 1; Models = ''; Args = @() }
    }
    foreach ($scenario in @('success', 'full-success', 'recompile', 'usb-transport', 'address-reused', 'dry-run', 'install-failure', 'build-failure', 'frontend-failure')) {
        $fastRun = $scenario -ne 'full-success'
        $env:FAKE_ADB_FAIL = if ($scenario -eq 'install-failure') { '1' } else { '0' }
        $env:FAKE_BUILD_FAIL = if ($scenario -eq 'build-failure') { '1' } else { '0' }
        $env:FAKE_ADB_USB = if ($scenario -eq 'usb-transport') { '1' } else { '0' }
        $env:FAKE_ADB_REUSE = if ($scenario -eq 'address-reused') { '1' } else { '0' }
        $env:FAKE_FRONTEND_FAIL = if ($scenario -eq 'frontend-failure') { '1' } else { '0' }
        $env:FAKE_MAIN_COMPILES = if ($scenario -eq 'recompile') { '2' } else { '1' }
        $env:FAKE_EXPECT_FAST = if ($fastRun) { '1' } else { '0' }
        if (Test-Path $env:FAKE_ADB_CALLS) { Remove-Item $env:FAKE_ADB_CALLS }
        foreach ($marker in @('frontend-built.txt', 'android-build-ran.txt')) { Remove-Item -LiteralPath (Join-Path $fixture $marker) -ErrorAction SilentlyContinue }
        $extra = $expect[$scenario].Args
        $timer = [Diagnostics.Stopwatch]::StartNew()
        # Output goes to a file (read below for the NOTE line), then to the host as before.
        $runLog = Join-Path $fixture "run-$scenario.log"
        $fastArgument = if ($fastRun) { @('-Fast') } else { @() }
        $runArguments = (@('-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', ('"' + (Join-Path $fixture 'scripts/build-all.ps1') + '"'), '-SkipWindows') + $fastArgument + @($extra)) -join ' '
        $run = Start-Process -FilePath (Join-Path $PSHOME 'powershell.exe') -ArgumentList $runArguments -NoNewWindow -PassThru -RedirectStandardOutput $runLog -RedirectStandardError "$runLog.err"
        $null = $run.Handle
        $run.WaitForExit()
        $exit = $run.ExitCode
        $runOutput = [IO.File]::ReadAllText($runLog) + [IO.File]::ReadAllText("$runLog.err")
        Write-Host $runOutput
        if (($exit -eq 0) -ne ($expect[$scenario].Exit -eq 0)) { throw "$scenario returned exit $exit" }
        $calls = @(if (Test-Path $env:FAKE_ADB_CALLS) { Get-Content $env:FAKE_ADB_CALLS })
        $models = (@($calls | ForEach-Object { ($_ -split '@')[0] } | Sort-Object)) -join ','
        if ($models -ne $expect[$scenario].Models) { throw "$scenario installed on [$($calls -join ', ')], expected models [$($expect[$scenario].Models)]" }
        if ($scenario -eq 'usb-transport' -and -not ($calls -contains 'G8142@USBSER123')) { throw "USB transport not used: $calls" }
        if ($scenario -eq 'address-reused' -and ($calls -match '192\.168\.1\.35')) { throw "Installed on a reused address: $calls" }
        # The frontend is built once before any build; install-only runs build nothing; a failed frontend stops the run.
        $frontendBuilt = Test-Path -LiteralPath (Join-Path $fixture 'frontend-built.txt')
        $buildRan = Test-Path -LiteralPath (Join-Path $fixture 'android-build-ran.txt')
        $expectBuild = $scenario -in @('success', 'full-success', 'recompile', 'build-failure')
        if ($frontendBuilt -ne $expectBuild) { throw "$scenario frontend built: $frontendBuilt" }
        if ($buildRan -ne $expectBuild) { throw "$scenario Android build ran: $buildRan" }
        # CARGO_TERM_VERBOSE reaches the build children only, not the frontend build or the caller.
        if ($frontendBuilt -and [IO.File]::ReadAllText((Join-Path $fixture 'frontend-built.txt')) -ne 'unset') { throw "$scenario CARGO_TERM_VERBOSE leaked to the frontend build" }
        if ($null -ne $env:CARGO_TERM_VERBOSE) { throw "$scenario CARGO_TERM_VERBOSE leaked to the caller" }
        if ($scenario -in @('success', 'full-success', 'recompile')) {
            $history = @(Get-Content -LiteralPath (Join-Path $fixture 'release/build-all-timings.jsonl') -Encoding UTF8)[-1] | ConvertFrom-Json
            $steps = @($history.steps | ForEach-Object { $_.step })
            if ($steps[0] -ne 'Clean old build data' -or $steps[1] -ne 'Frontend build (once, shared)') { throw "Unexpected step order: $($steps -join ', ')" }
            $androidName = if ($fastRun) { 'Android fast build' } else { 'Android build' }
            $androidStep = @($history.steps | Where-Object step -eq $androidName)[0]
            $firstReason = 'the file `src-tauri\build-version.txt` has changed (1 -> 2)'
            $secondReason = 'the file `dist\index.html` has changed (3 -> 4)'
            $expectedDetail = if ($scenario -ne 'recompile') { "built alone; main crate compiled 1x; dirty: (1) $firstReason" } else { "built alone; main crate compiled 2x (expected 1x); dirty: (1) $firstReason; (2) $secondReason" }
            if ($androidStep.detail -ne $expectedDetail) { throw "$scenario detail [$($androidStep.detail)], expected [$expectedDetail]" }
            $note = [regex]::Escape("second time because: $secondReason")
            if (($scenario -eq 'recompile') -ne ($runOutput -match $note)) { throw "$scenario NOTE with the second reason: expected $($scenario -eq 'recompile')" }
        }
        Write-Host ("PASS: {0} (exit {1}, {2:N1} s) {3}" -f $scenario, $exit, $timer.Elapsed.TotalSeconds, ($calls -join ', '))
        Start-Sleep -Seconds 1
    }} finally {
    foreach ($name in @('FAKE_ADB_CALLS', 'FAKE_ADB_FAIL', 'FAKE_BUILD_FAIL', 'FAKE_ADB_USB', 'FAKE_ADB_REUSE', 'FAKE_FRONTEND_FAIL', 'FAKE_MAIN_COMPILES', 'FAKE_EXPECT_FAST')) { Remove-Item "Env:$name" -ErrorAction SilentlyContinue }
    if ($null -ne $oldCargoVerbose) { $env:CARGO_TERM_VERBOSE = $oldCargoVerbose }
    Remove-Item -LiteralPath $fixture -Recurse -Force
}
