<#
.SYNOPSIS
  Start a scratch By Your Leave installation for verification: the kernel on a
  scripted model, the desktop dashboard, and (with -Network) the network
  dashboard on 127.0.0.2, which stands in for the mesh's address.

.DESCRIPTION
  Builds this checkout's binaries, writes a pack and a configuration into
  -Root, starts each process hidden, waits until each is usable, and writes
  what it started to <Root>\state.json (PIDs, links, paths). Prints that JSON.
  Never touches the owner's installations (data, data-c3, data-local).

.PARAMETER Config
  A folder holding a journey's own installation instead of the default one:
  byleave.json, and optionally packs\ and tools\. Every {BIN} in those files
  becomes this checkout's target\debug folder (forward slashes), so a
  configuration can name the scripted model and tool.

.EXAMPLE
  powershell -NoProfile -File .claude\skills\verify-byleave\launch.ps1 -Network
.EXAMPLE
  powershell -NoProfile -File .claude\skills\verify-byleave\launch.ps1 -Config .verification\70\install
#>
param(
    [string]$Root = (Join-Path (Get-Location) '.verification\_run'),
    [switch]$Network,
    [int]$NetworkPort = 8123,
    [switch]$NoBuild,
    [string]$Config
)
$ErrorActionPreference = 'Stop'
$repo = (git rev-parse --show-toplevel).Trim()
$bin = Join-Path $repo 'target\debug'

if (Test-Path (Join-Path $Root 'state.json')) {
    throw "${Root}\state.json exists: a run is still up. Run stop.ps1 first."
}
if (-not $NoBuild) {
    & cargo build -q -p byleave -p by-your-leave-agent -p by-your-leave-model-scripted -p by-your-leave-tool-scripted -p by-your-leave-dashboard
    if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
}

New-Item -ItemType Directory -Force (Join-Path $Root 'packs\notes') | Out-Null
$data = Join-Path $Root 'data'
$scripted = (Join-Path $bin 'byleave-model-scripted.exe') -replace '\\', '/'
if ($Config) {
    # A journey's own installation: copied, with {BIN} filled in.
    $binText = $bin -replace '\\', '/'
    $from = (Resolve-Path $Config).Path
    Get-ChildItem -Recurse -File $from | ForEach-Object {
        $to = Join-Path $Root $_.FullName.Substring($from.Length).TrimStart('\')
        New-Item -ItemType Directory -Force (Split-Path $to) | Out-Null
        (Get-Content -Raw $_.FullName).Replace('{BIN}', $binText) | Set-Content -Encoding ascii $to
    }
} else {
@'
{ "format": 1, "name": "notes", "version": "1.0.0", "description": "Writes short notes.",
  "roles": [{ "name": "writer", "subscribes": ["goal.submitted"], "model": "m",
              "instructions": "NOTES-WRITER",
              "output_schema": { "type": "object", "required": ["summary"] } }] }
'@ | Set-Content -Encoding ascii (Join-Path $Root 'packs\notes\pack.json')
@"
{ "packs": ["notes"], "pack_dirs": ["packs"],
  "adapters": { "scripted": { "command": "$scripted" } },
  "models": { "m": { "adapter": "scripted",
    "settings": { "model": "scripted-m", "rules": [{ "text": "{\"work\":{\"summary\":\"done\"}}" }] },
    "price": { "input_micros_per_mtok": 0, "output_micros_per_mtok": 0 } } } }
"@ | Set-Content -Encoding ascii (Join-Path $Root 'byleave.json')
}

function Start-Hidden($exe, $arguments, $name) {
    Start-Process -FilePath $exe -ArgumentList $arguments -WindowStyle Hidden -PassThru `
        -RedirectStandardOutput (Join-Path $Root "$name.out.txt") `
        -RedirectStandardError (Join-Path $Root "$name.err.txt")
}
function Wait-Until($what, $seconds, [scriptblock]$done) {
    $deadline = (Get-Date).AddSeconds($seconds)
    while (-not (& $done)) {
        if ((Get-Date) -gt $deadline) { throw "waited $seconds s for $what" }
        Start-Sleep -Milliseconds 250
    }
}

$byleave = Join-Path $bin 'byleave.exe'
$dashboard = Join-Path $bin 'byleave-dashboard.exe'
$state = [ordered]@{ root = $Root; data = $data; bin = $bin }

$kernel = Start-Hidden $byleave @('run', '--data', "`"$data`"", '--config', "`"$(Join-Path $Root 'byleave.json')`"") 'kernel'
$state.kernel = $kernel.Id
$state | ConvertTo-Json | Set-Content -Encoding utf8 (Join-Path $Root 'state.json')
# Native stderr is an error record in PowerShell 5.1: read the exit code only.
Wait-Until 'the kernel' 60 {
    $ErrorActionPreference = 'Continue'
    & $byleave status --data $data 2>&1 | Out-Null
    $LASTEXITCODE -eq 0
}

if ($Network) {
    $net = Start-Hidden $dashboard @('--data', "`"$data`"", '--listen', "127.0.0.2:$NetworkPort", '--host', 'desk.mesh', '--host', 'desk') 'network'
    $state.network = $net.Id
    $state | ConvertTo-Json | Set-Content -Encoding utf8 (Join-Path $Root 'state.json')
    Wait-Until 'the network dashboard' 30 {
        if ($net.HasExited) { throw "the network dashboard exited: $(Get-Content (Join-Path $Root 'network.err.txt') -Raw)" }
        Test-Path (Join-Path $data 'dashboard-network.json')
    }
    $state.networkLink = (Get-Content (Join-Path $data 'dashboard-network.json') -Raw | ConvertFrom-Json).link
}

$desk = Start-Hidden $dashboard @('--data', "`"$data`"") 'desktop'
$state.desktop = $desk.Id
Wait-Until 'the desktop dashboard' 30 {
    (Test-Path (Join-Path $Root 'desktop.out.txt')) -and ((Get-Content (Join-Path $Root 'desktop.out.txt') -Raw) -match 'http://')
}
$state.link = ((Get-Content (Join-Path $Root 'desktop.out.txt') -Raw).Trim() -split "`r?`n")[0]
$state | ConvertTo-Json | Set-Content -Encoding utf8 (Join-Path $Root 'state.json')
$state | ConvertTo-Json
