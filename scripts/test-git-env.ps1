# The Windows twin of test-git-env.sh, a nextest setup script: keep the global and system git setup of the
# computer out of every test process. nextest gives each test process the variables written to $env:NEXTEST_ENV.
$ErrorActionPreference = 'Stop'
if (-not $env:NEXTEST_ENV) {
    throw 'Run the tests with cargo nextest, which runs this script from .config/nextest.toml.'
}
$id = if ($env:NEXTEST_RUN_ID) { $env:NEXTEST_RUN_ID } else { $PID }
# A folder that is never created: git reads no global config, ignore or attributes file from it, and a
# `git config --global` write fails instead of leaving a file for a later test.
$absent = Join-Path ([System.IO.Path]::GetTempPath()) "adlc-absent-git-config-$id"
$lines = @(
    "GIT_CONFIG_GLOBAL=$(Join-Path $absent 'gitconfig')",
    # Git reads its default global ignore and attributes files, git/ignore and git/attributes, from here.
    "XDG_CONFIG_HOME=$absent",
    'GIT_CONFIG_NOSYSTEM=1',
    # The core reads no folder from the login shell of the computer.
    'ADLC_NEXT_LOGIN_PATH='
)
# LF line ends and UTF-8 without a byte order mark, as nextest reads the file.
[System.IO.File]::AppendAllText($env:NEXTEST_ENV, (($lines -join "`n") + "`n"))
