using System;
using System.Collections.Generic;
using System.IO;
using System.IO.Pipes;
using System.Linq;
using System.Security.AccessControl;
using System.Security.Principal;
using System.Text;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;
using PreySense.Core.Ipc;
using PreySense.Frontend.Services;
using PreySense.Mode;

namespace PreySense.Tests.Ipc;

[TestClass]
public class GameBarIpcServerTests
{
    private static readonly UTF8Encoding Utf8NoBom = new(encoderShouldEmitUTF8Identifier: false);

    [TestMethod]
    public void PipeSecurityGrantsAccessToAdministratorsCurrentUserAndAllApplicationPackages()
    {
        PipeSecurity security = GameBarIpcServer.CreatePipeSecurity();
        var rules = security.GetAccessRules(includeExplicit: true, includeInherited: false, typeof(SecurityIdentifier))
            .Cast<PipeAccessRule>()
            .ToList();

        var adminSid = new SecurityIdentifier(WellKnownSidType.BuiltinAdministratorsSid, null);
        var appPackagesSid = new SecurityIdentifier("S-1-15-2-1");

        Assert.IsTrue(rules.Any(r =>
            r.IdentityReference.Equals(adminSid)
            && r.AccessControlType == AccessControlType.Allow
            && r.PipeAccessRights.HasFlag(PipeAccessRights.FullControl)));

        using var identity = WindowsIdentity.GetCurrent();
        if (identity.User is { } currentUser)
        {
            Assert.IsTrue(rules.Any(r =>
                r.IdentityReference.Equals(currentUser)
                && r.AccessControlType == AccessControlType.Allow
                && r.PipeAccessRights.HasFlag(PipeAccessRights.FullControl)));
        }

        Assert.IsTrue(rules.Any(r =>
            r.IdentityReference.Equals(appPackagesSid)
            && r.AccessControlType == AccessControlType.Allow
            && r.PipeAccessRights.HasFlag(PipeAccessRights.ReadWrite)
            && r.PipeAccessRights.HasFlag(PipeAccessRights.CreateNewInstance)));
    }

