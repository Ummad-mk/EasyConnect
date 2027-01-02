#define Version "0.7.1"
[Setup]
AppId=EasySystem.EasyConnect
AppName=EasyConnect
AppVersion={#Version}
VersionInfoVersion={#Version}.0
AppPublisher=EasySystem
AppSupportURL=https://github.com/Ummad-mk/EasyConnect/issues
DefaultDirName={localappdata}\Programs\EasyConnect
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
MinVersion=10.0
DisableProgramGroupPage=yes
WizardStyle=modern
SetupIconFile=..\assests\easyconnect-transparent.ico
UninstallDisplayIcon={app}\easyconnect-ui.exe
OutputDir=..\target\installers
OutputBaseFilename=EasyConnect-{#Version}-Windows-x64-Setup
Compression=lzma2
SolidCompression=yes
RestartApplications=no

[Tasks]
Name: desktop; Description: "Create a desktop shortcut"; Flags: unchecked

[Files]
Source: "..\target\release\easyconnect-ui.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\easyconnect-agent.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\EasyConnect"; Filename: "{app}\easyconnect-ui.exe"; AppUserModelID: "EasySystem.EasyConnect"
Name: "{userdesktop}\EasyConnect"; Filename: "{app}\easyconnect-ui.exe"; Tasks: desktop

[Registry]
Root: HKCU; Subkey: "Software\Classes\easyconnect"; ValueType: string; ValueData: "URL:EasyConnect"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\easyconnect"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\easyconnect\shell\open\command"; ValueType: string; ValueData: """{app}\easyconnect-ui.exe"""

[Run]
Filename: "{app}\easyconnect-ui.exe"; Description: "Launch EasyConnect"; Flags: postinstall nowait skipifsilent

[Code]
procedure CurUninstallStepChanged(Step: TUninstallStep);
var
  Key, Cmd: String;
begin
  if Step = usUninstall then begin
    Key := 'Software\Classes\*\shell\EasyConnectSend';
    if RegQueryStringValue(HKCU, Key + '\command', '', Cmd) then
      if CompareText(Cmd, ExpandConstant('"{app}\easyconnect-ui.exe" --share "%1"')) = 0 then
        RegDeleteKeyIncludingSubkeys(HKCU, Key);
  end;
end;
