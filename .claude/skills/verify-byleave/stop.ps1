<#
.SYNOPSIS
  Stop what launch.ps1 started, by the PIDs in state.json, with the children
  the dashboards started (the `byleave --window` consoles of a hand-over),
  then remove the scratch installation. Evidence under .verification\<issue>
  is never touched.
#>
param(
    [string]$Root = (Join-Path (Get-Location) '.verification\_run'),
    [switch]$KeepData
)
$file = Join-Path $Root 'state.json'
if (-not (Test-Path $file)) { Write-Output "nothing to stop at $Root"; exit 0 }
$s = Get-Content $file -Raw | ConvertFrom-Json
function Stop-Tree([int]$id) {
    Get-CimInstance Win32_Process -Filter "ParentProcessId=$id" -ErrorAction SilentlyContinue |
        ForEach-Object { Stop-Tree $_.ProcessId }
    $p = Get-Process -Id $id -ErrorAction SilentlyContinue
    if ($p -and $p.Path -like "$($s.bin)*") {
        Stop-Process -Id $id -Force -ErrorAction SilentlyContinue
        Write-Output "stopped $id $($p.ProcessName)"
    } elseif ($p) {
        # Children of ours not of this checkout (conhost): stop them as well.
        Stop-Process -Id $id -Force -ErrorAction SilentlyContinue
        Write-Output "stopped $id $($p.ProcessName)"
    }
}
foreach ($name in 'desktop', 'network', 'kernel') {
    if ($s.$name) { Stop-Tree ([int]$s.$name) }
}
Start-Sleep -Milliseconds 500
if ($KeepData) {
    Remove-Item $file
} else {
    Remove-Item -Recurse -Force $Root
}
Write-Output "cleaned $Root"
