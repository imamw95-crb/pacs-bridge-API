<#
.SYNOPSIS
  Deploy pacs-bridge-rust dari Windows ke server 10.4.0.10.

.DESCRIPTION
  Laptop tidak punya Docker/WSL, jadi image di-build DI SERVER oleh deploy-rust.sh.
  Deploy dijalankan background (nohup) + log /tmp/deploy-rust.log lalu dipoll dari sini -
  output plink yang dipotong (mis. Select-Object -First) memutus pipe dan membunuh build.
  Password hanya dipakai saat skrip ini jalan; tidak ditulis ke repo atau log.

.EXAMPLE
  .\deploy-from-windows.ps1 -Password 'rahasia'
#>
param(
    [Parameter(Mandatory = $true)][string]$Password,
    [string]$Server = '10.4.0.10',
    [string]$User = 'pacs',
    [int]$TimeoutMinutes = 20
)
$ErrorActionPreference = 'Stop'

$pscp = 'C:\Program Files\PuTTY\pscp.exe'
$plink = 'C:\Program Files\PuTTY\plink.exe'
foreach ($exe in @($pscp, $plink)) {
    if (-not (Test-Path $exe)) { throw "Tidak menemukan $exe - install PuTTY dulu." }
}
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$pkg = Join-Path $env:TEMP 'pacs-bridge-rust.tar.gz'
$remotePkg = '/tmp/pacs-bridge-rust.tar.gz'
$remoteRunner = '/tmp/pacs-deploy-run.sh'
$remoteLog = '/tmp/deploy-rust.log'
$remoteDone = '/tmp/deploy-rust.done'
$target = "$User@${Server}"

Write-Host '== 1/5 paket source (tanpa target/data/storage/.env) =='
if (Test-Path $pkg) { Remove-Item $pkg -Force }
& tar -czf $pkg -C $repo `
    --exclude=pacs-bridge-rust/target `
    --exclude=pacs-bridge-rust/.env `
    --exclude=pacs-bridge-rust/data `
    --exclude=pacs-bridge-rust/storage `
    pacs-bridge-rust
if ($LASTEXITCODE -ne 0) { throw 'tar gagal' }
Write-Host ("   " + (Get-Item $pkg).Length + " byte")

Write-Host '== 2/5 upload paket + runner =='
& $pscp -batch -pw $Password $pkg "${target}:$remotePkg"
if ($LASTEXITCODE -ne 0) { throw 'pscp paket gagal' }

$runnerBody = @'
#!/bin/bash
set -e
rm -f /tmp/deploy-rust.done /tmp/deploy-rust.log
tar xzf /tmp/pacs-bridge-rust.tar.gz -C /opt
nohup bash -c 'bash /opt/pacs-bridge-rust/deploy/deploy-rust.sh /tmp/pacs-bridge-rust.tar.gz > /tmp/deploy-rust.log 2>&1; echo "EXIT=$?" > /tmp/deploy-rust.done' > /dev/null 2>&1 &
echo started
'@
$localRunner = Join-Path $env:TEMP 'pacs-deploy-run.sh'
[System.IO.File]::WriteAllText($localRunner, ($runnerBody -replace "`r`n", "`n") + "`n")
& $pscp -batch -pw $Password $localRunner "${target}:$remoteRunner"
if ($LASTEXITCODE -ne 0) { throw 'pscp runner gagal' }

Write-Host '== 3/5 mulai deploy di background (build Docker di server) =='
$start = "sed -i 's/\r`$//' $remoteRunner; echo '$Password' | sudo -S bash $remoteRunner"
& $plink -batch -pw $Password $target $start
if ($LASTEXITCODE -ne 0) { throw 'gagal memulai deploy' }

Write-Host '== 4/5 poll log sampai selesai =='
$deadline = (Get-Date).AddMinutes($TimeoutMinutes)
$exitLine = $null
while ((Get-Date) -lt $deadline) {
    Start-Sleep -Seconds 15
    $state = & $plink -batch -pw $Password $target "cat $remoteDone 2>/dev/null | tr -d '\n'"
    if ($state -match 'EXIT=') {
        $exitLine = $state.Trim()
        break
    }
    $tail = & $plink -batch -pw $Password $target "tail -n 1 $remoteLog 2>/dev/null"
    Write-Host ("   " + $tail)
}
if (-not $exitLine) { throw "deploy belum selesai setelah $TimeoutMinutes menit - cek: plink ... 'tail -n 30 $remoteLog'" }
Write-Host ("   " + $exitLine)
if ($exitLine -notmatch 'EXIT=0') {
    & $plink -batch -pw $Password $target "tail -n 40 $remoteLog"
    throw "deploy gagal ($exitLine)"
}

Write-Host '== 5/5 verifikasi =='
$verify = "echo '$Password' | sudo -S -v 2>/dev/null; " +
    "sudo docker ps --filter name=pacs-bridge --format '{{.Names}} | {{.Status}} | {{.Image}}'; " +
    "curl -s -o /dev/null -w 'GET / -> %{http_code}\n' http://127.0.0.1/; " +
    "curl -s -o /dev/null -w 'GET /health -> %{http_code}\n' http://127.0.0.1/health; " +
    "curl -s -o /dev/null -w 'GET /audit (tanpa sesi) -> %{http_code}\n' http://127.0.0.1/audit; " +
    "curl -s -o /dev/null -w 'GET /satusehat/workers (tanpa sesi) -> %{http_code}\n' http://127.0.0.1/satusehat/workers"
& $plink -batch -pw $Password $target $verify

Write-Host '== bersih-bersih temp di server =='
& $plink -batch -pw $Password $target "echo '$Password' | sudo -S rm -f $remotePkg $remoteRunner $remoteLog $remoteDone" 2>$null
Remove-Item $pkg, $localRunner -Force -ErrorAction SilentlyContinue

Write-Host ''
Write-Host 'Deploy selesai. Refresh dashboard (Ctrl+F5) bila UI berubah.'
Write-Host 'Rollback: lihat komentar di atas deploy/deploy-rust.sh (image pacs-bridge:1 / backup /opt/pacs-bridge-backup-*.tar.gz).'
