; Instalador do Aurora para Windows (Inno Setup 6).
; Compilar (na raiz do repositório, depois de `cargo build --release`):
;   iscc /DAppVersion=0.1.0 /DExeSource=..\..\target\release\aurora-player.exe packaging\windows\aurora.iss
; O instalador sai em dist\Aurora-<versão>-Windows-x64-Setup.exe.

#ifndef AppVersion
  #error Defina a versão: iscc /DAppVersion=x.y.z
#endif
#ifndef ExeSource
  #define ExeSource "..\..\target\release\aurora-player.exe"
#endif
#ifndef OutputDir
  #define OutputDir "..\..\dist"
#endif

#define AppName "Aurora"
#define AppExe "Aurora.exe"
#define AppUrl "https://github.com/campos2504/aurora-player"

[Setup]
; AppId fixo: novas versões substituem a anterior (não mude).
AppId={{595C0348-CA3C-4626-9E04-FFE130940A95}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=campos2504
AppPublisherURL={#AppUrl}
AppSupportURL={#AppUrl}/issues
AppUpdatesURL={#AppUrl}/releases
VersionInfoVersion={#AppVersion}
VersionInfoProductName={#AppName}
VersionInfoDescription={#AppName} Setup
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
; Todos os usuários (Program Files, pede administrador) ou só o usuário atual,
; escolhido numa caixa de diálogo no início.
PrivilegesRequired=admin
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir={#OutputDir}
OutputBaseFilename=Aurora-{#AppVersion}-Windows-x64-Setup
SetupIconFile=aurora.ico
UninstallDisplayIcon={app}\{#AppExe}
UninstallDisplayName={#AppName}
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
CloseApplications=yes
RestartApplications=no
LicenseFile=..\..\LICENSE

[Languages]
Name: "brazilianportuguese"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#ExeSource}"; DestDir: "{app}"; DestName: "{#AppExe}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExe}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent
