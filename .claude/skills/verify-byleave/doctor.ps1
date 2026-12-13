<#
.SYNOPSIS
  Read-only check that the scratch installation launch.ps1 started is worth
  driving: each process is up and is this checkout's build, the kernel
  answers, and each dashboard answers on its own address.
#>
param([string]$Root = (Join-Path (Get-Location) '.verification\_run'))
$ErrorActionPreference = 'Continue'
$file = Join-Path $Root 'state.json'
if (-not (Test-Path $file)) { throw "no run at ${Root}: start one with launch.ps1" }
$s = Get-Content $file -Raw | ConvertFrom-Json
$ok = $true
function Report($what, $good, $detail) {
    $mark = if ($good) { 'ok  ' } else { 'FAIL' }
    Write-Output "$mark $what $detail"
    if (-not $good) { $script:ok = $false }
}
foreach ($name in 'kernel', 'desktop', 'network') {
    $id = $s.$name
    if (-not $id) { continue }
    $p = Get-Process -Id $id -ErrorAction SilentlyContinue
    $mine = $p -and ($p.Path -like "$($s.bin)*")
    Report $name ([bool]$mine) "pid $id $(if ($p) { $p.Path } else { 'not running' })"
}
& (Join-Path $s.bin 'byleave.exe') status --data $s.data 2>&1 | Out-Null
Report 'kernel answers' ($LASTEXITCODE -eq 0) "byleave status --data $($s.data)"
# The URL's authority is the Host: the network server answers its address
# as well as its names, and PowerShell 5.1 sets no Host header by hand.
function Probe($url) {
    try {
        $r = Invoke-WebRequest -UseBasicParsing -Uri $url -TimeoutSec 5
        return $r.StatusCode
    } catch { return $_.Exception.Response.StatusCode.value__ }
}
$u = [Uri]$s.link
Report 'desktop dashboard' ((Probe "http://$($u.Authority)/app.js") -eq 200) $u.Authority
if ($s.networkLink) {
    $n = [Uri]$s.networkLink
    Report 'network dashboard' ((Probe "http://127.0.0.2:$($n.Port)/app.js") -eq 200) "127.0.0.2:$($n.Port) (named $($n.Authority))"
}
if (-not $ok) { exit 1 }
