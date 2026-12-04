#Requires -Version 7.3
[CmdletBinding()]
param(
    [string]$OutputDirectory = (Join-Path $PSScriptRoot '../target/dist'),
    [string]$Version,
    [ValidatePattern('\A[0-9a-fA-F]{7,40}\z')]
    [string]$Commit,
    [string]$SignPfxPath,
    [ValidatePattern('\A[0-9a-fA-F]{40}\z')]
    [string]$SignCertThumbprint,
    [string]$SignTimestampUrl = 'http://timestamp.digicert.com',
    [string]$SignToolPath
)

$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$output = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
$targetTriple = 'x86_64-pc-windows-msvc'

function Assert-NoBuildPaths([string]$File, [System.Collections.IDictionary]$Forbidden) {
    # Latin-1 preserves every byte and lets IndexOf search at any alignment.
    $bytes = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($File))
    foreach ($entry in $Forbidden.GetEnumerator()) {
        foreach ($encoding in [Text.Encoding]::UTF8, [Text.Encoding]::Unicode, [Text.Encoding]::BigEndianUnicode) {
            $needle = [Text.Encoding]::Latin1.GetString($encoding.GetBytes($entry.Key))
            if ($bytes.Contains($needle, [StringComparison]::OrdinalIgnoreCase)) {
                throw "$(Split-Path -Leaf $File) contains a forbidden build identifier ($($entry.Value))."
            }
        }
    }
}

