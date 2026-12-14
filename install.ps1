# Instala AeConsole.aex en las versiones de After Effects encontradas y (opcional) aparta FXConsole.
# Uso:  pwsh -ExecutionPolicy Bypass -File install.ps1 [-DisableFXConsole] [-Uninstall]
param([switch]$DisableFXConsole, [switch]$Uninstall, [string]$Backup = "$env:USERPROFILE\Documents\FXConsole-backup")

if (-not ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    $args2 = @('-ExecutionPolicy','Bypass','-File',"`"$PSCommandPath`"",'-Backup',"`"$Backup`"")
    if ($DisableFXConsole) { $args2 += '-DisableFXConsole' }
    if ($Uninstall) { $args2 += '-Uninstall' }
    $sh = if (Get-Command pwsh -ErrorAction SilentlyContinue) { "pwsh" } else { "powershell" }
    Start-Process $sh -Verb RunAs -ArgumentList $args2 -Wait
    exit
}

$src = Join-Path $PSScriptRoot 'dist\AeConsole.aex'
$log = Join-Path $PSScriptRoot 'install.log'
"--- $(Get-Date)" | Out-File $log -Append
Get-ChildItem 'C:\Program Files\Adobe' -Directory -Filter 'Adobe After Effects *' | ForEach-Object {
    $plug = Join-Path $_.FullName 'Support Files\Plug-ins'
    if (-not (Test-Path $plug)) { return }
    $dst = Join-Path $plug 'AeConsole.aex'
    if ($Uninstall) {
        Remove-Item $dst -Force -ErrorAction SilentlyContinue
        $bk = Join-Path $Backup ($_.Name -replace 'Adobe After Effects ','') | Join-Path -ChildPath 'FXConsole.aex'
        if (Test-Path $bk) { Move-Item $bk (Join-Path $plug 'VideoCopilot\FXConsole.aex') -Force; "restaurado FXConsole en $($_.Name)" | Out-File $log -Append }
        "quitado de $($_.Name)" | Out-File $log -Append
        return
    }
    try { Copy-Item $src $dst -Force -ErrorAction Stop; "instalado en $dst" | Out-File $log -Append } catch { "ERROR $dst : $_" | Out-File $log -Append }
    if ($DisableFXConsole) {
        Get-ChildItem $plug -Recurse -Filter 'FXConsole.aex' -ErrorAction SilentlyContinue | ForEach-Object {
            $to = Join-Path $Backup ($_.FullName -split 'Adobe After Effects ')[1].Split('\')[0]
            New-Item -ItemType Directory -Force $to | Out-Null
            Move-Item $_.FullName (Join-Path $to 'FXConsole.aex') -Force
            "FXConsole movido a $to" | Out-File $log -Append
        }
    }
}
