; JiaoLongControl 安装程序脚本 (Inno Setup 6)
;
; 用法 (由 tools/pack-release.ps1 调用):
;   ISCC.exe /DAppVersion=10.22.0 installer.iss
;
; 注意:
;   1. [Files] 里的 Excludes 排除了 config\ —— 升级安装时不会覆盖用户的
;      config.yaml 与 config/adaptive-fan.json; 卸载时同样不删除 config。
;   2. 自动更新 (InnoUpdater) 会以 /SILENT /SUPPRESSMSGBOXES /NORESTART 运行本安装包,
;      因此不要在这里依赖任何交互向导页。

#define MyAppName "JiaoLong Control-F"
#define MyAppExeName "JiaoLongControl.exe"
#define MyAppPublisher "YFantasyXX"
#define MyAppURL "https://github.com/YFantasyXX/JiaolongControl-F"

; 发布目录: 优先用 pack-release.ps1 传入的 JLC_PUBLISH (自包含发布在 win-x64 子目录),
; 未传时回退到自包含默认路径
#define PublishDir GetEnv("JLC_PUBLISH")
#if PublishDir == ""
  #define PublishDir "..\JiaoLongControl\bin\x64\Release\net8.0-windows10.0.19041.0\win-x64\publish"
#endif

; 版本号来源: 优先命令行 /DAppVersion=..., 否则读环境变量 JLC_VERSION (由 pack-release.ps1 设置)
#ifndef AppVersion
  #define AppVersion GetEnv("JLC_VERSION")
#endif
#if AppVersion == ""
  #define AppVersion "0.0.0"
#endif

