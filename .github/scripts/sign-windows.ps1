# Signs one Windows file with Azure Artifact Signing. cargo-packager runs it for the app's .exe
# and the installer, and NSIS runs it for the uninstaller it builds into the installer. Set up by
# setup-windows-signing.ps1; the Azure sign-in comes from AZURE_TENANT_ID, AZURE_CLIENT_ID and
# AZURE_CLIENT_SECRET in the environment.
param([Parameter(Mandatory)] [string] $File)

$ErrorActionPreference = 'Stop'

foreach ($name in 'SIGNTOOL_PATH', 'ARTIFACT_SIGNING_DLIB', 'ARTIFACT_SIGNING_METADATA') {
    if (-not [Environment]::GetEnvironmentVariable($name)) { throw "$name is not set; run setup-windows-signing.ps1 first." }
}

$description = if ($env:SIGN_DESCRIPTION) { $env:SIGN_DESCRIPTION } else { 'Moomu' }
$arguments = @(
    'sign', '/v', '/fd', 'SHA256',
    # Artifact Signing certificates last three days, so every signature carries Microsoft's
    # timestamp; that keeps it valid after the certificate expires.
    '/tr', 'http://timestamp.acs.microsoft.com', '/td', 'SHA256',
    '/d', $description, '/du', 'https://moomu.live',
    '/dlib', $env:ARTIFACT_SIGNING_DLIB, '/dmdf', $env:ARTIFACT_SIGNING_METADATA,
    $File
)

# The signing and timestamp services fail now and then; try a few times before failing the build.
for ($try = 1; $try -le 4; $try++) {
    & $env:SIGNTOOL_PATH @arguments
    if ($LASTEXITCODE -eq 0) {
        # NSIS hands over the uninstaller as a .tmp file, which Windows won't check by name;
        # the release workflow checks the app and the installer afterwards.
        if ([IO.Path]::GetExtension($File) -eq '.exe') {
            $signature = Get-AuthenticodeSignature -FilePath $File
            if ($signature.Status -ne 'Valid') { throw "Signed $File, but Windows reads its signature as $($signature.Status)." }
        }
        Write-Output "Signed $File"
        exit 0
    }
    Write-Output "Signing $File failed (try $try of 4)."
    if ($try -lt 4) { Start-Sleep -Seconds (10 * $try) }
}
exit 1