function Get-PathForms([string]$Path) {
    $Path
    $Path.Replace('\', '/')
    $Path.Replace('/', '\')
}

function Find-SignTool([string]$ExplicitPath) {
    if ($ExplicitPath) { return (Get-Item -LiteralPath $ExplicitPath -ErrorAction Stop).FullName }
    $command = Get-Command signtool.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($command) { return $command.Source }
    $sdk = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits/10/bin'
    $tool = Get-ChildItem -LiteralPath $sdk -Directory -ErrorAction SilentlyContinue |
        Where-Object Name -Match '^\d+\.\d+\.\d+\.\d+$' |
        Sort-Object { [version]$_.Name } -Descending |
        ForEach-Object { Join-Path $_.FullName 'x64/signtool.exe' } |
        Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } |
        Select-Object -First 1
    if (-not $tool) { throw 'SignTool was not found. Install the Windows SDK or specify -SignToolPath.' }
    return $tool
}

function Set-ReleaseSignature([string]$File, [string]$Tool, [string]$PfxPassword) {
    $signArguments = @('sign', '/fd', 'SHA256', '/tr', $SignTimestampUrl, '/td', 'SHA256')
    if ($SignPfxPath) {
        $signArguments += '/f', $SignPfxPath
        if ($PfxPassword) { $signArguments += '/p', $PfxPassword }
    } else {
        $signArguments += '/sha1', $SignCertThumbprint
    }
    $PSNativeCommandUseErrorActionPreference = $false
    # Keep native diagnostics out of logs because the command line contains the PFX password.
    & $Tool @signArguments $File *> $null
    if ($LASTEXITCODE -ne 0) { throw "SignTool failed for $(Split-Path -Leaf $File) (exit $LASTEXITCODE)." }
    $signature = Get-AuthenticodeSignature -LiteralPath $File
    if ($signature.Status -ne 'Valid' -or -not $signature.TimeStamperCertificate) {
        throw "Signature or timestamp validation failed for $(Split-Path -Leaf $File) ($($signature.Status))."
    }
    Write-Host "Authenticode signature verified: $(Split-Path -Leaf $File)"
}

if (-not $IsWindows) { throw 'Packaging requires Windows and the MSVC toolchain.' }
if ($SignPfxPath -and $SignCertThumbprint) { throw 'Specify either -SignPfxPath or -SignCertThumbprint.' }
if ($SignPfxPath) { $SignPfxPath = (Get-Item -LiteralPath $SignPfxPath -ErrorAction Stop).FullName }
$signTool = if ($SignPfxPath -or $SignCertThumbprint) { Find-SignTool $SignToolPath }
$savedEnvironment = @{}
foreach ($name in 'CARGO_TARGET_DIR', 'RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS', 'FAUSTX_BUILD_COMMIT', 'FAUSTX_SIGN_PFX_PASSWORD') {
    $savedEnvironment[$name] = [Environment]::GetEnvironmentVariable($name, 'Process')
}

Push-Location -LiteralPath $root
$scratch = $null
try {
    Remove-Item Env:FAUSTX_SIGN_PFX_PASSWORD -ErrorAction SilentlyContinue
    $manifest = Get-Content -LiteralPath Cargo.toml -Raw
    $workspacePackage = [regex]::Match($manifest, '(?ms)^\[workspace\.package\]\s*\r?\n([^\[]*)')
    $workspaceVersion = [regex]::Match($workspacePackage.Groups[1].Value, '(?m)^version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?)"').Groups[1].Value
    if (-not $workspaceVersion) { throw 'Could not read the workspace version from Cargo.toml.' }
    if (-not $PSBoundParameters.ContainsKey('Version')) { $Version = $workspaceVersion }
    if ($Version -cne $workspaceVersion) { throw "Version must match the workspace version ($workspaceVersion)." }

    if (-not $Commit) {
        $Commit = git rev-parse --short=12 HEAD
        if ($LASTEXITCODE -ne 0) { throw 'Could not resolve the build commit.' }
    }
    $env:FAUSTX_BUILD_COMMIT = $Commit

    $sysroot = rustc --print sysroot
    if ($LASTEXITCODE -ne 0 -or -not $sysroot) { throw 'Could not resolve the Rust sysroot.' }
    $userProfile = [Environment]::GetFolderPath('UserProfile')
    if (-not $userProfile) { throw 'Could not resolve the user profile.' }
    $cargoHome = $env:CARGO_HOME ?? (Join-Path $userProfile '.cargo')
    $rustupHome = $env:RUSTUP_HOME ?? (Join-Path $userProfile '.rustup')
    $profiles = @($userProfile, $env:USERPROFILE) | Where-Object { $_ }
    $scratch = [IO.Directory]::CreateTempSubdirectory('faustx-package-').FullName
    $env:CARGO_TARGET_DIR = Join-Path $scratch 'target'

    # rustc uses the last matching prefix. Add specific paths after the profile.
    $remaps = [ordered]@{}
    foreach ($path in $profiles) {
        $remaps[[IO.Path]::GetFullPath($path)] = '/profile'
    }
    $remaps[[IO.Path]::GetFullPath($cargoHome)] = '/cargo'
    $remaps[[IO.Path]::GetFullPath($rustupHome)] = '/rustup'
    $remaps[[IO.Path]::GetFullPath($sysroot)] = '/rustup/sysroot'
    $remaps[$root] = '/faustx'
    $remaps[$scratch] = '/build'

    $separator = [char]0x1f
    $flags = @(
        if ($null -ne $env:CARGO_ENCODED_RUSTFLAGS) {
            $env:CARGO_ENCODED_RUSTFLAGS -split $separator | Where-Object { $_ }
        } elseif ($env:RUSTFLAGS) {
            $env:RUSTFLAGS -split ' ' | Where-Object { $_ }
        }
        foreach ($entry in $remaps.GetEnumerator()) {
            foreach ($form in Get-PathForms $entry.Key | Select-Object -Unique) {
                "--remap-path-prefix=$form=$($entry.Value)"
            }
        }
        # Keep the ZIP runnable without installing the Visual C++ Redistributable.
        '-Ctarget-feature=+crt-static'
        '-Clink-arg=/PDBALTPATH:%_PDB%'
    )
    # Cargo's plain RUSTFLAGS uses spaces as separators. The encoded form
    # preserves remaps containing spaces and honors Cargo's env precedence.
    $env:CARGO_ENCODED_RUSTFLAGS = $flags -join $separator
    cargo build --release --locked --target $targetTriple -p faustx-app -p faustx-mcp
    if ($LASTEXITCODE -ne 0) { throw "Release build failed ($LASTEXITCODE)." }

    $release = Join-Path $env:CARGO_TARGET_DIR "$targetTriple/release"
    $executables = @(
        (Join-Path $release 'faustx-app.exe')
        (Join-Path $release 'faustx-mcp.exe')
    )
    $distributionFiles = $executables + @(
        'LICENSE-MIT', 'LICENSE-APACHE', 'THIRD_PARTY_NOTICES.md', 'README.md' |
            ForEach-Object { Join-Path $root $_ }
    )
    $buildInfo = Join-Path $scratch 'build.txt'
    @("Version: $Version", "Commit: $Commit") | Set-Content -LiteralPath $buildInfo -Encoding utf8
    $symbols = @(
        (Join-Path $release 'faustx_app.pdb')
        (Join-Path $release 'faustx_mcp.pdb')
        $buildInfo
    )
    $forbidden = [ordered]@{ runneradmin = 'runner username' }
    foreach ($path in (@('C:\Users\') + @($remaps.Keys))) {
        foreach ($form in Get-PathForms $path) { $forbidden[$form] = 'absolute path' }
    }
    $usernames = @($env:USERNAME) + @($profiles | Split-Path -Leaf)
    foreach ($name in $usernames) {
        if ($name) { $forbidden[$name] = 'build username' }
    }
    foreach ($file in ($distributionFiles + $buildInfo)) {
        Assert-NoBuildPaths $file $forbidden
        Write-Host "Build path check passed: $(Split-Path -Leaf $file)"
    }
    if ($signTool) {
        foreach ($file in $executables) {
            Set-ReleaseSignature $file $signTool $savedEnvironment['FAUSTX_SIGN_PFX_PASSWORD']
            Assert-NoBuildPaths $file $forbidden
        }
    }

    $baseName = "Faustx-v$Version-windows-x64"
    $archives = @("$baseName.zip", "$baseName-symbols.zip")
    Compress-Archive -LiteralPath $distributionFiles -DestinationPath (Join-Path $scratch $archives[0])
    Compress-Archive -LiteralPath $symbols -DestinationPath (Join-Path $scratch $archives[1])
    $sums = Join-Path $scratch 'SHA256SUMS.txt'
    $hashLines = foreach ($archive in $archives) {
        $hash = Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $scratch $archive)
        "$($hash.Hash.ToLowerInvariant())  $archive"
    }
    $hashLines | Set-Content -LiteralPath $sums -Encoding ascii
    Assert-NoBuildPaths $sums $forbidden

    [void][IO.Directory]::CreateDirectory($output)
    foreach ($name in ($archives + 'SHA256SUMS.txt')) {
        Copy-Item -LiteralPath (Join-Path $scratch $name) -Destination (Join-Path $output $name)
        Write-Host "Packaged $name"
    }
} finally {
    Pop-Location
    foreach ($name in $savedEnvironment.Keys) {
        [Environment]::SetEnvironmentVariable($name, $savedEnvironment[$name], 'Process')
    }
    if ($scratch -and (Test-Path -LiteralPath $scratch)) {
        # CreateTempSubdirectory returned this absolute, uniquely owned directory.
        Remove-Item -LiteralPath $scratch -Recurse -Force
    }
}
