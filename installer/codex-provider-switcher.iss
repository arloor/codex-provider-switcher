#ifndef MyAppVersion
  #define MyAppVersion "0.1.0"
#endif

[Setup]
AppId={{7E8B4F2C-5E41-4A9E-9A56-6D4B9E2E8B10}
AppName=Codex Provider Switcher
AppVersion={#MyAppVersion}
AppPublisher=arloor
AppPublisherURL=https://github.com/arloor/codex-provider-switcher
DefaultDirName={localappdata}\Programs\CodexProviderSwitcher
DefaultGroupName=Codex Provider Switcher
UninstallDisplayIcon={app}\codex-provider-switcher.exe
PrivilegesRequired=lowest
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\dist
OutputBaseFilename=CodexProviderSwitcher-Setup-{#MyAppVersion}-x64
SetupIconFile=..\assets\icon.ico

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "autostart"; Description: "Launch automatically at Windows sign-in (silent tray mode)"; GroupDescription: "Additional options:"

[Files]
Source: "..\target\release\codex-provider-switcher.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\Codex Provider Switcher"; Filename: "{app}\codex-provider-switcher.exe"
Name: "{group}\Uninstall Codex Provider Switcher"; Filename: "{uninstallexe}"

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "CodexProviderSwitcher"; ValueData: """{app}\codex-provider-switcher.exe"""; Flags: uninsdeletevalue; Tasks: autostart

[Run]
Filename: "{app}\codex-provider-switcher.exe"; Description: "Launch Codex Provider Switcher in system tray"; Flags: nowait postinstall skipifsilent
