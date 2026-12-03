#define AppName "WhatsApp Sender Pro"
#define AppVersion "2.0.6"
#ifndef PublishDir
#define PublishDir "..\artifacts\publish"
#endif
#ifndef OutputDir
#define OutputDir "..\artifacts"
#endif

[Setup]
AppId={{6D7E9D1B-7838-44DD-ABA8-5BDD31C639DF}
AppName={#AppName}
AppVersion={#AppVersion}
DefaultDirName={localappdata}\Programs\WhatsAppSenderPro
DefaultGroupName={#AppName}
UninstallDisplayIcon={app}\WhatsAppSenderPro.exe
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.19041
#if Ver >= EncodeVer(7,0,0)
SetupArchitecture=x64
#endif
PrivilegesRequired=lowest
OutputDir={#OutputDir}
OutputBaseFilename=WhatsAppSenderPro-Setup
SetupIconFile=..\assets\app.ico
Compression=lzma2/fast
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes

[Languages]
Name: "ru"; MessagesFile: "compiler:Languages\Russian.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktop"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[InstallDelete]
Type: filesandordirs; Name: "{app}\.playwright"
Type: filesandordirs; Name: "{app}\Browsers\chromium-*"
Type: filesandordirs; Name: "{app}\Browsers\ffmpeg-*"
Type: files; Name: "{app}\WhatsAppSenderPro.dll"
Type: files; Name: "{app}\WhatsAppSenderPro.deps.json"
Type: files; Name: "{app}\System.*.dll"; Check: LegacyRuntime
Type: files; Name: "{app}\Presentation*.dll"; Check: LegacyRuntime
Type: files; Name: "{app}\WindowsBase.dll"; Check: LegacyRuntime
Type: files; Name: "{app}\WindowsFormsIntegration.dll"; Check: LegacyRuntime
Type: files; Name: "{app}\coreclr.dll"; Check: LegacyRuntime
Type: files; Name: "{app}\clrjit.dll"; Check: LegacyRuntime
Type: files; Name: "{app}\hostfxr.dll"; Check: LegacyRuntime
Type: files; Name: "{app}\hostpolicy.dll"; Check: LegacyRuntime
Type: files; Name: "{app}\WhatsAppSenderPro.runtimeconfig.json"
Type: files; Name: "{app}\WhatsAppSender.*.dll"
Type: files; Name: "{app}\Microsoft.Playwright.dll"
Type: files; Name: "{app}\playwright.ps1"

Type: filesandordirs; Name: "{app}\Browsers\Chromium\locales"
Type: filesandordirs; Name: "{app}\Browsers\Chromium\hyphen-data"
Type: files; Name: "{app}\Browsers\Chromium\setup.exe"

[Files]
Source: "{#PublishDir}\*"; DestDir: "{app}"; Excludes: "*.pdb"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\WhatsApp Sender Pro"; Filename: "{app}\WhatsAppSenderPro.exe"
Name: "{autodesktop}\WhatsApp Sender Pro"; Filename: "{app}\WhatsAppSenderPro.exe"; Tasks: desktop

[Run]
Filename: "{app}\WhatsAppSenderPro.exe"; Description: "{cm:LaunchProgram,WhatsApp Sender Pro}"; Flags: postinstall nowait skipifsilent

[Code]
function LegacyRuntime: Boolean;
begin
  Result := FileExists(ExpandConstant('{app}\WhatsAppSenderPro.runtimeconfig.json'));
end;
