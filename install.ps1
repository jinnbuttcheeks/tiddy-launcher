# Installs the latest release of Tiddy for the signed-in account.
#
#   irm https://raw.githubusercontent.com/jinnbuttcheeks/tiddy-launcher/main/install.ps1 | iex
#
# It downloads tiddy.exe and tiddy-helper.exe from the latest release,
# checks them against the release's SHA256SUMS, installs them to
# %LOCALAPPDATA%\Programs\Tiddy or the folder Tiddy is already in, registers
# it to start at sign-in, and starts it. Nothing needs administrator rights.

$ErrorActionPreference = 'Stop'
$repository = 'jinnbuttcheeks/tiddy-launcher'

$release = Invoke-RestMethod "https://api.github.com/repos/$repository/releases/latest"
$folder = Join-Path $env:TEMP 'tiddy-setup'
New-Item -ItemType Directory -Force -Path $folder | Out-Null

function Get-Asset([string]$name) {
    $asset = $release.assets | Where-Object { $_.name -eq $name } | Select-Object -First 1
    if (-not $asset) { throw "The release $($release.tag_name) has no $name." }
    $file = Join-Path $folder $name
    Invoke-WebRequest -Uri $asset.browser_download_url -OutFile $file -UseBasicParsing
    $file
}

$sums = Get-Content (Get-Asset 'SHA256SUMS')
foreach ($name in 'tiddy.exe', 'tiddy-helper.exe') {
    $file = Get-Asset $name
    $wanted = ($sums | Where-Object { $_ -match "\s\*?$([regex]::Escape($name))$" }) -split '\s+' | Select-Object -First 1
    $actual = (Get-FileHash -Algorithm SHA256 $file).Hash
    if (-not $wanted -or $wanted -ne $actual) { throw "$name does not match the release's checksum." }
}

# A copy that is running is asked to close, and what it changed is put back.
# Tiddy has no console of its own, so it has to be waited for.
$install = Start-Process (Join-Path $folder 'tiddy.exe') '--install' -Wait -PassThru
if ($install.ExitCode -ne 0) { throw 'Tiddy could not be installed.' }
$entry = Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Tiddy' -ErrorAction SilentlyContinue
$target = if ($entry.InstallLocation) { $entry.InstallLocation } else { Join-Path $env:LOCALAPPDATA 'Programs\Tiddy' }
$installed = Join-Path $target 'tiddy.exe'
if (-not (Test-Path $installed)) { throw 'Tiddy was not installed.' }
# Releases before 0.8 leave the copy that is running as it is.
Get-Process tiddy -ErrorAction SilentlyContinue |
    Where-Object { $_.Path -and (Split-Path $_.Path) -eq $target } |
    Stop-Process -Force
Start-Process -FilePath $installed -ArgumentList '--start', '--welcome'
Remove-Item -Recurse -Force $folder -ErrorAction SilentlyContinue
"Tiddy $($release.tag_name) is installed. Rest the pointer on the bar at the top of the screen."
