using System;
using System.Collections.Concurrent;
using System.IO;
using System.IO.Pipes;
using System.Security.AccessControl;
using System.Security.Principal;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using PreySense.Core.Ipc;

namespace PreySense.Frontend.Services;

/// <summary>
/// Asynchronous, event-driven Named Pipe IPC server for Xbox Game Bar communication.
/// Configures PipeSecurity so sandboxed UWP AppContainer clients (S-1-15-2-1) can connect
/// to an elevated PreySense.exe host process.
/// </summary>
public sealed class GameBarIpcServer : IDisposable
{
    private static readonly SecurityIdentifier AllApplicationPackagesSid = new("S-1-15-2-1");
    private static readonly UTF8Encoding Utf8NoBom = new(encoderShouldEmitUTF8Identifier: false);

    private readonly IGameBarIpcBackend _backend;
    private readonly string _pipeName;
    private readonly SemaphoreSlim _commandGate = new(1, 1);
    private readonly ConcurrentDictionary<Guid, ClientConnection> _clients = new();
    private readonly object _lifecycleGate = new();

    private CancellationTokenSource? _cts;
    private Task? _acceptLoopTask;
    private bool _running;
    private bool _disposed;

    public GameBarIpcServer(IGameBarIpcBackend backend)
        : this(backend, GameBarIpcProtocol.PipeName)
    {
    }

    internal GameBarIpcServer(IGameBarIpcBackend backend, string pipeName)
    {
        _backend = backend ?? throw new ArgumentNullException(nameof(backend));
        if (string.IsNullOrWhiteSpace(pipeName))
            throw new ArgumentException("Pipe name cannot be empty.", nameof(pipeName));
        _pipeName = pipeName;
    }

    public string PipeName => _pipeName;
    public bool IsRunning
    {
        get
        {
            lock (_lifecycleGate)
                return _running;
        }
    }

    public int ConnectedClientCount => _clients.Count;

    /// <summary>
    /// Creates the Named Pipe ACL allowing elevated Administrators, the current user,
    /// and AppContainer UWP packages (ALL APPLICATION PACKAGES, S-1-15-2-1) to connect.
    /// </summary>
    internal static PipeSecurity CreatePipeSecurity()
    {
        var security = new PipeSecurity();

        security.AddAccessRule(new PipeAccessRule(
            new SecurityIdentifier(WellKnownSidType.BuiltinAdministratorsSid, null),
            PipeAccessRights.FullControl,
            AccessControlType.Allow));

        using (var identity = WindowsIdentity.GetCurrent())
        {
            if (identity.User is { } currentUser)
            {
                security.AddAccessRule(new PipeAccessRule(
                    currentUser,
                    PipeAccessRights.FullControl,
                    AccessControlType.Allow));
            }
        }

        security.AddAccessRule(new PipeAccessRule(
            AllApplicationPackagesSid,
            PipeAccessRights.ReadWrite | PipeAccessRights.CreateNewInstance,
            AccessControlType.Allow));

        return security;
    }

