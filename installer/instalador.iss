; Script de instalador para Convertidor Local (Inno Setup 6)
; Empaqueta el ejecutable Release, FFmpeg, PDFium, icono y avisos legales.

#define MyAppName "Convertidor Local"
#define MyAppVersion "0.1.0"
#define MyAppPublisher "Convertidor Local"
#define MyAppExeName "convertidor-local.exe"
#define MyAppAumid "ConvertidorLocal.App"

[Setup]
AppId={{8F6C2C4E-4B19-4C7D-9B31-5E2B41A8F901}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher={#MyAppPublisher}
DefaultDirName={autopf}\ConvertidorLocal
DefaultGroupName={#MyAppName}
AllowNoIcons=yes
LicenseFile=..\LICENSE
InfoAfterFile=..\THIRD_PARTY_LICENSES.md
OutputDir=Output
OutputBaseFilename=ConvertidorLocal-Setup-{#MyAppVersion}
SetupIconFile=..\resources\icon.ico
UninstallDisplayIcon={app}\{#MyAppExeName}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog

[Languages]
Name: "spanish"; MessagesFile: "compiler:Languages\Spanish.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\target\release\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\resources\ffmpeg.exe"; DestDir: "{app}\resources"; Flags: ignoreversion
Source: "..\resources\pdfium.dll"; DestDir: "{app}\resources"; Flags: ignoreversion
Source: "..\resources\icon.ico"; DestDir: "{app}\resources"; Flags: ignoreversion
Source: "..\resources\LICENSE-FFMPEG.txt"; DestDir: "{app}\licencias"; Flags: ignoreversion
Source: "..\resources\LICENSE-PDFIUM.txt"; DestDir: "{app}\licencias"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}\licencias"; Flags: ignoreversion
Source: "..\THIRD_PARTY_LICENSES.md"; DestDir: "{app}\licencias"; Flags: ignoreversion

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\resources\icon.ico"; AppUserModelID: "{#MyAppAumid}"
Name: "{group}\Desinstalar {#MyAppName}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\resources\icon.ico"; Tasks: desktopicon; AppUserModelID: "{#MyAppAumid}"

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent
