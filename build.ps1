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

$triple = 'x86_64-pc-windows-msvc'
cargo build --locked --release --target $triple
Check-Exit

$root = Join-Path $PSScriptRoot 'artifacts'
$publish = Join-Path $root 'publish'
$portable = Join-Path $root 'portable'
$cache = Join-Path $root 'downloads'
foreach ($directory in @($publish, $portable)) {
    if (Test-Path $directory) { Remove-Item $directory -Recurse -Force }
}
New-Item -ItemType Directory -Force -Path $publish, $cache | Out-Null
Copy-Item (Join-Path $PSScriptRoot "target\$triple\release\WhatsAppSenderPro.exe") $publish
Copy-Item (Join-Path $PSScriptRoot 'README.md') $publish

$version = (Get-Content 'browser-version.txt' -Raw).Trim()
$base = "https://storage.googleapis.com/chrome-for-testing-public/$version/win64"
$bundled = Join-Path $publish 'Browsers'
$staging = Join-Path $cache $version
New-Item -ItemType Directory -Force -Path $bundled, $staging | Out-Null
foreach ($archive in @('chrome-win64.zip', 'chromedriver-win64.zip')) {
    $zip = Join-Path $staging $archive
    if (!(Test-Path $zip)) {
        $temp = "$zip.part"
        Invoke-WebRequest "$base/$archive" -OutFile $temp
        Move-Item $temp $zip
    }
    Expand-Archive $zip -DestinationPath $bundled -Force
}
Move-Item (Join-Path $bundled 'chrome-win64') (Join-Path $bundled 'Chromium')
$driver = Join-Path $bundled 'chromedriver-win64'
Get-ChildItem $driver -File | Move-Item -Destination $bundled
Remove-Item $driver

$chromium = Join-Path $bundled 'Chromium'
$allowed = Get-Content 'browser-locales.txt' | ForEach-Object { $_.Trim() } | Where-Object { $_ }
$locales = Join-Path $chromium 'locales'
foreach ($locale in $allowed) {
    if (!(Test-Path (Join-Path $locales "$locale.pak") -PathType Leaf)) {
        throw "В Chromium отсутствует языковой пакет $locale."
    }
}
Get-ChildItem $locales -File -Filter '*.pak' | Where-Object { $_.BaseName.Split('_')[0] -notin $allowed } | Remove-Item
$hyphenation = $allowed | ForEach-Object { "hyph-$($_.ToLowerInvariant()).hyb" }
$dictionary = Join-Path $chromium 'hyphen-data'
if (Test-Path $dictionary -PathType Container) {
    Get-ChildItem $dictionary -File -Filter '*.hyb' | Where-Object { $_.Name -notin $hyphenation } | Remove-Item
}
$browserInstaller = Join-Path $chromium 'setup.exe'
if (Test-Path $browserInstaller -PathType Leaf) { Remove-Item $browserInstaller }

$previousChrome = $env:WA_TEST_CHROMIUM
$previousDriver = $env:WA_TEST_CHROMEDRIVER
try {
    $env:WA_TEST_CHROMIUM = Join-Path $bundled 'Chromium\chrome.exe'
    $env:WA_TEST_CHROMEDRIVER = Join-Path $bundled 'chromedriver.exe'
    cargo test --locked --no-default-features -- --include-ignored
    Check-Exit
} finally {
    $env:WA_TEST_CHROMIUM = $previousChrome
    $env:WA_TEST_CHROMEDRIVER = $previousDriver
}

Copy-Item $publish $portable -Recurse
New-Item -Path (Join-Path $portable 'portable.flag') -ItemType File | Out-Null
$zip = Join-Path $root 'WhatsAppSenderPro-Portable.zip'
if (Test-Path $zip) { Remove-Item $zip }
tar.exe -a -c -f $zip -C $root portable
Check-Exit

if (!$SkipInstaller) {
    if (!(Test-Path $Inno)) { $Inno = Join-Path $env:ProgramFiles 'Inno Setup 7\ISCC.exe' }
    if (!(Test-Path $Inno)) { throw 'Укажите путь к ISCC.exe через -Inno.' }
    & $Inno "/DPublishDir=$publish" "/DOutputDir=$root" 'Installer\WhatsAppSenderPro.iss'
    Check-Exit
}
