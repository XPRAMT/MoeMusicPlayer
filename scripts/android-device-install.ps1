<# Finds one Android device by model and installs the APK on it (started by build-all.ps1, one process per device).
Every place the device could be is tried at the same time:
  - transports already listed by `adb devices -l` (USB serial or any IP:port), matched by their model: field;
  - every known address of the device;
  - every address advertised by `adb mdns services` (wireless debugging; pairing services are skipped).
An address only counts after `getprop ro.product.model` on it returns this device's model, because an address can be
reused by another device. Each address follows the shared retry rule: up to 3 `adb connect` tries, each capped at 2 s,
waiting 2 s / 4 s between tries. The first confirmed transport wins: every other running adb client of this process is
killed at once, so an offline address never holds up the install, the summary or the end of the run. The device is
UNREACHABLE only after every candidate failed. -DryRun discovers and reports the transport without installing. #>
param(
    [string]$Name,
    [string]$Model,
    [string]$Addresses,
    [string]$Apk,
    [string]$AdbPath,
    [string]$ResultPath,
    [switch]$DryRun
)
$ErrorActionPreference = 'Stop'
$clock = [Diagnostics.Stopwatch]::StartNew()
$connectCapSeconds = 2
$retryWaits = @(2, 4)
$probeCapSeconds = 3
$listCapSeconds = 3
$pollMilliseconds = 50
$tempDirectory = Join-Path $env:TEMP ('moe-adb-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tempDirectory -Force | Out-Null
$children = New-Object System.Collections.ArrayList

function Get-Now { return [math]::Round($clock.Elapsed.TotalSeconds, 2) }
function ConvertTo-ModelKey([string]$Text) { return ($Text.Trim() -replace '\s+', '_').ToUpperInvariant() }

# Starts one adb client without waiting; its output goes to files (no pipes a stray process could keep open).
function Start-AdbClient([string[]]$Arguments, [double]$CapSeconds) {
    $id = [Guid]::NewGuid().ToString('N')
    $out = Join-Path $tempDirectory "$id.out"
    $err = Join-Path $tempDirectory "$id.err"
    $argumentText = (@($Arguments | ForEach-Object { '"' + $_ + '"' })) -join ' '
    $process = Start-Process -FilePath $AdbPath -ArgumentList $argumentText -NoNewWindow -PassThru -RedirectStandardOutput $out -RedirectStandardError $err
    $null = $process.Handle
    $client = [pscustomobject]@{ Process = $process; Out = $out; Err = $err; Deadline = $clock.Elapsed.TotalSeconds + $CapSeconds; Cap = $CapSeconds }
    [void]$children.Add($client)
    return $client
}

function Stop-AdbClient($Client) {
    if (-not $Client.Process.HasExited) {
        Stop-Process -Id $Client.Process.Id -Force -ErrorAction SilentlyContinue
        $null = $Client.Process.WaitForExit(2000)
    }
    $children.Remove($Client)
    Remove-Item -LiteralPath $Client.Out, $Client.Err -Force -ErrorAction SilentlyContinue
}

# Returns $null while the client is still running inside its cap; otherwise its output (killed when over the cap).
function Read-AdbClient($Client) {
    $timedOut = $false
    if (-not $Client.Process.HasExited) {
        if ($clock.Elapsed.TotalSeconds -lt $Client.Deadline) { return $null }
        $timedOut = $true
        Stop-Process -Id $Client.Process.Id -Force -ErrorAction SilentlyContinue
        $null = $Client.Process.WaitForExit(2000)
    }
    $stdout = Get-Content -LiteralPath $Client.Out -Raw -ErrorAction SilentlyContinue
    $stderr = Get-Content -LiteralPath $Client.Err -Raw -ErrorAction SilentlyContinue
    $children.Remove($Client)
    Remove-Item -LiteralPath $Client.Out, $Client.Err -Force -ErrorAction SilentlyContinue
    $text = ((@($stdout, $stderr) | Where-Object { $_ }) -join ' ').Trim()
    if ($timedOut) { $text = ("(no answer within {0} s) {1}" -f $Client.Cap, $text).Trim() }
    return [pscustomobject]@{ Text = $text; TimedOut = $timedOut }
}

$modelKey = ConvertTo-ModelKey $Model
$candidates = New-Object System.Collections.ArrayList
$winner = $null

function Add-Candidate([string]$Address, [string]$Source) {
    foreach ($existing in $candidates) { if ($existing.Address -eq $Address) { return } }
    $candidate = [pscustomobject]@{
        Address = $Address; Source = $Source; State = 'connect'; Try = 1; Client = $null; WaitUntil = 0
        Start = (Get-Now); End = $null; Outcome = ''; Log = (New-Object System.Collections.Generic.List[string])
    }
    $candidate.Client = Start-AdbClient @('connect', $Address) $connectCapSeconds
    [void]$candidates.Add($candidate)
}

function Set-FailedTry($Candidate, [string]$Reason) {
    if ($Candidate.Try -le $retryWaits.Count) {
        $Candidate.State = 'wait'
        $Candidate.WaitUntil = $clock.Elapsed.TotalSeconds + $retryWaits[$Candidate.Try - 1]
    }
    else {
        $Candidate.State = 'done'
        $Candidate.End = Get-Now
        $Candidate.Outcome = "unreachable ($Reason)"
    }
}

$listClient = Start-AdbClient @('devices', '-l') $listCapSeconds
$mdnsClient = Start-AdbClient @('mdns', 'services') $listCapSeconds
$listNote = 'adb devices: pending'
$mdnsNote = 'adb mdns: pending'
foreach ($address in @($Addresses -split ',' | ForEach-Object { $_.Trim() } | Where-Object { $_ })) { Add-Candidate $address 'known' }

while (-not $winner) {
    if ($listClient) {
        $read = Read-AdbClient $listClient
        if ($read) {
            $listClient = $null
            $seen = @()
            foreach ($line in @($read.Text -split '\r?\n')) {
                if ($line -match '^(\S+)\s+device\b.*\bmodel:(\S+)') {
                    $serial = $Matches[1]
                    $seen += "$serial=$($Matches[2])"
                    if (-not $winner -and (ConvertTo-ModelKey $Matches[2]) -eq $modelKey) {
                        $winner = [pscustomobject]@{ Address = $serial; Source = 'already connected'; At = (Get-Now) }
                    }
                }
            }
            $listNote = "adb devices at $(Get-Now) s: " + $(if ($seen.Count) { $seen -join ', ' } else { 'none' })
            if ($read.TimedOut) { $listNote += ' ' + $read.Text }
        }
    }
    if ($winner) { break }
    if ($mdnsClient) {
        $read = Read-AdbClient $mdnsClient
        if ($read) {
            $mdnsClient = $null
            $found = @()
            foreach ($line in @($read.Text -split '\r?\n')) {
                if ($line -match 'pairing') { continue }
                if ($line -match '(\d{1,3}(?:\.\d{1,3}){3}:\d+)') { $found += $Matches[1] }
            }
            $mdnsNote = "adb mdns at $(Get-Now) s: " + $(if ($found.Count) { $found -join ', ' } else { 'none' })
            if ($read.TimedOut) { $mdnsNote += ' ' + $read.Text }
            foreach ($address in $found) { Add-Candidate $address 'mdns' }
        }
    }
    foreach ($candidate in @($candidates)) {
        if ($winner) { break }
        switch ($candidate.State) {
            'wait' {
                if ($clock.Elapsed.TotalSeconds -ge $candidate.WaitUntil) {
                    $candidate.Try++
                    $candidate.State = 'connect'
                    $candidate.Client = Start-AdbClient @('connect', $candidate.Address) $connectCapSeconds
                }
            }
            'connect' {
                $read = Read-AdbClient $candidate.Client
                if ($read) {
                    $candidate.Client = $null
                    $candidate.Log.Add(("try {0} at {1} s: {2}" -f $candidate.Try, (Get-Now), $read.Text))
                    if (-not $read.TimedOut -and $read.Text -match '(already connected to|connected to)') {
                        $candidate.State = 'probe'
                        $candidate.Client = Start-AdbClient @('-s', $candidate.Address, 'shell', 'getprop', 'ro.product.model') $probeCapSeconds
                    }
                    else { Set-FailedTry $candidate 'connect failed' }
                }
            }
            'probe' {
                $read = Read-AdbClient $candidate.Client
                if ($read) {
                    $candidate.Client = $null
                    $candidate.Log.Add(("model at {0} s: {1}" -f (Get-Now), $read.Text))
                    if ($read.TimedOut -or -not $read.Text -or $read.Text -match '(?i)error|not found|offline|unauthorized') {
                        Set-FailedTry $candidate 'model check failed'
                    }
                    elseif ((ConvertTo-ModelKey $read.Text) -eq $modelKey) {
                        $candidate.State = 'done'
                        $candidate.End = Get-Now
                        $candidate.Outcome = 'this device'
                        $winner = [pscustomobject]@{ Address = $candidate.Address; Source = $candidate.Source; At = $candidate.End }
                    }
                    else {
                        $candidate.State = 'done'
                        $candidate.End = Get-Now
                        $candidate.Outcome = "other device (model $($read.Text.Trim()))"
                    }
                }
            }
        }
    }
    if ($winner) { break }
    $open = @($candidates | Where-Object { $_.State -ne 'done' })
    if ($open.Count -eq 0 -and -not $listClient -and -not $mdnsClient) { break }
    Start-Sleep -Milliseconds $pollMilliseconds
}

# Abandon everything still running for this device: no stray adb client may outlive the decision.
$abandonedAt = Get-Now
foreach ($client in @($children)) { Stop-AdbClient $client }
foreach ($candidate in $candidates) {
    if ($candidate.State -ne 'done') {
        $candidate.End = $abandonedAt
        $candidate.Outcome = "abandoned (try $($candidate.Try), $($candidate.State))"
    }
}
if ($listClient) { $listNote = "adb devices: abandoned at $abandonedAt s" }
if ($mdnsClient) { $mdnsNote = "adb mdns: abandoned at $abandonedAt s" }
Remove-Item -LiteralPath $tempDirectory -Recurse -Force -ErrorAction SilentlyContinue

$candidateRows = @($candidates | ForEach-Object {
        [pscustomobject]@{ address = $_.Address; source = $_.Source; start = $_.Start; end = $_.End; outcome = $_.Outcome; log = ($_.Log -join ' | ') }
    })
$tried = (@($candidateRows | ForEach-Object { "{0} [{1}] {2}-{3} s {4}" -f $_.address, $_.source, $_.start, $_.end, $_.outcome })) -join '; '
$transport = $null
$source = $null
if (-not $winner) {
    $status = 'UNREACHABLE'
    $detail = "tried: $tried; $listNote; $mdnsNote"
}
else {
    $transport = $winner.Address
    $source = $winner.Source
    $via = "via $transport ($source) at $($winner.At) s"
    if ($DryRun) {
        $status = 'FOUND'
        $detail = "$via; dry run, not installed"
    }
    else {
        $install = ((& $AdbPath -s $transport install -r $Apk 2>&1) | Out-String).Trim()
        $ok = $install -match '(?m)^Success\s*$'
        $status = $(if ($ok) { 'OK' } else { 'FAILED' })
        $lastLine = @($install -split "`n" | Where-Object { $_.Trim() } | Select-Object -Last 1)
        $detail = "$via; " + ($lastLine -join '')
    }
}
[pscustomobject]@{
    device = $Name
    model = $Model
    result = $status
    seconds = [math]::Round($clock.Elapsed.TotalSeconds, 1)
    transport = $transport
    source = $source
    detail = $detail
    candidates = $candidateRows
    devicesList = $listNote
    mdns = $mdnsNote
} | ConvertTo-Json -Depth 4 -Compress | Set-Content -LiteralPath $ResultPath -Encoding UTF8
exit 0
