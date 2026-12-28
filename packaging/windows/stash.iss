; Per-user installer, so the app can update itself without admin rights.
#define AppVersion GetEnv("STASH_VERSION")

[Setup]
AppId={{6C1E4F0B-9B7A-4C55-9C1E-5A7D2F3E8B21}
AppName=Stash
AppVersion={#AppVersion}
AppPublisher=Sync-Stash
DefaultDirName={localappdata}\Programs\Stash
DefaultGroupName=Stash
PrivilegesRequired=lowest
OutputDir=..\..\dist
OutputBaseFilename=Stash-{#AppVersion}-windows-x64-setup
Compression=lzma2
SolidCompression=yes
DisableProgramGroupPage=yes
; Closing the window only hides it to the tray, so Setup has to end the process.
CloseApplications=force
SetupIconFile=..\..\assets\icon.ico
UninstallDisplayIcon={app}\stash.exe

[Files]
Source: "..\..\target\release\stash.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\Stash"; Filename: "{app}\stash.exe"
Name: "{userstartup}\Stash"; Filename: "{app}\stash.exe"; Parameters: "--background"

[Run]
Filename: "{app}\stash.exe"; Description: "Launch Stash"; Flags: nowait postinstall skipifsilent
