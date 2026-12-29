#include "..\desktop\build\SonataVersion.iss"
[Setup]
AppId={{49F9B8C6-E21F-4F07-8743-FAAD09EEBF96}
AppName=Sonata Studio Mixer
AppVersion={#AppVer}
VersionInfoVersion={#AppVer}.0
DefaultDirName={localappdata}\Programs\Sonata
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.19041
UninstallDisplayIcon={app}\Sonata.exe
SetupIconFile=..\assets\sona.ico
DisableProgramGroupPage=yes
OutputDir=..\dist
OutputBaseFilename=Sonata-Setup-{#AppVer}-x64
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
AppMutex=Local\SonaConsoleLock
RestartApplications=no
DisableReadyPage=no

[Languages]
Name: "ru"; MessagesFile: "compiler:Languages\Russian.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[Messages]
ru.ReadyLabel1=Sonata — свободная программа под лицензией GNU AGPL v3. Полный текст лицензии на английском языке будет в папке программы в файле LICENSE.txt.
en.ReadyLabel1=Sonata is free software licensed under GNU AGPL v3. The full license will be installed as LICENSE.txt in the application folder.

[Files]
Source: "..\desktop\build\Sonata.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\desktop\build\tray.png"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\THIRD_PARTY_NOTICES.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\Sonata\Sonata Studio Mixer"; Filename: "{app}\Sonata.exe"
Name: "{userprograms}\Sonata\Sonata (Safe Mode)"; Filename: "{app}\Sonata.exe"; Parameters: "--safe-mode"

[Run]
Filename: "{app}\Sonata.exe"; Flags: nowait; Check: IsSonataUpdate
Filename: "{app}\Sonata.exe"; Description: "{cm:LaunchProgram,Sonata}"; Flags: postinstall nowait skipifsilent unchecked; Check: not IsSonataUpdate

[Code]
function IsSonataUpdate: Boolean;
begin
  Result := ExpandConstant('{param:SONATAUPDATE|0}') = '1';
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
var
  Value: String;
begin
  if Step = usUninstall then
    if RegQueryStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Sonata', Value) then
      if CompareText(Value, ExpandConstant('"{app}\Sonata.exe" --startup')) = 0 then
        RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Sonata');
end;
