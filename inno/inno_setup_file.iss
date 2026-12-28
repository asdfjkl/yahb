; Inno Setup script packaging both yahb.exe (CLI) and yahbackup.exe (GUI).
; Build release binaries first: cargo build --release --workspace
; Compile installer from repo root: iscc inno\inno_setup_file.iss

#define MyAppName "YAHB"
#define MyGuiName "YAHBackup"
#define MyAppVersion "1.2.0"
#define MyAppPublisher "asdfjkl"
#define MyAppURL "https://github.com/asdfjkl/yahb"
#define MyCliExeName "yahb.exe"
#define MyGuiExeName "yahbackup.exe"

#include "environment.iss"

[Code]
procedure CurStepChanged(CurStep: TSetupStep);
begin
    if (CurStep = ssPostInstall) and WizardIsTaskSelected('envPath') then
        EnvAddPath(ExpandConstant('{app}'));
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
    if CurUninstallStep = usPostUninstall then
        EnvRemovePath(ExpandConstant('{app}'));
end;

[Tasks]
Name: envPath; Description: "Add yahb command-line tool to PATH"
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Setup]
; Keep AppId identical to prior 1.x releases for seamless winget upgrades.
AppId={{828D92DF-53A9-4DC2-B60B-360DE739E493}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}
AppUpdatesURL={#MyAppURL}
DefaultDirName={autopf}\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
LicenseFile=..\LICENSE
UninstallDisplayIcon={app}\{#MyGuiExeName}
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\target\inno
OutputBaseFilename=yahb_setup
Compression=lzma
SolidCompression=yes
WizardStyle=modern
ChangesEnvironment=true

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[InstallDelete]
; Clean up obsolete C# / AlphaVSS files when upgrading from 1.0.x / 1.1.x.
Type: files; Name: "{app}\AlphaFS.dll"
Type: files; Name: "{app}\AlphaFS.xml"
Type: files; Name: "{app}\AlphaVSS.Common.dll"
Type: files; Name: "{app}\AlphaVSS.x64.dll"
Type: files; Name: "{app}\AlphaVSS.x86.dll"
Type: files; Name: "{app}\app.manifest"
Type: files; Name: "{app}\yahb.exe.config"

[Files]
Source: "..\target\release\{#MyCliExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\{#MyGuiExeName}"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#MyGuiName}"; Filename: "{app}\{#MyGuiExeName}"
Name: "{autodesktop}\{#MyGuiName}"; Filename: "{app}\{#MyGuiExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyGuiExeName}"; Description: "{cm:LaunchProgram,{#MyGuiName}}"; Flags: nowait postinstall skipifsilent
