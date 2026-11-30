param([switch]$NoSweep)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    $sweep = -not $NoSweep -and [bool](Get-Command cargo-sweep -ErrorAction SilentlyContinue)
    if (-not $NoSweep -and -not $sweep) { Write-Host 'cargo-sweep is missing; install with: cargo install cargo-sweep' }
    if ($sweep) { cargo sweep --stamp; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE } }
    # On verification failure, skip cleanup to preserve artifacts for diagnosis.
    $commands = @(
        @('fmt', '--all', '--', '--check'),
        @('clippy', '--workspace', '--all-targets', '--', '-D', 'warnings'),
        @('test', '--workspace'),
        @('run', '--release', '-p', 'faustx-app', '--', '--self-test')
    )
    foreach ($arguments in $commands) {
        & cargo @arguments
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }
    if ($sweep) {
        $target = (cargo metadata --no-deps --format-version 1 | ConvertFrom-Json).target_directory
        function SizeGB($path) {
            if (-not (Test-Path -LiteralPath $path)) { return 0 }
            $sum = (Get-ChildItem -LiteralPath $path -File -Recurse -Force | Measure-Object Length -Sum).Sum
            return [math]::Round($sum / 1GB, 2)
        }
        Write-Host "Target before sweep: $(SizeGB $target) GiB"
        cargo sweep --file
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        Write-Host "Target after sweep: $(SizeGB $target) GiB"
    }
} finally { Pop-Location }
