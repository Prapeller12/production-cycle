# Release workstations only. Use a copy of the binary before creating the final package.
[CmdletBinding()]
param(
    [Parameter(Mandatory=$true)][string]$Source,
    [Parameter(Mandatory=$true)][string]$Destination,
    [Parameter(Mandatory=$true)][ValidatePattern('^[0-9A-Fa-f]{40}$')][string]$Thumbprint,
    [Parameter(Mandatory=$true)][ValidatePattern('^https?://')][string]$TimestampServer
)
$ErrorActionPreference='Stop'
if(Test-Path -LiteralPath $Destination){throw 'Выберите новое имя файла. Существующий EXE не заменяется.'}
if([IO.Path]::GetExtension($Destination) -ne '.exe'){throw 'Нужен выходной файл .exe'}
$cert=Get-ChildItem -Path Cert:\CurrentUser\My -CodeSigningCert | Where-Object { $_.Thumbprint -eq $Thumbprint -and $_.HasPrivateKey }
if(!$cert -or $cert.NotBefore -gt (Get-Date) -or $cert.NotAfter -le (Get-Date)){throw 'Нужен действующий сертификат подписи кода с доступом к ключу в хранилище текущего пользователя.'}
if((Get-AuthenticodeSignature -LiteralPath $Source).Status -ne 'NotSigned'){throw 'Проверьте существующую подпись исходного файла.'}
[IO.File]::Copy((Resolve-Path -LiteralPath $Source).Path,$ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Destination),$false)
$signed=Set-AuthenticodeSignature -FilePath $Destination -Certificate $cert -TimestampServer $TimestampServer -HashAlgorithm SHA256
$check=Get-AuthenticodeSignature -LiteralPath $Destination
if ($signed.Status -ne 'Valid' -or $check.Status -ne 'Valid' -or $check.SignerCertificate.Thumbprint -ne $Thumbprint -or !$check.TimeStamperCertificate) {
    throw 'Подпись или метка времени не подтверждена. Не распространяйте полученную копию.'
}
Get-FileHash -LiteralPath $Destination -Algorithm SHA256
