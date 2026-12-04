#Requires -Version 7.4
param(
    [Parameter(Mandatory)][string]$Tag,
    [Parameter(Mandatory)][string]$Repository,
    [Parameter(Mandatory)][string]$Directory
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$version = (Get-Content -LiteralPath (Join-Path $Directory 'version.txt') -Raw).Trim()
if ($Tag -cne "v$version" -or $Tag -notmatch '^v\d+\.\d+\.\d+(?:-rc\.[1-9][0-9]*)?$') {
    throw 'The package version does not match the release tag.'
}

$fileName = "LineIn-Player-$Tag-windows-x64.zip"
$archive = Join-Path $Directory $fileName
$checksums = Join-Path $Directory 'SHA256SUMS.txt'
$notes = Join-Path $Directory 'release-notes.md'
$archiveHash = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
$checksumHash = (Get-FileHash -LiteralPath $checksums -Algorithm SHA256).Hash.ToLowerInvariant()
if ((Get-Content -LiteralPath $checksums -Raw).Trim() -cne "$archiveHash  $fileName") {
    throw 'The release ZIP does not match SHA256SUMS.txt.'
}
$present = @(gh api --paginate "repos/$Repository/releases?per_page=100" --jq '[.[] | {id, tag_name, draft, prerelease}] | @json' |
    ForEach-Object { $_ | ConvertFrom-Json } | Where-Object tag_name -CEQ $Tag)
$prerelease = $Tag.Contains('-rc.')
if ($present -and !$present[0].draft) {
    $assets = @(gh api "repos/$Repository/releases/$($present[0].id)/assets" --jq '.[].name')
    if ($fileName -cnotin $assets -or 'SHA256SUMS.txt' -cnotin $assets -or $present[0].prerelease -ne $prerelease) {
        throw "Release $Tag exists with unexpected metadata or assets."
    }
    Write-Output "Release $Tag is already published."
    return
}
if (!$present) {
    $arguments = @('release', 'create', $Tag, '--repo', $Repository, '--verify-tag',
        '--draft', '--title', "LineIn Player $Tag", '--notes-file', $notes)
    if ($prerelease) {
        $arguments += '--prerelease'
    }
    gh @arguments
}
gh release edit $Tag --repo $Repository --notes-file $notes "--prerelease=$($prerelease.ToString().ToLowerInvariant())"
gh release upload $Tag $archive $checksums --repo $Repository --clobber
$release = gh release view $Tag --repo $Repository --json databaseId,isDraft | ConvertFrom-Json
if (!$release.isDraft) {
    throw "Expected $Tag to be a draft."
}
$uploaded = @(gh api "repos/$Repository/releases/$($release.databaseId)/assets" --jq '@json' | ConvertFrom-Json)
$expected = @{ $fileName = "sha256:$archiveHash"; 'SHA256SUMS.txt' = "sha256:$checksumHash" }
foreach ($name in $expected.Keys) {
    if (!($uploaded | Where-Object { $_.name -ceq $name -and $_.digest -ceq $expected[$name] })) {
        throw "GitHub did not confirm the uploaded digest for $name."
    }
}
$latest = (!$prerelease).ToString().ToLowerInvariant()
gh release edit $Tag --repo $Repository --draft=false "--latest=$latest"
