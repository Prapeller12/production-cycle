param([Parameter(Mandatory)][string]$Kit)
$ErrorActionPreference='Stop'
if($env:GITHUB_ACTIONS -ne 'true'){throw 'Only run this account fixture inside a disposable CI runner'}
$folder=Join-Path $env:ProgramFiles ('ProductionCycleQA-'+[guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $folder | Out-Null
$exe=Join-Path $folder 'ProductionCycle.exe'
Copy-Item -LiteralPath (Join-Path $Kit 'ProductionCycle.exe') -Destination $exe
Start-Service seclogon
try{
  foreach($i in 1,2){
    $name='PcSolo'+([guid]::NewGuid().ToString('N').Substring(0,8))
    $password=ConvertTo-SecureString ([guid]::NewGuid().ToString()+'aA1!') -AsPlainText -Force
    $u=New-LocalUser -Name $name -Password $password -AccountNeverExpires -PasswordNeverExpires
    $proc=$null
    try{
      Add-LocalGroupMember -SID 'S-1-5-32-545' -Member $u
      $cred=[pscredential]::new("$env:COMPUTERNAME\$name",$password)
      $launch=@{FilePath=$exe;WorkingDirectory=$folder;Credential=$cred;LoadUserProfile=$true;PassThru=$true}
      $err=Join-Path $env:RUNNER_TEMP "$name-stderr.txt"
      $proc=Start-Process @launch -ArgumentList '--serve' -RedirectStandardError $err
      $ready=$false
      foreach($n in 1..140){
        if($proc.HasExited){
          if(Test-Path $err){Get-Content $err -Encoding utf8 -ErrorAction Continue}
          $homeDir=Join-Path "$env:SystemDrive/Users" $name
          Write-Host "Expected user folder exists: $(Test-Path $homeDir)"
          Write-Host "Expected app folder exists: $(Test-Path (Join-Path $homeDir 'AppData/Local/ProductionCycle/Autonomous/data'))"
          throw "Standard account program exited $($proc.ExitCode)"
        }
        try{
          $result=Invoke-RestMethod -Uri 'http://127.0.0.1:18081/health' -TimeoutSec 2
          if($result.mode -eq 'autonomous'){$ready=$true;break}
        } catch {}
        Start-Sleep -Milliseconds 150
      }
      if(!$ready){throw 'Standard user could not start portable EXE'}
      $uri='http://127.0.0.1:18081/api/invoke'
      $session=New-Object Microsoft.PowerShell.Commands.WebRequestSession
      $params=@{Uri=$uri;WebSession=$session;Method='Post';Headers=@{Origin='http://127.0.0.1:18081';'X-Production-Request'='1'};ContentType='application/json'}
      $list=Invoke-RestMethod @params -Body '{"command":"audit_list_users","args":{}}'
      if(!$list.ok -or $list.result.Count -ne 0){throw 'Profiles leaked between Windows logins'}
      $auth=Invoke-RestMethod @params -Body '{"command":"network_login","args":{"userId":null,"pin":""}}'
      if(!$auth.ok){throw 'Bootstrap failed'}
      $admin=Invoke-RestMethod @params -Body '{"command":"audit_create_user","args":{"input":{"displayName":"Local profile","pin":"372895","role":"admin","isAdmin":true}}}'
      if(!$admin.ok -or $admin.result.role -ne 'admin'){throw 'Admin not created'}
      $projects=Invoke-RestMethod @params -Body '{"command":"production_list_projects","args":{}}'
      if(!$projects.ok -or $projects.result.Count -ne 0){throw 'Expected empty project list'}
      $stop=Start-Process @launch -ArgumentList '--stop'
      if(!$stop.WaitForExit(32000) -or !$proc.WaitForExit(6000) -or $stop.ExitCode -ne 0){throw 'Standard user stop failed'}
      if(@(Get-ChildItem -Force $folder).Count -ne 1){throw 'Wrote into the EXE folder'}
      Write-Host "STANDARD PASS $i / empty profiles and projects, local administrator, no write next to the EXE"
    }finally{
      if($proc -and !$proc.HasExited){$proc.Kill();$proc.WaitForExit()}
      Remove-LocalUser -Name $name
    }
  }
}finally{
  Remove-Item -LiteralPath $folder -Recurse -Force
}
