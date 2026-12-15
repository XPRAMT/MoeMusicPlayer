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
  public static int Main(string[] args) {
    if (args.Length == 0) { System.Threading.Thread.Sleep(1000); return 0; }
    if (args[0] == "connect") { Console.WriteLine("connected to " + args[1]); return 0; }
    if (args[0] == "-s") {
      File.AppendAllText(Environment.GetEnvironmentVariable("FAKE_ADB_CALLS"), args[1] + "\n");
      if (Environment.GetEnvironmentVariable("FAKE_ADB_FAIL") == "1" && args[1].Contains(".10:")) { Console.WriteLine("Failure [TEST]"); return 1; }
      Console.WriteLine("Success"); return 0;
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
$fakeBuild = @(
    'param([switch]$Fast)',
    'if (-not $Fast) { throw "Expected -Fast" }',
    'if ($env:FAKE_BUILD_FAIL -eq "1") { exit 7 }',
    '$apk = Join-Path $PSScriptRoot "../src-tauri/gen/android/app/build/outputs/apk/universal/release/app-universal-release.apk"',
    'New-Item -ItemType Directory -Path (Split-Path $apk) -Force | Out-Null',
    '[IO.File]::WriteAllText($apk, "fixture APK, never installed on a real device")'
) -join "`n"
[IO.File]::WriteAllText((Join-Path $fixture 'scripts/build-android-release.ps1'), $fakeBuild, [Text.UTF8Encoding]::new($true))
$env:FAKE_ADB_CALLS = Join-Path $fixture 'calls.txt'
try {
    foreach ($scenario in @('success', 'install-failure', 'build-failure')) {
        $env:FAKE_ADB_FAIL = if ($scenario -eq 'install-failure') { '1' } else { '0' }
        $env:FAKE_BUILD_FAIL = if ($scenario -eq 'build-failure') { '1' } else { '0' }
        if (Test-Path $env:FAKE_ADB_CALLS) { Remove-Item $env:FAKE_ADB_CALLS }
        & (Join-Path $PSHOME 'powershell.exe') -NoProfile -NonInteractive -ExecutionPolicy Bypass -File (Join-Path $fixture 'scripts/build-all.ps1') -SkipWindows
        $exit = $LASTEXITCODE
        if ($scenario -eq 'success' -and $exit -ne 0) { throw 'Successful workflow returned failure' }
        if ($scenario -ne 'success' -and $exit -eq 0) { throw "$scenario returned success" }
        $calls = @(if (Test-Path $env:FAKE_ADB_CALLS) { Get-Content $env:FAKE_ADB_CALLS })
        if ($scenario -eq 'build-failure') {
            if ($calls.Count -ne 0) { throw 'Build failure did not stop before install' }
        } elseif (($calls -join ',') -ne '192.168.1.35:5555,192.168.1.10:5555,192.168.1.92:5555') { throw "Not all devices attempted in order: $calls" }
        Write-Host "PASS: $scenario (exit $exit)"
        Start-Sleep -Seconds 1
    }
} finally {
    foreach ($name in @('FAKE_ADB_CALLS', 'FAKE_ADB_FAIL', 'FAKE_BUILD_FAIL')) { Remove-Item "Env:$name" -ErrorAction SilentlyContinue }
    Remove-Item -LiteralPath $fixture -Recurse -Force
}
