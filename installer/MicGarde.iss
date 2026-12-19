; MicGarde installer (Inno Setup 6 or 7), built by build.ps1:
;   ISCC.exe /DAppVersion=0.3.2 installer\MicGarde.iss
; Produces dist\MicGarde-Setup-<version>.exe

#define AppName "MicGarde"
#ifndef AppVersion
  #define AppVersion "0.3.2"
#endif
#define AppExe "MicGarde.exe"
#define AppUrl "https://github.com/Lucky12348/micgarde"

[Setup]
; Fixed identifier: never change it (Windows uses it for updates and uninstalling).
AppId={{DEACC882-867B-49E2-AD79-0056C5F5C404}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=Lucky12348
AppPublisherURL={#AppUrl}
AppSupportURL={#AppUrl}/issues
AppUpdatesURL={#AppUrl}/releases
; Program Files: protected folder, required for the audio module's administrator command.
DefaultDirName={autopf}\{#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
LicenseFile=..\LICENSE
OutputDir=..\dist
OutputBaseFilename=MicGarde-Setup-{#AppVersion}
SetupIconFile=..\dist\MicGarde.ico
UninstallDisplayIcon={app}\{#AppExe}
UninstallDisplayName={#AppName}
VersionInfoVersion={#AppVersion}
VersionInfoDescription={#AppName} installer
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
; Closes a version already running from the install folder.
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "french"; MessagesFile: "compiler:Languages\French.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\dist\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\THIRD_PARTY.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Registry]
; The start-with-Windows entry is created by the app itself (first run); it is removed here.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "MicGarde"; Flags: uninsdeletevalue

[Run]
; Removes the administrator key relay task of the withdrawn "Games run as administrator"
; option (its process was already stopped with MicGarde). No effect when it does not exist.
Filename: "{sys}\schtasks.exe"; Parameters: "/Delete /TN ""MicGarde Key Relay"" /F"; Flags: runhidden waituntilterminated
Filename: "{app}\{#AppExe}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent runasoriginaluser
; Silent install = update started from the app: restart MicGarde (as the user, not elevated).
Filename: "{app}\{#AppExe}"; Flags: nowait runasoriginaluser; Check: WizardSilent

[UninstallRun]
; Removes the audio module (if installed) and the start-with-Windows entry.
Filename: "{app}\{#AppExe}"; Parameters: "uninstall-cleanup"; Flags: runhidden waituntilterminated; RunOnceId: "MicGardeCleanup"

[UninstallDelete]
; Noise reduction models added from the Engines page (written by the app, not the installer).
Type: filesandordirs; Name: "{app}\models"

[Code]
{ Stops every MicGarde instance, including a copy started from another folder:
  otherwise the installed app would detect an existing instance and hand over to it. }
procedure StopMicGarde();
var
  ResultCode: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM {#AppExe}', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;

function InitializeSetup(): Boolean;
begin
  StopMicGarde();
  Result := True;
end;

function InitializeUninstall(): Boolean;
begin
  StopMicGarde();
  Result := True;
end;
