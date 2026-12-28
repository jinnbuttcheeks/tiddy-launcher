# Measures a build of Tiddy from the outside and, through the test hook's
# `bench` command, from the inside: start, open and close, tabs, typing,
# processor time and memory. Takes about a minute.
#
#   scripts\perf-lab.ps1 -Exe target\release\tiddy.exe -Tag after
#   scripts\perf-lab.ps1 -Exe target\release\tiddy.exe -Tag big -Games 1000 -Cover some.jpg
#
# The copy it starts keeps its data in a folder of its own, so the installed
# Tiddy and its settings are not touched. The panel opens and closes on the
# screen while it runs, without taking the keyboard. Nothing is measured
# while a full-screen window is in front.
param(
  [Parameter(Mandatory)][string]$Exe,
  [Parameter(Mandatory)][string]$Tag,
  [string]$Out = "$env:TEMP\tiddy-perf",
  # Made-up games to add to the library, all of them with this cover.
  [int]$Games = 0,
  [string]$Cover = '',
  [int]$Opens = 60,
  [int]$Starts = 5,
  [int]$RestSeconds = 15
)
$ErrorActionPreference = 'Stop'
$Exe = (Resolve-Path $Exe).Path
$work = "$Out\$Tag"; $ctl = "$work\ctl"; $data = "$work\data"
New-Item -ItemType Directory -Force $ctl, "$data\Tiddy" | Out-Null
Add-Type -AssemblyName System.Windows.Forms
Add-Type -Namespace PerfLab -Name Win -MemberDefinition @'
[DllImport("user32.dll")] public static extern System.IntPtr GetForegroundWindow();
[DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(System.IntPtr h, out uint pid);
[DllImport("user32.dll")] public static extern bool GetWindowRect(System.IntPtr h, out RECT r);
public struct RECT { public int L, T, R, B; }
'@ -ErrorAction SilentlyContinue
function Assert-NoGame {
  $h = [PerfLab.Win]::GetForegroundWindow(); $id = 0
  [void][PerfLab.Win]::GetWindowThreadProcessId($h, [ref]$id)
  $name = (Get-Process -Id $id -ErrorAction SilentlyContinue).Name
  $r = New-Object PerfLab.Win+RECT; [void][PerfLab.Win]::GetWindowRect($h, [ref]$r)
  foreach ($s in [System.Windows.Forms.Screen]::AllScreens) {
    $b = $s.Bounds
    if ($r.L -le $b.Left -and $r.T -le $b.Top -and $r.R -ge $b.Right -and $r.B -ge $b.Bottom -and $name -notin 'explorer', 'RustyFiles') {
      throw "A full-screen window ($name) is in front; nothing was measured."
    }
  }
}
function Send([string]$text) {
  Set-Content "$ctl\cmd.tmp" $text -Encoding ASCII; Move-Item -Force "$ctl\cmd.tmp" "$ctl\cmd.txt"
}
function State([string]$key) {
  $line = Get-Content "$ctl\state.txt" -ErrorAction SilentlyContinue | Where-Object { $_ -like "$key=*" } | Select-Object -First 1
  if ($line) { $line.Substring($key.Length + 1) }
}
function Start-Copy([string[]]$more) {
  Remove-Item "$ctl\*.txt" -ErrorAction SilentlyContinue
  $old = $env:LOCALAPPDATA; $env:LOCALAPPDATA = $data
  try { $script:watch = [Diagnostics.Stopwatch]::StartNew(); $script:copy = Start-Process $Exe -ArgumentList (@('--control', "`"$ctl`"") + $more) -PassThru }
  finally { $env:LOCALAPPDATA = $old }
  while (-not (Test-Path "$ctl\state.txt") -and $watch.ElapsedMilliseconds -lt 10000) { [Threading.Thread]::Sleep(1) }
  $watch.Elapsed.TotalMilliseconds
}
function Stop-Copy {
  Send 'quit'; if (-not $copy.WaitForExit(3000)) { Stop-Process -Id $copy.Id -Force }
}
function Bench([string]$what) {
  Remove-Item "$ctl\bench.txt" -ErrorAction SilentlyContinue
  Send "bench $what"; $t = [Diagnostics.Stopwatch]::StartNew()
  while (-not (Test-Path "$ctl\bench.txt")) {
    if ($copy.HasExited) { throw 'The copy being measured ended.' }
    if ($t.Elapsed.TotalSeconds -gt 90) { "bench $what did not finish"; return }
    Start-Sleep -Milliseconds 100
  }
  Start-Sleep -Milliseconds 50
  Get-Content "$ctl\bench.txt"
}
function Memory([string]$label) {
  $copy.Refresh()
  $gpu = ((Get-Counter "\GPU Process Memory(pid_$($copy.Id)_*)\Dedicated Usage" -ErrorAction SilentlyContinue).CounterSamples | Measure-Object CookedValue -Sum).Sum
  $private = (Get-CimInstance Win32_PerfFormattedData_PerfProc_Process -Filter "IDProcess=$($copy.Id)").WorkingSetPrivate
  '{0,-24} video_MB={1,6:N1} private_ws_MB={2,6:N1} commit_MB={3,6:N1} ws_MB={4,6:N1} threads={5} handles={6}' -f $label, ($gpu / 1MB), ($private / 1MB), ($copy.PrivateMemorySize64 / 1MB), ($copy.WorkingSet64 / 1MB), $copy.Threads.Count, $copy.HandleCount
}

Assert-NoGame
# Nothing that would change the owner's desktop, taskbar or Steam.
@{ peek = $false; hide_over_games = $false; tray_icon = $false; keep_tidy = $false; hide_taskbar = $false; steam_as_admin = $false } |
  ConvertTo-Json | Set-Content "$data\Tiddy\settings.json" -Encoding ASCII
if ($Games) {
  # Each has a cover, so that no artwork is looked for on the network.
  if (-not (Test-Path $Cover)) { throw '-Games needs -Cover, a picture to copy.' }
  New-Item -ItemType Directory -Force "$data\covers" | Out-Null
  $manual = foreach ($n in 1..$Games) {
    $to = "$data\covers\$n.jpg"; if (-not (Test-Path $to)) { Copy-Item $Cover $to }
    @{ id = "manual:$n"; name = "Game $n"; exe = $Exe; args = @(); cover = $to; process_name = $null }
  }
  @{ manual = @($manual); hidden = @() } | ConvertTo-Json -Depth 4 | Set-Content "$data\Tiddy\library.json" -Encoding ASCII
}
& {
  "== $Tag  $(Get-Date -Format s)  exe_MB=$([math]::Round((Get-Item $Exe).Length / 1MB, 2))  made-up games=$Games"
  [void](Start-Copy @()); Start-Sleep -Seconds 3; Stop-Copy   # The first start fills the caches.
  $starts = foreach ($n in 1..$Starts) { [math]::Round((Start-Copy @()), 1); Start-Sleep -Milliseconds 400; Stop-Copy }
  "start to first frame, ms: $($starts -join ', ')"
  [void](Start-Copy @('--control-quiet')); Start-Sleep -Seconds 4
  Memory 'at rest, never opened'
  $a = $copy.TotalProcessorTime; $w = [Diagnostics.Stopwatch]::StartNew(); Start-Sleep -Seconds $RestSeconds
  $copy.Refresh(); 'at rest: {0:N1} ms of processor time in {1:N1} s' -f ($copy.TotalProcessorTime - $a).TotalMilliseconds, $w.Elapsed.TotalSeconds
  Assert-NoGame
  Bench "open $Opens"
  Memory 'after opening'
  Send 'toggle quiet'; Start-Sleep -Milliseconds 800
  Bench 'tabs 300'
  Bench 'type 300'
  Memory 'open, after tabs'
  Stop-Copy
} | Tee-Object "$work\report.txt"
