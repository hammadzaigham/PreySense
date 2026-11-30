using System;
using System.Collections.Concurrent;
using System.IO;
using System.IO.Pipes;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using PreySense.GameBar.Models;
using Windows.Data.Json;

namespace PreySense.GameBar.Services
{
    public sealed class GameBarIpcActiveSession
    {
        public bool IsActive { get; set; }
        public string GameName { get; set; }
        public string ProcessName { get; set; }
        public bool HasSavedProfile { get; set; }
        public bool HasTemporaryOverrides { get; set; }
    }

    public sealed class GameBarIpcStateSnapshot
    {
        public byte PerformanceMode { get; set; } = 0x01;
        public string PerformanceModeName { get; set; } = "Balanced";
        public bool IsCustomTuning { get; set; }
        public int CpuPl1Watts { get; set; }
        public int CpuPl2Watts { get; set; }
        public int CpuTauSeconds { get; set; }
        public int CpuBoostMode { get; set; }
        public int? GpuPowerLimitWatts { get; set; }
        public FanMode FanMode { get; set; } = FanMode.Auto;
        public bool IsMaxFanEnabled { get; set; }
        public int ManualCpuFanDutyPercent { get; set; }
        public int ManualGpuFanDutyPercent { get; set; }
        public bool IsOverlayVisible { get; set; }
        public GameBarIpcActiveSession ActiveSession { get; set; } = new GameBarIpcActiveSession();
    }

    public sealed class GameBarIpcCapabilities
    {
        public int ProtocolVersion { get; set; } = 1;
        public bool CpuPowerLimitsSupported { get; set; } = true;
        public int CpuPl1MinWatts { get; set; } = 5;
        public int CpuPl1MaxWatts { get; set; } = 300;
        public int CpuPl2MinWatts { get; set; } = 5;
        public int CpuPl2MaxWatts { get; set; } = 300;
        public bool CpuBoostSupported { get; set; } = true;
        public int CpuBoostMinMode { get; set; }
        public int CpuBoostMaxMode { get; set; } = 6;
        public bool GpuPowerLimitSupported { get; set; } = true;
        public int GpuMinWatts { get; set; } = 5;
        public int GpuMaxWatts { get; set; } = 175;
        public bool FanControlSupported { get; set; } = true;
        public int FanDutyMinPercent { get; set; }
        public int FanDutyMaxPercent { get; set; } = 100;
        public bool OverlaySupported { get; set; } = true;
        public bool GameProfilesSupported { get; set; } = true;
    }

    public sealed class GameBarIpcResponse
    {
        public bool Success { get; set; }
        public string RequestId { get; set; }
        public string ErrorCode { get; set; }
        public string ErrorMessage { get; set; }
        public GameBarIpcStateSnapshot State { get; set; }
        public GameBarIpcCapabilities Capabilities { get; set; }
        public GameBarIpcActiveSession ActiveSession { get; set; }
    }

    public sealed class GameBarStateChangedEventArgs : EventArgs
    {
        public GameBarStateChangedEventArgs(string reason, GameBarIpcStateSnapshot state)
        {
            Reason = reason;
            State = state;
        }

        public string Reason { get; }
        public GameBarIpcStateSnapshot State { get; }
    }

    /// <summary>
    /// Asynchronous, event-driven Named Pipe IPC client for communicating with PreySense.exe.
    /// Zero polling and zero background reconnect timers.
    /// </summary>
    public sealed class GameBarIpcClient : IDisposable
    {
        public const int ProtocolVersion = 1;
        public const string PipeName = "PreySense.GameBar.Ipc";

        private static readonly UTF8Encoding Utf8NoBom = new UTF8Encoding(false);
        private static readonly TimeSpan ConnectTimeout = TimeSpan.FromMilliseconds(1500);
        private static readonly TimeSpan CommandTimeout = TimeSpan.FromSeconds(5);

