param([switch]$Apply)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$raw = git -C $root worktree list --porcelain
if ($LASTEXITCODE -ne 0) { throw 'Cannot list worktrees' }
$items = @(); $item = @{}
foreach ($line in ($raw + '')) {
    if ($line -eq '') { if ($item.Count) { $items += [pscustomobject]$item; $item = @{} }; continue }
    if ($line -match '^worktree (.*)$') { $item.path = $Matches[1] }
    elseif ($line -match '^branch refs/heads/(.*)$') { $item.branch = $Matches[1] }
    elseif ($line -eq 'detached') { $item.detached = $true }
}
$current = (git -C $root rev-parse --show-toplevel)
if ($LASTEXITCODE -ne 0) { throw 'Cannot identify current worktree' }
$mainPath = $items[0].path
$mainTip = git -C $root rev-parse refs/heads/main
if ($LASTEXITCODE -ne 0) { throw 'Cannot resolve main' }
$processes = @(Get-CimInstance Win32_Process | Select-Object ExecutablePath, CommandLine)
foreach ($wt in $items) {
    if ($wt.path -eq $mainPath -or $wt.path -eq $current) { Write-Host "Skip $($wt.path): main or current"; continue }
    if (-not $wt.branch) { Write-Host "Skip $($wt.path): detached or missing branch"; continue }
    # A freshly created worktree has no commits of its own yet and would look "merged".
    $tip = git -C $root rev-parse "refs/heads/$($wt.branch)"
    if ($LASTEXITCODE -ne 0 -or $tip -eq $mainTip) { Write-Host "Skip $($wt.path): branch tip equals main (possibly still in use)"; continue }
    git -C $root merge-base --is-ancestor "refs/heads/$($wt.branch)" main
    if ($LASTEXITCODE -ne 0) { Write-Host "Skip $($wt.path): not merged into main or ancestry unavailable"; continue }
    $status = git -C $wt.path status --porcelain
    if ($LASTEXITCODE -ne 0 -or $status) { Write-Host "Skip $($wt.path): dirty or status unavailable"; continue }
    $winPath = $wt.path -replace '/', '\'
    $inUse = $processes | Where-Object {
        ($_.ExecutablePath -and $_.ExecutablePath.StartsWith($winPath, [StringComparison]::OrdinalIgnoreCase)) -or
        ($_.CommandLine -and $_.CommandLine.IndexOf($winPath, [StringComparison]::OrdinalIgnoreCase) -ge 0)
    }
    if ($inUse) { Write-Host "Skip $($wt.path): in use by a running process"; continue }
    $target = Join-Path $wt.path 'target'
    $size = 0
    if (Test-Path -LiteralPath $target) { $size = (Get-ChildItem -LiteralPath $target -File -Recurse -Force | Measure-Object Length -Sum).Sum / 1GB }
    Write-Host "Candidate $($wt.path): $([math]::Round($size, 2)) GiB"
    if ($Apply) { git -C $root worktree remove -- $wt.path; if ($LASTEXITCODE -ne 0) { throw "Removal failed: $($wt.path)" } }
}
