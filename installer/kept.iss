; Kept installer (Inno Setup 6). Built by .github/workflows/release.yml:
;   ISCC /DAppVersion=0.3.0 /DSourceDir=<folder with kept.exe, ffmpeg.exe, ffprobe.exe> installer\kept.iss
; Installs per user (no admin prompt), so Kept can update itself silently later.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef SourceDir
  #define SourceDir "..\dist"
#endif

[Setup]
AppId={{7D3C1E52-6A4B-4F7E-9C21-3B8E5A1D0C47}
AppName=Kept
AppVersion={#AppVersion}
AppVerName=Kept {#AppVersion}
AppPublisher=Kehz
AppPublisherURL=https://github.com/Kehz/kept
AppSupportURL=https://github.com/Kehz/kept/issues
AppUpdatesURL=https://github.com/Kehz/kept/releases
VersionInfoVersion={#AppVersion}
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\Kept
DisableDirPage=auto
DisableProgramGroupPage=yes
DisableReadyPage=yes
UsePreviousTasks=yes
OutputDir=..\out
OutputBaseFilename=Kept-v{#AppVersion}-setup
SetupIconFile=..\assets\kept.ico
UninstallDisplayIcon={app}\kept.exe
UninstallDisplayName=Kept
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
WizardImageFile=..\assets\setup-large.bmp
WizardSmallImageFile=..\assets\setup-small.bmp
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; We wait for Kept ourselves (see InitializeSetup): closing its window only hides it to the tray.
CloseApplications=no

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked
Name: "autostart"; Description: "Start Kept when I sign in to Windows (runs quietly in the system tray)"; Flags: unchecked

[Files]
Source: "{#SourceDir}\kept.exe"; DestDir: "{app}"; Flags: ignoreversion
; Installed over Clipr (the app's name up to 0.9): its updater reopens clipr.exe, and so do shortcuts
; pinned to the taskbar. Under that name the exe only starts kept.exe.
Source: "{#SourceDir}\kept.exe"; DestDir: "{app}"; DestName: "clipr.exe"; Flags: ignoreversion; Check: WasClipr
Source: "{#SourceDir}\ffmpeg.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\ffprobe.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\ffmpeg-license\*"; DestDir: "{app}\ffmpeg-license"; Flags: ignoreversion recursesubdirs
Source: "{#SourceDir}\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\licenses\*"; DestDir: "{app}\licenses"; Flags: ignoreversion

[InstallDelete]
Type: files; Name: "{autoprograms}\Clipr.lnk"
Type: files; Name: "{autodesktop}\Clipr.lnk"; Tasks: desktopicon

[Icons]
Name: "{autoprograms}\Kept"; Filename: "{app}\kept.exe"
Name: "{autodesktop}\Kept"; Filename: "{app}\kept.exe"; Tasks: desktopicon

[Registry]
; Same entry Kept's own "Start Kept when I sign in to Windows" setting uses.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Kept"; ValueData: """{app}\kept.exe"" --tray"; Tasks: autostart

[Run]
Filename: "{app}\kept.exe"; Description: "Open Kept"; Flags: nowait postinstall skipifsilent
; After an automatic update, open the new version again.
Filename: "{app}\kept.exe"; Flags: nowait; Check: IsUpdate

[Code]
const
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';
  { From when the app was called Clipr. The app still uses it, so this also sees old copies. }
  RunningMutex = 'Clipr-running';

function IsUpdate: Boolean;
begin
  Result := ExpandConstant('{param:update|0}') = '1';
end;

function WasClipr: Boolean;
begin
  Result := FileExists(ExpandConstant('{app}\clipr.exe'));
end;

function InitializeSetup: Boolean;
var
  i: Integer;
begin
  Result := True;
  if IsUpdate then
  begin
    { Kept started us and is quitting: give it time to finish any recording. }
    for i := 1 to 120 do
    begin
      if not CheckForMutexes(RunningMutex) then Exit;
      Sleep(250);
    end;
    Result := False; { still running after 30 s: don't install over it }
    Exit;
  end;
  while CheckForMutexes(RunningMutex) do
  begin
    if MsgBox('Kept is running.' #13#10#13#10 +
              'Quit it first: right-click its icon in the system tray and choose "Quit". Then click OK.',
              mbInformation, MB_OKCANCEL) = IDCANCEL then
    begin
      Result := False;
      Exit;
    end;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  { Remove the sign-in entry whichever way it was turned on. Clips and settings are kept. }
  if CurUninstallStep = usUninstall then
    begin
    RegDeleteValue(HKEY_CURRENT_USER, RunKey, 'Kept');
    RegDeleteValue(HKEY_CURRENT_USER, RunKey, 'Clipr');
  end;
end;

function InitializeUninstall: Boolean;
begin
  Result := True;
  while CheckForMutexes(RunningMutex) do
  begin
    if MsgBox('Kept is running.' #13#10#13#10 +
              'Quit it first: right-click its icon in the system tray and choose "Quit". Then click OK.',
              mbInformation, MB_OKCANCEL) = IDCANCEL then
    begin
      Result := False;
      Exit;
    end;
  end;
end;