        private readonly object _lifecycleGate = new object();
        private readonly SemaphoreSlim _writeLock = new SemaphoreSlim(1, 1);
        private readonly ConcurrentDictionary<string, TaskCompletionSource<GameBarIpcResponse>> _pendingRequests =
            new ConcurrentDictionary<string, TaskCompletionSource<GameBarIpcResponse>>(StringComparer.Ordinal);

        private NamedPipeClientStream _pipe;
        private StreamReader _reader;
        private StreamWriter _writer;
        private CancellationTokenSource _readCts;
        private Task _readLoopTask;
        private bool _isDisposed;

        public event EventHandler<GameBarStateChangedEventArgs> StateChanged;
        public event EventHandler Disconnected;

        public bool IsConnected
        {
            get
            {
                lock (_lifecycleGate)
                {
                    return _pipe != null && _pipe.IsConnected;
                }
            }
        }

        public async Task<bool> ConnectAsync(CancellationToken cancellationToken = default(CancellationToken))
        {
            Disconnect();

            lock (_lifecycleGate)
            {
                if (_isDisposed)
                {
                    return false;
                }
            }

            NamedPipeClientStream pipe = null;
            try
            {
                pipe = new NamedPipeClientStream(".", PipeName, PipeDirection.InOut, PipeOptions.Asynchronous);
                using (CancellationTokenSource timeoutCts = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken))
                {
                    timeoutCts.CancelAfter(ConnectTimeout);
                    await pipe.ConnectAsync(timeoutCts.Token).ConfigureAwait(false);
                }

                StreamReader reader = new StreamReader(pipe, Utf8NoBom, false, 4096, leaveOpen: true);
                StreamWriter writer = new StreamWriter(pipe, Utf8NoBom, 4096, leaveOpen: true)
                {
                    AutoFlush = true
                };

                CancellationTokenSource readCts = new CancellationTokenSource();

                lock (_lifecycleGate)
                {
                    if (_isDisposed)
                    {
                        writer.Dispose();
                        reader.Dispose();
                        pipe.Dispose();
                        readCts.Dispose();
                        return false;
                    }

                    _pipe = pipe;
                    _reader = reader;
                    _writer = writer;
                    _readCts = readCts;
                    _readLoopTask = Task.Run(() => ReadLoopAsync(pipe, reader, readCts.Token));
                }

                return true;
            }
            catch (OperationCanceledException)
            {
                pipe?.Dispose();
                return false;
            }
            catch (TimeoutException)
            {
                pipe?.Dispose();
                return false;
            }
            catch (IOException)
            {
                pipe?.Dispose();
                return false;
            }
            catch (UnauthorizedAccessException)
            {
                pipe?.Dispose();
                return false;
            }
            catch (Exception)
            {
                pipe?.Dispose();
                return false;
            }
        }

        public void Disconnect()
        {
            NamedPipeClientStream pipe;
            StreamReader reader;
            StreamWriter writer;
            CancellationTokenSource readCts;

            lock (_lifecycleGate)
            {
                pipe = _pipe;
                reader = _reader;
                writer = _writer;
                readCts = _readCts;

                _pipe = null;
                _reader = null;
                _writer = null;
                _readCts = null;
                _readLoopTask = null;
            }

            if (readCts != null)
            {
                try
                {
                    readCts.Cancel();
                }
                catch (ObjectDisposedException)
                {
                }
                readCts.Dispose();
            }

            try { writer?.Dispose(); } catch (Exception) { }
            try { reader?.Dispose(); } catch (Exception) { }
            try { pipe?.Dispose(); } catch (Exception) { }

            FailAllPendingRequests("Disconnected from PreySense IPC.");
        }

        public Task<GameBarIpcResponse> GetStateSnapshotAsync(CancellationToken cancellationToken = default(CancellationToken))
        {
            return SendCommandAsync("GetStateSnapshot", null, cancellationToken);
        }

        public Task<GameBarIpcResponse> GetCapabilitiesAsync(CancellationToken cancellationToken = default(CancellationToken))
        {
            return SendCommandAsync("GetCapabilities", null, cancellationToken);
        }

