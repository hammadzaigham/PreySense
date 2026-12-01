using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Text;
using System.Threading;
using System.Threading.Channels;
using System.Threading.Tasks;
using PreySense.Core.Configuration;
using PreySense.Core.Diagnostics;

namespace PreySense
{
    public enum LogLevel
    {
        Debug = 0,
        Information = 1,
        Warning = 2,
        Error = 3,
        Critical = 4
    }

    /// <summary>
    /// Bounded, asynchronous, single-file logger with privacy sanitization and rate limiting.
    /// </summary>
    public sealed class RollingFileLogger : IDisposable
    {
        public const string DefaultLogFileName = "preysense.log";
        public const long DefaultMaxFileBytes = 20L * 1024 * 1024;
        public const long DefaultRetainedBytes = 10L * 1024 * 1024;
        public const int DefaultQueueCapacity = 2048;

        private readonly record struct LogEntry(DateTimeOffset TimestampUtc, LogLevel Level, string Message);

        private sealed class RateLimitState
        {
            public DateTimeOffset LastLoggedUtc;
            public int SuppressedCount;
        }

        private readonly string _primaryDirectory;
        private readonly string? _fallbackDirectory;
        private readonly long _maxFileBytes;
        private readonly long _retainedBytes;
        private readonly TimeSpan _flushInterval;
        private readonly TimeSpan _rateLimitWindow;
        private readonly Func<DateTimeOffset> _utcNow;

        private readonly Channel<LogEntry> _channel;
        private readonly SemaphoreSlim _ioGate = new(1, 1);
        private readonly object _rateLimitGate = new();
        private readonly Dictionary<string, RateLimitState> _rateLimits = new(StringComparer.Ordinal);
        private readonly object _recentGate = new();
        private readonly Queue<string> _recentIssues = new(16);
        private readonly ConcurrentQueue<(long Sequence, TaskCompletionSource<bool> Tcs)> _flushWaiters = new();

        private readonly Task _writerTask;
        private StreamWriter? _writer;
        private string _activeDirectory;
        private long _currentFileBytes;
        private long _droppedCount;
        private long _enqueuedSequence;
        private long _processedSequence;
        private int _minimumLevel = (int)LogLevel.Information;
        private int _disposed;
        private bool _fileSinkDisabled;
        private bool _legacyLogsConsolidated;

        public RollingFileLogger(
            string primaryDirectory,
            string? fallbackDirectory = null,
            long maxFileBytes = DefaultMaxFileBytes,
            long retainedBytes = DefaultRetainedBytes,
            int queueCapacity = DefaultQueueCapacity,
            TimeSpan? flushInterval = null,
            TimeSpan? rateLimitWindow = null,
            Func<DateTimeOffset>? utcNow = null)
        {
            if (string.IsNullOrWhiteSpace(primaryDirectory))
                throw new ArgumentException("Primary log directory cannot be empty.", nameof(primaryDirectory));

            _primaryDirectory = primaryDirectory;
            _fallbackDirectory = string.IsNullOrWhiteSpace(fallbackDirectory) ? null : fallbackDirectory;
            _activeDirectory = _primaryDirectory;
            _maxFileBytes = Math.Max(512, maxFileBytes);
            _retainedBytes = Math.Clamp(retainedBytes, 256, _maxFileBytes);
            _flushInterval = flushInterval ?? TimeSpan.FromMilliseconds(150);
            _rateLimitWindow = rateLimitWindow ?? TimeSpan.FromSeconds(10);
            _utcNow = utcNow ?? (() => DateTimeOffset.UtcNow);

            _channel = Channel.CreateBounded<LogEntry>(new BoundedChannelOptions(Math.Max(16, queueCapacity))
            {
                SingleReader = true,
                SingleWriter = false,
                FullMode = BoundedChannelFullMode.Wait
            });

            _writerTask = Task.Run(ProcessQueueAsync);
        }

        public LogLevel MinimumLevel
        {
            get => (LogLevel)Volatile.Read(ref _minimumLevel);
            set => Volatile.Write(ref _minimumLevel, (int)value);
        }

        public bool IsDebugEnabled => MinimumLevel <= LogLevel.Debug;

        public string ActiveDirectory => Volatile.Read(ref _activeDirectory);

        public string ActiveLogFilePath => Path.Combine(ActiveDirectory, DefaultLogFileName);

        public long DroppedCount => Interlocked.Read(ref _droppedCount);

        public bool IsEnabled(LogLevel level) => level >= MinimumLevel;