    [TestMethod]
    public async Task NamedPipeRoundtripHandlesCommandsValidationAndStateChangedEvents()
    {
        string pipeName = $"PreySense.GameBar.Ipc.Test.{Guid.NewGuid():N}";
        var backend = new FakeGameBarIpcBackend();
        using var server = new GameBarIpcServer(backend, pipeName);

        server.Start();
        Assert.IsTrue(server.IsRunning);

        using var cts = new CancellationTokenSource(TimeSpan.FromSeconds(10));
        using var client = new NamedPipeClientStream(".", pipeName, PipeDirection.InOut, PipeOptions.Asynchronous);
        await client.ConnectAsync(cts.Token);

        using var reader = new StreamReader(client, Utf8NoBom, detectEncodingFromByteOrderMarks: false, bufferSize: 4096, leaveOpen: true);
        using var writer = new StreamWriter(client, Utf8NoBom, bufferSize: 4096, leaveOpen: true) { AutoFlush = true };

        // 1. GetCapabilities
        var capsResponse = await SendAsync(writer, reader, GameBarIpcProtocol.CreateRequest(GameBarIpcCommand.GetCapabilities, "c1"), cts.Token);
        Assert.IsTrue(capsResponse.Success);
        Assert.AreEqual("c1", capsResponse.RequestId);
        Assert.IsNotNull(capsResponse.Capabilities);
        Assert.AreEqual(175, capsResponse.Capabilities.GpuMaxWatts);

        // 2. GetStateSnapshot
        var stateResponse = await SendAsync(writer, reader, GameBarIpcProtocol.CreateRequest(GameBarIpcCommand.GetStateSnapshot, "c2"), cts.Token);
        Assert.IsTrue(stateResponse.Success);
        Assert.AreEqual((byte)0x01, stateResponse.State?.PerformanceMode);

        // 3. SetPerformanceMode (valid)
        var modeResponse = await SendAsync(writer, reader,
            GameBarIpcProtocol.CreateRequest(GameBarIpcCommand.SetPerformanceMode, new SetPerformanceModePayload(0x04), "c3"), cts.Token);
        Assert.IsTrue(modeResponse.Success);
        Assert.AreEqual((byte)0x04, modeResponse.State?.PerformanceMode);
        Assert.AreEqual("Performance", modeResponse.State?.PerformanceModeName);

        // 4. SetCpuPowerLimits (invalid PL2 < PL1 rejected)
        var badCpuResponse = await SendAsync(writer, reader,
            GameBarIpcProtocol.CreateRequest(GameBarIpcCommand.SetCpuPowerLimits, new SetCpuPowerLimitsPayload(100, 80, 56), "c4"), cts.Token);
        Assert.IsFalse(badCpuResponse.Success);
        Assert.AreEqual("c4", badCpuResponse.RequestId);
        Assert.AreEqual(GameBarIpcErrorCodes.ValidationFailed, badCpuResponse.ErrorCode);

        // 5. Unknown command rejected
        await writer.WriteLineAsync("""{"version":1,"requestId":"c5","command":"FormatDrive"}""".AsMemory(), cts.Token);
        string? unknownLine = await reader.ReadLineAsync(cts.Token);
        var unknownResponse = JsonSerializer.Deserialize<GameBarCommandResponse>(unknownLine!, GameBarIpcProtocol.JsonOptions);
        Assert.IsNotNull(unknownResponse);
        Assert.IsFalse(unknownResponse.Success);
        Assert.AreEqual("c5", unknownResponse.RequestId);
        Assert.AreEqual(GameBarIpcErrorCodes.UnknownCommand, unknownResponse.ErrorCode);

        // 6. Push StateChanged event from backend
        backend.RaiseStateChanged("ExternalModeSwitch");
        string? eventLine = await reader.ReadLineAsync(cts.Token);
        Assert.IsNotNull(eventLine);
        var pushedEvent = JsonSerializer.Deserialize<GameBarStateChangedEvent>(eventLine, GameBarIpcProtocol.JsonOptions);
        Assert.IsNotNull(pushedEvent);
        Assert.AreEqual(GameBarIpcProtocol.MessageTypeEvent, pushedEvent.Type);
        Assert.AreEqual(GameBarIpcProtocol.EventNameStateChanged, pushedEvent.EventName);
        Assert.AreEqual("ExternalModeSwitch", pushedEvent.Reason);

        server.Stop();
        Assert.IsFalse(server.IsRunning);
    }

    private static async Task<GameBarCommandResponse> SendAsync(
        StreamWriter writer,
        StreamReader reader,
        GameBarCommandRequest request,
        CancellationToken ct)
    {
        await writer.WriteLineAsync(GameBarIpcProtocol.SerializeLine(request).AsMemory(), ct);
        string? line = await reader.ReadLineAsync(ct);
        Assert.IsNotNull(line, "Expected response line from IPC server.");
        var response = JsonSerializer.Deserialize<GameBarCommandResponse>(line, GameBarIpcProtocol.JsonOptions);
        Assert.IsNotNull(response);
        return response;
    }

    private sealed class FakeGameBarIpcBackend : IGameBarIpcBackend
    {
        private GameBarStateSnapshot _state = new()
        {
            PerformanceMode = 0x01,
            PerformanceModeName = "Balanced",
            CpuPl1Watts = 65,
            CpuPl2Watts = 140,
            CpuTauSeconds = 56,
            CpuBoostMode = 1,
            GpuPowerLimitWatts = 140,
            FanMode = FanControlMode.Auto,
            ActiveSession = new GameBarActiveSession
            {
                IsActive = true,
                GameName = "Test Game",
                ProcessName = "TestGame.exe",
                HasSavedProfile = true
            }
        };

