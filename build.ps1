param(
    [string]$Inno = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
    [switch]$SkipInstaller
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
Set-Location $PSScriptRoot
function Check-Exit {
    if ($LASTEXITCODE -ne 0) { throw "Ошибка внешней команды, код $LASTEXITCODE" }
}

$root = Join-Path $PSScriptRoot 'artifacts'
$publish = Join-Path $root 'publish'
$portable = Join-Path $root 'portable'
foreach ($directory in @($publish, $portable)) {
    if (Test-Path $directory) { Remove-Item $directory -Recurse -Force }
}
dotnet publish WhatsAppSender.App -c Release -r win-x64 --self-contained true -p:PlaywrightPlatform=win -o $publish
Check-Exit

$previous = $env:PLAYWRIGHT_BROWSERS_PATH
try {
    $env:PLAYWRIGHT_BROWSERS_PATH = Join-Path $publish 'Browsers'
    & (Join-Path $publish '.playwright\node\win32_x64\node.exe') (Join-Path $publish '.playwright\package\cli.js') install chromium --no-shell
    Check-Exit
    dotnet test WhatsAppSender.Tests -c Release --logger 'console;verbosity=normal'
    Check-Exit
} finally {
    $env:PLAYWRIGHT_BROWSERS_PATH = $previous
}
Remove-Item (Join-Path $publish 'Browsers\.links') -Recurse -Force -ErrorAction SilentlyContinue
Copy-Item (Join-Path $PSScriptRoot "README.md") $publish
Copy-Item $publish $portable -Recurse
New-Item -Path (Join-Path $portable 'portable.flag') -ItemType File | Out-Null
$zip = Join-Path $root 'WhatsAppSenderPro-Portable.zip'
if (Test-Path $zip) { Remove-Item $zip }
tar.exe -a -c -f $zip -C $root portable
Check-Exit

if (!$SkipInstaller) {
    if (!(Test-Path $Inno)) {
        $Inno = Join-Path $env:ProgramFiles 'Inno Setup 7\ISCC.exe'
    }
    if (!(Test-Path $Inno)) { throw 'Укажите путь к ISCC.exe через -Inno.' }
    & $Inno "/DPublishDir=$publish" "/DOutputDir=$root" 'Installer\WhatsAppSenderPro.iss'
    Check-Exit
}
