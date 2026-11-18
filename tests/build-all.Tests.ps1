# PowerShell 5 integration tests; fake builds/adb run only in a unique temp fixture.
$ErrorActionPreference = 'Stop'
$repo = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$source = Join-Path $repo 'scripts/build-all.ps1'
$tokens = $null; $errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile($source, [ref]$tokens, [ref]$errors)
if ($errors.Count) { throw "Parse errors: $errors" }
$function = $ast.FindAll({ param($node) $node -is [Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -in @('New-PlayerStartInfo', 'Start-DetachedPlayer') }, $true)
foreach ($definition in $function) { . ([scriptblock]::Create($definition.Extent.Text)) }
$env:MOE_TEST_OVERRIDE = 'must-not-inherit'
$oldWebview = $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = '--old-debug-flag'
try {
    $info = New-PlayerStartInfo 'C:\fixture\release\moemusicplayer.exe'
    if ($info.UseShellExecute -or $info.Arguments -or $info.EnvironmentVariables.ContainsKey('MOE_TEST_OVERRIDE')) { throw 'Unsafe player launch environment/arguments' }
    if ($info.EnvironmentVariables['WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS'] -ne '--remote-debugging-port=9222') { throw 'Missing canonical CDP argument' }
    Write-Host 'PASS: clean player environment, CDP 9222 and no playback arguments'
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
$frontendScript = 'node -e "if (process.env.FAKE_FRONTEND_FAIL === ''1'') process.exit(3); require(''fs'').writeFileSync(''frontend-built.txt'', ''x'')"'
$packageJson = [pscustomobject]@{ name = 'moe-build-all-fixture'; private = $true; scripts = [pscustomobject]@{ build = $frontendScript } } | ConvertTo-Json -Depth 4
[IO.File]::WriteAllText((Join-Path $fixture 'package.json'), $packageJson, [Text.UTF8Encoding]::new($false))
$fakeBuild = @(
    'param([switch]$Fast, [switch]$SkipFrontendBuild)',
    'if (-not $Fast) { throw "Expected -Fast" }',
    'if (-not $SkipFrontendBuild) { throw "Expected -SkipFrontendBuild: build-all builds the frontend once" }',
    'if (-not (Test-Path (Join-Path $PSScriptRoot "../frontend-built.txt"))) { throw "The frontend was not built before the build started" }',
    '[IO.File]::WriteAllText((Join-Path $PSScriptRoot "../android-build-ran.txt"), "x")',
    'if ($env:FAKE_BUILD_FAIL -eq "1") { exit 7 }',
    '$apk = Join-Path $PSScriptRoot "../src-tauri/gen/android/app/build/outputs/apk/universal/release/app-universal-release.apk"',
    'New-Item -ItemType Directory -Path (Split-Path $apk) -Force | Out-Null',
    '[IO.File]::WriteAllText($apk, "fixture APK, never installed on a real device")'
) -join "`n"
[IO.File]::WriteAllText((Join-Path $fixture 'scripts/build-android-release.ps1'), $fakeBuild, [Text.UTF8Encoding]::new($true))
$env:FAKE_ADB_CALLS = Join-Path $fixture 'calls.txt'
try {
    # Each device installs exactly once, on a transport whose model is that device's model.
    $expect = @{
        'success' = @{ Exit = 0; Models = '23046RP50C,G8142,NX809J'; Args = @() }
        'usb-transport' = @{ Exit = 0; Models = '23046RP50C,G8142,NX809J'; Args = @('-InstallOnly') }
        'address-reused' = @{ Exit = 0; Models = '23046RP50C,NX809J'; Args = @('-InstallOnly') }
        'dry-run' = @{ Exit = 0; Models = ''; Args = @('-DryRun') }
        'install-failure' = @{ Exit = 1; Models = '23046RP50C,G8142,NX809J'; Args = @('-InstallOnly') }
        'build-failure' = @{ Exit = 1; Models = ''; Args = @() }
        'frontend-failure' = @{ Exit = 1; Models = ''; Args = @() }
    }
    foreach ($scenario in @('success', 'usb-transport', 'address-reused', 'dry-run', 'install-failure', 'build-failure', 'frontend-failure')) {
        $env:FAKE_ADB_FAIL = if ($scenario -eq 'install-failure') { '1' } else { '0' }
        $env:FAKE_BUILD_FAIL = if ($scenario -eq 'build-failure') { '1' } else { '0' }
        $env:FAKE_ADB_USB = if ($scenario -eq 'usb-transport') { '1' } else { '0' }
        $env:FAKE_ADB_REUSE = if ($scenario -eq 'address-reused') { '1' } else { '0' }
        $env:FAKE_FRONTEND_FAIL = if ($scenario -eq 'frontend-failure') { '1' } else { '0' }
        if (Test-Path $env:FAKE_ADB_CALLS) { Remove-Item $env:FAKE_ADB_CALLS }
        foreach ($marker in @('frontend-built.txt', 'android-build-ran.txt')) { Remove-Item -LiteralPath (Join-Path $fixture $marker) -ErrorAction SilentlyContinue }
        $extra = $expect[$scenario].Args
        $timer = [Diagnostics.Stopwatch]::StartNew()
        & (Join-Path $PSHOME 'powershell.exe') -NoProfile -NonInteractive -ExecutionPolicy Bypass -File (Join-Path $fixture 'scripts/build-all.ps1') -SkipWindows @extra
        $exit = $LASTEXITCODE
        if (($exit -eq 0) -ne ($expect[$scenario].Exit -eq 0)) { throw "$scenario returned exit $exit" }
        $calls = @(if (Test-Path $env:FAKE_ADB_CALLS) { Get-Content $env:FAKE_ADB_CALLS })
        $models = (@($calls | ForEach-Object { ($_ -split '@')[0] } | Sort-Object)) -join ','
        if ($models -ne $expect[$scenario].Models) { throw "$scenario installed on [$($calls -join ', ')], expected models [$($expect[$scenario].Models)]" }
        if ($scenario -eq 'usb-transport' -and -not ($calls -contains 'G8142@USBSER123')) { throw "USB transport not used: $calls" }
        if ($scenario -eq 'address-reused' -and ($calls -match '192\.168\.1\.35')) { throw "Installed on a reused address: $calls" }
        # The frontend is built once before any build; install-only runs build nothing; a failed frontend stops the run.
        $frontendBuilt = Test-Path -LiteralPath (Join-Path $fixture 'frontend-built.txt')
        $buildRan = Test-Path -LiteralPath (Join-Path $fixture 'android-build-ran.txt')
        $expectBuild = $scenario -in @('success', 'build-failure')
        if ($frontendBuilt -ne ($scenario -in @('success', 'build-failure'))) { throw "$scenario frontend built: $frontendBuilt" }
        if ($buildRan -ne $expectBuild) { throw "$scenario Android build ran: $buildRan" }
        if ($scenario -eq 'success') {
            $history = @(Get-Content -LiteralPath (Join-Path $fixture 'release/build-all-timings.jsonl') -Encoding UTF8)[-1] | ConvertFrom-Json
            $steps = @($history.steps | ForEach-Object { $_.step })
            if ($steps[0] -ne 'Clean old build data' -or $steps[1] -ne 'Frontend build (once, shared)') { throw "Unexpected step order: $($steps -join ', ')" }
            $androidStep = @($history.steps | Where-Object step -eq 'Android fast build')[0]
            if ($androidStep.detail -notmatch 'main crate compiled 0x') { throw "Missing main crate compile count: $($androidStep.detail)" }
        }
        Write-Host ("PASS: {0} (exit {1}, {2:N1} s) {3}" -f $scenario, $exit, $timer.Elapsed.TotalSeconds, ($calls -join ', '))
        Start-Sleep -Seconds 1
    }} finally {
    foreach ($name in @('FAKE_ADB_CALLS', 'FAKE_ADB_FAIL', 'FAKE_BUILD_FAIL', 'FAKE_ADB_USB', 'FAKE_ADB_REUSE', 'FAKE_FRONTEND_FAIL')) { Remove-Item "Env:$name" -ErrorAction SilentlyContinue }
    Remove-Item -LiteralPath $fixture -Recurse -Force
}