        public void Log(LogLevel level, string message, Exception? exception = null)
        {
            if (Volatile.Read(ref _disposed) != 0 || !IsEnabled(level))
                return;

            if (string.IsNullOrWhiteSpace(message) && exception is null)
                return;

            string formatted = FormatExceptionMessage(message, exception);
            DateTimeOffset now = _utcNow();

            if (level >= LogLevel.Warning && _rateLimitWindow > TimeSpan.Zero)
            {
                if (!TryPassRateLimit(level, formatted, now, out int suppressed))
                    return;

                if (suppressed > 0)
                    formatted = $"{formatted} (suppressed {suppressed} similar)";
            }

            if (_channel.Writer.TryWrite(new LogEntry(now, level, formatted)))
            {
                Interlocked.Increment(ref _enqueuedSequence);
            }
            else
            {
                Interlocked.Increment(ref _droppedCount);
            }
        }

        public bool Flush(TimeSpan? timeout = null)
        {
            if (Volatile.Read(ref _disposed) != 0)
                return true;

            long target = Interlocked.Read(ref _enqueuedSequence);
            if (Interlocked.Read(ref _processedSequence) >= target)
                return true;

            var tcs = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
            _flushWaiters.Enqueue((target, tcs));

            if (Interlocked.Read(ref _processedSequence) >= target)
                tcs.TrySetResult(true);

            try
            {
                return tcs.Task.Wait(timeout ?? TimeSpan.FromSeconds(2));
            }
            catch
            {
                return false;
            }
        }

        public IReadOnlyList<string> GetRecentWarningsAndErrors(int maxCount = 5)
        {
            if (maxCount <= 0)
                return Array.Empty<string>();

            lock (_recentGate)
            {
                if (_recentIssues.Count == 0)
                    return Array.Empty<string>();

                int skip = Math.Max(0, _recentIssues.Count - maxCount);
                var result = new List<string>(Math.Min(maxCount, _recentIssues.Count));
                int index = 0;
                foreach (string item in _recentIssues)
                {
                    if (index++ >= skip)
                        result.Add(item);
                }
                return result;
            }
        }

        public void Clear()
        {
            if (Volatile.Read(ref _disposed) != 0)
                return;

            Flush(TimeSpan.FromSeconds(1));

            _ioGate.Wait();
            try
            {
                CloseWriterNoThrow();
                _currentFileBytes = 0;
                _fileSinkDisabled = false;

                lock (_recentGate)
                    _recentIssues.Clear();

                TruncateLogFileInDirectory(ActiveDirectory);
                if (!string.IsNullOrWhiteSpace(_fallbackDirectory) &&
                    !string.Equals(_fallbackDirectory, ActiveDirectory, StringComparison.OrdinalIgnoreCase))
                {
                    TruncateLogFileInDirectory(_fallbackDirectory);
                }
            }
            catch
            {
            }
            finally
            {
                _ioGate.Release();
            }
        }

        public void Dispose()
        {
            if (Interlocked.Exchange(ref _disposed, 1) != 0)
                return;

            _channel.Writer.TryComplete();
            try
            {
                _writerTask.Wait(TimeSpan.FromSeconds(2));
            }
            catch
            {
            }

            _ioGate.Wait();
            try
            {
                CloseWriterNoThrow();
            }
            finally
            {
                _ioGate.Release();
                _ioGate.Dispose();
            }
        }

        private async Task ProcessQueueAsync()
        {
            var batch = new List<LogEntry>(64);
            var reader = _channel.Reader;

            try
            {
                while (await reader.WaitToReadAsync().ConfigureAwait(false))
                {
                    batch.Clear();
                    while (batch.Count < 64 && reader.TryRead(out var entry))
                        batch.Add(entry);

                    if (batch.Count == 0)
                        continue;

                    WriteBatch(batch);
                    Interlocked.Add(ref _processedSequence, batch.Count);
                    CompleteFlushWaiters();

                    if (reader.Count == 0 && _flushInterval > TimeSpan.Zero)
                        await Task.Delay(_flushInterval).ConfigureAwait(false);
                }
            }
            catch
            {
            }
            finally
            {
                while (reader.TryRead(out var remaining))
                {
                    batch.Clear();
                    batch.Add(remaining);
                    while (batch.Count < 64 && reader.TryRead(out var next))
                        batch.Add(next);
                    WriteBatch(batch);
                    Interlocked.Add(ref _processedSequence, batch.Count);
                }

                CompleteFlushWaiters();
            }
        }

