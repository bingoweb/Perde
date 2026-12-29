# Prints the context an implementing agent needs for one card (AGENTS.md TOKEN ECONOMY).
# talvora_agent_brief runs this script as the signed-in user; Codex may run it directly:
#   pwsh -NoProfile -File scripts/Get-CodexContext.ps1 [-Card A1]
# The brief is cut from the END when it is too long, so the most important parts come first:
# card, newest Log entry, pending queue additions, open proposals, file line counts, then a
# compact STATUS (finished [x] and [-] lines are left out). The whole report stays within ~250 lines.
# When the first open queue line is a [C] line (Claude's item), no card is printed: the agent stops.
# Requires PowerShell 7 (pwsh); Windows PowerShell 5.1 cannot read this file.
#requires -Version 7.0
[CmdletBinding()]
param(
    [string] $Card
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$OutputEncoding = [Text.UTF8Encoding]::new($false)
$repoRoot = Split-Path -Parent $PSScriptRoot
$statusPath = Join-Path $repoRoot 'docs/codex/STATUS.md'
if (-not (Test-Path -LiteralPath $statusPath -PathType Leaf)) { throw 'docs/codex/STATUS.md is missing.' }
$status = [IO.File]::ReadAllText($statusPath)
$logMatch = [regex]::Match($status, '(?m)^## Log[ \t]*\r?$')
if (-not $logMatch.Success) { throw 'STATUS.md is missing its Log heading.' }
$statusHeader = $status.Substring(0, $logMatch.Index).TrimEnd()
$logBody = $status.Substring($logMatch.Index + $logMatch.Length)
# The newest entry is the first "- " bullet plus its indented continuation lines (Self-review lines).
$recent = [regex]::Match($logBody, '(?m)^- .*(?:\r?\n(?![-#]|\r?\n)[^\r\n]*)*')

# A card id is letters+digits with an optional lowercase suffix (A1, F0, A2b),
# or a dotted number such as 1.4.
$idPattern = '(?:[A-Za-z]+[0-9]+[a-z]?|[0-9]+(?:\.[0-9]+)+)'

$script:ContextLines = [Collections.Generic.List[string]]::new()
function Add-ContextText {
    param([string] $Value)
    foreach ($line in ($Value.TrimEnd() -split '\r?\n')) {
        $script:ContextLines.Add($line)
    }
}

# Walk the agent queue in order. [x], [-] and [?] lines are skipped ([?] lines are remembered for the
# "every card is blocked" stop); a [~] line is the agent's own pending check unless it is marked
# (Claude) or (user). The test is a plain, case-sensitive "contains": an agent's own pending line
# must never contain these two markers. The first [ ] line decides the next card.
$queue = [regex]::Match($statusHeader, '(?ms)^## Agent queue[^\r\n]*(?:\r?\n|\z)(.*?)(?=^## |\z)')
$pendingChecks = [Collections.Generic.List[string]]::new()
$blockedLines = [Collections.Generic.List[string]]::new()
$firstOpenLine = $null
if ($queue.Success) {
    foreach ($rawLine in ($queue.Groups[1].Value -split '\r?\n')) {
        $line = $rawLine.Trim()
        $marker = [regex]::Match($line, '^-\s+\[(?<mark>[ xX~?\-])\]')
        if (-not $marker.Success) { continue }
        switch ($marker.Groups['mark'].Value) {
            '~' {
                if ($line -cnotmatch '\(Claude\)|\(user\)') { $pendingChecks.Add($line) }
            }
            '?' { $blockedLines.Add($line) }
            ' ' {
                if ($null -eq $firstOpenLine) { $firstOpenLine = $line }
            }
        }
    }
}
if ($pendingChecks.Count -gt 0) {
    Add-ContextText '=== FINISH FIRST (CONTINUE PROTOCOL step 5) ==='
    foreach ($pendingLine in $pendingChecks) { Add-ContextText $pendingLine }
    Add-ContextText 'Finish these checks before starting a new card.'
}

$itemText = $null   # the line the selected id came from (shown for dependency-update items)
if ([string]::IsNullOrWhiteSpace($Card)) {
    # In progress: the section holds exactly one line '<id> — <title>' or '(none)' (text after '(none)'
    # still counts as none). The line is read minus bullet, bold and the label; every other non-empty
    # line that is not '(none)' is an error, never a silent choice.
    $progress = [regex]::Match($statusHeader, '(?ms)^## In progress[^\r\n]*(?:\r?\n|\z)(.*?)(?=^## |\z)')
    if ($progress.Success) {
        $progressPrefix = '^(?:-\s+)?(?:\*\*)?(?:(?i:In progress:)(?:\*\*)?\s*(?:\*\*)?)?\s*'
        $progressNone = '^\(none\)(?=\s|$)'
        $progressLines = @($progress.Groups[1].Value -split '\r?\n' | Where-Object { $_.Trim() })
        $progressLine = $progressLines | Select-Object -First 1
        $progressText = if ($null -eq $progressLine) { '' } else { ([string] $progressLine).Trim() }
        $progressRest = [regex]::Replace($progressText, $progressPrefix, '')
        $progressStray = @($progressLines | Select-Object -Skip 1 | Where-Object {
                [regex]::Replace(([string] $_).Trim(), $progressPrefix, '') -notmatch $progressNone })
        if ($progressStray.Count -gt 0) {
            throw "The In progress section must hold exactly one line '<id> — <title>' or '(none)'."
        }
        if ($progressRest -ne '' -and $progressRest -notmatch $progressNone) {
            $current = [regex]::Match($progressRest, '^(?<id>' + $idPattern + ')(?=$|\s|\*\*|\(|—|–|-)')
            if (-not $current.Success) { throw "The In progress line names no card id: $progressText" }
            $Card = $current.Groups['id'].Value
            $itemText = $progressText
        }
    }
    if ([string]::IsNullOrWhiteSpace($Card)) {
        if (-not $queue.Success) { throw 'STATUS.md has no Agent queue.' }
        if ($null -eq $firstOpenLine) {
            $userQueue = [regex]::Match($statusHeader, '(?ms)^## User queue[^\r\n]*(?:\r?\n|\z)(.*?)(?=^## |\z)')
            $script:ContextLines
            if ($blockedLines.Count -gt 0) {
                # Only blocked ([?]) cards remain: the agent must not start anything else.
                Write-Output 'EVERY REMAINING CARD IS BLOCKED - STOP (AGENTS.md -> Stop conditions).'
                Write-Output 'List the open proposals to the user in Turkish and tell them to ask Claude for an audit. Do not start anything else.'
                foreach ($blockedLine in $blockedLines) { Write-Output $blockedLine }
            }
            else {
                # An empty queue is the protocol's normal stop condition, not a failure: say so plainly (exit 0).
                Write-Output 'AGENT QUEUE EMPTY - STOP (AGENTS.md -> Stop conditions).'
                Write-Output 'No open card. Follow CONTINUE PROTOCOL step 5: take an in-scope Dependabot PR only if MODERNIZATION FLOW 1 allows it in this project; otherwise report to the user in Turkish that the agent queue is empty and list the user queue below. Do not invent work.'
            }
            Write-Output ''
            Write-Output '## User queue'
            if ($userQueue.Success) { Write-Output $userQueue.Groups[1].Value.Trim() }
            exit 0
        }
        # [C] marks Claude's item only directly after the checkbox or directly after the id (case-sensitive).
        if ($firstOpenLine -cmatch ('^-\s+\[ \]\s+(?:\[C\]|(?:\*\*)?' + $idPattern + '(?:\*\*)?\s+\[C\](?=\s|—|–|-|$))')) {
            $script:ContextLines
            Write-Output ("=== NEXT ITEM IS CLAUDE'S: $firstOpenLine — STOP AND REPORT `"Sıra Claude'da`" ===")
            Write-Output 'Do not start, take over or look ahead past it. Report to the user in Turkish: "Sıra Claude''da: <item>". Wait for Claude to tick it.'
            exit 0
        }
        $next = [regex]::Match($firstOpenLine, '^-\s+\[ \]\s+(?:\*\*)?(?<id>' + $idPattern + ')(?=\*\*|\s|$)')
        if (-not $next.Success) { throw "The first open queue line has no card id: $firstOpenLine" }
        $Card = $next.Groups['id'].Value
        $itemText = $firstOpenLine
    }
}
if ($null -eq $itemText) { $itemText = $Card }

# A dependency-update item (DEP<number>) has no ROADMAP card.
$isDependencyItem = $Card -cmatch '^DEP[0-9]+$'
$source = 'docs/codex/ROADMAP.md'
$cardText = ''
if ($isDependencyItem) {
    Add-ContextText "=== ITEM $Card (dependency update; no card) ==="
    Add-ContextText $itemText
    Add-ContextText 'Follow AGENTS.md -> MODERNIZATION FLOW.'
}
else {
    $roadmapPath = Join-Path $repoRoot $source
    if (-not (Test-Path -LiteralPath $roadmapPath -PathType Leaf)) { throw "$source is missing." }
    $roadmap = [IO.File]::ReadAllText($roadmapPath)
    $cardPattern = '(?ms)^#{2,3}[ \t]+' + [regex]::Escape($Card) + '[ \t]+[—–-].*?(?=^#{2,3}[ \t]+|\z)'
    $cardMatch = [regex]::Match($roadmap, $cardPattern)
    if (-not $cardMatch.Success) { throw "Card $Card could not be found in $source." }
    $cardText = $cardMatch.Value.TrimEnd()
    Add-ContextText "=== CARD $Card ($source) ==="
    Add-ContextText $cardText
}
Add-ContextText '=== NEWEST LOG ==='
if ($recent.Success) { Add-ContextText $recent.Value.TrimEnd() } else { Add-ContextText '(none)' }

$additionsPath = Join-Path $repoRoot 'docs/codex/QUEUE-ADDITIONS.md'
$pending = ''
if (Test-Path -LiteralPath $additionsPath -PathType Leaf) {
    $pending = [regex]::Match([IO.File]::ReadAllText($additionsPath),
        '(?ms)^## Pending[ \t]*\r?\n(?<body>.*?)(?=^## |\z)').Groups['body'].Value.Trim()
}
Add-ContextText '=== PENDING QUEUE ADDITIONS ==='
if ($pending -and $pending -ne '(none)') { Add-ContextText $pending } else { Add-ContextText '(none)' }

$proposalsPath = Join-Path $repoRoot 'docs/codex/PROPOSALS.md'
$openTitles = @()
if (Test-Path -LiteralPath $proposalsPath -PathType Leaf) {
    $openBody = [regex]::Match([IO.File]::ReadAllText($proposalsPath),
        '(?ms)^## Open[ \t]*\r?\n(?<body>.*?)(?=^## |\z)').Groups['body'].Value
    $openTitles = @([regex]::Matches($openBody, '(?m)^### P-\d+[^\r\n]*') |
        ForEach-Object { $_.Value })
}
Add-ContextText '=== OPEN PROPOSALS (titles only) ==='
if ($openTitles.Count) { foreach ($title in $openTitles) { Add-ContextText $title } }
else { Add-ContextText '(none)' }

Add-ContextText '=== FILE LINE COUNTS ==='
$filesLine = [regex]::Match($cardText, '(?m)^\*\*Files:\*\*\s*(.+)$')
if ($isDependencyItem) { Add-ContextText '(no card)' }
elseif ($filesLine.Success) {
    $paths = @([regex]::Matches($filesLine.Groups[1].Value, '\x60([^\x60]+)\x60') |
        ForEach-Object { $_.Groups[1].Value } | Select-Object -Unique)
    foreach ($relative in $paths) {
        $full = Join-Path $repoRoot $relative
        if ($relative.Contains('*')) { Add-ContextText "$relative : (pattern)" }
        elseif (Test-Path -LiteralPath $full -PathType Leaf) {
            Add-ContextText "$relative : $([IO.File]::ReadAllLines($full).Length) lines"
        }
        elseif (Test-Path -LiteralPath $full -PathType Container) {
            Add-ContextText "$relative : (directory)"
        }
        else { Add-ContextText "$relative : (new or unspecified path)" }
    }
}
else { Add-ContextText '(card does not declare files)' }

# STATUS goes last and without finished queue lines, so a size cap trims STATUS, never the card.
Add-ContextText '=== STATUS (open items; finished work is in git history) ==='
Add-ContextText (($statusHeader -split '\r?\n' | Where-Object { $_ -notmatch '^- \[(x|-)\] ' }) -join "`n")

$cap = 250
if ($script:ContextLines.Count -gt $cap) {
    $omitted = $script:ContextLines.Count - ($cap - 1)
    $script:ContextLines.RemoveRange($cap - 1, $omitted)
    $script:ContextLines.Add("... ($omitted more lines trimmed; run with -Card <id> or read the file window you need)")
}
$script:ContextLines
