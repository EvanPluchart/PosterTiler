; PosterTiler's installer (Inno Setup 6), modelled on Kerno's (same author, MIT): for the current
; user only, no administrator, into %LOCALAPPDATA%\Programs\PosterTiler. Built by
; scripts/bundle-windows.sh.
;
; An update from the app (src/update.rs) runs it with
;   /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /NOCLOSEAPPLICATIONS /relaunch=1 /pid=<n> /app=<exe> /LOG=<file>
; It waits for that process to quit, installs, then starts the new PosterTiler, or the old one
; again when it could not install.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef Source
  #define Source "..\dist\stage"
#endif
#ifndef OutputDir
  #define OutputDir "..\dist"
#endif

[Setup]
; Never change: Windows knows the installed app by it.
AppId={{7C0E4B52-9D3A-4F61-8B7E-52A1D6C93F08}
AppName=PosterTiler
AppVersion={#AppVersion}
AppVerName=PosterTiler {#AppVersion}
AppPublisher=Evan Pluchart
AppPublisherURL=https://github.com/EvanPluchart/PosterTiler
AppSupportURL=https://github.com/EvanPluchart/PosterTiler/issues
AppUpdatesURL=https://github.com/EvanPluchart/PosterTiler/releases
PrivilegesRequired=lowest
DefaultDirName={userpf}\PosterTiler
DisableDirPage=yes
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=..\logo\postertiler.ico
UninstallDisplayIcon={app}\PosterTiler.exe
UninstallDisplayName=PosterTiler
OutputDir={#OutputDir}
OutputBaseFilename=PosterTiler-{#AppVersion}-windows-x86_64-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "fr"; MessagesFile: "compiler:Languages\French.isl"

[CustomMessages]
en.StillRunning=PosterTiler is still running from %1. Close it, then update again.
fr.StillRunning=PosterTiler est encore ouvert depuis %1. Ferme-le, puis relance la mise à jour.

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
; The program first: when it cannot be replaced, nothing else was.
Source: "{#Source}\PosterTiler.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Source}\LICENSE-MIT"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Source}\LICENSE-APACHE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Source}\README.md"; DestDir: "{app}"; Flags: ignoreversion

[UninstallDelete]
; Only downloads of past updates and the skipped version live there.
Type: filesandordirs; Name: "{localappdata}\PosterTiler"

[Icons]
Name: "{userprograms}\PosterTiler"; Filename: "{app}\PosterTiler.exe"
Name: "{userdesktop}\PosterTiler"; Filename: "{app}\PosterTiler.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\PosterTiler.exe"; Description: "{cm:LaunchProgram,PosterTiler}"; Flags: nowait postinstall skipifsilent
Filename: "{app}\PosterTiler.exe"; Flags: nowait; Check: RelaunchAsked

[Code]
const
  Synchronize = $00100000;
  WaitTimeout = 258;
  QuitLimit = 120000;

var
  Installed: Boolean;
  { The app that asked never quit: it is not started a second time. }
  AskerRuns: Boolean;

function OpenProcess(Access: Cardinal; Inherit: Boolean; Pid: Cardinal): THandle;
  external 'OpenProcess@kernel32.dll stdcall';
function WaitForSingleObject(Handle: THandle; Milliseconds: Cardinal): Cardinal;
  external 'WaitForSingleObject@kernel32.dll stdcall';
function CloseHandle(Handle: THandle): Boolean;
  external 'CloseHandle@kernel32.dll stdcall';
function SetEnvironmentVariable(Name: String; Value: String): Boolean;
  external 'SetEnvironmentVariableW@kernel32.dll stdcall';
{ The same function with a null value: the variable is removed. }
function RemoveEnvironmentVariable(Name: String; Null: Cardinal): Boolean;
  external 'SetEnvironmentVariableW@kernel32.dll stdcall';

function RelaunchAsked(): Boolean;
begin
  Result := ExpandConstant('{param:relaunch|0}') = '1';
end;

{ The app started Setup with TEMP and TMP set to the download's folder: the user's own are put
  back, so that the PosterTiler started at the end does not inherit a folder about to go. }
procedure RestoreTemporaryFolder(const Name: String);
var
  Value: String;
begin
  Value := GetEnv('POSTERTILER_SETUP_' + Name);
  if Value <> '' then
    SetEnvironmentVariable(Name, Value)
  else
    RemoveEnvironmentVariable(Name, 0);
  RemoveEnvironmentVariable('POSTERTILER_SETUP_' + Name, 0);
end;

function InitializeSetup(): Boolean;
begin
  Result := True;
  if GetEnv('POSTERTILER_SETUP_ENV') = '1' then
  begin
    RestoreTemporaryFolder('TEMP');
    RestoreTemporaryFolder('TMP');
    RemoveEnvironmentVariable('POSTERTILER_SETUP_ENV', 0);
  end;
end;

{ False when process Pid still runs after QuitLimit ms. }
function WaitForAsker(Pid: Integer): Boolean;
var
  Process: THandle;
begin
  Result := True;
  if Pid <= 0 then
    Exit;
  Process := OpenProcess(Synchronize, False, Pid);
  if Process = 0 then
    Exit;
  Result := WaitForSingleObject(Process, QuitLimit) <> WaitTimeout;
  CloseHandle(Process);
end;

{ Whether Path can be opened for writing: a running program's file cannot. }
function Replaceable(const Path: String): Boolean;
var
  Stream: TFileStream;
begin
  Result := True;
  if not FileExists(Path) then
    Exit;
  try
    Stream := TFileStream.Create(Path, fmOpenReadWrite or fmShareExclusive);
    Stream.Free;
  except
    Result := False;
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Waited: Integer;
  Exe: String;
begin
  Result := '';
  if not RelaunchAsked() then
    Exit;
  AskerRuns := not WaitForAsker(StrToIntDef(ExpandConstant('{param:pid|0}'), 0));
  Exe := ExpandConstant('{app}\PosterTiler.exe');
  Waited := 0;
  while (not AskerRuns) and (not Replaceable(Exe)) and (Waited < 10000) do
  begin
    Sleep(250);
    Waited := Waited + 250;
  end;
  if AskerRuns or not Replaceable(Exe) then
    Result := FmtMessage(CustomMessage('StillRunning'), [ExpandConstant('{app}')]);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
    Installed := True;
end;

{ An update that did not install: the app that asked starts again and says so. }
procedure DeinitializeSetup();
var
  Old: String;
  Code: Integer;
begin
  if RelaunchAsked() and not Installed and not AskerRuns then
  begin
    Old := ExpandConstant('{param:app|}');
    if (Old <> '') and FileExists(Old) then
      Exec(Old, '', '', SW_SHOWNORMAL, ewNoWait, Code);
  end;
end;