        private void CompleteFlushWaiters()
        {
            long processed = Interlocked.Read(ref _processedSequence);
            while (_flushWaiters.TryPeek(out var waiter) && processed >= waiter.Sequence)
            {
                if (_flushWaiters.TryDequeue(out waiter))
                    waiter.Tcs.TrySetResult(true);
            }
        }

        private void WriteBatch(List<LogEntry> batch)
        {
            _ioGate.Wait();
            try
            {
                long dropped = Interlocked.Exchange(ref _droppedCount, 0);
                if (dropped > 0)
                    WriteLineInternal(new LogEntry(_utcNow(), LogLevel.Warning, $"Log queue overflow: dropped {dropped} entries."));

                foreach (var entry in batch)
                    WriteLineInternal(entry);

                _writer?.Flush();
            }
            catch
            {
                CloseWriterNoThrow();
            }
            finally
            {
                _ioGate.Release();
            }
        }

        private void WriteLineInternal(LogEntry entry)
        {
            string sanitized = DiagnosticReportSanitizer.Sanitize(entry.Message);
            string line = $"[{entry.TimestampUtc.ToLocalTime():yyyy-MM-dd HH:mm:ss.fff}] [{FormatLevel(entry.Level)}] {sanitized}";

            if (entry.Level >= LogLevel.Warning)
                RecordRecentIssue($"[{FormatLevel(entry.Level)}] {sanitized}");

            System.Diagnostics.Debug.WriteLine(line);

            if (_fileSinkDisabled)
                return;

            long lineBytes = Encoding.UTF8.GetByteCount(line) + Encoding.UTF8.GetByteCount(Environment.NewLine);
            if (!EnsureWriterOpen(lineBytes))
                return;

            try
            {
                _writer!.WriteLine(line);
                _currentFileBytes += lineBytes;
            }
            catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or ObjectDisposedException)
            {
                CloseWriterNoThrow();
                if (TrySwitchToFallback() && EnsureWriterOpen(lineBytes))
                {
                    try
                    {
                        _writer!.WriteLine(line);
                        _currentFileBytes += lineBytes;
                    }
                    catch
                    {
                        CloseWriterNoThrow();
                        _fileSinkDisabled = true;
                    }
                }
                else
                {
                    _fileSinkDisabled = true;
                }
            }
        }

        private bool EnsureWriterOpen(long incomingBytes)
        {
            if (_writer is not null)
            {
                if (_currentFileBytes > 0 && _currentFileBytes + incomingBytes > _maxFileBytes)
                    TrimOldestEntries(Path.Combine(ActiveDirectory, DefaultLogFileName));
                return _writer is not null || OpenWriter(incomingBytes);
            }

            return OpenWriter(incomingBytes);
        }

        private bool OpenWriter(long incomingBytes = 0)
        {
            for (int attempt = 0; attempt < 2; attempt++)
            {
                try
                {
                    string dir = ActiveDirectory;
                    Directory.CreateDirectory(dir);
                    string path = Path.Combine(dir, DefaultLogFileName);
                    ConsolidateLegacyLogsOnce(dir, path);

                    if (File.Exists(path))
                    {
                        long existingLen = new FileInfo(path).Length;
                        if (existingLen > 0 && existingLen + incomingBytes > _maxFileBytes)
                            TrimOldestEntries(path);
                        else
                            _currentFileBytes = existingLen;
                    }
                    else
                    {
                        _currentFileBytes = 0;
                    }

                    var stream = new FileStream(path, FileMode.Append, FileAccess.Write, FileShare.ReadWrite);
                    _writer = new StreamWriter(stream, new UTF8Encoding(encoderShouldEmitUTF8Identifier: false))
                    {
                        AutoFlush = false
                    };
                    return true;
                }
                catch (Exception ex) when (ex is UnauthorizedAccessException or IOException or DirectoryNotFoundException)
                {
                    CloseWriterNoThrow();
                    if (attempt == 0 && TrySwitchToFallback())
                        continue;
                    _fileSinkDisabled = true;
                    return false;
                }
                catch
                {
                    CloseWriterNoThrow();
                    _fileSinkDisabled = true;
                    return false;
                }
            }

            return false;
        }

        private bool TrySwitchToFallback()
        {
            if (string.IsNullOrWhiteSpace(_fallbackDirectory) ||
                string.Equals(ActiveDirectory, _fallbackDirectory, StringComparison.OrdinalIgnoreCase))
            {
                return false;
            }

            Volatile.Write(ref _activeDirectory, _fallbackDirectory);
            _currentFileBytes = 0;
            return true;
        }

