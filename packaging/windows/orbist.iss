[Setup]
AppId=dev.orbist.desktop
AppName=Orbist
AppVersion={#Version}
ArchitecturesAllowed={#Architecture}
DefaultDirName={localappdata}\Programs\Orbist
PrivilegesRequired=lowest
DisableProgramGroupPage=yes
ChangesEnvironment=yes
UninstallDisplayIcon={app}\orbist.exe

[Files]
Source: "{#Binary}"; DestDir: "{app}"; DestName: "orbist.exe"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\Orbist"; Filename: "{app}\orbist.exe"

[Code]
procedure UpdatePath(Install: Boolean);
var
  Path, Entry: String;
  Index: Integer;
begin
  if not RegQueryStringValue(HKCU, 'Environment', 'Path', Path) then
    Path := '';
  Entry := ExpandConstant('{app}');
  Path := ';' + Path + ';';
  Index := Pos(';' + Uppercase(Entry) + ';', Uppercase(Path));
  if Install then begin
    if Index <> 0 then exit;
    if Path = ';;' then Path := ';';
    Path := Path + Entry + ';';
  end else begin
    if Index = 0 then exit;
    Delete(Path, Index, Length(Entry) + 1);
  end;
  Path := Copy(Path, 2, Length(Path) - 2);
  if not RegWriteExpandStringValue(HKCU, 'Environment', 'Path', Path) then
    RaiseException('Could not update the user PATH.');
end;

procedure CurStepChanged(Step: TSetupStep);
begin
  if Step = ssPostInstall then UpdatePath(True);
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
begin
  if Step = usUninstall then UpdatePath(False);
end;
