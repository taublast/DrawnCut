; The Windows installer: DrawnCut for the current user, no admin rights (no UAC prompt).
; Built by installer.ps1, which passes the version and the release folder.
#ifndef Version
  #define Version "0.0.0"
#endif
#ifndef Built
  #define Built "target\release"
#endif

[Setup]
AppId={{6B0E2F4C-6A0D-4B8E-9C1A-2D7C5E3F9A10}
AppName=DrawnCut
AppVersion={#Version}
AppVerName=DrawnCut {#Version}
AppPublisher=AppoMobi
AppPublisherURL=https://github.com/taublast/DrawnCut
AppSupportURL=https://github.com/taublast/DrawnCut/issues
AppUpdatesURL=https://github.com/taublast/DrawnCut/releases
DefaultDirName={localappdata}\Programs\DrawnCut
DisableProgramGroupPage=yes
DisableDirPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
OutputDir=dist-installer
OutputBaseFilename=drawncut-{#Short}-setup-winx64
SetupIconFile=icon.ico
WizardSmallImageFile=brand\setup-small.bmp,brand\setup-small-2x.bmp
; Tells Explorer to read icons again: an update in the same folder shows the new icon at once.
ChangesAssociations=yes
UninstallDisplayIcon={app}\DrawnCut.exe
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; An update installs over a running DrawnCut: it is closed first and started again after.
CloseApplications=force
RestartApplications=no

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "de"; MessagesFile: "compiler:Languages\German.isl"
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl"
Name: "fr"; MessagesFile: "compiler:Languages\French.isl"
Name: "it"; MessagesFile: "compiler:Languages\Italian.isl"
Name: "pt"; MessagesFile: "compiler:Languages\Portuguese.isl"
Name: "ru"; MessagesFile: "compiler:Languages\Russian.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#Built}\DrawnCut.exe"; DestDir: "{app}"; Flags: ignoreversion
; The Microsoft C++ runtime the exe needs, from the newest Visual Studio redist (installer.ps1 passes Crt).
Source: "{#Crt}\msvcp140.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Crt}\vcruntime140.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Crt}\vcruntime140_1.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "assets\*"; DestDir: "{app}\assets"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{userprograms}\DrawnCut"; Filename: "{app}\DrawnCut.exe"
Name: "{userdesktop}\DrawnCut"; Filename: "{app}\DrawnCut.exe"; Tasks: desktopicon

[Registry]
; Start with Windows is the app's own setting; the uninstaller takes its entry away.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueName: "DrawnCut"; ValueType: none; Flags: uninsdeletevalue

[Run]
Filename: "{app}\DrawnCut.exe"; Description: "{cm:LaunchProgram,DrawnCut}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "taskkill.exe"; Parameters: "/F /IM DrawnCut.exe"; Flags: runhidden; RunOnceId: "StopDrawnCut"
