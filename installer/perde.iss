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
; One fixed place under Program Files: the logon task starts this program with
; administrator rights, so nothing without those rights may be able to replace it.
DefaultDirName={autopf}\Perde
DisableDirPage=yes
UsePreviousAppDir=no
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.22000
WizardStyle=modern
SetupIconFile={#SourceDir}\crates\perde-client\resources\perde.ico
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
; Windows keeps the driver loaded, and its file locked, after Perde has stopped.
; An unchanged driver is therefore left alone instead of failing the upgrade.
Source: "{#WindivertDir}\WinDivert64.sys"; DestDir: "{app}"; Flags: ignoreversion; Check: Differs('WinDivert64.sys', '{#GetSHA256OfFile(SourcePath + "\" + WindivertDir + "\WinDivert64.sys")}')
Source: "{#WindivertDir}\LICENSE"; DestDir: "{app}"; DestName: "WinDivert-LICENSE.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\perde-client.exe"; WorkingDir: "{app}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\perde-client.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
; An older version may have registered the logon task for a copy installed elsewhere.
Filename: "{app}\perde-client.exe"; Parameters: "--gorev"; Flags: runhidden waituntilterminated
Filename: "{app}\perde-client.exe"; Description: "Perde'yi şimdi başlat"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; Perde is stopped first (CurUninstallStepChanged), so nothing can block traffic again after this step.
Filename: "{app}\perde-client.exe"; Parameters: "--kaldir"; Flags: runhidden waituntilterminated; RunOnceId: "PerdeCleanup"

[UninstallDelete]
Type: filesandordirs; Name: "{localappdata}\Perde"
Type: filesandordirs; Name: "{userappdata}\Perde"
Type: filesandordirs; Name: "{commonappdata}\Perde"
Type: filesandordirs; Name: "{app}"

[Code]
// True when the installed file is missing, unreadable or not the one in this Setup.
function Differs(Name, Hash: String): Boolean;
var
  Path: String;
begin
  Result := True;
  Path := ExpandConstant('{app}\') + Name;
  if FileExists(Path) then
  try
    Result := CompareText(GetSHA256OfFile(Path), Hash) <> 0;
  except
    Log('Could not read ' + Path + ': ' + GetExceptionMessage);
  end;
end;

// Any user may create folders in ProgramData: a link planted there is not followed.
function IsLink(Path: String): Boolean;
var
  Find: TFindRec;
begin
  Result := False;
  if FindFirst(Path, Find) then
  try
    Result := Find.Attributes and $400 <> 0;
  finally
    FindClose(Find);
  end;
end;

// Stop a running Perde and its watchdog. The marker tells the watchdog that this
// is not a crash; the next start of Perde removes it. User configuration in
// %APPDATA%\Perde stays untouched.
procedure MarkStopped(StateDir: String);
begin
  if IsLink(StateDir) then
    Exit;
  ForceDirectories(StateDir);
  // Deleted first: a link planted under this name must not be written through.
  DeleteFile(StateDir + '\stop.flag');
  SaveStringToFile(StateDir + '\stop.flag', 'setup', False);
end;

procedure StopPerde();
var
  ResultCode: Integer;
begin
  // Versions up to 0.1.12 look in ProgramData, later ones beside the program.
  MarkStopped(ExpandConstant('{commonappdata}\Perde'));
  MarkStopped(ExpandConstant('{app}\state'));
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/IM perde-client.exe /F /T', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;

// Runs when the user has confirmed the installation, so closing the wizard earlier
// leaves Perde running. Stopping a protected client may leave outbound traffic
// blocked: the new client undoes that at once, whether or not the copy succeeds.
// An installed 0.1.8 does not know --geri-al, hence the temporary copy.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  ResultCode: Integer;
begin
  StopPerde();
  ExtractTemporaryFile('WinDivert.dll');
  ExtractTemporaryFile('perde-client.exe');
  Exec(ExpandConstant('{tmp}\perde-client.exe'), '--geri-al', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Result := '';
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
    StopPerde();
end;