    public void Start()
    {
        lock (_lifecycleGate)
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            if (_running)
                return;

            _cts = new CancellationTokenSource();
            _running = true;
            _backend.StateChanged += OnBackendStateChanged;
            _acceptLoopTask = Task.Run(() => AcceptLoopAsync(_cts.Token));
        }
    }

    public void Stop()
    {
        CancellationTokenSource? cts;
        Task? acceptTask;

        lock (_lifecycleGate)
        {
            if (!_running)
                return;

            _running = false;
            _backend.StateChanged -= OnBackendStateChanged;
            cts = _cts;
            _cts = null;
            acceptTask = _acceptLoopTask;
            _acceptLoopTask = null;
        }

        try
        {
            cts?.Cancel();
        }
        catch (ObjectDisposedException)
        {
        }

        foreach (var kvp in _clients)
        {
            if (_clients.TryRemove(kvp.Key, out var client))
                client.Dispose();
        }

        if (acceptTask is not null)
        {
            try
            {
                acceptTask.Wait(TimeSpan.FromSeconds(2));
            }
            catch (AggregateException)
            {
            }
        }

        cts?.Dispose();
    }

    public void Dispose()
    {
        lock (_lifecycleGate)
        {
            if (_disposed)
                return;
            _disposed = true;
        }

        Stop();
        _commandGate.Dispose();
    }

    private async Task AcceptLoopAsync(CancellationToken ct)
    {
        while (!ct.IsCancellationRequested)
        {
            NamedPipeServerStream? pipeServer = null;
            try
            {
                pipeServer = NamedPipeServerStreamAcl.Create(
                    _pipeName,
                    PipeDirection.InOut,
                    NamedPipeServerStream.MaxAllowedServerInstances,
                    PipeTransmissionMode.Byte,
                    PipeOptions.Asynchronous,
                    inBufferSize: 0,
                    outBufferSize: 0,
                    CreatePipeSecurity());

                await pipeServer.WaitForConnectionAsync(ct).ConfigureAwait(false);

                var connection = new ClientConnection(pipeServer);
                pipeServer = null; // Ownership transferred to ClientConnection.

                _clients[connection.Id] = connection;
                _ = Task.Run(() => HandleClientAsync(connection, ct), CancellationToken.None);
            }
            catch (OperationCanceledException)
            {
                pipeServer?.Dispose();
                break;
            }
            catch (Exception ex)
            {
                pipeServer?.Dispose();
                AppLogger.Error($"GameBarIpcServer accept error: {ex.Message}");
                if (ct.IsCancellationRequested)
                    break;
            }
        }
    }

    private async Task HandleClientAsync(ClientConnection connection, CancellationToken ct)
    {
        try
        {
            while (!ct.IsCancellationRequested && connection.IsConnected)
            {
                string? line = await connection.Reader.ReadLineAsync(ct).ConfigureAwait(false);
                if (line is null)
                    break;

                if (string.IsNullOrWhiteSpace(line))
                    continue;

                GameBarCommandResponse response = await ProcessRequestLineAsync(line, ct).ConfigureAwait(false);
                string responseLine = GameBarIpcProtocol.SerializeLine(response);

                if (!await connection.TryWriteLineAsync(responseLine, ct).ConfigureAwait(false))
                    break;
            }
        }
        catch (OperationCanceledException)
        {
        }
        catch (IOException)
        {
        }
        catch (ObjectDisposedException)
        {
        }
        catch (Exception ex)
        {
            AppLogger.Error($"GameBarIpcServer client error: {ex.Message}");
        }
        finally
        {
            if (_clients.TryRemove(connection.Id, out var removed))
                removed.Dispose();
            else
                connection.Dispose();
        }
    }

    private async Task<GameBarCommandResponse> ProcessRequestLineAsync(string line, CancellationToken ct)
    {
        if (!GameBarIpcProtocol.TryDeserializeRequest(line, out var request, out var errorCode, out var errorMessage))
        {
            return GameBarCommandResponse.Fail(
                request?.RequestId ?? string.Empty,
                errorCode ?? GameBarIpcErrorCodes.InvalidRequest,
                errorMessage ?? "Invalid request.");
        }

        GameBarIpcProtocol.TryParseAllowlistedCommand(request!.Command, out var command);

        await _commandGate.WaitAsync(ct).ConfigureAwait(false);
        try
        {
            return await ExecuteCommandAsync(request, command, ct).ConfigureAwait(false);
        }
        catch (OperationCanceledException)
        {
            throw;
        }
        catch (NotSupportedException ex)
        {
            return GameBarCommandResponse.Fail(request.RequestId, GameBarIpcErrorCodes.NotSupported, ex.Message);
        }
        catch (ArgumentOutOfRangeException ex)
        {
            return GameBarCommandResponse.Fail(request.RequestId, GameBarIpcErrorCodes.ValidationFailed, ex.Message);
        }
        catch (Exception ex)
        {
            return GameBarCommandResponse.Fail(request.RequestId, GameBarIpcErrorCodes.ExecutionFailed, ex.Message);
        }
        finally
        {
            _commandGate.Release();
        }
    }

    private async Task<GameBarCommandResponse> ExecuteCommandAsync(
        GameBarCommandRequest request,
        GameBarIpcCommand command,
        CancellationToken ct)
    {
        switch (command)
        {
            case GameBarIpcCommand.GetStateSnapshot:
                return GameBarCommandResponse.Ok(
                    request.RequestId,
                    state: await _backend.GetStateSnapshotAsync(ct).ConfigureAwait(false));

            case GameBarIpcCommand.GetCapabilities:
                return GameBarCommandResponse.Ok(
                    request.RequestId,
                    capabilities: await _backend.GetCapabilitiesAsync(ct).ConfigureAwait(false));

            case GameBarIpcCommand.GetActiveSession:
                return GameBarCommandResponse.Ok(
                    request.RequestId,
                    activeSession: await _backend.GetActiveSessionAsync(ct).ConfigureAwait(false));

            case GameBarIpcCommand.SetPerformanceMode:
            {
                if (!GameBarIpcProtocol.TryDeserializePayload<SetPerformanceModePayload>(request, out var payload, out var err))
                    return GameBarCommandResponse.Fail(request.RequestId, GameBarIpcErrorCodes.ValidationFailed, err!);
                if (!GameBarIpcProtocol.ValidatePerformanceMode(payload!.Mode, out err))
                    return GameBarCommandResponse.Fail(request.RequestId, GameBarIpcErrorCodes.ValidationFailed, err!);

                var state = await _backend.SetPerformanceModeAsync(payload.Mode, ct).ConfigureAwait(false);
                return GameBarCommandResponse.Ok(request.RequestId, state: state);
            }

            case GameBarIpcCommand.SetCpuPowerLimits:
            {
                if (!GameBarIpcProtocol.TryDeserializePayload<SetCpuPowerLimitsPayload>(request, out var payload, out var err))
                    return GameBarCommandResponse.Fail(request.RequestId, GameBarIpcErrorCodes.ValidationFailed, err!);
                if (!GameBarIpcProtocol.ValidateCpuPowerLimits(payload!.Pl1Watts, payload.Pl2Watts, payload.TauSeconds, out err))
                    return GameBarCommandResponse.Fail(request.RequestId, GameBarIpcErrorCodes.ValidationFailed, err!);

                var state = await _backend.SetCpuPowerLimitsAsync(payload.Pl1Watts, payload.Pl2Watts, payload.TauSeconds, ct).ConfigureAwait(false);
                return GameBarCommandResponse.Ok(request.RequestId, state: state);
            }

            case GameBarIpcCommand.SetCpuBoost:
            {
                if (!GameBarIpcProtocol.TryDeserializePayload<SetCpuBoostPayload>(request, out var payload, out var err))
                    return GameBarCommandResponse.Fail(request.RequestId, GameBarIpcErrorCodes.ValidationFailed, err!);
                if (!GameBarIpcProtocol.ValidateCpuBoost(payload!.BoostMode, out err))
                    return GameBarCommandResponse.Fail(request.RequestId, GameBarIpcErrorCodes.ValidationFailed, err!);

                var state = await _backend.SetCpuBoostAsync(payload.BoostMode, ct).ConfigureAwait(false);
                return GameBarCommandResponse.Ok(request.RequestId, state: state);
            }

            case GameBarIpcCommand.SetGpuPowerLimit:
            {
                if (!GameBarIpcProtocol.TryDeserializePayload<SetGpuPowerLimitPayload>(request, out var payload, out var err))
                    return GameBarCommandResponse.Fail(request.RequestId, GameBarIpcErrorCodes.ValidationFailed, err!);

                var caps = await _backend.GetCapabilitiesAsync(ct).ConfigureAwait(false);
                if (!GameBarIpcProtocol.ValidateGpuPowerLimit(payload!.Watts, caps.GpuMaxWatts, out err))
                    return GameBarCommandResponse.Fail(request.RequestId, GameBarIpcErrorCodes.ValidationFailed, err!);

                var state = await _backend.SetGpuPowerLimitAsync(payload.Watts, ct).ConfigureAwait(false);
                return GameBarCommandResponse.Ok(request.RequestId, state: state);
            }

            case GameBarIpcCommand.SetFanMode:
            {
                if (!GameBarIpcProtocol.TryDeserializePayload<SetFanModePayload>(request, out var payload, out var err))
                    return GameBarCommandResponse.Fail(request.RequestId, GameBarIpcErrorCodes.ValidationFailed, err!);
                if (!GameBarIpcProtocol.ValidateFanMode(payload!.FanMode, payload.CpuDutyPercent, payload.GpuDutyPercent, out err))
                    return GameBarCommandResponse.Fail(request.RequestId, GameBarIpcErrorCodes.ValidationFailed, err!);

                var state = await _backend.SetFanModeAsync(payload.FanMode, payload.CpuDutyPercent, payload.GpuDutyPercent, ct).ConfigureAwait(false);
                return GameBarCommandResponse.Ok(request.RequestId, state: state);
            }

            case GameBarIpcCommand.SetMaxFan:
            {
                if (!GameBarIpcProtocol.TryDeserializePayload<SetMaxFanPayload>(request, out var payload, out var err))
                    return GameBarCommandResponse.Fail(request.RequestId, GameBarIpcErrorCodes.ValidationFailed, err!);

                var state = await _backend.SetMaxFanAsync(payload!.Enabled, ct).ConfigureAwait(false);
                return GameBarCommandResponse.Ok(request.RequestId, state: state);
            }

            case GameBarIpcCommand.SetOverlayVisibility:
            {
                if (!GameBarIpcProtocol.TryDeserializePayload<SetOverlayVisibilityPayload>(request, out var payload, out var err))
                    return GameBarCommandResponse.Fail(request.RequestId, GameBarIpcErrorCodes.ValidationFailed, err!);

                var state = await _backend.SetOverlayVisibilityAsync(payload!.Visible, ct).ConfigureAwait(false);
                return GameBarCommandResponse.Ok(request.RequestId, state: state);
            }

            case GameBarIpcCommand.SaveActiveGameProfile:
                return GameBarCommandResponse.Ok(
                    request.RequestId,
                    state: await _backend.SaveActiveGameProfileAsync(ct).ConfigureAwait(false));

            case GameBarIpcCommand.RestoreSavedGameProfile:
                return GameBarCommandResponse.Ok(
                    request.RequestId,
                    state: await _backend.RestoreSavedGameProfileAsync(ct).ConfigureAwait(false));

            case GameBarIpcCommand.RestoreGlobalConfig:
                return GameBarCommandResponse.Ok(
                    request.RequestId,
                    state: await _backend.RestoreGlobalConfigAsync(ct).ConfigureAwait(false));

            default:
                return GameBarCommandResponse.Fail(
                    request.RequestId,
                    GameBarIpcErrorCodes.UnknownCommand,
                    $"Unsupported command '{request.Command}'.");
        }
    }

    private void OnBackendStateChanged(object? sender, GameBarStateChangedEvent evt)
    {
        if (!IsRunning || _clients.IsEmpty)
            return;

        string eventLine = GameBarIpcProtocol.SerializeLine(evt);
        CancellationToken ct = _cts?.Token ?? CancellationToken.None;
        _ = Task.Run(() => BroadcastEventAsync(eventLine, ct), CancellationToken.None);
    }

    private async Task BroadcastEventAsync(string eventLine, CancellationToken ct)
    {
        foreach (var kvp in _clients)
        {
            if (ct.IsCancellationRequested)
                break;

            ClientConnection client = kvp.Value;
            if (!await client.TryWriteLineAsync(eventLine, ct).ConfigureAwait(false))
            {
                if (_clients.TryRemove(kvp.Key, out var removed))
                    removed.Dispose();
            }
        }
    }

    private sealed class ClientConnection : IDisposable
    {
        private readonly NamedPipeServerStream _pipe;
        private readonly SemaphoreSlim _writeGate = new(1, 1);
        private int _disposed;

        public ClientConnection(NamedPipeServerStream pipe)
        {
            _pipe = pipe;
            Reader = new StreamReader(_pipe, Utf8NoBom, detectEncodingFromByteOrderMarks: false, bufferSize: 4096, leaveOpen: true);
            Writer = new StreamWriter(_pipe, Utf8NoBom, bufferSize: 4096, leaveOpen: true)
            {
                AutoFlush = true
            };
        }

        public Guid Id { get; } = Guid.NewGuid();
        public StreamReader Reader { get; }
        public StreamWriter Writer { get; }
        public bool IsConnected => Volatile.Read(ref _disposed) == 0 && _pipe.IsConnected;

        public async Task<bool> TryWriteLineAsync(string line, CancellationToken ct)
        {
            if (Volatile.Read(ref _disposed) != 0)
                return false;

            await _writeGate.WaitAsync(ct).ConfigureAwait(false);
            try
            {
                if (Volatile.Read(ref _disposed) != 0 || !_pipe.IsConnected)
                    return false;

                await Writer.WriteLineAsync(line.AsMemory(), ct).ConfigureAwait(false);
                return true;
            }
            catch (IOException)
            {
                return false;
            }
            catch (ObjectDisposedException)
            {
                return false;
            }
            finally
            {
                _writeGate.Release();
            }
        }

        public void Dispose()
        {
            if (Interlocked.Exchange(ref _disposed, 1) != 0)
                return;

            try { Reader.Dispose(); } catch { }
            try { Writer.Dispose(); } catch { }
            try { _pipe.Dispose(); } catch { }
            _writeGate.Dispose();
        }
    }
}
