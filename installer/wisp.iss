; Inno Setup script for wisp. Build the release binaries first, then compile:
;   cargo build --release --workspace
;   & "C:\Program Files\Inno Setup 7\ISCC.exe" installer\wisp.iss
; The installer is written to target\installer\.

#define AppName "wisp"
#define BuildDir "..\target\release"
#ifndef AppVersion
  #define AppVersion GetStringFileInfo(BuildDir + "\wisp.exe", "ProductVersion")
#endif
#define RepoUrl "https://github.com/Nhathuy7080zz/wisp"

[Setup]
AppId={{88982B99-65CF-4E5A-8408-F63BFA5779F9}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=Phan Nhat Huy
AppPublisherURL={#RepoUrl}
AppSupportURL={#RepoUrl}/issues
AppUpdatesURL={#RepoUrl}/releases
VersionInfoVersion={#AppVersion}
; Per-user install into %LOCALAPPDATA%\Programs\wisp: no UAC prompt, and every file wisp
; writes at runtime lives in the same user profile the uninstaller cleans.
PrivilegesRequired=lowest
DefaultDirName={autopf}\{#AppName}
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.18362
LicenseFile=..\LICENSE
SetupIconFile=..\assets\icon\wisp.ico
UninstallDisplayIcon={app}\wisp.exe
UninstallDisplayName={#AppName}
WizardStyle=modern dynamic
Compression=lzma2/ultra64
SolidCompression=yes
OutputDir=..\target\installer
OutputBaseFilename=wisp-{#AppVersion}-setup
; wisp is stopped through its own Exit command in [Code]. Restart Manager would end it
; without restoring the taskbar.
CloseApplications=no

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"

[CustomMessages]
en.LaunchWisp=Start wisp
en.RestartExplorer=Explorer still has a wisp file open. Restart Explorer now so it can be removed?%n%nOpen File Explorer windows will close. If you choose No, the file is removed the next time you sign in.

[Files]
Source: "{#BuildDir}\wisp.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#BuildDir}\wisp-ui.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#BuildDir}\wisp_tap.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\wisp.example.toml"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\wisp.exe"

[Run]
Filename: "{app}\wisp.exe"; Description: "{cm:LaunchWisp}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; Anything left in the install folder, such as a portable wisp.toml placed next to wisp.exe.
Type: filesandordirs; Name: "{app}"

[Code]
const
  WM_CLOSE = $0010;
  WM_COMMAND = $0111;
  CMD_EXIT = 1004;
  DaemonWindowClass = 'WispDaemonControllerWindow';
  SettingsWindowClass = 'WispFluentControlCenter';
  DaemonMutex = 'Local\WispDesktopDaemon_SingleInstance_v1';
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';
  StartupApprovedKey = 'Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run';
  TrayIconKey = 'Control Panel\NotifyIconSettings';
  RunOnceKey = 'Software\Microsoft\Windows\CurrentVersion\RunOnce';

function WispRunning: Boolean;
begin
  Result := CheckForMutexes(DaemonMutex) or (FindWindowByClassName(SettingsWindowClass) <> 0);
end;

{ Asks the tray daemon to exit the normal way, which puts the taskbar and any shell tweaks
  back, and closes the Settings window. Force-closes only if they don't exit within 10 s. }
procedure StopWisp;
var
  Wnd: HWND;
  I, ResultCode: Integer;
begin
  Wnd := FindWindowByClassName(SettingsWindowClass);
  if Wnd <> 0 then
    PostMessage(Wnd, WM_CLOSE, 0, 0);
  Wnd := FindWindowByClassName(DaemonWindowClass);
  if Wnd <> 0 then
    PostMessage(Wnd, WM_COMMAND, CMD_EXIT, 0);

  for I := 1 to 100 do
  begin
    if not WispRunning then
      Exit;
    Sleep(100);
  end;

  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM wisp.exe /IM wisp-ui.exe', '',
    SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopWisp;
  Result := '';
end;

{ Windows 11 keeps a settings key for every app that has shown a tray icon. }
procedure RemoveTrayIconSettings;
var
  Names: TArrayOfString;
  I: Integer;
  ExePath: String;
begin
  if not RegGetSubkeyNames(HKCU, TrayIconKey, Names) then
    Exit;
  for I := 0 to GetArrayLength(Names) - 1 do
    if RegQueryStringValue(HKCU, TrayIconKey + '\' + Names[I], 'ExecutablePath', ExePath)
      and (CompareText(ExePath, ExpandConstant('{app}\wisp.exe')) = 0) then
      RegDeleteKeyIncludingSubkeys(HKCU, TrayIconKey + '\' + Names[I]);
end;

procedure RestartExplorer;
var
  I, ResultCode: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM explorer.exe', '', SW_HIDE,
    ewWaitUntilTerminated, ResultCode);
  Sleep(500);
  DelTree(ExpandConstant('{localappdata}\wisp'), True, True, True);
  { Windows may bring the shell back by itself; start it only if it did not. }
  for I := 1 to 20 do
  begin
    if FindWindowByClassName('Shell_TrayWnd') <> 0 then
      Exit;
    Sleep(100);
  end;
  Exec(ExpandConstant('{win}\explorer.exe'), '', '', SW_SHOWNORMAL, ewNoWait, ResultCode);
end;

{ Removes the config (%APPDATA%\wisp) and the runtime state (%LOCALAPPDATA%\wisp: log,
  thumbnails, tweak journal and the taskbar helper copies). }
procedure RemoveUserData;
var
  StateDir: String;
begin
  DelTree(ExpandConstant('{userappdata}\wisp'), True, True, True);
  StateDir := ExpandConstant('{localappdata}\wisp');
  DelTree(StateDir, True, True, True);
  if not DirExists(StateDir) then
    Exit;

  { Explorer keeps the injected taskbar helper (tap\wisp_tap-*.dll) loaded until it restarts. }
  if (not UninstallSilent)
    and (MsgBox(CustomMessage('RestartExplorer'), mbConfirmation, MB_YESNO) = IDYES) then
    RestartExplorer;

  if DirExists(StateDir) then
    RegWriteStringValue(HKCU, RunOnceKey, 'wisp-cleanup',
      '"' + ExpandConstant('{cmd}') + '" /c rd /s /q "' + StateDir + '"');
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  ResultCode: Integer;
begin
  case CurUninstallStep of
    usUninstall:
      begin
        StopWisp;
        { A clean exit already undid the shell tweaks; this covers a crash that left some behind. }
        Exec(ExpandConstant('{app}\wisp.exe'), '--restore', '', SW_HIDE,
          ewWaitUntilTerminated, ResultCode);
        RegDeleteValue(HKCU, RunKey, 'Wisp');
        RegDeleteValue(HKCU, StartupApprovedKey, 'Wisp');
        RemoveTrayIconSettings;
      end;
    usPostUninstall:
      RemoveUserData;
  end;
end;
