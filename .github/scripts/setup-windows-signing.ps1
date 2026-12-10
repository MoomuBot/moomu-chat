# Prepares Windows code signing with Azure Artifact Signing (formerly Trusted Signing) for
# cargo-packager. When the signing secrets are in place, it fetches Microsoft's signing client,
# writes its settings and points cargo-packager's sign-command at sign-windows.ps1, which then
# signs the app's .exe, the uninstaller inside the installer, and the installer itself (the file
# the in-app updater downloads). Without the secrets it changes nothing and the build goes on
# unsigned, so releases keep working before the Azure account exists.
#
# Needs these environment variables, all set from repository secrets:
#   AZURE_TENANT_ID, AZURE_CLIENT_ID, AZURE_CLIENT_SECRET   the app registration that may sign
#   AZURE_SIGNING_ENDPOINT   for example https://wus2.codesigning.azure.net
#   AZURE_SIGNING_ACCOUNT    the Artifact Signing account name
#   AZURE_SIGNING_PROFILE    the certificate profile name
param(
    # The Cargo.toml whose [package.metadata.packager] table cargo-packager reads.
    [Parameter(Mandatory)] [string] $Manifest,
    # Shown by Windows as the program's name when it asks whether to run it.
    [Parameter(Mandatory)] [string] $Description
)

$ErrorActionPreference = 'Stop'

# Microsoft's signing client (the "dlib" SignTool loads). Pinned so a new upload can't change
# what runs with the signing credentials.
$ClientVersion = '1.0.151'
$ClientSha256 = '35375A4BC4E1102DA729FC3D8D9925F774C3BAAE6B8B7FF6398D948CA9AB0D8A'

$required = 'AZURE_TENANT_ID', 'AZURE_CLIENT_ID', 'AZURE_CLIENT_SECRET',
    'AZURE_SIGNING_ENDPOINT', 'AZURE_SIGNING_ACCOUNT', 'AZURE_SIGNING_PROFILE'
$missing = @($required | Where-Object { -not [Environment]::GetEnvironmentVariable($_) })
if ($missing.Count -eq $required.Count) {
    Write-Output '::warning title=Windows build not signed::The Azure Artifact Signing secrets are not set, so this Windows build is not code signed.'
    exit 0
}
if ($missing.Count -gt 0) {
    # Some but not all: a typo in a secret name. Fail rather than ship unsigned by accident.
    Write-Output "::error title=Windows signing secrets incomplete::Missing: $($missing -join ', ')"
    exit 1
}

# SignTool from the newest Windows SDK on the runner. Artifact Signing needs 10.0.22621 or newer.
$signtool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\10.*\x64\signtool.exe" |
    Sort-Object { [version]$_.Directory.Parent.Name } -Descending |
    Select-Object -First 1
if (-not $signtool -or [version]$signtool.Directory.Parent.Name -lt [version]'10.0.22621.0') {
    throw "No SignTool from Windows SDK 10.0.22621 or newer on this runner."
}
Write-Output "SignTool: $($signtool.FullName)"

$dir = Join-Path $env:RUNNER_TEMP 'artifact-signing'
New-Item -ItemType Directory -Force -Path $dir | Out-Null
$nupkg = Join-Path $dir "client.$ClientVersion.zip"
$url = "https://api.nuget.org/v3-flatcontainer/microsoft.artifactsigning.client/$ClientVersion/microsoft.artifactsigning.client.$ClientVersion.nupkg"
Invoke-WebRequest -Uri $url -OutFile $nupkg -MaximumRetryCount 5 -RetryIntervalSec 5
$hash = (Get-FileHash $nupkg -Algorithm SHA256).Hash
if ($hash -ne $ClientSha256) { throw "The signing client package's SHA-256 is $hash, expected $ClientSha256." }
Expand-Archive -Path $nupkg -DestinationPath (Join-Path $dir 'client') -Force
$dlib = Get-ChildItem (Join-Path $dir 'client') -Recurse -Filter 'Azure.CodeSigning.Dlib.dll' |
    Where-Object { $_.Directory.Name -eq 'x64' } |
    Select-Object -First 1
if (-not $dlib) { throw "Azure.CodeSigning.Dlib.dll (x64) not found in the signing client package." }
Write-Output "Signing client: $($dlib.FullName)"

# Only the client secret from the environment is used to sign in, never a cached or interactive one.
$metadata = Join-Path $dir 'metadata.json'
@{
    Endpoint               = $env:AZURE_SIGNING_ENDPOINT
    CodeSigningAccountName = $env:AZURE_SIGNING_ACCOUNT
    CertificateProfileName = $env:AZURE_SIGNING_PROFILE
    ExcludeCredentials     = @(
        'ManagedIdentityCredential', 'WorkloadIdentityCredential', 'SharedTokenCacheCredential',
        'VisualStudioCredential', 'VisualStudioCodeCredential', 'AzureCliCredential',
        'AzurePowerShellCredential', 'AzureDeveloperCliCredential', 'InteractiveBrowserCredential'
    )
} | ConvertTo-Json | Set-Content -Path $metadata -Encoding utf8

# For sign-windows.ps1, which cargo-packager and NSIS run once per file.
@(
    "SIGNTOOL_PATH=$($signtool.FullName)"
    "ARTIFACT_SIGNING_DLIB=$($dlib.FullName)"
    "ARTIFACT_SIGNING_METADATA=$metadata"
    "SIGN_DESCRIPTION=$Description"
    "WINDOWS_SIGNING=1"
) | Add-Content -Path $env:GITHUB_ENV -Encoding utf8

# cargo-packager splits sign-command on single spaces and also hands it to NSIS for the
# uninstaller, which runs it from another folder. So: an absolute path with forward slashes,
# no spaces, and %1 for the file.
$script = (Join-Path $PSScriptRoot 'sign-windows.ps1') -replace '\\', '/'
if ($script -match ' ') { throw "The signing script's path has a space, which cargo-packager can't pass: $script" }
$command = "pwsh -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $script %1"
Add-Content -Path $Manifest -Encoding utf8 -Value @"

[package.metadata.packager.windows]
sign-command = "$command"
"@
Write-Output "Windows code signing is on: $($env:AZURE_SIGNING_ACCOUNT) / $($env:AZURE_SIGNING_PROFILE)"
