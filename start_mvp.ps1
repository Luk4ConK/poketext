param(
    [int]$Port = 8080,
    [string]$DbPath = "data/poketext.db",
    [switch]$OpenBrowser
)

$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $Root
$env:PYTHONPATH = Join-Path $Root "src"

# Cleanly stop any previous server already listening on $Port so stale routes never answer!
$listeners = Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue
if ($listeners) {
    $pids = $listeners | Select-Object -ExpandProperty OwningProcess -Unique
    foreach ($procId in $pids) {
        if ($procId -gt 0) {
            Write-Host "Deteniendo servidor previo en puerto $Port (PID $procId)..." -ForegroundColor Yellow
            Stop-Process -Id $procId -Force -ErrorAction SilentlyContinue
        }
    }
    Start-Sleep -Milliseconds 400
}

if ($OpenBrowser) {
    Start-Process "http://127.0.0.1:$Port"
}

Write-Host "Starting Poketext Cash-Game RTA & AIVAT MVP on http://127.0.0.1:$Port ..." -ForegroundColor Cyan
python -m poketext serve --host 127.0.0.1 --port $Port --db $DbPath
