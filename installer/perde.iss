; Perde Windows installer (Inno Setup 6).
; Build: ISCC.exe /DAppVersion=<version> installer\perde.iss
; Produces a single Perde-Setup-<version>.exe that carries the client, WinDivert.dll
; and WinDivert64.sys. The client statically links the C runtime, so no separate
; redistributable or extra DLL is needed on the machine.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

#define AppName "Perde"
#define SourceDir ".."
#define WindivertDir "..\crates\perde-client\resources\windivert"

[Setup]
AppId={{8F2C4E1A-5B3D-4A7E-9C61-2D4B7E9A1F35}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=Taylan Soylu
AppPublisherURL=https://github.com/bingoweb/Perde
AppSupportURL=https://github.com/bingoweb/Perde
DefaultDirName={autopf}\Perde
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=admin
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.22000
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
OutputDir=..\dist-installer
OutputBaseFilename=Perde-Setup-{#AppVersion}
UninstallDisplayName={#AppName}
UninstallDisplayIcon={app}\perde-client.exe
SetupLogging=yes
CloseApplications=yes
RestartApplications=no
VersionInfoVersion={#AppVersion}
VersionInfoCompany=Taylan Soylu
VersionInfoDescription={#AppName} setup
VersionInfoProductName={#AppName}
VersionInfoProductVersion={#AppVersion}

[Languages]
Name: "turkish"; MessagesFile: "compiler:Languages\Turkish.isl"

[Tasks]
Name: "desktopicon"; Description: "Masaüstünde kısayol oluştur"; GroupDescription: "Ek kısayollar:"

[Files]
Source: "{#SourceDir}\target\release\perde-client.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#WindivertDir}\WinDivert.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#WindivertDir}\WinDivert64.sys"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#WindivertDir}\LICENSE"; DestDir: "{app}"; DestName: "WinDivert-LICENSE.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\perde-client.exe"; WorkingDir: "{app}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\perde-client.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\perde-client.exe"; Description: "Perde'yi şimdi başlat"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{app}\perde-client.exe"; Parameters: "--kaldir"; Flags: runhidden waituntilterminated; RunOnceId: "PerdeCleanup"
Filename: "{sys}\taskkill.exe"; Parameters: "/IM perde-client.exe /F /T"; Flags: runhidden waituntilterminated; RunOnceId: "PerdeStop"

[UninstallDelete]
Type: filesandordirs; Name: "{localappdata}\Perde"
Type: filesandordirs; Name: "{userappdata}\Perde"
Type: filesandordirs; Name: "{commonappdata}\Perde"
Type: filesandordirs; Name: "{app}"

[Code]
function InitializeSetup(): Boolean;
var
  ResultCode: Integer;
begin
  // Stop a running Perde (and its watchdog) so the files can be replaced; user
  // configuration in %APPDATA%\Perde stays untouched during install/upgrade.
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/IM perde-client.exe /F /T', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Result := True;
end;

