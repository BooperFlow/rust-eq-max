; Rust EQ Max installer (Inno Setup 6). Build with:  iscc installer\rust-eq-max.iss
; Expects the release binary in target\release (run `cargo build --release` first).

#define AppName "Rust EQ Max"
#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif
#define AppExe "rust-eq-max.exe"

[Setup]
AppId={{8F4D5C1A-7E2B-4C9A-9A61-3B1E2D7F0A55}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher={#AppName}
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
OutputDir=..\dist
OutputBaseFilename=rust-eq-max-Setup-{#AppVersion}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Per-user install by default (no admin needed); user may choose all-users.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
UninstallDisplayIcon={app}\{#AppExe}
CloseApplications=yes

[Tasks]
Name: "autostart"; Description: "Start the EQ engine automatically when I sign in"; GroupDescription: "Startup:"
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Shortcuts:"; Flags: unchecked

[Files]
Source: "..\target\release\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\Rust EQ Max Settings"; Filename: "{app}\{#AppExe}"
Name: "{group}\Start Rust EQ Max Engine"; Filename: "{app}\{#AppExe}"; Parameters: "--engine"
Name: "{group}\Uninstall Rust EQ Max"; Filename: "{uninstallexe}"
Name: "{autodesktop}\Rust EQ Max"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Rust EQ Max Engine"; ValueData: """{app}\{#AppExe}"" --engine"; Flags: uninsdeletevalue; Tasks: autostart

[Run]
Filename: "{app}\{#AppExe}"; Parameters: "--engine"; Flags: nowait
Filename: "{app}\{#AppExe}"; Description: "Open Rust EQ Max settings"; Flags: nowait postinstall skipifsilent
; In-app updates run this installer with /SILENT /relaunch=1: reopen the settings window.
Filename: "{app}\{#AppExe}"; Flags: nowait; Check: ShouldRelaunch

[UninstallRun]
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM {#AppExe}"; Flags: runhidden; RunOnceId: "KillRustEqMax"

[Code]
function ShouldRelaunch: Boolean;
begin
  Result := ExpandConstant('{param:relaunch|0}') = '1';
end;

function VBCableInstalled: Boolean;
var
  FindRec: TFindRec;
begin
  Result := FindFirst(ExpandConstant('{sys}\drivers\vbaudio_cable*.sys'), FindRec);
  if Result then
    FindClose(FindRec);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  ResultCode: Integer;
begin
  { Stop running instances (engine + settings) so the exe can be replaced on upgrade. }
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM {#AppExe}', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Result := '';
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  ErrorCode: Integer;
begin
  if (CurStep = ssPostInstall) and (not VBCableInstalled) then
  begin
    if MsgBox('Rust EQ Max needs the free "VB-Audio Virtual Cable" driver, which provides the' + #13#10 +
              'virtual output device your apps play into. It was not detected.' + #13#10#13#10 +
              'Open the download page now? (Install it as administrator, then reboot.)',
              mbConfirmation, MB_YESNO) = IDYES then
      ShellExec('open', 'https://vb-audio.com/Cable/', '', '', SW_SHOWNORMAL, ewNoWait, ErrorCode);
  end;
end;
