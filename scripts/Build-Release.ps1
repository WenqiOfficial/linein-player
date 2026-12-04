#Requires -Version 7.4
param(
    [string]$Tag,
    [string]$OutputDirectory = 'target/dist'
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$target = 'x86_64-pc-windows-msvc'
$metadata = cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
$app = $metadata.packages | Where-Object name -eq 'linein-gui'
$version = $app.version
if ($version -notmatch '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-rc\.[1-9][0-9]*)?$') {
    throw "Unsupported release version: $version"
}
if ($metadata.packages | Where-Object version -ne $version) {
    throw 'Workspace package versions must match.'
}
if ($Tag) {
    if ($Tag -cne "v$version") {
        throw "Tag $Tag does not match Cargo version $version."
    }
    $tagCommit = git rev-parse "refs/tags/${Tag}^{commit}"
    if ($tagCommit -cne (git rev-parse HEAD)) {
        throw "The checkout does not match $Tag."
    }
    git merge-base --is-ancestor HEAD refs/remotes/origin/master
}

cargo build --locked --release -p linein-gui --target $target
$binary = Join-Path $metadata.target_directory "$target/release/linein-gui.exe"
$output = New-Item -ItemType Directory -Force -Path $OutputDirectory
$archive = Join-Path $output.FullName "LineIn-Player-v$version-windows-x64.zip"
Compress-Archive -LiteralPath @($binary, (Join-Path $PSScriptRoot '../docs/快速开始.txt')) -DestinationPath $archive -Force
$digest = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
"$digest  $(Split-Path $archive -Leaf)" | Set-Content (Join-Path $output.FullName 'SHA256SUMS.txt') -Encoding ascii
$version | Set-Content (Join-Path $output.FullName 'version.txt') -Encoding ascii
