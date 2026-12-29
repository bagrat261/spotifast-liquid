; Spotifast Liquid Windows installer (Inno Setup 6)
;
; Build from a release binary:
;   ISCC.exe /DVersion=0.18.1-beta.1 /DArch=x86_64 ^
;            /DBinary=C:\path\to\spotifast.exe ^
;            /DOutputDir=C:\path\to\dist ^
;            packaging\windows\spotifast-liquid.iss
;
; Installs per-user under %LOCALAPPDATA%\Programs\Spotifast Liquid with no
; administrator rights required. Includes the spotifast-installer.txt marker
; so fastframe-update can apply signed silent updates automatically.

#ifndef Version
  #error Version must be defined on the ISCC command line
#endif
#ifndef Arch
  #error Arch must be defined on the ISCC command line (x86_64 or aarch64)
#endif
#ifndef Binary
  #error Binary must be defined on the ISCC command line
#endif
#ifndef OutputDir
  #error OutputDir must be defined on the ISCC command line
#endif
#if Arch == "aarch64"
  #define InnoArch "arm64"
#else
  #define InnoArch "x64compatible"
#endif

#define AppName "Spotifast Liquid"
#define AppExeName "spotifast.exe"
#define AppIdentity "SpotifastLiquid"

[Setup]
; Unique AppId so Spotifast Liquid never conflicts with upstream Spotifast.
AppId={{A7D4B61E-52E1-4F3A-9C8B-8D4F6A2B1C9E}
AppName={#AppName}
AppVersion={#Version}
AppVerName={#AppName} {#Version}
AppPublisher=bagrat261
AppCopyright=© 2026 Carmine Paolino; Spotifast Liquid fork
AppPublisherURL=https://github.com/bagrat261/spotifast-liquid
AppSupportURL=https://github.com/bagrat261/spotifast-liquid/issues
AppUpdatesURL=https://github.com/bagrat261/spotifast-liquid/releases
DefaultDirName={localappdata}\Programs\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed={#InnoArch}
ArchitecturesInstallIn64BitMode={#InnoArch}
MinVersion=10.0
LicenseFile=..\..\LICENSE
OutputDir={#OutputDir}
OutputBaseFilename=spotifast-v{#Version}-{#Arch}-pc-windows-msvc-setup
SetupIconFile=spotifast.ico
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no
UninstallDisplayIcon={app}\{#AppExeName}
; The file version has to be numbers: a pre-release suffix like -beta.1 comes off.
#define Dash Pos("-", Version)
#if Dash > 0
  #define NumericVersion Copy(Version, 1, Dash - 1)
#else
  #define NumericVersion Version
#endif
VersionInfoVersion={#NumericVersion}.0

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Additional shortcuts:"

[Files]
Source: "{#Binary}"; DestDir: "{app}"; Flags: ignoreversion
Source: "spotifast-installer.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "sni-proxies.txt"; DestDir: "{app}"; Flags: onlyifdoesntexist uninsneveruninstall
Source: "Check-SNI.cmd"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExeName}"; Parameters: "--no-librespot --sni-list ""{app}\sni-proxies.txt"""; WorkingDir: "{app}"
Name: "{autoprograms}\{#AppName} (Direct or Proxy)"; Filename: "{app}\{#AppExeName}"; Parameters: "--no-librespot"; WorkingDir: "{app}"
Name: "{autoprograms}\{#AppName} (Check SNI)"; Filename: "{app}\Check-SNI.cmd"; WorkingDir: "{app}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; Parameters: "--no-librespot --sni-list ""{app}\sni-proxies.txt"""; WorkingDir: "{app}"; Tasks: desktopicon

[Registry]
; Spotify links (spotify:track:...) open in Spotifast Liquid. Registered for
; this user only, with a unique ProgId so uninstalling does not disturb
; upstream Spotifast.
Root: HKCU; Subkey: "Software\Classes\spotify"; ValueType: string; ValueName: ""; ValueData: "URL:Spotify link"
Root: HKCU; Subkey: "Software\Classes\spotify"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\spotify\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExeName}"",0"
Root: HKCU; Subkey: "Software\Classes\spotify\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExeName}"" --no-librespot --sni-list ""{app}\sni-proxies.txt"" ""%1"""
Root: HKCU; Subkey: "Software\Classes\SpotifastLiquid.spotify"; ValueType: string; ValueName: ""; ValueData: "URL:Spotify link"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\SpotifastLiquid.spotify"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\SpotifastLiquid.spotify\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExeName}"",0"
Root: HKCU; Subkey: "Software\Classes\SpotifastLiquid.spotify\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExeName}"" --no-librespot --sni-list ""{app}\sni-proxies.txt"" ""%1"""
Root: HKCU; Subkey: "Software\{#AppIdentity}\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "{#AppName}"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\{#AppIdentity}\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "A native Spotify client with Liquid Karaoke and SNI routing"
Root: HKCU; Subkey: "Software\{#AppIdentity}\Capabilities\URLAssociations"; ValueType: string; ValueName: "spotify"; ValueData: "SpotifastLiquid.spotify"
Root: HKCU; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "{#AppIdentity}"; ValueData: "Software\{#AppIdentity}\Capabilities"; Flags: uninsdeletevalue

[Run]
Filename: "{app}\{#AppExeName}"; Parameters: "--no-librespot --sni-list ""{app}\sni-proxies.txt"""; WorkingDir: "{app}"; Description: "Launch {#AppName}"; Flags: nowait postinstall skipifsilent

[Code]
procedure CloseInstalledSpotifast;
var
  Locator, Services, Processes, Process, Path: Variant;
  Index: Integer;
  Exe: String;
begin
  Exe := ExpandConstant('{app}\{#AppExeName}');
  try
    Locator := CreateOleObject('WbemScripting.SWbemLocator');
    Services := Locator.ConnectServer('', 'root\CIMV2');
    Processes := Services.ExecQuery('SELECT * FROM Win32_Process WHERE Name = ''{#AppExeName}''');
    for Index := 0 to Processes.Count - 1 do begin
      Process := Processes.ItemIndex(Index);
      Path := Process.ExecutablePath;
      // A portable or upstream copy can share the same exe name. Never close it by name alone.
      if not VarIsNull(Path) then
        if CompareText(Path, Exe) = 0 then
          Log('Closing installed Spotifast Liquid: result ' + IntToStr(Process.Terminate(0)));
    end;
  except
    Log('Could not close installed Spotifast Liquid: ' + GetExceptionMessage);
  end;
end;

// CloseApplications covers Setup, not Uninstall. Check the installed file
// before removing anything, including the uninstaller needed to try again.
function InitializeUninstall: Boolean;
var
  Exe: String;
  Probe: TFileStream;
begin
  Result := False;
  Exe := ExpandConstant('{app}\{#AppExeName}');
  while FileExists(Exe) do begin
    try
      // Windows denies write access to a running executable. Do not write
      // anything: opening it also catches other locks on this exact copy.
      Probe := TFileStream.Create(Exe, fmOpenReadWrite or fmShareExclusive);
      Probe.Free;
      Result := True;
      Exit;
    except
      Log('Cannot open the installed executable for uninstall: ' + GetExceptionMessage);
    end;
    if UninstallSilent then
      Exit;
    case SuppressibleTaskDialogMsgBox('Spotifast Liquid cannot be removed yet.',
      'Its program file is in use or inaccessible. Quit Spotifast Liquid and retry, or close it here to continue.' + #13#10#13#10 +
      'Close Spotifast Liquid ends the process immediately. Unsaved changes may be lost.',
      mbError, MB_YESNOCANCEL, ['Retry', 'Close Spotifast Liquid'], 0, IDCANCEL) of
      IDYES: ;
      IDNO: begin
        CloseInstalledSpotifast;
        Sleep(200);
      end;
    else
      Exit;
    end;
  end;
  Result := True;
end;

// Remove the Moscow REG.RU SNI entry (31.31.207.68) from existing user lists on
// upgrade because Spotify returns HTTP 403 on authenticated Web API /v1/me calls
// through it, writing back valid UTF-8 without BOM while preserving user IPs.
procedure CurStepChanged(CurStep: TSetupStep);
var
  ListPath: String;
  Lines: TArrayOfString;
  Kept: TArrayOfString;
  Index, OutCount: Integer;
  Trimmed: String;
  Changed: Boolean;
begin
  if CurStep <> ssPostInstall then
    Exit;
  ListPath := ExpandConstant('{app}\sni-proxies.txt');
  if not FileExists(ListPath) then
    Exit;
  if not LoadStringsFromFile(ListPath, Lines) then
    Exit;
  SetArrayLength(Kept, GetArrayLength(Lines));
  OutCount := 0;
  Changed := False;
  for Index := 0 to GetArrayLength(Lines) - 1 do begin
    Trimmed := Trim(Lines[Index]);
    if Trimmed = '31.31.207.68' then begin
      Changed := True;
    end else begin
      Kept[OutCount] := Lines[Index];
      OutCount := OutCount + 1;
    end;
  end;
  if Changed then begin
    SetArrayLength(Kept, OutCount);
    SaveStringsToUTF8FileWithoutBOM(ListPath, Kept, False);
    Log('Removed blocked Moscow SNI IP 31.31.207.68 from existing sni-proxies.txt');
  end;
end;

// The spotify: scheme key is shared with whatever else opens the links, so
// uninstalling takes it away only while it still names this program.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Command: String;
  Exe: String;
begin
  if CurUninstallStep <> usUninstall then
    Exit;
  if not RegQueryStringValue(HKCU, 'Software\Classes\spotify\shell\open\command', '', Command) then
    Exit;
  Exe := Lowercase(ExpandConstant('{app}\{#AppExeName}'));
  if Pos(Exe, Lowercase(Command)) > 0 then
    RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Classes\spotify');
end;
