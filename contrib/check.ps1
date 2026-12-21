<#
.SYNOPSIS
Runs the checks a change must pass before it is pushed or handed off for review.

.DESCRIPTION
Runs rustfmt, strict Clippy on every target (tests included), once with every
feature and once with the default ones, and rustdoc with the routine Windows
toolchain and the same flags as the CI workflows and the review gates. It stops at the first failure. Its last line
names what it checked: HEAD, the index tree and whether the working tree had
other changes.

The pre-push hook in .githooks runs it. Install the hook once per clone:

    git config core.hooksPath .githooks

Run it by hand before handing off a patch:

    pwsh -NoProfile -File contrib/check.ps1

The checks use the checkout's usual target folder (CARGO_TARGET_DIR or the
.cargo configuration), so a warm folder makes a run take minutes.

.PARAMETER Toolchain
The rustup toolchain. The routine gates use 1.99.0.

.PARAMETER Test
Also run the workspace tests, as the full gates do.

.PARAMETER SkipDocs
Leave out rustdoc.
#>
[CmdletBinding()]
param(
    [string]$Toolchain = '1.99.0',
    [switch]$Test,
    [switch]$SkipDocs
)

$ErrorActionPreference = 'Stop'

# The same commands as .github/workflows/ci.yml and lint.yml.
$steps = [System.Collections.Generic.List[object]]::new()
$steps.Add(@{ Name = 'rustfmt'; Args = @('fmt', '--all', '--', '--check') })
$steps.Add(@{ Name = 'clippy'; Args = @('clippy', '--workspace', '--all-targets', '--all-features', '--', '-D', 'warnings') })
# A default build leaves out the RoF2 client, so code that only it uses, or that
# is missing without it, shows only here.
$steps.Add(@{ Name = 'clippy with default features'; Args = @('clippy', '--workspace', '--all-targets', '--', '-D', 'warnings') })
if (-not $SkipDocs) {
    $steps.Add(@{ Name = 'rustdoc'; Args = @('doc', '--workspace', '--all-features', '--no-deps'); DocFlags = $true })
}
if ($Test) {
    $steps.Add(@{ Name = 'tests with default features'; Args = @('test', '--workspace', '--all-targets') })
    $steps.Add(@{ Name = 'tests'; Args = @('test', '--workspace', '--all-targets', '--all-features') })
}

$root = (& git -C $PSScriptRoot rev-parse --show-toplevel).Trim()
Set-Location $root

& rustup run $Toolchain cargo clippy --version *> $null
if ($LASTEXITCODE -ne 0) {
    Write-Host "CHECK FAILED: Rust $Toolchain with Clippy is not installed. Install it with:"
    Write-Host "  rustup toolchain install $Toolchain --profile minimal -c clippy,rustfmt"
    exit 1
}

foreach ($step in $steps) {
    Write-Host "== $($step.Name): cargo +$Toolchain $($step.Args -join ' ')"
    $oldDocFlags = $env:RUSTDOCFLAGS
    if ($step.DocFlags) { $env:RUSTDOCFLAGS = '-D warnings' }
    try {
        & cargo "+$Toolchain" @($step.Args)
        $code = $LASTEXITCODE
    }
    finally {
        if ($step.DocFlags) { $env:RUSTDOCFLAGS = $oldDocFlags }
    }
    if ($code -ne 0) {
        Write-Host "CHECK FAILED at $($step.Name) (exit $code)."
        exit $code
    }
}

$head = (& git rev-parse HEAD).Trim()
$tree = (& git write-tree).Trim()
& git diff --quiet
$unstaged = $LASTEXITCODE -ne 0
$untracked = @(& git ls-files --others --exclude-standard).Count -gt 0
$worktree = if ($unstaged -or $untracked) {
    'WORKING TREE DIFFERS FROM THE INDEX (unstaged or untracked files were checked too)'
} else { 'working tree same as the index' }
$names = ($steps | ForEach-Object { $_.Name }) -join ', '
Write-Host "CHECK PASSED ($names) with Rust $Toolchain on HEAD $head, index tree $tree, $worktree."
