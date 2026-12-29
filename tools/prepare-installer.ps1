# Run on the x64 packaging machine only. Never fetch dependencies at install time.
[CmdletBinding()]
param([string]$CrtDirectory)
$ErrorActionPreference = 'Stop'
$root = Join-Path (Split-Path -Parent $PSScriptRoot) 'target\installer-deps'
New-Item -ItemType Directory -Force -Path $root | Out-Null
if (-not $CrtDirectory) {
    $paths = Get-ChildItem -Path "$([Environment]::GetFolderPath('ProgramFilesX86'))\Microsoft Visual Studio\*\*\VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT\vcruntime140.dll"
    $CrtDirectory = ($paths | Sort-Object { [version]$_.Directory.Parent.Parent.Name } -Descending | Select-Object -First 1).DirectoryName
}
if (-not $CrtDirectory) { throw 'Install Visual Studio x64 C++ redistributable build files or specify -CrtDirectory.' }
$runtime = Join-Path $CrtDirectory 'vcruntime140.dll'
$sig = Get-AuthenticodeSignature -LiteralPath $runtime
if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch 'O=Microsoft Corporation,') {
    throw 'Expected a Microsoft-signed VC++ runtime.'
}
function Get-VerifiedDependency([string]$Url,[string]$Name,[string]$Digest) {
    $path = Join-Path $root $Name
    if (!(Test-Path -LiteralPath $path) -or (Get-FileHash -LiteralPath $path).Hash -ne $Digest) {
        Invoke-WebRequest -UseBasicParsing -Uri $Url -OutFile $path
    }
    if ((Get-FileHash -LiteralPath $path).Hash -ne $Digest) { throw "Unexpected SHA-256 for $Name" }
}
$baseUrl = 'https://github.com/ip7z/7zip/releases/download/26.06'
Get-VerifiedDependency "$baseUrl/7z2606-x64.exe" '7z2606-x64.exe' '9b697f65ecc2d9b0152f5ee96d72dde522a7827690349d9307935dacf40f42ec'
Get-VerifiedDependency "$baseUrl/7z2606-src.7z" '7z2606-src.7z' 'e0364d39e8208557d939472c9a12d02ed1c12f45ca402e3b408bcaa63b36dd93'
Get-VerifiedDependency 'https://www.gnu.org/licenses/old-licenses/lgpl-2.1.txt' 'lgpl-2.1.txt' '20E50FE7AAE3E56378EBF0417D9DE904F55A0E61E4DF315333E632A4D3555D95'
& "$env:ProgramFiles\7-Zip\7z.exe" e "$root\7z2606-x64.exe" "-o$root" -y 7z.exe 7z.dll License.txt | Out-Null
if ($LASTEXITCODE) { throw 'Could not extract 7-Zip installer payload.' }
$expected = @{
    '7z.exe'='DC0493429FE28136FCB177A0E77C9875CBB3B0BFF5F2F8EEBA4DF302E98CEF76'
    '7z.dll'='500DB9EB17F3C21B729BA41DD02ECFE1823DA05028C7E4BA129084CC74CC364E'
    'License.txt'='519AC0A4BDED9C18EA02E0AFB71F663D8C47373BD9FACD3AC96A79F51D77765D'
}
foreach ($name in $expected.Keys) {
    if ((Get-FileHash -LiteralPath (Join-Path $root $name)).Hash -ne $expected[$name]) { throw "Unexpected $name" }
}
Copy-Item -LiteralPath $runtime -Destination "$root\vcruntime140.dll" -Force
Write-Output "Installer dependencies verified in $root"
