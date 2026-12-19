param([Parameter(Mandatory=$true)][string]$Exe,[Parameter(Mandatory=$true)][string]$Work)
$ErrorActionPreference='Stop'
Add-Type @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class StartupFailureTest {
 [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string type,string title);
 [DllImport("user32.dll")] public static extern IntPtr GetDlgItem(IntPtr hwnd,int id);
 [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr SendMessage(IntPtr hwnd,uint msg,IntPtr size,StringBuilder text);
 [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hwnd,uint msg,IntPtr first,IntPtr second);
 [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd,out uint pid);
}
'@
$broken=Join-Path $Work 'missing-config'
New-Item $broken -ItemType Directory -Force | Out-Null
$copy=Join-Path $broken 'production-cycle.exe'
Copy-Item -LiteralPath $Exe -Destination $copy
# Build title from code points to keep this file safe under Windows PowerShell 5.
$title=(-join (1055,1088,1086,1080,1079,1074,1086,1076,1089,1090,1074,1077,1085,1085,1099,1081 | ForEach-Object {[char]$_}))+' '+(-join (1094,1080,1082,1083 | ForEach-Object {[char]$_}))+' '+[char]8212+' '+(-join (1086,1096,1080,1073,1082,1072,32,1079,1072,1087,1091,1089,1082,1072 | ForEach-Object {[char]$_}))
$process=Start-Process -FilePath $copy -ArgumentList '--offline-workstation' -PassThru
try {
 $until=(Get-Date).AddSeconds(25)
 while((Get-Date) -lt $until){
  if($process.HasExited){throw 'Broken package exited without a startup error window'}
  $window=[StartupFailureTest]::FindWindow('ProductionCycleStartupDiagnostic',$title)
  if($window -ne [IntPtr]::Zero){
   [uint32]$pidFromWindow=0
   $null=[StartupFailureTest]::GetWindowThreadProcessId($window,[ref]$pidFromWindow)
   if($pidFromWindow -eq $process.Id){
    $edit=[StartupFailureTest]::GetDlgItem($window,1001)
    if($edit -ne [IntPtr]::Zero){
     $body=[Text.StringBuilder]::new(4096)
     $null=[StartupFailureTest]::SendMessage($edit,13,[IntPtr]4096,$body)
     if($body.ToString().Contains('config/portable.json')){
      if(![StartupFailureTest]::PostMessage($window,16,[IntPtr]::Zero,[IntPtr]::Zero)){throw 'Could not close startup error window'}
      if(!$process.WaitForExit(10000) -or $process.ExitCode -ne 1){throw 'Broken package did not return the expected failure code'}
      Write-Output 'Native startup error window displayed the missing configuration and closed cleanly.'
      return
     }
    }
   }
  }
  Start-Sleep -Milliseconds 150
 }
 throw 'Native startup error window did not show the missing configuration'
} finally {if(!$process.HasExited){Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue};$process.Dispose()}
