param(
  [string]$DatabaseUrl = $env:DATABASE_URL,
  [string]$BackupDir = ".\backups",
  [int]$RetentionDays = 14,
  [switch]$VerifyRestore
)

$ErrorActionPreference = "Stop"

if (-not $DatabaseUrl) {
  throw "DATABASE_URL is required (pass -DatabaseUrl or set `$env:DATABASE_URL)."
}

New-Item -ItemType Directory -Force -Path $BackupDir | Out-Null
$stamp = (Get-Date).ToUniversalTime().ToString("yyyyMMddTHHmmssZ")
$backupFile = Join-Path $BackupDir "fairpay_${stamp}.dump"

$hasPgDump = [bool](Get-Command pg_dump -ErrorAction SilentlyContinue)
if ($hasPgDump) {
  & pg_dump $DatabaseUrl --format=custom --no-owner --no-privileges --file=$backupFile
  if ($LASTEXITCODE -ne 0) { throw "pg_dump failed with exit code $LASTEXITCODE" }
} else {
  $hasDocker = [bool](Get-Command docker -ErrorAction SilentlyContinue)
  if (-not $hasDocker) {
    throw "Neither pg_dump nor docker was found in PATH."
  }
  $containerName = "fairpay-postgres"
  $bytes = & docker exec $containerName pg_dump $DatabaseUrl --format=custom --no-owner --no-privileges
  if ($LASTEXITCODE -ne 0) { throw "docker exec pg_dump failed with exit code $LASTEXITCODE" }
  [System.IO.File]::WriteAllBytes($backupFile, [System.Text.Encoding]::UTF8.GetBytes(($bytes -join "`n")))
}

if (-not (Test-Path $backupFile) -or (Get-Item $backupFile).Length -eq 0) {
  throw "Backup file was not created or is empty: $backupFile"
}

Write-Host "[backup] Created $backupFile ($((Get-Item $backupFile).Length) bytes)"

if ($VerifyRestore -and $hasPgDump) {
  $verifyDb = "fairpay_restore_verify_$stamp"
  $baseUrl = $DatabaseUrl.Substring(0, $DatabaseUrl.LastIndexOf("/"))
  $adminUrl = "$baseUrl/postgres"
  $verifyUrl = "$baseUrl/$verifyDb"
  try {
    & psql $adminUrl -v ON_ERROR_STOP=1 -c "CREATE DATABASE `"$verifyDb`";" | Out-Null
    & pg_restore --no-owner --no-privileges --dbname=$verifyUrl $backupFile
    $tableCount = & psql $verifyUrl -tAc "SELECT count(*) FROM information_schema.tables WHERE table_schema = 'public';"
    if ([int]$tableCount -lt 1) { throw "Restore verification failed: 0 tables found." }
    Write-Host "[verify] Restored $tableCount public tables into $verifyDb."
  } finally {
    & psql $adminUrl -c "DROP DATABASE IF EXISTS `"$verifyDb`" WITH (FORCE);" | Out-Null
  }
}

Get-ChildItem -Path $BackupDir -Filter "fairpay_*.dump" |
  Where-Object { $_.LastWriteTimeUtc -lt (Get-Date).ToUniversalTime().AddDays(-$RetentionDays) } |
  Remove-Item -Force