        public Task<GameBarIpcResponse> SetPerformanceModeAsync(byte mode, CancellationToken cancellationToken = default(CancellationToken))
        {
            JsonObject payload = new JsonObject();
            payload["mode"] = JsonValue.CreateNumberValue(mode);
            return SendCommandAsync("SetPerformanceMode", payload, cancellationToken);
        }

        public Task<GameBarIpcResponse> SetCpuPowerLimitsAsync(int pl1Watts, int pl2Watts, int tauSeconds, CancellationToken cancellationToken = default(CancellationToken))
        {
            JsonObject payload = new JsonObject();
            payload["pl1Watts"] = JsonValue.CreateNumberValue(pl1Watts);
            payload["pl2Watts"] = JsonValue.CreateNumberValue(pl2Watts);
            payload["tauSeconds"] = JsonValue.CreateNumberValue(tauSeconds);
            return SendCommandAsync("SetCpuPowerLimits", payload, cancellationToken);
        }

        public Task<GameBarIpcResponse> SetCpuBoostAsync(int boostMode, CancellationToken cancellationToken = default(CancellationToken))
        {
            JsonObject payload = new JsonObject();
            payload["boostMode"] = JsonValue.CreateNumberValue(boostMode);
            return SendCommandAsync("SetCpuBoost", payload, cancellationToken);
        }

        public Task<GameBarIpcResponse> SetGpuPowerLimitAsync(int? watts, CancellationToken cancellationToken = default(CancellationToken))
        {
            JsonObject payload = new JsonObject();
            payload["watts"] = watts.HasValue
                ? JsonValue.CreateNumberValue(watts.Value)
                : JsonValue.CreateNullValue();
            return SendCommandAsync("SetGpuPowerLimit", payload, cancellationToken);
        }

        public Task<GameBarIpcResponse> SetFanModeAsync(FanMode fanMode, int? cpuDutyPercent = null, int? gpuDutyPercent = null, CancellationToken cancellationToken = default(CancellationToken))
        {
            JsonObject payload = new JsonObject();
            payload["fanMode"] = JsonValue.CreateStringValue(fanMode.ToString());
            if (cpuDutyPercent.HasValue)
            {
                payload["cpuDutyPercent"] = JsonValue.CreateNumberValue(cpuDutyPercent.Value);
            }
            if (gpuDutyPercent.HasValue)
            {
                payload["gpuDutyPercent"] = JsonValue.CreateNumberValue(gpuDutyPercent.Value);
            }
            return SendCommandAsync("SetFanMode", payload, cancellationToken);
        }

        public Task<GameBarIpcResponse> SetMaxFanAsync(bool enabled, CancellationToken cancellationToken = default(CancellationToken))
        {
            JsonObject payload = new JsonObject();
            payload["enabled"] = JsonValue.CreateBooleanValue(enabled);
            return SendCommandAsync("SetMaxFan", payload, cancellationToken);
        }

        public Task<GameBarIpcResponse> SetOverlayVisibilityAsync(bool visible, CancellationToken cancellationToken = default(CancellationToken))
        {
            JsonObject payload = new JsonObject();
            payload["visible"] = JsonValue.CreateBooleanValue(visible);
            return SendCommandAsync("SetOverlayVisibility", payload, cancellationToken);
        }

        public Task<GameBarIpcResponse> SaveActiveGameProfileAsync(CancellationToken cancellationToken = default(CancellationToken))
        {
            return SendCommandAsync("SaveActiveGameProfile", null, cancellationToken);
        }

        public Task<GameBarIpcResponse> RestoreSavedGameProfileAsync(CancellationToken cancellationToken = default(CancellationToken))
        {
            return SendCommandAsync("RestoreSavedGameProfile", null, cancellationToken);
        }

        public Task<GameBarIpcResponse> RestoreGlobalConfigAsync(CancellationToken cancellationToken = default(CancellationToken))
        {
            return SendCommandAsync("RestoreGlobalConfig", null, cancellationToken);
        }

