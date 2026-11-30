# Installs meowNY on Windows, or updates it to the latest release. One line in PowerShell:
#
#   irm https://v1nc3t.github.io/meowNY/install.ps1 | iex
#
# It installs the app and nothing else: it makes no data, no account and no passphrase. The first time meowNY opens, it walks
# you through the setup and you choose your own passphrase there.
#
# It runs the setup (the app, in the Start menu) and puts the command line, meowny.exe, in %LOCALAPPDATA%\meowNY\bin on
# your PATH. Every download is checked against the release's SHA256SUMS before it is used. To remove it all: uninstall.ps1.
#
#   $env:MEOWNY_VERSION = '1.0.1'   install that version instead of the latest

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

$Repo = 'v1nc3t/meowNY'
$Site = 'https://v1nc3t.github.io/meowNY'

function Step($N, $Text) { Write-Host ''; Write-Host "  [$N/4] " -NoNewline -ForegroundColor DarkGray; Write-Host $Text }
function Info($Text) { Write-Host "        $Text" }
function Ok($Text) { Write-Host '        ok  ' -NoNewline -ForegroundColor Green; Write-Host $Text }
# A throw, not exit: under `irm | iex` an exit would close the user's PowerShell window.
function Fail($Text) { throw "meowNY: $Text" }

& {
  Write-Host ''
  Write-Host '  meowNY installer'

  Step 1 'Checking this computer'
  if (-not [Environment]::Is64BitOperatingSystem) { Fail 'only 64-bit Windows is supported' }
  Ok 'windows, x86_64'

  Step 2 'Finding the release'
  $version = $env:MEOWNY_VERSION
  if (-not $version) {
    try { $version = (Invoke-RestMethod "https://api.github.com/repos/$Repo/releases/latest" -UseBasicParsing).tag_name }
    catch { Fail "could not reach GitHub: $($_.Exception.Message)" }
  }
  $version = $version -replace '^v', ''
  if ($version -notmatch '^\d+\.\d+\.\d+$') { Fail "could not tell the latest version (got '$version')" }
  $download = "https://github.com/$Repo/releases/download/v$version"
  Ok "meowNY $version"

  # Where the setup records the installed version.
  $keys = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*', 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*'
  $installed = Get-ItemProperty $keys -ErrorAction SilentlyContinue | Where-Object { $_.DisplayName -eq 'meowNY' } |
    Select-Object -First 1 -ExpandProperty DisplayVersion
  if ($installed -eq $version) { Write-Host ''; Write-Host "  Done. meowNY $version is already installed and up to date."; Write-Host ''; return }
  if ($installed) { Info "installed: $installed, updating to $version" } else { Info 'not installed yet' }

  $tmp = Join-Path ([IO.Path]::GetTempPath()) ("meowny-" + [guid]::NewGuid())
  New-Item -ItemType Directory -Path $tmp | Out-Null
  try {
    Step 3 'Downloading and checking'
    $sums = (Invoke-WebRequest "$download/SHA256SUMS" -UseBasicParsing).Content
    if ($sums -is [byte[]]) { $sums = [Text.Encoding]::UTF8.GetString($sums) }

    function Fetch($Name) {
      Info $Name
      $path = Join-Path $tmp $Name
      Invoke-WebRequest "$download/$Name" -OutFile $path -UseBasicParsing
      $line = ($sums -split "`n") | Where-Object { ($_ -split '\s+')[1] -in $Name, "*$Name" } | Select-Object -First 1
      if (-not $line) { Fail "$Name is not in SHA256SUMS" }
      $want = ($line -split '\s+')[0]
      $got = (Get-FileHash $path -Algorithm SHA256).Hash
      if ($got -ne $want) { Fail "$Name does not match its checksum: not installing it" }
      Ok 'checksum matches'
      $path
    }

    $setup = Fetch "meowNY_${version}_x64-setup.exe"
    $cli = Fetch "meowny-${version}-windows-x86_64.exe"

    Step 4 'Installing'
    Info 'running the setup (Windows may ask to allow it)'
    $run = Start-Process -FilePath $setup -ArgumentList '/S' -Wait -PassThru
    if ($run.ExitCode -ne 0) { Fail "the setup did not finish (exit code $($run.ExitCode))" }
    Ok 'meowNY'

    $bin = Join-Path $env:LOCALAPPDATA 'meowNY\bin'
    New-Item -ItemType Directory -Path $bin -Force | Out-Null
    Copy-Item $cli (Join-Path $bin 'meowny.exe') -Force
    $path = [Environment]::GetEnvironmentVariable('Path', 'User')
    if (($path -split ';') -notcontains $bin) {
      [Environment]::SetEnvironmentVariable('Path', ((@($path, $bin) | Where-Object { $_ }) -join ';'), 'User')
      $env:Path = "$env:Path;$bin"
    }
    Ok 'meowny command line (in a new terminal)'

    Write-Host ''
    Write-Host '  Done. ' -NoNewline -ForegroundColor Green; Write-Host "meowNY $version is installed."
    Write-Host ''
    Info 'Open it: meowNY in the Start menu'
    # Data from an earlier install is opened as it is, so say so.
    $data = Join-Path $env:APPDATA 'org.meowny.app'
    if (Test-Path $data) {
      Info "meowNY data from an earlier install is in ${data}: the app opens it."
      Info 'To start fresh instead, uninstall with all data first:'
      Info "  irm $Site/uninstall.ps1 | iex"
    }
    else { Info 'The first time it opens, it walks you through the setup: you choose your own passphrase there.' }
    Write-Host ''
  }
  finally {
    Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
  }
}
