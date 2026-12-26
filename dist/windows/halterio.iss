; Halterio for Windows — per-user installer (Inno Setup 6).
;
; Built by scripts/package-windows.ps1, which passes the version, the package
; architecture, and the staged portable directory:
;   ISCC.exe /DAppVersion=0.2.97 /DArch=x86_64 /DPackageDir=<stage> /DOutputDir=<out> halterio.iss
;
; Installs into %LOCALAPPDATA%\Programs\Halterio without elevation, like VS
; Code's user setup: the directory stays writable by its user, so the in-app
; updater (crates/update/src/windows.rs) can replace halterio.exe in place. The
; staged directory already carries halterio-update.json, which marks the install
; as update-managed. Re-running a newer installer upgrades in place; user data
; lives in %LOCALAPPDATA%\Halterio and is never touched here.

#ifndef AppVersion
  #error AppVersion must be defined (/DAppVersion=x.y.z)
#endif
#ifndef Arch
  #error Arch must be defined (/DArch=x86_64 or /DArch=aarch64)
#endif
#ifndef PackageDir
  #error PackageDir must be defined (/DPackageDir=<staged package directory>)
#endif
#ifndef OutputDir
  #define OutputDir "."
#endif

#if Arch == "aarch64"
  #define ArchAllowed "arm64"
#else
  #define ArchAllowed "x64compatible"
#endif

[Setup]
; Never change AppId: it identifies the installation across upgrades, and
; crates/update/src/windows.rs refreshes DisplayVersion under this key after
; in-app updates.
AppId={{59A716E9-0A92-4BFF-B11F-2E4875867C5F}
AppName=Halterio
AppVersion={#AppVersion}
AppVerName=Halterio {#AppVersion}
AppPublisher=Halterio
AppPublisherURL=https://github.com/zobeli-dev/halterio
AppSupportURL=https://github.com/zobeli-dev/halterio/issues
AppUpdatesURL=https://github.com/zobeli-dev/halterio/releases
VersionInfoVersion={#AppVersion}
PrivilegesRequired=lowest
DefaultDirName={autopf}\Halterio
DisableProgramGroupPage=yes
DisableDirPage=auto
DisableReadyPage=yes
ArchitecturesAllowed={#ArchAllowed}
ArchitecturesInstallIn64BitMode={#ArchAllowed}
MinVersion=10.0
OutputDir={#OutputDir}
OutputBaseFilename=halterio-{#AppVersion}-windows-{#Arch}-setup
SetupIconFile=halterio.ico
UninstallDisplayIcon={app}\halterio.exe
UninstallDisplayName=Halterio
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
; A running Halterio is closed through the Restart Manager before its files are
; replaced; the updated app starts again from the finish page. `force`: the
; background engine (`halterio.exe engine`) has no window, so it can't be asked
; to close and would otherwise keep halterio.exe locked ("file in use"). The
; Restart Manager still asks first and ends only what doesn't close.
CloseApplications=force
RestartApplications=no
#ifdef Sign
; Authenticode: scripts/package-windows.ps1 passes /DSign and the `signtool`
; command (scripts/windows-sign.ps1) when the release job signs.
SignTool=signtool
SignedUninstaller=yes
#endif

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#PackageDir}\halterio.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#PackageDir}\agent-desktop.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#PackageDir}\halterio-update.json"; DestDir: "{app}"; Flags: ignoreversion
; The installed version (crates/update/src/windows.rs): an engine left running
; from an older version reads it to restart into this one.
Source: "{#PackageDir}\halterio-version"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#PackageDir}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#PackageDir}\THIRD_PARTY_NOTICES.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#PackageDir}\licenses\*"; DestDir: "{app}\licenses"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\Halterio"; Filename: "{app}\halterio.exe"
Name: "{autodesktop}\Halterio"; Filename: "{app}\halterio.exe"; Tasks: desktopicon

[Registry]
; halterio:// conversation links — the scheme macOS registers in Info.plist and
; Linux in halterio.desktop.
Root: HKCU; Subkey: "Software\Classes\halterio"; ValueType: string; ValueName: ""; ValueData: "URL:Halterio"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\halterio"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\halterio\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\halterio.exe"",0"
; `--` ends option parsing: whatever the browser passes as %1 is the URL,
; never a subcommand or a flag (security audit 2026-12-05, LO-10).
Root: HKCU; Subkey: "Software\Classes\halterio\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\halterio.exe"" -- ""%1"""
; The AppUserModelID toasts are posted under (crates/notify/src/windows.rs). The
; app registers it again when it posts, with its icon (IconUri, a PNG it writes
; to %LOCALAPPDATA%\Halterio); this entry lets uninstall remove it.
Root: HKCU; Subkey: "Software\Classes\AppUserModelId\dev.halterio.app"; ValueType: string; ValueName: "DisplayName"; ValueData: "Halterio"; Flags: uninsdeletekey

[Run]
Filename: "{app}\halterio.exe"; Description: "{cm:LaunchProgram,Halterio}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; Leftovers of in-app updates (crates/update/src/windows.rs, exe_swap.rs).
Type: files; Name: "{app}\halterio.exe.old"
Type: files; Name: "{app}\halterio.exe.old-*"
Type: files; Name: "{app}\.halterio-update-incoming.exe"
Type: filesandordirs; Name: "{app}\.halterio-update-*"
