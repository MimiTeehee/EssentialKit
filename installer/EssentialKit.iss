; Inno Setup 6 script for EssentialKit (Windows x64)
#ifndef AppVersion
  #define AppVersion "0.5.0"
#endif

[Setup]
AppId={{D9C6A4E1-4F2B-4B7A-9B35-7E6D5A3F1C08}
AppName=EssentialKit
AppVersion={#AppVersion}
AppPublisher=MimiTeehee
AppPublisherURL=https://github.com/MimiTeehee/EssentialKit
AppSupportURL=https://github.com/MimiTeehee/EssentialKit/releases
AppUpdatesURL=https://github.com/MimiTeehee/EssentialKit/releases
DefaultDirName={autopf}\EssentialKit
DefaultGroupName=EssentialKit
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=..\assets\rumble.ico
UninstallDisplayIcon={app}\EssentialKit.exe
UninstallDisplayName=EssentialKit
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ChangesEnvironment=yes
AppMutex=Local\EssentialKitGuiRunning
CloseApplications=yes
OutputDir=..\target\installer
OutputBaseFilename=EssentialKit-v{#AppVersion}-Setup

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut"; GroupDescription: "Additional options:"; Flags: checkedonce
Name: "addtopath"; Description: "Add EssentialKit to &PATH"; GroupDescription: "Additional options:"; Flags: checkedonce

[Files]
Source: "..\target\release\EssentialKit.exe"; DestDir: "{app}"; DestName: "EssentialKit.exe"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\THIRD_PARTY.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\EssentialKit"; Filename: "{app}\EssentialKit.exe"
Name: "{autodesktop}\EssentialKit"; Filename: "{app}\EssentialKit.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\EssentialKit.exe"; Description: "{cm:LaunchProgram,EssentialKit}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: files; Name: "{app}\EssentialKit.exe.old*"
Type: files; Name: "{app}\EssentialKit.exe.download"

[Code]
function EnvKeyPath(): string;
begin
  if IsAdminInstallMode then
    Result := 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment'
  else
    Result := 'Environment';
end;

function EnvRootKey(): Integer;
begin
  if IsAdminInstallMode then
    Result := HKEY_LOCAL_MACHINE
  else
    Result := HKEY_CURRENT_USER;
end;

function NormalizeDir(const S: string): string;
begin
  Result := Trim(S);
  while (Length(Result) > 0) and (Result[Length(Result)] = '\') do
    Delete(Result, Length(Result), 1);
  Result := Uppercase(Result);
end;

function PathContainsDir(const Paths, Target: string): Boolean;
var
  Remaining, Segment, NormTarget: string;
  P: Integer;
begin
  Result := False;
  NormTarget := NormalizeDir(Target);
  Remaining := Paths;
  while Length(Remaining) > 0 do
  begin
    P := Pos(';', Remaining);
    if P > 0 then
    begin
      Segment := Copy(Remaining, 1, P - 1);
      Delete(Remaining, 1, P);
    end
    else
    begin
      Segment := Remaining;
      Remaining := '';
    end;
    if (Length(Segment) > 0) and (NormalizeDir(Segment) = NormTarget) then
    begin
      Result := True;
      Exit;
    end;
  end;
end;

procedure EnvAddPath(const Dir: string);
var
  Paths: string;
begin
  if not RegQueryStringValue(EnvRootKey(), EnvKeyPath(), 'Path', Paths) then
    Paths := '';
  if PathContainsDir(Paths, Dir) then
    Exit;
  if (Length(Paths) > 0) and (Paths[Length(Paths)] <> ';') then
    Paths := Paths + ';';
  Paths := Paths + Dir;
  RegWriteExpandStringValue(EnvRootKey(), EnvKeyPath(), 'Path', Paths);
end;

procedure EnvRemovePath(const Dir: string);
var
  Paths, NewPaths, Remaining, Segment, NormTarget: string;
  P: Integer;
  Changed: Boolean;
begin
  if not RegQueryStringValue(EnvRootKey(), EnvKeyPath(), 'Path', Paths) then
    Exit;
  NormTarget := NormalizeDir(Dir);
  Remaining := Paths;
  NewPaths := '';
  Changed := False;
  while Length(Remaining) > 0 do
  begin
    P := Pos(';', Remaining);
    if P > 0 then
    begin
      Segment := Copy(Remaining, 1, P - 1);
      Delete(Remaining, 1, P);
    end
    else
    begin
      Segment := Remaining;
      Remaining := '';
    end;
    if (Length(Segment) > 0) and (NormalizeDir(Segment) = NormTarget) then
    begin
      Changed := True;
    end
    else if Length(Trim(Segment)) > 0 then
    begin
      if Length(NewPaths) > 0 then
        NewPaths := NewPaths + ';';
      NewPaths := NewPaths + Segment;
    end;
  end;
  if Changed then
    RegWriteExpandStringValue(EnvRootKey(), EnvKeyPath(), 'Path', NewPaths);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and WizardIsTaskSelected('addtopath') then
    EnvAddPath(ExpandConstant('{app}'));
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    EnvRemovePath(ExpandConstant('{app}'));
end;
