using System.Collections.Concurrent;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Net.Sockets;
using System.Runtime.InteropServices;
using System.Text;
using JiaoLongControl.Server.Core.Utils;

namespace JiaoLongControl.Server.Core.Services;

/// <summary>
/// Rust 常驻硬件后端（jiaolongd.exe，127.0.0.1:48610）的客户端。
/// - 随主程序启动子进程，并用 Job Object（KILL_ON_JOB_CLOSE）保证主程序崩溃/退出时子进程一并结束；
/// - 持久 TCP 连接池（Nagle 关闭），同连接请求串行，避免每调用重建连接；
/// - 所有失败都安静地返回 null，由 Bridge 决定回退到 C# 控制器（Rust 不可用时应用仍可完整工作）。
/// </summary>
public sealed class RustDaemonClient : IDisposable
{
    private const int DefaultPort = 48610;
    private static readonly Log Logger = Log.For<RustDaemonClient>();

    private sealed class Conn
    {
        public required TcpClient Client;
        public required NetworkStream Stream;
        public required StreamReader Reader;
        public required StreamWriter Writer;
        public readonly object Gate = new();
    }

    private readonly ConcurrentBag<Conn> _pool = new();
    private readonly ManualResetEventSlim _started = new(false);
    private readonly int _port;
    private Process? _process;
    private IntPtr _job = IntPtr.Zero;
    private Thread? _startThread;
    private string _startConfigPath = "";
    private long _seq;
    private volatile bool _disposed;
    private volatile bool _available;
    private volatile bool _connected;
    private volatile bool _startFailed;
    public string LastError { get; private set; } = "";

    private RustDaemonClient(int port, Process? process, IntPtr job)
    {
        _port = port;
        _process = process;
        _job = job;
    }

    public bool Available => _available && !_disposed;

    /// <summary>
    /// 立即返回并在后台线程启动/连接 Rust 后端（不阻塞窗口显示）；首次 RPC 会自动等待就绪。
    /// exe 不存在时返回 null（全量回退 C# 实现）。
    /// </summary>
    public static RustDaemonClient? TryStart(string configPath)
    {
        if (FindExe() == null)
            return null;
        var client = new RustDaemonClient(DefaultPort, null, IntPtr.Zero)
        {
            _startConfigPath = configPath,
            _available = true,
        };
        client._startThread = new Thread(client.StartCore)
        {
            IsBackground = true,
            Name = "RustDaemonStart",
        };
        client._startThread.Start();
        return client;
    }

    private void StartCore()
    {
        try
        {
            if (PortAlive(_port))
            {
                _connected = true;
                Logger.Info($"Rust 后端已存在，直接复用 (port={_port})");
                return;
            }
            string? exe = FindExe();
            if (exe == null)
            {
                _startFailed = true;
                _available = false;
                return;
            }
            IntPtr job = CreateKillOnCloseJob();
            Process? proc = null;
            try
            {
                var psi = new ProcessStartInfo
                {
                    FileName = exe,
                    Arguments = $"--port {_port} --no-alerts --on-demand",
                    WorkingDirectory = Path.GetDirectoryName(exe) ?? AppContext.BaseDirectory,
                    UseShellExecute = false,
                    CreateNoWindow = true,
                    WindowStyle = ProcessWindowStyle.Hidden,
                };
                if (!string.IsNullOrWhiteSpace(_startConfigPath))
                    psi.Environment["JLC_CONFIG"] = _startConfigPath;
                proc = Process.Start(psi);
                if (proc == null)
                {
                    Logger.Warn("jiaolongd.exe 启动失败: Process.Start 返回 null");
                    _startFailed = true;
                    _available = false;
                    DestroyJob(job);
                    return;
                }
                if (job != IntPtr.Zero && !AssignProcessToJobObject(job, proc.Handle))
                {
                    Logger.Warn($"jiaolongd 加入 Job Object 失败 (err={Marshal.GetLastWin32Error()})，将退化为手动结束进程");
                    DestroyJob(job);
                    job = IntPtr.Zero;
                }
                _process = proc;
                _job = job;
                Logger.Info($"Rust 后端正在启动 (pid={proc.Id}, port={_port})");
            }
            catch (Exception ex)
            {
                Logger.Warn($"启动 jiaolongd.exe 失败: {ex.Message}");
                proc?.Dispose();
                DestroyJob(job);
                _startFailed = true;
                _available = false;
            }
        }
        catch (Exception ex)
        {
            Logger.Warn($"Rust 后端初始化异常: {ex.Message}");
            _startFailed = true;
            _available = false;
        }
        finally
        {
            _started.Set();
        }
    }

