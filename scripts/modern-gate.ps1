<#
.SYNOPSIS
    Modern gate step: scans the changed lines with modern-tara and stops on high-confidence modern findings.
.DESCRIPTION
    The project's full gate calls this script before its success line, and the agent runs it before each commit.
    Without -Range it scans the work tree against HEAD (untracked files whole); with -Range it scans a commit
    range such as origin/main..HEAD. The exit code is modern-tara's own: 0 clean, 1 high-confidence modern
    findings, 2 a touched stack could not be scanned (2 as well when modern-tara or the repository is missing).
    Only Claude adds `--allow-skipped <stack>` here, with the reason in a comment beside it.
#>
param([string] $Range)

# A caller's 'Stop' would turn modern-tara's stderr summary into a terminating error under Windows PowerShell 5.1.
$ErrorActionPreference = 'Continue'

if (-not (Get-Command -Name modern-tara -CommandType Application -ErrorAction Ignore)) {
    [Console]::Error.WriteLine('modern-gate: modern-tara is not on PATH; install it from https://github.com/bingoweb/modern-tara/releases')
    exit 2
}
# The whole repository, wherever this script lives: --repo <subfolder> would limit the scan to that folder.
$root = git -C $PSScriptRoot rev-parse --show-toplevel
if ($LASTEXITCODE -ne 0) {
    [Console]::Error.WriteLine("modern-gate: $PSScriptRoot is not inside a git repository")
    exit 2
}
$scope = if ($Range) { @('--range', $Range) } else { @() }
# The JSON report goes to stdout; it is shown only when the gate does not pass, so a clean run stays short.
$report = modern-tara scan --repo $root @scope --gate
$code = $LASTEXITCODE
if ($code -ne 0) { $report }
exit $code