[Setup]
; AppId 固定不变, 升级安装才会识别为同一应用; 与上游安装包刻意使用不同 GUID
AppId={{7F3C9A24-5D18-4E6B-9A21-C4E8B0D5F712}
AppName={#MyAppName}
AppVersion={#AppVersion}
AppVerName={#MyAppName} {#AppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}
AppUpdatesURL={#MyAppURL}
VersionInfoVersion={#AppVersion}
VersionInfoCompany={#MyAppPublisher}
VersionInfoDescription={#MyAppName} Setup
VersionInfoProductName={#MyAppName}
VersionInfoProductVersion={#AppVersion}

DefaultDirName={autopf}\JiaoLongControl
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
AllowNoIcons=yes

; 程序清单要求管理员权限, 安装也一并提权, 避免写入 Program Files 失败
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

OutputDir=..\..\dist
OutputBaseFilename=JiaoLongControl-v{#AppVersion}_Setup
SetupIconFile=..\JiaoLongControl\Server\Resources\Icons\app.ico
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; 品牌向导图: 左侧竖幅(164x314)与右上角标(55x55, 透明底32位BMP), 由 tools/make-installer-assets.py 生成
; 右上角标带 alpha 通道, 随向导页眉深浅底色自适应; 左侧竖幅为 24 位 BMP 不受该指令影响
WizardImageFile=installer-assets\wizard-side.bmp
WizardSmallImageFile=installer-assets\wizard-small.bmp
WizardImageAlphaFormat=defined

; 升级时若程序仍在托盘运行(或旧版本残留进程), 必须强制结束, 否则新版本启动会被
; 单实例 Mutex 拦下、显示"程序已在运行中"。force 不用 Restart Manager 询问用户,
; 直接结束占用安装文件的进程, 静默更新(自动更新)链路才不会卡住。
CloseApplications=force
RestartApplications=no

UninstallDisplayIcon={app}\{#MyAppExeName}
UninstallDisplayName={#MyAppName} {#AppVersion}

[Languages]
; 只保留简体中文: 单语言时不会先弹语言选择框, 双击即进中文向导。
; 需要英文界面时加回: Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "chinesesimplified"; MessagesFile: "lang\ChineseSimplified.isl"

[Messages]
; 覆盖安装向导几处关键文案, 去掉默认系统味的套话, 改成本软件的说明
SetupWindowTitle=安装 - %1
WelcomeLabel1=欢迎安装 [name]
WelcomeLabel2=本向导将把 [name/ver] 安装到您的电脑。%n%n安装过程会自动更新驱动服务与开机启动项，无需手动关闭其他程序；点击“下一步”继续。
WizardReady=准备安装
WizardPreparing=正在准备安装
WizardInstalling=正在安装
FinishedHeadingLabel=[name] 安装完成
FinishedLabel=已将 [name/ver] 安装到您的电脑。%n%n点击“完成”立即启动软件。
FinishedLabelNoIcons=已将 [name/ver] 安装到您的电脑。%n%n点击“完成”立即启动软件。
ClickFinish=点击“完成”退出安装程序并启动软件。

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
; 全量拷贝发布目录, 但绝不带 config (用户配置与学习数据)
Source: "{#PublishDir}\*"; DestDir: "{app}"; \
    Excludes: "config\*,config\*.*,*.pdb"; \
    Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
; 故意留空: 快捷方式改由 [Code] 的 EnsureShortcuts 按需创建。
; 用 [Icons] 每次升级都会删掉旧 .lnk 再新建, Windows 资源管理器会把它当成新图标、
; 自动挪到桌面最外侧的空位 —— 用户手动摆好的位置每次升级都会丢。
; 代码版只在快捷方式不存在时创建, 已存在则原样保留。

[Run]
; 去掉 skipifsilent: 自动更新是静默安装的, 装完必须由这里把新版本拉起来,
; 否则用户会看到"更新完了但程序不见了"。
; shellexec 必须加: JiaoLongControl.exe 的清单是 requireAdministrator,
; 用默认的 CreateProcess 启动会直接报 "CreateProcess 失败; 错误代码 740 请求的操作需要提升";
; ShellExecuteEx 走 runas 语义, 父进程已提权时静默成功、否则自动弹 UAC。
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; \
    Flags: nowait postinstall shellexec

[UninstallDelete]
; 只清理自身安装的文件, 不触碰 {app}\config (用户配置与学习数据保留)
Type: filesandordirs; Name: "{app}\WebView2UserData"

[Code]
const
  DriverServiceName = 'JiaoLongDriver64';
  AppExeName        = 'JiaoLongControl.exe';

{ 先优雅关闭: 程序 OnExit 会 StopService + DeleteService 卸载内核驱动, 从而释放 .sys 文件锁。
  再强杀兜底。顺序不能反 —— 直接 force 杀进程会跳过 Dispose, 驱动残留在内核里,
  之后覆盖 Drivers\Blding\JiaoLongDriver64.sys 就报 "DeleteFile 失败; 错误代码 5 拒绝访问"。 }
function IsAppRunning: Boolean;
var
  ResultCode: Integer;
begin
  Exec(ExpandConstant('{cmd}'),
       '/c tasklist /FI "IMAGENAME eq ' + AppExeName + '" /NH 2>nul | find /I "' + AppExeName + '" >nul 2>&1',
       '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Result := ResultCode = 0;
end;

{ 先优雅关闭: 程序 OnExit 会 StopService + DeleteService 卸载内核驱动, 从而释放 .sys 文件锁。
  再强杀兜底。顺序不能反 —— 直接 force 杀进程会跳过 Dispose, 驱动残留在内核里,
  之后覆盖 Drivers\Blding\JiaoLongDriver64.sys 就报 "DeleteFile 失败; 错误代码 5 拒绝访问"。
  优化: 进程本就不存在时零等待直接返回; 存在时改为轮询, 通常 0.4s 内退出, 不再固定睡 2.5s。 }
procedure StopRunningApp;
var
  ResultCode, I: Integer;
begin
  if not IsAppRunning then Exit;

  Exec(ExpandConstant('{sys}\taskkill.exe'), '/IM ' + AppExeName,
       '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  for I := 1 to 15 do
  begin
    Sleep(200);
    if not IsAppRunning then Exit;
  end;

  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM ' + AppExeName,
       '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  for I := 1 to 10 do
  begin
    Sleep(150);
    if not IsAppRunning then Exit;
  end;
end;

{ 驱动服务还在注册/运行状态时, .sys 被内核锁定, 必须 stop + delete 才能覆盖。
  优化: 服务本来就不存在/未运行时不再固定等待 2s。 }
procedure RemoveDriverService;
var
  StopCode, DelCode: Integer;
begin
  Exec(ExpandConstant('{sys}\sc.exe'), 'stop ' + DriverServiceName,
       '', SW_HIDE, ewWaitUntilTerminated, StopCode);
  Exec(ExpandConstant('{sys}\sc.exe'), 'delete ' + DriverServiceName,
       '', SW_HIDE, ewWaitUntilTerminated, DelCode);
  if (StopCode = 0) or (DelCode = 0) then
    Sleep(1500); { 等内核真正释放文件句柄 }
end;

{ 最后一道保险: 直接删掉旧的 .sys。删成功说明锁已释放, 随后 [Files] 会重新拷入新文件;
  删不掉也不致命 —— 用户可以在覆盖失败提示里选「跳过此文件」, 驱动没改动时不影响使用。
  优化: 删除成功后立即退出, 不再白睡 800ms。 }
procedure TryRemoveOldSys;
var
  Target: string;
  ResultCode, I: Integer;
begin
  Target := ExpandConstant('{app}\Drivers\Blding\JiaoLongDriver64.sys');
  for I := 1 to 3 do
  begin
    if not FileExists(Target) then Exit;
    Exec(ExpandConstant('{cmd}'), '/c del /f /q "' + Target + '" >nul 2>&1',
         '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
    if not FileExists(Target) then Exit;
    Sleep(600);
  end;
end;

{ 已存在就绝不重写: 保住桌面/开始菜单里图标的位置; 只有缺失时才新建 }
procedure CreateShortcutIfMissing(const LinkPath, TargetPath, WorkingDirectory, IconPath, Description: String);
var
  Shell, Shortcut: Variant;
  ParentDir: String;
begin
  if FileExists(LinkPath) then Exit;
  ParentDir := ExtractFileDir(LinkPath);
  if (ParentDir <> '') and (not DirExists(ParentDir)) then
    ForceDirectories(ParentDir);
  try
    Shell := CreateOleObject('WScript.Shell');
    Shortcut := Shell.CreateShortcut(LinkPath);
    Shortcut.TargetPath := TargetPath;
    Shortcut.WorkingDirectory := WorkingDirectory;
    Shortcut.IconLocation := IconPath;
    if Description <> '' then
      Shortcut.Description := Description;
    Shortcut.Save;
  except
    { 快捷方式创建失败不阻断安装主流程 }
  end;
end;

{ 旧版本名为 JiaoLongControl.lnk: 新名字不存在时原地改名(尽量保住图标位置),
  新名字已存在则删掉旧名字的残留 }
procedure MigrateLegacyShortcut(const LegacyPath, NewPath: String);
begin
  if not FileExists(LegacyPath) then Exit;
  if FileExists(NewPath) then
    DeleteFile(LegacyPath)
  else
    RenameFile(LegacyPath, NewPath);
end;

procedure EnsureShortcuts;
var
  ExePath, WorkDir, IconPath, NewLink, OldLink: String;
begin
  ExePath := ExpandConstant('{app}\{#MyAppExeName}');
  if not FileExists(ExePath) then Exit;
  WorkDir := ExpandConstant('{app}');
  IconPath := ExePath + ',0';

  { 开始菜单快捷方式: 缺失时补建, 已存在不碰 }
  NewLink := ExpandConstant('{autoprograms}\{#MyAppName}.lnk');
  OldLink := ExpandConstant('{autoprograms}\JiaoLongControl.lnk');
  MigrateLegacyShortcut(OldLink, NewLink);
  CreateShortcutIfMissing(NewLink, ExePath, WorkDir, IconPath, '{#MyAppName}');

  { 桌面快捷方式: 已存在一律不覆盖(无论勾选与否), 仅勾选了 desktopicon 且缺失时新建 }
  NewLink := ExpandConstant('{autodesktop}\{#MyAppName}.lnk');
  OldLink := ExpandConstant('{autodesktop}\JiaoLongControl.lnk');
  MigrateLegacyShortcut(OldLink, NewLink);
  if WizardIsTaskSelected('desktopicon') then
    CreateShortcutIfMissing(NewLink, ExePath, WorkDir, IconPath, '{#MyAppName}');
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
    EnsureShortcuts;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopRunningApp;
  RemoveDriverService;
  TryRemoveOldSys;
  Result := '';
end;

{ 卸载同理: 驱动还在跑时 .sys 删不掉, 会留下残留文件和无法结束的卸载;
  快捷方式由代码创建, 不在 Inno 卸载日志里, 这里手工清理 }
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
  begin
    StopRunningApp;
    RemoveDriverService;
    DeleteFile(ExpandConstant('{autoprograms}\{#MyAppName}.lnk'));
    DeleteFile(ExpandConstant('{autoprograms}\JiaoLongControl.lnk'));
    DeleteFile(ExpandConstant('{autodesktop}\{#MyAppName}.lnk'));
    DeleteFile(ExpandConstant('{autodesktop}\JiaoLongControl.lnk'));
  end;
end;
