#ifndef BuildDir
  #define BuildDir "target\release"
#endif
#define Version GetStringFileInfo(BuildDir + "\ModStation.exe", "ProductVersion")
#ifndef DependencyDir
  #define DependencyDir "target\installer-deps"
#endif
[Setup]
AppId={{40EFE309-4102-4D0A-BA3B-E3F85450B04C}
AppName=Mod Station for ZZZ
AppVersion={#Version}
VersionInfoVersion={#GetFileVersion(BuildDir + "\ModStation.exe")}
VersionInfoProductTextVersion={#Version}
VersionInfoTextVersion={#Version}
AppVerName=Mod Station for ZZZ {#Version}
DefaultDirName={localappdata}\Programs\ModStation
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
DisableProgramGroupPage=yes
DisableDirPage=auto
UninstallDisplayIcon={app}\ModStation.exe
SetupIconFile=assets\modstation.ico
WizardStyle=modern
OutputDir=dist
OutputBaseFilename=ModStation-Setup
Compression=lzma2
SolidCompression=yes
CloseApplications=yes
RestartApplications=no
[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked
[Files]
; App-local x64 runtime and offline archive support. See tools/prepare-installer.ps1.
Source: "{#DependencyDir}\vcruntime140.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#DependencyDir}\7z.exe"; DestDir: "{app}\7-Zip"; Flags: ignoreversion
Source: "{#DependencyDir}\7z.dll"; DestDir: "{app}\7-Zip"; Flags: ignoreversion
Source: "{#DependencyDir}\License.txt"; DestDir: "{app}\7-Zip"; Flags: ignoreversion
Source: "{#DependencyDir}\lgpl-2.1.txt"; DestDir: "{app}\7-Zip"; Flags: ignoreversion
Source: "{#DependencyDir}\7z2606-src.7z"; DestDir: "{app}\7-Zip"; Flags: ignoreversion
Source: "{#BuildDir}\ModStation.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "assets\modstation.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "REPAIRS.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "THIRD-PARTY-NOTICES.txt"; DestDir: "{app}"; Flags: ignoreversion
[Icons]
Name: "{userprograms}\Mod Station for ZZZ"; Filename: "{app}\ModStation.exe"; WorkingDir: "{app}"
Name: "{userdesktop}\Mod Station for ZZZ"; Filename: "{app}\ModStation.exe"; WorkingDir: "{app}"; Tasks: desktopicon
[Run]
Filename: "{app}\ModStation.exe"; Description: "Launch Mod Station for ZZZ"; Flags: postinstall nowait skipifsilent
Filename: "{app}\ModStation.exe"; Flags: nowait; Check: RestartAfterUpgrade

[Code]
function RestartAfterUpgrade(): Boolean;
begin
  Result := WizardSilent and (ExpandConstant('{param:MSRELAUNCH|0}') = '1');
end;

function InitializeSetup(): Boolean;
begin
  if ExpandConstant('{param:MSUPDATE|0}') = '1' then Sleep(1800);
  Result := True;
end;