        private async Task<GameBarIpcResponse> SendCommandAsync(string command, JsonObject payload, CancellationToken cancellationToken)
        {
            StreamWriter writer;
            NamedPipeClientStream pipe;
            lock (_lifecycleGate)
            {
                writer = _writer;
                pipe = _pipe;
            }

            if (writer == null || pipe == null || !pipe.IsConnected)
            {
                return new GameBarIpcResponse
                {
                    Success = false,
                    ErrorCode = "Disconnected",
                    ErrorMessage = "Not connected to PreySense."
                };
            }

            string requestId = Guid.NewGuid().ToString("N");
            TaskCompletionSource<GameBarIpcResponse> tcs =
                new TaskCompletionSource<GameBarIpcResponse>(TaskCreationOptions.RunContinuationsAsynchronously);
            _pendingRequests[requestId] = tcs;

            JsonObject requestObj = new JsonObject();
            requestObj["version"] = JsonValue.CreateNumberValue(ProtocolVersion);
            requestObj["requestId"] = JsonValue.CreateStringValue(requestId);
            requestObj["command"] = JsonValue.CreateStringValue(command);
            if (payload != null)
            {
                requestObj["payload"] = payload;
            }

            string jsonLine = requestObj.Stringify();

            try
            {
                await _writeLock.WaitAsync(cancellationToken).ConfigureAwait(false);
                try
                {
                    await writer.WriteLineAsync(jsonLine).ConfigureAwait(false);
                    await writer.FlushAsync().ConfigureAwait(false);
                }
                finally
                {
                    _writeLock.Release();
                }

                using (CancellationTokenSource timeoutCts = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken))
                {
                    timeoutCts.CancelAfter(CommandTimeout);
                    using (timeoutCts.Token.Register(() => tcs.TrySetCanceled()))
                    {
                        return await tcs.Task.ConfigureAwait(false);
                    }
                }
            }
            catch (OperationCanceledException)
            {
                _pendingRequests.TryRemove(requestId, out _);
                return new GameBarIpcResponse
                {
                    Success = false,
                    RequestId = requestId,
                    ErrorCode = "Timeout",
                    ErrorMessage = "Timed out waiting for PreySense response."
                };
            }
            catch (Exception ex)
            {
                _pendingRequests.TryRemove(requestId, out _);
                HandleUnexpectedDisconnect();
                return new GameBarIpcResponse
                {
                    Success = false,
                    RequestId = requestId,
                    ErrorCode = "ConnectionError",
                    ErrorMessage = ex.Message
                };
            }
        }

        private async Task ReadLoopAsync(NamedPipeClientStream pipe, StreamReader reader, CancellationToken token)
        {
            bool unexpectedDisconnect = false;
            try
            {
                while (!token.IsCancellationRequested && pipe.IsConnected)
                {
                    string line = await reader.ReadLineAsync().ConfigureAwait(false);
                    if (line == null)
                    {
                        unexpectedDisconnect = !token.IsCancellationRequested;
                        break;
                    }

                    if (string.IsNullOrWhiteSpace(line))
                    {
                        continue;
                    }

                    ProcessIncomingLine(line);
                }
            }
            catch (ObjectDisposedException)
            {
            }
            catch (IOException)
            {
                unexpectedDisconnect = !token.IsCancellationRequested;
            }
            catch (Exception)
            {
                unexpectedDisconnect = !token.IsCancellationRequested;
            }

            if (unexpectedDisconnect)
            {
                HandleUnexpectedDisconnect();
            }
        }

        private void HandleUnexpectedDisconnect()
        {
            bool wasConnected;
            lock (_lifecycleGate)
            {
                wasConnected = _pipe != null;
            }

            if (wasConnected)
            {
                Disconnect();
                Disconnected?.Invoke(this, EventArgs.Empty);
            }
        }

        private void ProcessIncomingLine(string line)
        {
            JsonObject root;
            if (!JsonObject.TryParse(line, out root) || root == null)
            {
                return;
            }

            string msgType = GetString(root, "type");
            if (string.Equals(msgType, "response", StringComparison.OrdinalIgnoreCase))
            {
                string requestId = GetString(root, "requestId");
                if (!string.IsNullOrEmpty(requestId) &&
                    _pendingRequests.TryRemove(requestId, out TaskCompletionSource<GameBarIpcResponse> tcs))
                {
                    tcs.TrySetResult(ParseResponse(root, requestId));
                }
            }
            else if (string.Equals(msgType, "event", StringComparison.OrdinalIgnoreCase))
            {
                string eventName = GetString(root, "eventName");
                if (string.Equals(eventName, "StateChanged", StringComparison.OrdinalIgnoreCase))
                {
                    string reason = GetString(root, "reason");
                    JsonObject stateObj = GetObject(root, "state");
                    if (stateObj != null)
                    {
                        GameBarIpcStateSnapshot snapshot = ParseStateSnapshot(stateObj);
                        StateChanged?.Invoke(this, new GameBarStateChangedEventArgs(reason, snapshot));
                    }
                }
            }
        }

        private void FailAllPendingRequests(string message)
        {
            foreach (var kvp in _pendingRequests)
            {
                if (_pendingRequests.TryRemove(kvp.Key, out TaskCompletionSource<GameBarIpcResponse> tcs))
                {
                    tcs.TrySetResult(new GameBarIpcResponse
                    {
                        Success = false,
                        RequestId = kvp.Key,
                        ErrorCode = "Disconnected",
                        ErrorMessage = message
                    });
                }
            }
        }

        private static GameBarIpcResponse ParseResponse(JsonObject root, string requestId)
        {
            GameBarIpcResponse response = new GameBarIpcResponse
            {
                RequestId = requestId,
                Success = GetBool(root, "success"),
                ErrorCode = GetString(root, "errorCode"),
                ErrorMessage = GetString(root, "errorMessage")
            };

            JsonObject stateObj = GetObject(root, "state");
            if (stateObj != null)
            {
                response.State = ParseStateSnapshot(stateObj);
            }

            JsonObject capObj = GetObject(root, "capabilities");
            if (capObj != null)
            {
                response.Capabilities = ParseCapabilities(capObj);
            }

            JsonObject sessionObj = GetObject(root, "activeSession");
            if (sessionObj != null)
            {
                response.ActiveSession = ParseActiveSession(sessionObj);
            }

            return response;
        }

        private static GameBarIpcStateSnapshot ParseStateSnapshot(JsonObject obj)
        {
            GameBarIpcStateSnapshot snapshot = new GameBarIpcStateSnapshot
            {
                PerformanceMode = (byte)GetInt(obj, "performanceMode", 0x01),
                PerformanceModeName = GetString(obj, "performanceModeName") ?? "Balanced",
                IsCustomTuning = GetBool(obj, "isCustomTuning"),
                CpuPl1Watts = GetInt(obj, "cpuPl1Watts", 65),
                CpuPl2Watts = GetInt(obj, "cpuPl2Watts", 140),
                CpuTauSeconds = GetInt(obj, "cpuTauSeconds", 56),
                CpuBoostMode = GetInt(obj, "cpuBoostMode", 4),
                GpuPowerLimitWatts = GetNullableInt(obj, "gpuPowerLimitWatts"),
                FanMode = ParseFanMode(GetString(obj, "fanMode")),
                IsMaxFanEnabled = GetBool(obj, "isMaxFanEnabled"),
                ManualCpuFanDutyPercent = GetInt(obj, "manualCpuFanDutyPercent", 55),
                ManualGpuFanDutyPercent = GetInt(obj, "manualGpuFanDutyPercent", 55),
                IsOverlayVisible = GetBool(obj, "isOverlayVisible")
            };

            JsonObject sessionObj = GetObject(obj, "activeSession");
            if (sessionObj != null)
            {
                snapshot.ActiveSession = ParseActiveSession(sessionObj);
            }

            return snapshot;
        }

        private static GameBarIpcActiveSession ParseActiveSession(JsonObject obj)
        {
            return new GameBarIpcActiveSession
            {
                IsActive = GetBool(obj, "isActive"),
                GameName = GetString(obj, "gameName"),
                ProcessName = GetString(obj, "processName"),
                HasSavedProfile = GetBool(obj, "hasSavedProfile"),
                HasTemporaryOverrides = GetBool(obj, "hasTemporaryOverrides")
            };
        }

        private static GameBarIpcCapabilities ParseCapabilities(JsonObject obj)
        {
            return new GameBarIpcCapabilities
            {
                ProtocolVersion = GetInt(obj, "protocolVersion", 1),
                CpuPowerLimitsSupported = GetBool(obj, "cpuPowerLimitsSupported", true),
                CpuPl1MinWatts = GetInt(obj, "cpuPl1MinWatts", 5),
                CpuPl1MaxWatts = GetInt(obj, "cpuPl1MaxWatts", 300),
                CpuPl2MinWatts = GetInt(obj, "cpuPl2MinWatts", 5),
                CpuPl2MaxWatts = GetInt(obj, "cpuPl2MaxWatts", 300),
                CpuBoostSupported = GetBool(obj, "cpuBoostSupported", true),
                CpuBoostMinMode = GetInt(obj, "cpuBoostMinMode", 0),
                CpuBoostMaxMode = GetInt(obj, "cpuBoostMaxMode", 6),
                GpuPowerLimitSupported = GetBool(obj, "gpuPowerLimitSupported", true),
                GpuMinWatts = GetInt(obj, "gpuMinWatts", 5),
                GpuMaxWatts = GetInt(obj, "gpuMaxWatts", 175),
                FanControlSupported = GetBool(obj, "fanControlSupported", true),
                FanDutyMinPercent = GetInt(obj, "fanDutyMinPercent", 0),
                FanDutyMaxPercent = GetInt(obj, "fanDutyMaxPercent", 100),
                OverlaySupported = GetBool(obj, "overlaySupported", true),
                GameProfilesSupported = GetBool(obj, "gameProfilesSupported", true)
            };
        }

        private static FanMode ParseFanMode(string value)
        {
            if (Enum.TryParse(value, true, out FanMode parsed))
            {
                return parsed;
            }
            return FanMode.Auto;
        }

        private static string GetString(JsonObject obj, string key)
        {
            if (obj.TryGetValue(key, out IJsonValue val) && val.ValueType == JsonValueType.String)
            {
                return val.GetString();
            }
            return null;
        }

        private static bool GetBool(JsonObject obj, string key, bool defaultValue = false)
        {
            if (obj.TryGetValue(key, out IJsonValue val) && val.ValueType == JsonValueType.Boolean)
            {
                return val.GetBoolean();
            }
            return defaultValue;
        }

        private static int GetInt(JsonObject obj, string key, int defaultValue = 0)
        {
            if (obj.TryGetValue(key, out IJsonValue val) && val.ValueType == JsonValueType.Number)
            {
                return (int)Math.Round(val.GetNumber());
            }
            return defaultValue;
        }

        private static int? GetNullableInt(JsonObject obj, string key)
        {
            if (obj.TryGetValue(key, out IJsonValue val) && val.ValueType == JsonValueType.Number)
            {
                return (int)Math.Round(val.GetNumber());
            }
            return null;
        }

        private static JsonObject GetObject(JsonObject obj, string key)
        {
            if (obj.TryGetValue(key, out IJsonValue val) && val.ValueType == JsonValueType.Object)
            {
                return val.GetObject();
            }
            return null;
        }

        public void Dispose()
        {
            lock (_lifecycleGate)
            {
                if (_isDisposed)
                {
                    return;
                }
                _isDisposed = true;
            }

            Disconnect();
            _writeLock.Dispose();
        }
    }
}
