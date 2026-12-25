using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text.Encodings.Web;
using System.Text.Json;

namespace JiaoLongControl.Server.Core.Utils;

[ComVisible(true)]
[ClassInterface(ClassInterfaceType.AutoDual)]
public class CommandResult
{
    private static readonly Log Logger = Log.For<CommandResult>();

    private static readonly JsonSerializerOptions JsonOptions = new()
    {
        Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping,
        WriteIndented = false
    };

    public CommandResult(bool success, string message, object data = null,
        [CallerFilePath] string file = "",
        [CallerLineNumber] int line = 0,
        [CallerMemberName] string member = "")
    {
        Success = success;
        Message = message;
        Data = data;
        Logger.Debug($"{success} {message} {Describe(data)}", file, line, member);
    }

    public bool Success { get; set; }
    public string Message { get; set; }
    public object Data { get; set; }

    public string toJson() => JsonSerializer.Serialize(this, JsonOptions);

    private const int MaxDescribeLength = 300;

    private static string Describe(object data)
    {
        switch (data)
        {
            case null:
                return "";
            case string text:
                return Clip(text);
        }

        try
        {
            return Clip(JsonSerializer.Serialize(data, JsonOptions));
        }
        catch
        {
            return Clip(data.ToString() ?? "");
        }
    }

    // 传感器快照 / 遥测历史等大对象每次轮询都会走这里: 全量写日志会把日志撑到百 MB 级,
    // 同步磁盘 IO 还会拖慢 UI 线程, 只保留开头摘要即可定位问题
    private static string Clip(string? text)
    {
        if (string.IsNullOrEmpty(text) || text.Length <= MaxDescribeLength)
            return text ?? "";
        return $"{text.Substring(0, MaxDescribeLength)}…(共 {text.Length} 字符)";
    }
}