    private static string? FindExe()
    {
        string baseDir = AppContext.BaseDirectory;
        string[] candidates =
        {
            Path.Combine(baseDir, "jiaolongd.exe"),
            Path.Combine(baseDir, "rust", "jiaolongd.exe"),
        };
        foreach (var c in candidates)
            if (File.Exists(c)) return c;
        return null;
    }

    private static bool PortAlive(int port)
    {
        try
        {
            using var probe = new TcpClient();
            var task = probe.ConnectAsync("127.0.0.1", port);
            if (!task.Wait(180)) return false;
            if (!probe.Connected) return false;
            return PingOnce(probe, port);
        }
        catch
        {
            return false;
        }
    }

    private static bool PingOnce(TcpClient client, int port)
    {
        try
        {
            // 简单发一条 system.ping 并读取一行；端口被非 RPC 服务占用时失败
            var stream = client.GetStream();
            byte[] req = Encoding.UTF8.GetBytes("{\"id\":0,\"method\":\"System.Ping\",\"params\":{}}\n");
            stream.Write(req, 0, req.Length);
            stream.ReadTimeout = 300;
            using var reader = new StreamReader(stream, new UTF8Encoding(false), false, 1024, leaveOpen: true);
            string? line = reader.ReadLine();
            return line != null && line.Contains("\"Success\":true", StringComparison.Ordinal);
        }
        catch
        {
            return false;
        }
    }

    private static bool WaitPing(int port, Process proc, int timeoutMs)
    {
        var sw = Stopwatch.StartNew();
        while (sw.ElapsedMilliseconds < timeoutMs)
        {
            try
            {
                if (proc.HasExited) return false;
            }
            catch { }
            if (PortAlive(port)) return true;
            Thread.Sleep(40);
        }
        return false;
    }

    /// <summary>发送一条 RPC，返回 Rust 原始响应 JSON 行；失败返回 null（调用方回退）。</summary>
    public string? Request(string method, string paramsJson)
    {
        if (_disposed) return null;
        if (!_started.IsSet && !_started.Wait(3000))
        {
            _available = false;
            LastError = "daemon start timeout";
            return null;
        }
        if (_startFailed) return null;
        if (!_connected && _process != null)
        {
            // 首个请求可能早于 daemon 完成监听：最多等 2.5s 就绪（通常 <100ms 已命中）
            if (!WaitPing(_port, _process, 2500))
            {
                _available = false;
                _startFailed = true;
                LastError = "daemon not ready";
                return null;
            }
            _connected = true;
        }
        if (string.IsNullOrWhiteSpace(paramsJson)) paramsJson = "{}";
        long id = Interlocked.Increment(ref _seq);
        string req = string.Concat("{\"id\":", id.ToString(CultureInfo.InvariantCulture),
            ",\"method\":\"", EscapeJson(method), "\",\"params\":", paramsJson, "}\n");

        for (int attempt = 0; attempt < 2; attempt++)
        {
            Conn? conn = Rent();
            if (conn == null) return null;
            try
            {
                lock (conn.Gate)
                {
                    conn.Writer.Write(req);
                    conn.Writer.Flush();
                    string? line = conn.Reader.ReadLine();
                    if (string.IsNullOrEmpty(line))
                        throw new IOException("daemon 连接已关闭");
                    _pool.Add(conn);
                    _available = true;
                    _connected = true;
                    return line;
                }
            }
            catch (Exception ex)
            {
                DisposeConn(conn);
                LastError = ex.Message;
                if (attempt == 1)
                {
                    _available = false;
                    _connected = false;
                    return null;
                }
            }
        }
        return null;
    }

    private Conn? Rent()
    {
        if (_pool.TryTake(out var conn))
            return conn;
        return Connect();
    }

    private Conn? Connect()
    {
        try
        {
            var client = new TcpClient
            {
                NoDelay = true,
                ReceiveTimeout = 9000,
                SendTimeout = 5000,
            };
            var task = client.ConnectAsync("127.0.0.1", _port);
            if (!task.Wait(1500))
            {
                client.Dispose();
                return null;
            }
            var stream = client.GetStream();
            return new Conn
            {
                Client = client,
                Stream = stream,
                Reader = new StreamReader(stream, new UTF8Encoding(false), false, 8192, leaveOpen: true),
                Writer = new StreamWriter(stream, new UTF8Encoding(false), 4096, leaveOpen: true),
            };
        }
        catch
        {
            return null;
        }
    }