        private readonly GameBarCapabilities _capabilities = new()
        {
            GpuMaxWatts = 175
        };

        public event EventHandler<GameBarStateChangedEvent>? StateChanged;

        public Task<GameBarStateSnapshot> GetStateSnapshotAsync(CancellationToken cancellationToken) => Task.FromResult(_state);
        public Task<GameBarCapabilities> GetCapabilitiesAsync(CancellationToken cancellationToken) => Task.FromResult(_capabilities);
        public Task<GameBarActiveSession> GetActiveSessionAsync(CancellationToken cancellationToken) => Task.FromResult(_state.ActiveSession);

        public Task<GameBarStateSnapshot> SetPerformanceModeAsync(byte mode, CancellationToken cancellationToken)
        {
            _state = _state with
            {
                PerformanceMode = mode,
                PerformanceModeName = ProfileManager.ModeToProfileName(mode)
            };
            return Task.FromResult(_state);
        }

        public Task<GameBarStateSnapshot> SetCpuPowerLimitsAsync(int pl1Watts, int pl2Watts, int tauSeconds, CancellationToken cancellationToken)
        {
            _state = _state with
            {
                CpuPl1Watts = pl1Watts,
                CpuPl2Watts = pl2Watts,
                CpuTauSeconds = tauSeconds,
                IsCustomTuning = true
            };
            return Task.FromResult(_state);
        }

        public Task<GameBarStateSnapshot> SetCpuBoostAsync(int boostMode, CancellationToken cancellationToken)
        {
            _state = _state with { CpuBoostMode = boostMode };
            return Task.FromResult(_state);
        }

        public Task<GameBarStateSnapshot> SetGpuPowerLimitAsync(int? watts, CancellationToken cancellationToken)
        {
            _state = _state with { GpuPowerLimitWatts = watts };
            return Task.FromResult(_state);
        }

        public Task<GameBarStateSnapshot> SetFanModeAsync(FanControlMode fanMode, int? cpuDutyPercent, int? gpuDutyPercent, CancellationToken cancellationToken)
        {
            _state = _state with
            {
                FanMode = fanMode,
                IsMaxFanEnabled = fanMode == FanControlMode.Max,
                ManualCpuFanDutyPercent = cpuDutyPercent ?? _state.ManualCpuFanDutyPercent,
                ManualGpuFanDutyPercent = gpuDutyPercent ?? _state.ManualGpuFanDutyPercent
            };
            return Task.FromResult(_state);
        }

        public Task<GameBarStateSnapshot> SetMaxFanAsync(bool enabled, CancellationToken cancellationToken)
        {
            _state = _state with
            {
                IsMaxFanEnabled = enabled,
                FanMode = enabled ? FanControlMode.Max : FanControlMode.Auto
            };
            return Task.FromResult(_state);
        }

        public Task<GameBarStateSnapshot> SetOverlayVisibilityAsync(bool visible, CancellationToken cancellationToken)
        {
            _state = _state with { IsOverlayVisible = visible };
            return Task.FromResult(_state);
        }

        public Task<GameBarStateSnapshot> SaveActiveGameProfileAsync(CancellationToken cancellationToken)
        {
            _state = _state with
            {
                ActiveSession = _state.ActiveSession with { HasSavedProfile = true, HasTemporaryOverrides = false }
            };
            return Task.FromResult(_state);
        }

        public Task<GameBarStateSnapshot> RestoreSavedGameProfileAsync(CancellationToken cancellationToken) => Task.FromResult(_state);
        public Task<GameBarStateSnapshot> RestoreGlobalConfigAsync(CancellationToken cancellationToken) => Task.FromResult(_state);

        public void RaiseStateChanged(string reason) =>
            StateChanged?.Invoke(this, new GameBarStateChangedEvent { Reason = reason, State = _state });
    }
}
