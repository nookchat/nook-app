; The installer for the native app, built by Inno Setup in the desktop release workflow.
; It installs for this person only, with no admin prompt, into a folder they can write,
; so the app can swap in its own updates. NOOK_VERSION comes from the workflow.

#define AppVersion GetEnv("NOOK_VERSION")
#if AppVersion == ""
  #define AppVersion "0.0.0"
#endif

[Setup]
AppId={{6F3C1E52-9B7A-4D2E-A8C1-4E5B7D9F0A13}
AppName=Nook Native
AppVersion={#AppVersion}
AppVerName=Nook Native {#AppVersion}
AppPublisher=Nook
AppPublisherURL=https://github.com/nookchat/nook-app
DefaultDirName={localappdata}\Programs\Nook Native
DisableProgramGroupPage=yes
DisableDirPage=yes
PrivilegesRequired=lowest
OutputDir=..\target\installer
OutputBaseFilename=Nook-Native-Setup
SetupIconFile=..\crates\nook-desktop\assets\nook.ico
UninstallDisplayIcon={app}\nook.exe
UninstallDisplayName=Nook Native
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
CloseApplications=yes
RestartApplications=no

[Tasks]
Name: "desktopicon"; Description: "Put Nook on the desktop"; Flags: unchecked

[Files]
Source: "..\target\release\nook.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Nook Native"; Filename: "{app}\nook.exe"; AppUserModelID: "Nook.Native"
Name: "{autodesktop}\Nook Native"; Filename: "{app}\nook.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\nook.exe"; Description: "Open Nook"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: files; Name: "{app}\nook.exe.old"
Type: files; Name: "{app}\nook.exe.new"
