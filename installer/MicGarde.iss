; Installateur MicGarde (Inno Setup 6) — compilé par build.ps1 :
;   ISCC.exe /DAppVersion=0.1.0 installer\MicGarde.iss
; Produit dist\MicGarde-Setup-<version>.exe

#define AppName "MicGarde"
#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif
#define AppExe "MicGarde.exe"
#define AppUrl "https://github.com/Lucky12348/micgarde"

[Setup]
; Identifiant fixe : ne jamais le changer (Windows s'en sert pour les mises à jour et la désinstallation).
AppId={{DEACC882-867B-49E2-AD79-0056C5F5C404}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=Lucky12348
AppPublisherURL={#AppUrl}
AppSupportURL={#AppUrl}/issues
AppUpdatesURL={#AppUrl}/releases
; Program Files : dossier protégé, nécessaire pour la commande administrateur du module audio.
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
VersionInfoDescription=Installateur de {#AppName}
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
; Ferme une version déjà en cours d'exécution depuis le dossier d'installation.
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
; Le lancement avec Windows est créé par l'appli elle-même (premier lancement) ; on le retire ici.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "MicGarde"; Flags: uninsdeletevalue

[Run]
Filename: "{app}\{#AppExe}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent runasoriginaluser

[UninstallRun]
; Retire le module audio (s'il est installé) et le lancement avec Windows.
Filename: "{app}\{#AppExe}"; Parameters: "uninstall-cleanup"; Flags: runhidden waituntilterminated; RunOnceId: "MicGardeCleanup"

[Code]
{ Arrête toute instance de MicGarde, y compris une copie lancée depuis un autre dossier :
  sinon l'appli installée détecterait une instance existante et lui passerait la main. }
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
