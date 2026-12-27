# Install or update Fusion on Windows 10 or 11 (64-bit Intel or AMD). No administrator rights needed.
#
#   irm https://fusion.app.adeelahmad.net/install.ps1 | iex
#
# It finds the newest release that has a Windows build (pre-releases too), checks its SHA-256, puts Fusion in
# %LOCALAPPDATA%\Programs\Fusion, adds it to the Start menu and to your PATH, and opens it in your browser.
# Running it again updates Fusion. Your recordings and settings are kept somewhere else and aren't touched.
# Settings: $env:FUSION_VERSION='v0.6.0' picks a release; FUSION_REPO=owner/name; FUSION_API=address of the release
# list; FUSION_DIR=folder puts Fusion elsewhere; FUSION_NO_START=1 installs without opening it.
# Source: site/install.ps1 in https://github.com/adeelahmad/fusion.app (docs/install.md).

& {
  $ErrorActionPreference = 'Stop'
  $ProgressPreference = 'SilentlyContinue'   # Windows PowerShell's progress bar makes downloads many times slower

  $repo = if ($env:FUSION_REPO) { $env:FUSION_REPO } else { 'adeelahmad/fusion.app' }
  $api = if ($env:FUSION_API) { $env:FUSION_API } else { "https://api.github.com/repos/$repo/releases?per_page=20" }
  $dir = if ($env:FUSION_DIR) { $env:FUSION_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\Fusion' }
  $name = 'fusion-Windows-X64.zip'

  function Step($what) { Write-Host "==> $what" }
  function Stop-Install($why) { throw "Fusion was not installed: $why" }

  if (-not [Environment]::Is64BitOperatingSystem) {
    Stop-Install 'Fusion needs 64-bit Windows 10 or 11, and this computer has 32-bit Windows.'
  }
  # (Windows PowerShell 5 may still start with an older TLS, which GitHub refuses)
  [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

  Step 'Looking for the newest Fusion release'
  try { $releases = @(Invoke-RestMethod -UseBasicParsing -Uri $api | ForEach-Object { $_ }) }
  catch { Stop-Install "could not reach GitHub ($api). Check your connection and run this again." }
  if ($env:FUSION_VERSION) {
    $v = 'v' + $env:FUSION_VERSION.TrimStart('v')
    $releases = @($releases | Where-Object { $_.tag_name -eq $v })
  }
  $asset = $null
  foreach ($r in $releases) {
    $asset = $r.assets | Where-Object { $_.name -eq $name } | Select-Object -First 1
    if ($asset) { $tag = $r.tag_name; break }
  }
  if (-not $asset) { Stop-Install "no release has a Windows build yet. See https://github.com/$repo/releases." }

  $work = Join-Path ([IO.Path]::GetTempPath()) ('fusion-' + [Guid]::NewGuid().ToString('N'))
  New-Item -ItemType Directory -Path $work | Out-Null
  try {
    $zip = Join-Path $work $name
    Step "Downloading Fusion $($tag.TrimStart('v')) ($name)"
    try {
      Invoke-WebRequest -UseBasicParsing -Uri $asset.browser_download_url -OutFile $zip
      Invoke-WebRequest -UseBasicParsing -Uri "$($asset.browser_download_url).sha256" -OutFile "$zip.sha256"
    } catch { Stop-Install 'the download failed. Check your connection and run this again.' }
    $want = ((Get-Content -Raw "$zip.sha256").Trim() -split '\s+')[0]
    $got = (Get-FileHash -Algorithm SHA256 $zip).Hash
    if ($got -ne $want) {
      Stop-Install "the download does not match its SHA-256 (expected $want, got $got). Nothing was changed; run this again."
    }
    Step 'Checked its SHA-256'
    $new = Join-Path $work 'new'
    Expand-Archive -Path $zip -DestinationPath $new

    # a Fusion that's open keeps its file locked: this install's own copy is closed first, no other program
    $exe = Join-Path $dir 'fusion.exe'
    Get-Process -Name fusion -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe } | ForEach-Object {
      Step 'Closing the Fusion that is open'
      Stop-Process -Id $_.Id -Force
      $_.WaitForExit(10000) | Out-Null
    }
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    Copy-Item -Path (Join-Path $new '*') -Destination $dir -Recurse -Force
  } finally {
    Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
  }

  $menu = Join-Path ([Environment]::GetFolderPath('Programs')) 'Fusion.lnk'
  $link = (New-Object -ComObject WScript.Shell).CreateShortcut($menu)
  $link.TargetPath = $exe
  $link.Arguments = 'serve --open'
  $link.WorkingDirectory = $dir
  $link.WindowStyle = 7
  $link.Description = 'Opens Fusion in your browser. Close its window to stop it.'
  $link.Save()

  $path = [Environment]::GetEnvironmentVariable('Path', 'User')
  if (@("$path" -split ';') -notcontains $dir) {
    [Environment]::SetEnvironmentVariable('Path', ("$path".TrimEnd(';') + ";$dir").TrimStart(';'), 'User')
    $env:Path = "$env:Path;$dir"
  }

  Step "Fusion is installed. Open it from the Start menu any time."
  if (-not $env:FUSION_NO_START) {
    Step 'Opening Fusion in your browser'
    Start-Process -FilePath $exe -ArgumentList 'serve', '--open' -WorkingDirectory $dir -WindowStyle Minimized
  }
}
