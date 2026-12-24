$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

if ($env:OS -ne 'Windows_NT' -or -not [Environment]::Is64BitOperatingSystem -or
    $env:PROCESSOR_ARCHITECTURE -ne 'AMD64') {
    throw 'Build on Windows x64 using 64-bit PowerShell.'
}

$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).ProviderPath
$frontend = Join-Path $root 'frontend'
$tauri = Join-Path $frontend 'src-tauri'
$work = Join-Path $root 'build/windows'
$toolchain = Join-Path $work 'toolchain'
$resources = Join-Path $tauri 'resources/windows'
$backendBundle = Join-Path $resources 'onyx-backend'
$target = 'x86_64-pc-windows-msvc'
$pythonVersion = '3.14.11'
$pythonArchiveHash = '8A4FA1EA5416120D30B6488AC4757CD0CCCA3F132E3B7DA22D696CCAD30090AE'
$requirements = Join-Path $PSScriptRoot 'requirements-windows.lock'

function Invoke-Checked {
    param([string] $Program, [string[]] $ToolArguments)
    & $Program @ToolArguments
    if ($LASTEXITCODE -ne 0) {
        throw "$Program exited with code $LASTEXITCODE."
    }
}

function Assert-BuildDirectory {
    param([string] $Directory)
    # PyInstaller replaces its previous onedir output. Reject junctions and
    # symlinks on the build paths before giving it the destination.
    $path = [IO.Path]::GetFullPath($Directory)
    $prefix = $root + [IO.Path]::DirectorySeparatorChar
    if (-not $path.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) {
        throw "Build path is outside the checkout: $path"
    }
    while ($path -ne $root) {
        if (Test-Path -LiteralPath $path) {
            $item = Get-Item -LiteralPath $path -Force
            if (-not $item.PSIsContainer -or $item.LinkType -in @('Junction', 'SymbolicLink')) {
                throw "Build path must be a regular directory: $path"
            }
        }
        $path = Split-Path -Parent $path
    }
}

Get-Command cargo.exe, node.exe, npm.cmd, curl.exe -ErrorAction Stop | Out-Null
$nodeVersion = [version]((& node.exe -p 'process.versions.node').Split('-')[0])
if ($nodeVersion -lt [version]'22.12.0') {
    throw 'Node.js 22.12 or newer is required to build the installer.'
}
foreach ($directory in @($toolchain, $backendBundle, (Join-Path $tauri 'target'), (Join-Path $root 'engine/target'))) {
    Assert-BuildDirectory $directory
}
New-Item -ItemType Directory -Force -Path $toolchain, $resources | Out-Null

$archive = Join-Path $toolchain "python-$pythonVersion.zip"
$pythonHome = Join-Path $toolchain "python-$pythonVersion"
$python = Join-Path $pythonHome 'tools/python.exe'
Assert-BuildDirectory $pythonHome
if (-not (Test-Path -LiteralPath $archive -PathType Leaf)) {
    $url = "https://api.nuget.org/v3-flatcontainer/python/$pythonVersion/python.$pythonVersion.nupkg"
    Invoke-Checked curl.exe @('--fail', '--location', '--retry', '3', '--output', "$archive.download", $url)
    Move-Item -LiteralPath "$archive.download" -Destination $archive
}
if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -ne $pythonArchiveHash) {
    throw "CPython package checksum verification failed: $archive"
}
if (-not (Test-Path -LiteralPath $python -PathType Leaf)) {
    Expand-Archive -LiteralPath $archive -DestinationPath $pythonHome -Force
}

$dependencyHash = (Get-FileHash -LiteralPath $requirements -Algorithm SHA256).Hash.Substring(0, 12)
$buildEnvironment = Join-Path $work "python-$pythonVersion-$dependencyHash"
$builder = Join-Path $buildEnvironment 'Scripts/python.exe'
Assert-BuildDirectory $buildEnvironment
Invoke-Checked $python @('-I', '-m', 'venv', $buildEnvironment)
Invoke-Checked $builder @('-I', '-m', 'pip', '--disable-pip-version-check', 'install',
    '--only-binary=:all:', '--require-hashes', '-r', $requirements)

$oldRustFlags = $env:RUSTFLAGS
$oldTargetDirectory = $env:CARGO_TARGET_DIR
Push-Location $root
try {
    # The native executables use the static MSVC CRT. The Python runtime and
    # its redistributable DLLs are collected in PyInstaller's _internal.
    $env:RUSTFLAGS = '-C target-feature=+crt-static'
    $engineTarget = Join-Path $root 'engine/target'
    $env:CARGO_TARGET_DIR = $engineTarget
    Invoke-Checked cargo.exe @('build', '--locked', '--release', '--target', $target,
        '--manifest-path', (Join-Path $root 'engine/Cargo.toml'))
    $engine = Join-Path $engineTarget "$target/release/engine.exe"

    $pack = @('-I', '-m', 'PyInstaller', '--onedir', '--console', '--clean', '--noconfirm',
        '--name', 'onyx-backend', '--paths', $root, '--distpath', $resources,
        '--workpath', (Join-Path $work 'pyinstaller'), '--specpath', $work,
        '--collect-submodules', 'uvicorn')
    foreach ($distribution in @('fastapi', 'uvicorn', 'cryptography')) {
        $pack += @('--recursive-copy-metadata', $distribution)
    }
    foreach ($distribution in @('httptools', 'websockets', 'python-dotenv', 'PyYAML', 'watchfiles')) {
        $pack += @('--copy-metadata', $distribution)
    }
    $pack += (Join-Path $PSScriptRoot 'desktop-entrypoint.py')
    Invoke-Checked $builder $pack
    Copy-Item -LiteralPath $engine -Destination $backendBundle
    Copy-Item -LiteralPath (Join-Path $pythonHome 'tools/LICENSE.txt') -Destination (Join-Path $backendBundle 'LICENSE-Python.txt')

    Push-Location $frontend
    try {
        Invoke-Checked npm.cmd @('ci')
        $env:CARGO_TARGET_DIR = Join-Path $tauri 'target'
        Invoke-Checked npm.cmd @('run', 'tauri', '--', 'build', '--ci', '--target', $target,
            '--bundles', 'nsis', '--config', 'src-tauri/tauri.installer.conf.json', '--', '--locked')
    } finally {
        Pop-Location
    }
} finally {
    Pop-Location
    $env:RUSTFLAGS = $oldRustFlags
    $env:CARGO_TARGET_DIR = $oldTargetDirectory
}

$config = Get-Content -LiteralPath (Join-Path $tauri 'tauri.conf.json') -Raw | ConvertFrom-Json
$name = '{0}_{1}_x64-setup.exe' -f $config.productName, $config.version
$installer = Get-Item -LiteralPath (Join-Path $tauri "target/$target/release/bundle/nsis/$name")
Write-Host ("Installer: {0} ({1:N0} bytes)" -f $installer.FullName, $installer.Length)
