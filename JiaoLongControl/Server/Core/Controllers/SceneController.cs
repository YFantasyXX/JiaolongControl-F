using JiaoLongControl.Server.Core.Models;
using JiaoLongControl.Server.Core.Services;
using JiaoLongControl.Server.Interop;
using JiaoLongControl.Server.Core.Utils;

namespace JiaoLongControl.Server.Core.Controllers;

/// <summary>场景一键切换: 应用配置中的场景 (CPU 档位 + GPU 上限 + 风扇方案)。</summary>
[System.Runtime.InteropServices.ComVisible(true)]
[System.Runtime.InteropServices.ClassInterface(System.Runtime.InteropServices.ClassInterfaceType.AutoDual)]
public class SceneController
{
    public CommandResult Apply(string name) => ProfileApplier.ApplySceneByName(name ?? "");
}
