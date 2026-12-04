#Requires -Version 7.4
param(
    [Parameter(Mandatory)][string]$Repository,
    [Parameter(Mandatory)][string]$Version,
    [string]$OutputPath = 'target/dist/release-notes.md'
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
if ($Version -notmatch '^(\d+\.\d+\.\d+)(?:-rc\.(\d+))?$') {
    throw "Unsupported release version: $Version"
}
$stableVersion = [version]$Matches[1]
$candidateNumber = [int]$Matches[2]
$currentTag = "v$Version"
$head = git rev-parse HEAD
$published = gh api --paginate "repos/$Repository/releases?per_page=100" --jq '.[] | select(.draft | not) | .tag_name'
$ancestorTags = @(git tag --merged HEAD)
$stable = $null
$candidate = $null
foreach ($tag in $published) {
    if ($tag -cnotin $ancestorTags) {
        continue
    }
    if ($tag -cmatch '^v(\d+\.\d+\.\d+)$') {
        $priorVersion = [version]$Matches[1]
        if ($priorVersion -lt $stableVersion -and (!$stable -or $priorVersion -gt $stable.Version)) {
            $stable = @{ Tag = $tag; Version = $priorVersion }
        }
    } elseif ($tag -cmatch '^v(\d+\.\d+\.\d+)-rc\.(\d+)$') {
        $priorCandidate = [int]$Matches[2]
        if ([version]$Matches[1] -eq $stableVersion -and $priorCandidate -lt $candidateNumber -and
            (!$candidate -or $priorCandidate -gt $candidate.Number)) {
            $candidate = @{ Tag = $tag; Number = $priorCandidate }
        }
    }
}
$baseline = ($candidate ?? $stable).Tag
$range = if ($baseline) { "$baseline..HEAD" } else { 'HEAD' }
$commits = @(git log --first-parent '--format=%H%x09%s' $range)
$sections = [ordered]@{ '新功能' = @(); '修复' = @(); '性能' = @(); '其他变更' = @() }
$seen = [System.Collections.Generic.HashSet[int]]::new()
$web = "https://github.com/$Repository"
foreach ($commit in $commits) {
    $sha, $subject = $commit -split "`t", 2
    $pulls = @(gh api --paginate "repos/$Repository/commits/$sha/pulls?per_page=100" --jq '[.[] | select(.merged_at != null and .base.ref == "master")] | @json' |
        ForEach-Object { $_ | ConvertFrom-Json })
    $pull = $pulls | Where-Object { $_.base.repo.full_name -eq $Repository } |
        Sort-Object number | Select-Object -First 1
    if ($pull) {
        if (!$seen.Add($pull.number)) {
            continue
        }
        $subject = $pull.title
        $entry = $subject
        if ($pull.body -match '(?im)^\s*(?:发版说明|Release note)\s*[:：]\s*(.+)$') {
            $entry = $Matches[1].Trim()
        }
        $reference = "[#$($pull.number)]($web/pull/$($pull.number))"
    } else {
        $entry = $subject
        $reference = "[$($sha.Substring(0, 7))]($web/commit/$sha)"
    }
    $section = switch -Regex ($subject) {
        '^feat(?:\(|!?:)' { '新功能'; break }
        '^fix(?:\(|!?:)' { '修复'; break }
        '^perf(?:\(|!?:)' { '性能'; break }
        default { '其他变更' }
    }
    $sections[$section] += "- $entry ($reference)"
}

$notes = @('Windows x64 便携版。下载 ZIP，解压后运行 `linein-gui.exe`。附件 `SHA256SUMS.txt` 可用于核对 ZIP。', '')
if (Test-Path -LiteralPath CHANGELOG.md) {
    $changelog = Get-Content -LiteralPath CHANGELOG.md -Raw
    $escapedVersion = [regex]::Escape($Version)
    $highlights = [regex]::Match($changelog, "(?ms)^## \[$escapedVersion\][^\r\n]*\r?\n(.*?)(?=^## |\z)")
    if ($highlights.Success) {
        $notes += @($highlights.Groups[1].Value.Trim(), '')
    }
}
foreach ($section in $sections.Keys) {
    if ($sections[$section].Count) {
        $notes += @("### $section", '') + $sections[$section] + @('')
    }
}
if ($baseline) {
    $notes += "[完整变更]($web/compare/$baseline...$head)"
} else {
    $notes += "[提交历史]($web/commits/$head)"
}
$notes | Set-Content -LiteralPath $OutputPath -Encoding utf8
