using System.IO;
using System.IO.Pipes;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using JiaoLongControl.Server.Core.Utils;

namespace JiaoLongControl.Server.Core.Services;

/// <summary>
/// THRM Core 的命名管道客户端。
/// 协议: Windows Named Pipe + 每行一条 JSON 帧 (UTF-8, 以 \n 分隔), protocolVersion 3.0。
/// 管道: \\.\pipe\THRM-IPC (兼容 \\.\pipe\BS2PRO-Controller-IPC)。
/// 每次请求短连接: 连上 -> 写一行请求 -> 读到匹配 requestId 的响应 -> 关闭。
/// </summary>
public sealed class ThrmIpcClient
{
    private const string PrimaryPipe = "THRM-IPC";
    private const string LegacyPipe = "BS2PRO-Controller-IPC";
    private const string ProtocolVersion = "3.0";
    private const int ConnectTimeoutMs = 1200;
    private const int ReadTimeoutMs = 4000;
    private const int MaxFrameBytes = 4 * 1024 * 1024;

    private static readonly Log Logger = Log.For<ThrmIpcClient>();
    private static int _requestSeq;

    public static bool IsPipeAvailable()
    {
        foreach (var name in new[] { PrimaryPipe, LegacyPipe })
        {
            try
            {
                using var pipe = new NamedPipeClientStream(".", name, PipeDirection.InOut);
                pipe.Connect(ConnectTimeoutMs);
                return true;
            }
            catch (TimeoutException) { }
            catch (IOException) { }
            catch (UnauthorizedAccessException) { }
            catch (Exception ex)
            {
                Logger.Warn($"THRM 管道探测失败 ({name}): {ex.Message}");
            }
        }
        return false;
    }

    /// <summary>发送一条请求, 返回响应中的 data 节点 (失败抛异常)</summary>
    public JsonNode? Request(string type, object? data = null)
    {
        var requestId = $"jl-{DateTime.UtcNow.Ticks}-{Interlocked.Increment(ref _requestSeq)}";
        var frame = new JsonObject
        {
            ["protocolVersion"] = ProtocolVersion,
            ["requestId"] = requestId,
            ["timestamp"] = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds(),
            ["type"] = type,
        };
        if (data != null)
            frame["data"] = JsonSerializer.SerializeToNode(data);

        string line = frame.ToJsonString() + "\n";

        foreach (var name in new[] { PrimaryPipe, LegacyPipe })
        {
            try
            {
                using var pipe = new NamedPipeClientStream(".", name, PipeDirection.InOut);
                pipe.Connect(ConnectTimeoutMs);

                byte[] bytes = Encoding.UTF8.GetBytes(line);
                pipe.Write(bytes, 0, bytes.Length);
                pipe.Flush();

                using var reader = new StreamReader(pipe, new UTF8Encoding(false), false, 4096, true);
                string? responseLine;
                var deadline = DateTime.UtcNow.AddMilliseconds(ReadTimeoutMs);

                while (DateTime.UtcNow < deadline &&
                       (responseLine = ReadLineBounded(reader)) != null)
                {
                    if (responseLine.Length == 0) continue;
                    if (responseLine.Length > MaxFrameBytes) break;

                    JsonNode? node;
                    try { node = JsonNode.Parse(responseLine); }
                    catch { continue; }
                    if (node is not JsonObject obj) continue;

                    // 服务端主动事件: 不是本次请求的响应, 跳过
                    bool isEvent = obj["isEvent"]?.GetValue<bool>() == true;
                    if (isEvent) continue;

                    bool isResponse = obj["isResponse"]?.GetValue<bool>() == true;
                    if (!isResponse) continue;

                    string? rid = obj["requestId"]?.GetValue<string>();
                    if (!string.IsNullOrEmpty(rid) && rid != requestId) continue;

                    bool success = obj["success"]?.GetValue<bool>() == true;
                    if (!success)
                    {
                        string error = obj["error"]?.GetValue<string>() ?? "未知错误";
                        throw new InvalidOperationException($"THRM 拒绝请求 {type}: {error}");
                    }

                    return obj["data"]?.DeepClone();
                }

                throw new TimeoutException($"THRM 未在 {ReadTimeoutMs}ms 内响应 {type}");
            }
            catch (TimeoutException)
            {
                // 主管道超时可能是旧版未响应, 继续试兼容管道
            }
            catch (IOException ex)
            {
                Logger.Warn($"THRM 管道 {name} 通信失败: {ex.Message}");
            }
            catch (UnauthorizedAccessException)
            {
                Logger.Warn($"THRM 管道 {name} 拒绝访问 (需管理员权限)");
            }
        }

        throw new IOException("无法连接 THRM Core (\\.\\pipe\\THRM-IPC), 确认 THRM 正在运行且本程序以管理员身份启动");
    }

    /// <summary>尝试请求, 任何异常返回 null, 用于状态轮询</summary>
    public JsonNode? TryRequest(string type, object? data = null)
    {
        try { return Request(type, data); }
        catch (Exception ex)
        {
            Logger.Warn($"THRM 请求 {type} 失败: {ex.Message}");
            return null;
        }
    }

    private static string? ReadLineBounded(StreamReader reader)
    {
        var sb = new StringBuilder();
        while (sb.Length <= MaxFrameBytes)
        {
            int ch = reader.Read();
            if (ch < 0) return sb.Length > 0 ? sb.ToString() : null;
            if (ch == '\n') return sb.ToString();
            sb.Append((char)ch);
        }
        return sb.ToString();
    }
}
