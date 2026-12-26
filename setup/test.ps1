# Tests the real setup on a computer without After Effects, for GitHub Actions: it installs
# and deletes things in Program Files. Usage: test.ps1 <AeConsole-Setup.exe>
param([string]$Setup)
if (-not $env:CI) { throw "Only for GitHub Actions." }
$Setup = (Resolve-Path $Setup).Path
$script:failed = $false
function Check([string]$What, [bool]$Ok) {
  if ($Ok) { "ok    $What" } else { "FAIL  $What"; $script:failed = $true }
}
function Invoke-Setup([string]$Exe, [string[]]$Arguments) {
  $p = Start-Process $Exe $Arguments -PassThru
  if (-not $p.WaitForExit(60000)) { $p.Kill(); return "it did not end" }
  $p.ExitCode
}
function Wait-Until([scriptblock]$Test, [int]$Seconds = 20) {
  $end = (Get-Date).AddSeconds($Seconds)
  while ((Get-Date) -lt $end) { if (& $Test) { return $true }; Start-Sleep -Milliseconds 100 }
  $false
}
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class Win {
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowW(string c, IntPtr t);
  [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
}
'@
function Press([int]$Key) { [Win]::PostMessageW($window, 0x100, [IntPtr]$Key, [IntPtr]0) | Out-Null }
function Open-Setup([string]$Exe, [string]$Argument) {
  $script:process = if ($Argument) { Start-Process $Exe $Argument -PassThru } else { Start-Process $Exe -PassThru }
  if (-not (Wait-Until { [Win]::FindWindowW("AeConsoleSetup", [IntPtr]::Zero) -ne [IntPtr]::Zero })) { throw "The window did not open." }
  $script:window = [Win]::FindWindowW("AeConsoleSetup", [IntPtr]::Zero)
  Start-Sleep 2
}

$adobe = "$env:ProgramFiles\Adobe"
function Plugin([int]$Year) { "$adobe\Adobe After Effects $Year\Support Files\Plug-ins\AeConsole.aex" }
$entry = "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\AeConsole"
$copy = "$env:ProgramFiles\AeConsole\AeConsole-Setup.exe"

Check "without After Effects there is nothing to do" ((Invoke-Setup $Setup "--silent") -eq 2)
foreach ($year in 2024, 2026) {
  $support = "$adobe\Adobe After Effects $year\Support Files"
  New-Item -ItemType Directory -Force "$support\Plug-ins" | Out-Null
  Copy-Item "$env:SystemRoot\System32\PING.EXE" "$support\AfterFX.exe"
}
$open = Start-Process "$adobe\Adobe After Effects 2026\Support Files\AfterFX.exe" "-t 127.0.0.1" -PassThru -WindowStyle Hidden
Check "with After Effects open it does not install" ((Invoke-Setup $Setup "--silent") -eq 3 -and -not (Test-Path (Plugin 2024)))
$open.Kill(); $open.WaitForExit()

Check "it installs without a window" ((Invoke-Setup $Setup "--silent") -eq 0)
Check "in every version" ((Test-Path (Plugin 2024)) -and (Test-Path (Plugin 2026)))
Check "it is in the Windows apps" ((Test-Path $entry) -and (Test-Path $copy))
$app = Get-ItemProperty $entry
$app | Select-Object DisplayName, DisplayVersion, Publisher, EstimatedSize, UninstallString | Format-List
Check "with its version" ($app.DisplayVersion -eq (Get-Item $Setup).VersionInfo.FileVersion)
Check "its copy uninstalls without a window" ((Invoke-Setup $copy "--uninstall", "--silent") -eq 0)
Check "nothing is left" (-not ((Test-Path (Plugin 2024)) -or (Test-Path (Plugin 2026)) -or (Test-Path $entry) -or (Test-Path (Split-Path $copy))))

Open-Setup $Setup
Press 0x0D  # Enter: Install
Check "the window installs" (Wait-Until { (Test-Path (Plugin 2026)) -and (Test-Path $entry) -and (Test-Path $copy) })
Start-Sleep 3
Press 0x1B
Check "it closes" ($process.WaitForExit(5000) -and $process.ExitCode -eq 0)

# As the Uninstall button of Windows does it.
$command = (Get-ItemProperty $entry).UninstallString
Check "the uninstall command is right" ($command -eq "`"$copy`" --uninstall")
Open-Setup $copy "--uninstall"
Press 0x1B  # Cancel
Check "Cancel closes and leaves everything" ($process.WaitForExit(5000) -and (Test-Path (Plugin 2026)) -and (Test-Path $entry))
Open-Setup $copy "--uninstall"
Press 0x09; Press 0x0D  # Tab, Enter: Uninstall
Check "the window uninstalls" (Wait-Until { -not ((Test-Path (Plugin 2024)) -or (Test-Path (Plugin 2026)) -or (Test-Path $entry)) })
Start-Sleep 3
Press 0x1B
Check "it closes again" ($process.WaitForExit(5000) -and $process.ExitCode -eq 0)
Check "its own copy goes away" (-not (Test-Path (Split-Path $copy)))
if ($failed) { exit 1 }
