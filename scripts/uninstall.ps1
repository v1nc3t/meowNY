# Removes meowNY from this Windows computer, with all of its data. One line in PowerShell:
#
#   irm https://v1nc3t.github.io/meowNY/uninstall.ps1 | iex
#
# It runs the app's uninstaller, and removes the meowny command line (and its place on your PATH) and its saved token, the
# data folder (the encrypted database, documents and settings), the app's webview files and the key it kept in the Windows
# Credential Manager. Nothing can bring the data back afterwards, so it asks you to type DELETE first. Make a backup in the
# app before, if you may want the data again.
#
#   $env:MEOWNY_YES = '1'   do not ask (for scripts)

$ErrorActionPreference = 'Stop'
$Site = 'https://v1nc3t.github.io/meowNY'

function Step($N, $Text) { Write-Host ''; Write-Host "  [$N/3] " -NoNewline -ForegroundColor DarkGray; Write-Host $Text }
function Info($Text) { Write-Host "        $Text" }
function Ok($Text) { Write-Host '        ok  ' -NoNewline -ForegroundColor Green; Write-Host $Text }
# A throw, not exit: under `irm | iex` an exit would close the user's PowerShell window.
function Fail($Text) { throw "meowNY: $Text" }

& {
  Write-Host ''
  Write-Host '  meowNY uninstaller'

  Step 1 'Finding meowNY'
  $keys = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*', 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*'
  $entry = Get-ItemProperty $keys -ErrorAction SilentlyContinue | Where-Object { $_.DisplayName -eq 'meowNY' } | Select-Object -First 1
  $uninstaller = if ($entry) { $entry.UninstallString -replace '^"([^"]+)".*$', '$1' }
  $installDir = if ($uninstaller) { Split-Path $uninstaller }
  if ($entry) { Info "meowNY $($entry.DisplayVersion) in $installDir" }
  $bin = Join-Path $env:LOCALAPPDATA 'meowNY\bin'
  # The install folder is removed after the uninstaller only when it is meowNY's own, never a folder a broken entry names.
  $ownDir = if ($installDir -and (Split-Path $installDir -Leaf) -eq 'meowNY') { $installDir }
  # Everything meowNY writes: the data, the webview's own files, the command line and its token.
  $paths = @((Join-Path $env:APPDATA 'org.meowny.app'), (Join-Path $env:LOCALAPPDATA 'org.meowny.app'), (Join-Path $env:APPDATA 'meowny'), $bin, $ownDir) |
    Where-Object { $_ } | Select-Object -Unique
  $found = @($paths | Where-Object { Test-Path $_ })
  foreach ($p in $found) { if ($p -ne $ownDir) { Info $p } }
  $credential = 'database-key.org.meowny.app'
  $keychain = (cmdkey /list:$credential | Out-String) -match [regex]::Escape($credential)
  if ($keychain) { Info 'its key in the Windows Credential Manager' }
  if (-not $entry -and -not $found -and -not $keychain) {
    Write-Host ''; Write-Host '  Done. meowNY is not on this computer: nothing to remove.'; Write-Host ''; return
  }

  Step 2 'Confirming'
  Write-Host '        This deletes every meowNY record, document and setting on this computer.' -ForegroundColor Red
  Info 'It cannot be undone. Data synced to a phone stays on the phone.'
  if ($env:MEOWNY_YES -ne '1') {
    $answer = Read-Host '        Type DELETE to remove it all'
    if ($answer -cne 'DELETE') { Fail 'nothing was removed' }
  }

  Step 3 'Removing'
  # A running app would write its files again, and would keep the uninstaller from removing it.
  $running = Get-Process meowny-desktop -ErrorAction SilentlyContinue
  if ($running) { $running | Stop-Process -Force; $running | Wait-Process -ErrorAction SilentlyContinue; Ok 'closed the running app' }
  if ($uninstaller -and (Test-Path $uninstaller)) {
    # _?= keeps the uninstaller from copying itself away and returning early, so -Wait waits for it; the folder goes below.
    $run = Start-Process -FilePath $uninstaller -ArgumentList '/S', "_?=$installDir" -Wait -PassThru
    if ($run.ExitCode -ne 0) { Fail "the uninstaller did not finish (exit code $($run.ExitCode))" }
    Ok 'meowNY'
  }
  foreach ($p in $paths) {
    if (Test-Path $p) { Remove-Item $p -Recurse -Force; Ok $p }
  }
  $path = [Environment]::GetEnvironmentVariable('Path', 'User')
  if (($path -split ';') -contains $bin) {
    [Environment]::SetEnvironmentVariable('Path', (($path -split ';' | Where-Object { $_ -and $_ -ne $bin }) -join ';'), 'User')
    Ok 'meowny removed from your PATH'
  }
  if ($keychain) { cmdkey /delete:$credential | Out-Null; Ok 'its key in the Windows Credential Manager' }

  Write-Host ''
  Write-Host '  Done. ' -NoNewline -ForegroundColor Green; Write-Host 'meowNY and all of its data are gone.'
  Info "To install it again: irm $Site/install.ps1 | iex"
  Write-Host ''
}