    private static void DisposeConn(Conn conn)
    {
        try { conn.Client.Dispose(); } catch { }
    }

    private static string EscapeJson(string s)
    {
        if (s.IndexOfAny(new[] { '"', '\\', '\n', '\r', '\t' }) < 0) return s;
        var sb = new StringBuilder(s.Length + 8);
        foreach (char c in s)
        {
            switch (c)
            {
                case '"': sb.Append("\\\""); break;
                case '\\': sb.Append("\\\\"); break;
                case '\n': sb.Append("\\n"); break;
                case '\r': sb.Append("\\r"); break;
                case '\t': sb.Append("\\t"); break;
                default: sb.Append(c); break;
            }
        }
        return sb.ToString();
    }

    public void Dispose()
    {
        if (_disposed) return;
        try { _started.Wait(1500); } catch { }
        // 通知 daemon 正常退出（若复用的是外部实例）；随后 Job 关闭会兜底结束自有子进程
        if (_connected)
        {
            try { Request("System.Shutdown", "{}"); } catch { }
        }
        _disposed = true;
        _available = false;
        while (_pool.TryTake(out var c))
            DisposeConn(c);
        try
        {
            if (_process != null && !_process.HasExited)
            {
                if (!_process.WaitForExit(400))
                {
                    _process.Kill(entireProcessTree: true);
                    _process.WaitForExit(800);
                }
            }
        }
        catch { }
        try { _process?.Dispose(); } catch { }
        _process = null;
        DestroyJob(_job);
        _job = IntPtr.Zero;
    }

    // ===== Job Object（KILL_ON_JOB_CLOSE）=====

    [StructLayout(LayoutKind.Sequential)]
    private struct JOBOBJECT_BASIC_LIMIT_INFORMATION
    {
        public long PerProcessUserTimeLimit;
        public long PerJobUserTimeLimit;
        public uint LimitFlags;
        public UIntPtr MinimumWorkingSetSize;
        public UIntPtr MaximumWorkingSetSize;
        public uint ActiveProcessLimit;
        public UIntPtr Affinity;
        public uint PriorityClass;
        public uint SchedulingClass;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct IO_COUNTERS
    {
        public ulong ReadOperationCount;
        public ulong WriteOperationCount;
        public ulong OtherOperationCount;
        public ulong ReadTransferCount;
        public ulong WriteTransferCount;
        public ulong OtherTransferCount;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct JOBOBJECT_EXTENDED_LIMIT_INFORMATION
    {
        public JOBOBJECT_BASIC_LIMIT_INFORMATION BasicLimitInformation;
        public IO_COUNTERS IoInfo;
        public UIntPtr ProcessMemoryLimit;
        public UIntPtr JobMemoryLimit;
        public UIntPtr PeakProcessMemoryUsed;
        public UIntPtr PeakJobMemoryUsed;
    }

    private const int JobObjectExtendedLimitInformation = 9;
    private const uint JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE = 0x2000;

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern IntPtr CreateJobObject(IntPtr lpJobAttributes, string? lpName);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool SetInformationJobObject(IntPtr hJob, int infoClass, IntPtr lpJobObjectInfo, uint cbJobObjectInfoLength);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool AssignProcessToJobObject(IntPtr hJob, IntPtr hProcess);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool CloseHandle(IntPtr hObject);

    private static IntPtr CreateKillOnCloseJob()
    {
        IntPtr job = CreateJobObject(IntPtr.Zero, null);
        if (job == IntPtr.Zero) return IntPtr.Zero;
        var info = new JOBOBJECT_EXTENDED_LIMIT_INFORMATION();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | 0x800; // BREAKAWAY_OK: 更新器安装器 cmd 可脱离 Job
        int size = Marshal.SizeOf<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>();
        IntPtr ptr = Marshal.AllocHGlobal(size);
        try
        {
            Marshal.StructureToPtr(info, ptr, false);
            if (!SetInformationJobObject(job, JobObjectExtendedLimitInformation, ptr, (uint)size))
            {
                CloseHandle(job);
                return IntPtr.Zero;
            }
        }
        finally
        {
            Marshal.FreeHGlobal(ptr);
        }
        return job;
    }

    private static void DestroyJob(IntPtr job)
    {
        if (job != IntPtr.Zero)
        {
            try { CloseHandle(job); } catch { }
        }
    }
}
