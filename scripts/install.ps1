# Installs meowNY on Windows, or updates it to the latest release. One line in PowerShell:
#
#   irm https://v1nc3t.github.io/meowNY/install.ps1 | iex
#
# It runs the setup (the app, in the Start menu) and puts the command line, meowny.exe, in %LOCALAPPDATA%\meowNY\bin on
# your PATH. Every download is checked against the release's SHA256SUMS before it is used.
#
#   $env:MEOWNY_VERSION = '1.0.1'   install that version instead of the latest

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

$Repo = 'v1nc3t/meowNY'

function Say($Text) { Write-Host "meowNY: $Text" }
# A throw, not exit: under `irm | iex` an exit would close the user's PowerShell window.
function Fail($Text) { throw "meowNY: $Text" }

& {
  if (-not [Environment]::Is64BitOperatingSystem) { Fail 'only 64-bit Windows is supported' }

  $version = $env:MEOWNY_VERSION
  if (-not $version) {
    try { $version = (Invoke-RestMethod "https://api.github.com/repos/$Repo/releases/latest" -UseBasicParsing).tag_name }
    catch { Fail "could not reach GitHub: $($_.Exception.Message)" }
  }
  $version = $version -replace '^v', ''
  if ($version -notmatch '^\d+\.\d+\.\d+$') { Fail "could not tell the latest version (got '$version')" }
  $download = "https://github.com/$Repo/releases/download/v$version"

  # Where the setup records the installed version.
  $keys = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*', 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*'
  $installed = Get-ItemProperty $keys -ErrorAction SilentlyContinue | Where-Object { $_.DisplayName -eq 'meowNY' } |
    Select-Object -First 1 -ExpandProperty DisplayVersion
  if ($installed -eq $version) { Say "meowNY $version is already installed and up to date"; return }
  if ($installed) { Say "updating meowNY $installed to $version" } else { Say "installing meowNY $version" }

  $tmp = Join-Path ([IO.Path]::GetTempPath()) ("meowny-" + [guid]::NewGuid())
  New-Item -ItemType Directory -Path $tmp | Out-Null
  try {
    $sums = (Invoke-WebRequest "$download/SHA256SUMS" -UseBasicParsing).Content
    if ($sums -is [byte[]]) { $sums = [Text.Encoding]::UTF8.GetString($sums) }

    function Fetch($Name) {
      Say "downloading $Name"
      $path = Join-Path $tmp $Name
      Invoke-WebRequest "$download/$Name" -OutFile $path -UseBasicParsing
      $line = ($sums -split "`n") | Where-Object { ($_ -split '\s+')[1] -in $Name, "*$Name" } | Select-Object -First 1
      if (-not $line) { Fail "$Name is not in SHA256SUMS" }
      $want = ($line -split '\s+')[0]
      $got = (Get-FileHash $path -Algorithm SHA256).Hash
      if ($got -ne $want) { Fail "$Name does not match its checksum: not installing it" }
      $path
    }

    $setup = Fetch "meowNY_${version}_x64-setup.exe"
    $cli = Fetch "meowny-${version}-windows-x86_64.exe"

    Say 'running the setup (Windows may ask to allow it)'
    $run = Start-Process -FilePath $setup -ArgumentList '/S' -Wait -PassThru
    if ($run.ExitCode -ne 0) { Fail "the setup did not finish (exit code $($run.ExitCode))" }

    $bin = Join-Path $env:LOCALAPPDATA 'meowNY\bin'
    New-Item -ItemType Directory -Path $bin -Force | Out-Null
    Copy-Item $cli (Join-Path $bin 'meowny.exe') -Force
    $path = [Environment]::GetEnvironmentVariable('Path', 'User')
    if (($path -split ';') -notcontains $bin) {
      [Environment]::SetEnvironmentVariable('Path', ((@($path, $bin) | Where-Object { $_ }) -join ';'), 'User')
      $env:Path = "$env:Path;$bin"
    }
    Say 'done: open meowNY from the Start menu. The command line is meowny (in a new terminal).'
  }
  finally {
    Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
  }
}