        private void TrimOldestEntries(string path)
        {
            CloseWriterNoThrow();
            try
            {
                if (!File.Exists(path))
                {
                    _currentFileBytes = 0;
                    return;
                }

                long length = new FileInfo(path).Length;
                if (length <= _retainedBytes)
                {
                    _currentFileBytes = length;
                    return;
                }

                long startOffset = Math.Max(0, length - _retainedBytes);
                byte[] tail;
                using (var reader = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite))
                {
                    reader.Seek(startOffset, SeekOrigin.Begin);
                    // Advance past the next newline so we never split a UTF-8 character or log line.
                    if (startOffset > 0)
                    {
                        int b;
                        while ((b = reader.ReadByte()) != -1)
                        {
                            if (b == '\n')
                                break;
                        }
                    }

                    long remaining = reader.Length - reader.Position;
                    tail = new byte[Math.Max(0, remaining)];
                    int readTotal = 0;
                    while (readTotal < tail.Length)
                    {
                        int n = reader.Read(tail, readTotal, tail.Length - readTotal);
                        if (n == 0) break;
                        readTotal += n;
                    }
                    if (readTotal < tail.Length)
                        Array.Resize(ref tail, readTotal);
                }

                using (var writer = new FileStream(path, FileMode.Create, FileAccess.Write, FileShare.ReadWrite))
                {
                    writer.Write(tail, 0, tail.Length);
                    writer.Flush();
                }

                _currentFileBytes = tail.Length;
            }
            catch
            {
                _currentFileBytes = 0;
            }
        }

        private void ConsolidateLegacyLogsOnce(string dir, string activeLogPath)
        {
            if (_legacyLogsConsolidated)
                return;
            _legacyLogsConsolidated = true;

            try
            {
                var sources = new List<string>();
                string legacyDir = Path.Combine(dir, "logs");
                if (Directory.Exists(legacyDir))
                {
                    // Collect archived preysense.<n>.log from oldest to newest, then preysense.log.
                    var numbered = new List<(int Index, string Path)>();
                    foreach (string file in Directory.EnumerateFiles(legacyDir, "preysense.*.log"))
                    {
                        string stem = Path.GetFileNameWithoutExtension(file);
                        if (stem.Length > "preysense.".Length && int.TryParse(stem.AsSpan("preysense.".Length), out int idx))
                            numbered.Add((idx, file));
                    }
                    numbered.Sort((a, b) => b.Index.CompareTo(a.Index));
                    foreach (var item in numbered)
                        sources.Add(item.Path);

                    string legacyCurrent = Path.Combine(legacyDir, DefaultLogFileName);
                    if (File.Exists(legacyCurrent))
                        sources.Add(legacyCurrent);
                }

                // Also consolidate any rotated preysense.<n>.log or debug.log directly in dir.
                var rootNumbered = new List<(int Index, string Path)>();
                foreach (string file in Directory.EnumerateFiles(dir, "preysense.*.log"))
                {
                    string stem = Path.GetFileNameWithoutExtension(file);
                    if (stem.Length > "preysense.".Length && int.TryParse(stem.AsSpan("preysense.".Length), out int idx))
                        rootNumbered.Add((idx, file));
                }
                rootNumbered.Sort((a, b) => b.Index.CompareTo(a.Index));
                foreach (var item in rootNumbered)
                    sources.Add(item.Path);

                string legacyDebug = Path.Combine(dir, "debug.log");
                if (File.Exists(legacyDebug))
                    sources.Add(legacyDebug);

                if (sources.Count == 0)
                    return;

                using (var target = new FileStream(activeLogPath, FileMode.Append, FileAccess.Write, FileShare.ReadWrite))
                {
                    foreach (string src in sources)
                    {
                        try
                        {
                            using (var input = new FileStream(src, FileMode.Open, FileAccess.Read, FileShare.ReadWrite))
                                input.CopyTo(target);
                            File.Delete(src);
                        }
                        catch { }
                    }
                }

                if (Directory.Exists(legacyDir) && !Directory.EnumerateFileSystemEntries(legacyDir).Any())
                {
                    try { Directory.Delete(legacyDir); } catch { }
                }
            }
            catch { }
        }

        private static void TruncateLogFileInDirectory(string directory)
        {
            if (string.IsNullOrWhiteSpace(directory) || !Directory.Exists(directory))
                return;

            string path = Path.Combine(directory, DefaultLogFileName);
            if (!File.Exists(path))
                return;

            try
            {
                using var stream = new FileStream(path, FileMode.Truncate, FileAccess.Write, FileShare.ReadWrite);
            }
            catch { }
        }

        private void CloseWriterNoThrow()
        {
            try { _writer?.Flush(); } catch { }
            try { _writer?.Dispose(); } catch { }
            _writer = null;
        }

        private void RecordRecentIssue(string sanitizedIssue)
        {
            lock (_recentGate)
            {
                if (_recentIssues.Count >= 16)
                    _recentIssues.Dequeue();
                _recentIssues.Enqueue(sanitizedIssue);
            }
        }

        private bool TryPassRateLimit(LogLevel level, string message, DateTimeOffset now, out int suppressedCount)
        {
            suppressedCount = 0;
            string key = $"{(int)level}:{(message.Length > 160 ? message[..160] : message)}";

            lock (_rateLimitGate)
            {
                if (_rateLimits.TryGetValue(key, out var state))
                {
                    if (now - state.LastLoggedUtc < _rateLimitWindow)
                    {
                        state.SuppressedCount++;
                        return false;
                    }

                    suppressedCount = state.SuppressedCount;
                    state.LastLoggedUtc = now;
                    state.SuppressedCount = 0;
                    return true;
                }

                if (_rateLimits.Count >= 128)
                    _rateLimits.Clear();

                _rateLimits[key] = new RateLimitState { LastLoggedUtc = now };
                return true;
            }
        }

        private static string FormatExceptionMessage(string? message, Exception? exception)
        {
            if (exception is null)
                return message ?? string.Empty;

            string code = exception.HResult != 0 ? $" [0x{exception.HResult:X8}]" : string.Empty;
            string exPart = $"{exception.GetType().Name}{code}: {exception.Message}";
            return string.IsNullOrWhiteSpace(message) ? exPart : $"{message} ({exPart})";
        }

        private static string FormatLevel(LogLevel level) => level switch
        {
            LogLevel.Debug => "DBG",
            LogLevel.Information => "INF",
            LogLevel.Warning => "WRN",
            LogLevel.Error => "ERR",
            LogLevel.Critical => "CRT",
            _ => "INF"
        };
    }

    public static class AppLogger
    {
        private static readonly RollingFileLogger Instance = new(
            primaryDirectory: ConfigurationService.DefaultConfigDirectory,
            fallbackDirectory: Path.Combine(
                Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                "PreySense"));

        public static string LogDirectory => Instance.ActiveDirectory;

        public static string LogPath => Instance.ActiveLogFilePath;

        public static LogLevel MinimumLevel
        {
            get => Instance.MinimumLevel;
            set => Instance.MinimumLevel = value;
        }

        public static bool IsDebugEnabled => Instance.IsDebugEnabled;

        public static bool IsEnabled(LogLevel level) => Instance.IsEnabled(level);

        public static void SetDebugLogging(bool enabled) =>
            Instance.MinimumLevel = enabled ? LogLevel.Debug : LogLevel.Information;

        public static void Debug(string message)
        {
            if (Instance.IsDebugEnabled)
                Instance.Log(LogLevel.Debug, message);
        }

        public static void Debug(Func<string> messageFactory)
        {
            if (Instance.IsDebugEnabled && messageFactory is not null)
                Instance.Log(LogLevel.Debug, messageFactory());
        }

        public static void Info(string message) => Instance.Log(LogLevel.Information, message);

        public static void Information(string message) => Instance.Log(LogLevel.Information, message);

        public static void Warn(string message) => Instance.Log(LogLevel.Warning, message);

        public static void Warning(string message) => Instance.Log(LogLevel.Warning, message);

        public static void Error(string message, Exception? exception = null) =>
            Instance.Log(LogLevel.Error, message, exception);

        public static void Critical(string message, Exception? exception = null) =>
            Instance.Log(LogLevel.Critical, message, exception);

        public static void Diagnostic(string message) => Instance.Log(LogLevel.Information, message);

        public static void Log(string message)
        {
            if (string.IsNullOrWhiteSpace(message))
                return;

            Instance.Log(IsError(message) ? LogLevel.Error : LogLevel.Debug, message);
        }

        public static IReadOnlyList<string> GetRecentWarningsAndErrors(int maxCount = 5) =>
            Instance.GetRecentWarningsAndErrors(maxCount);

        public static bool Flush(TimeSpan? timeout = null) => Instance.Flush(timeout);

        public static void Shutdown() => Instance.Dispose();

        public static void Clear() => Instance.Clear();

        private static bool IsError(string message)
        {
            return message.Contains("error", StringComparison.OrdinalIgnoreCase)
                || message.Contains("fail", StringComparison.OrdinalIgnoreCase)
                || message.Contains("exception", StringComparison.OrdinalIgnoreCase);
        }
    }
}
