; Makes Onair-setup.exe out of the folder Onair. scripts\build-windows.ps1 runs this.
#ifndef Version
  #error Run scripts\build-windows.ps1: it passes the version along
#endif

[Setup]
; never change AppId: it is how a new version finds the old one
AppId={{6E0B7E52-3C1D-4E0B-9B53-0E7A5D0C8F41}
AppName=Onair
AppVersion={#Version}
AppPublisher=Randal Vanheede
; for this user only: no administrator needed, and the app can write its web cache next to itself
PrivilegesRequired=lowest
DefaultDirName={autopf}\Onair
DisableProgramGroupPage=yes
UninstallDisplayIcon={app}\onair.exe
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
CloseApplications=yes
RestartApplications=no
SourceDir=..
OutputDir=.
OutputBaseFilename=Onair-setup
SetupIconFile=assets\onair.ico
SolidCompression=yes
LZMAUseSeparateProcess=yes
WizardStyle=modern

[Tasks]
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"

[InstallDelete]
; plugins of an older version would still be loaded
Type: filesandordirs; Name: "{app}\gstreamer-1.0"
Type: filesandordirs; Name: "{app}\gio-modules"

[Files]
Source: "Onair\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{autoprograms}\Onair"; Filename: "{app}\onair.exe"
Name: "{autodesktop}\Onair"; Filename: "{app}\onair.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\onair.exe"; Description: "{cm:LaunchProgram,Onair}"; Flags: nowait postinstall skipifsilent
; the app updates itself with /SILENT /UPDATE=1, and has to come back
Filename: "{app}\onair.exe"; Flags: nowait; Check: IsUpdate

[UninstallDelete]
; the web cache; settings in %APPDATA%\Onair stay
Type: filesandordirs; Name: "{app}\onair.exe.WebView2"

[Code]
const
  WebView = 'Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}';

function IsUpdate: Boolean;
begin
  Result := WizardSilent and (ExpandConstant('{param:UPDATE|0}') = '1');
end;

function HasWebView: Boolean;
var
  V: String;
begin
  Result := (RegQueryStringValue(HKLM32, WebView, 'pv', V) or RegQueryStringValue(HKCU, WebView, 'pv', V))
    and (V <> '') and (V <> '0.0.0.0');
end;

// The window is drawn by Microsoft's WebView2. Windows 11 has it, some Windows 10 PCs don't.
procedure CurStepChanged(CurStep: TSetupStep);
var
  Code: Integer;
begin
  if (CurStep <> ssPostInstall) or HasWebView then exit;
  WizardForm.StatusLabel.Caption := 'Installing Microsoft WebView2...';
  try
    DownloadTemporaryFile('https://go.microsoft.com/fwlink/p/?LinkId=2124703', 'webview2.exe', '', nil);
    Exec(ExpandConstant('{tmp}\webview2.exe'), '/silent /install', '', SW_SHOW, ewWaitUntilTerminated, Code);
  except
    Log(GetExceptionMessage);
  end;
  if not HasWebView then
    SuppressibleMsgBox('Onair is installed, but it also needs Microsoft WebView2, and that did not install.'#13#10
      + 'Get it from https://developer.microsoft.com/microsoft-edge/webview2', mbError, MB_OK, IDOK);
end;

// Windows can't write to a program that is running.
function IsRunning: Boolean;
var
  F: TFileStream;
begin
  Result := False;
  if not FileExists(ExpandConstant('{app}\onair.exe')) then exit;
  try
    F := TFileStream.Create(ExpandConstant('{app}\onair.exe'), fmOpenReadWrite);
    F.Free;
  except
    Result := True;
  end;
end;

function InitializeUninstall: Boolean;
begin
  Result := True;
  while Result and IsRunning do
    Result := SuppressibleMsgBox('Onair is still open. Close it, then choose Retry.', mbError, MB_RETRYCANCEL, IDCANCEL) = IDRETRY;
end;
