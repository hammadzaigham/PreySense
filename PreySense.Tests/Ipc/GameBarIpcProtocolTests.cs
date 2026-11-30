using System;
using System.Linq;
using PreySense.Core.Ipc;
using PreySense.Mode;

namespace PreySense.Tests.Ipc;

[TestClass]
public class GameBarIpcProtocolTests
{
    [TestMethod]
    public void ConstantsAndAllowlistMatchSpecification()
    {
        int version = GameBarIpcProtocol.ProtocolVersion;
        string pipeName = GameBarIpcProtocol.PipeName;
        string fullPath = GameBarIpcProtocol.FullPipePath;
        Assert.AreEqual(1, version);
        Assert.AreEqual("PreySense.GameBar.Ipc", pipeName);
        Assert.AreEqual(@"\\.\pipe\PreySense.GameBar.Ipc", fullPath);

        string[] expectedCommands =
        [
            "GetStateSnapshot",
            "GetCapabilities",
            "GetActiveSession",
            "SetPerformanceMode",
            "SetCpuPowerLimits",
            "SetCpuBoost",
            "SetGpuPowerLimit",
            "SetFanMode",
            "SetMaxFan",
            "SetOverlayVisibility",
            "SaveActiveGameProfile",
            "RestoreSavedGameProfile",
            "RestoreGlobalConfig"
        ];

        var allowlisted = GameBarIpcProtocol.GetAllowlistedCommandNames();
        Assert.HasCount(expectedCommands.Length, allowlisted);
        foreach (string cmd in expectedCommands)
        {
            Assert.IsTrue(allowlisted.Contains(cmd), $"Missing allowlisted command: {cmd}");
            Assert.IsTrue(GameBarIpcProtocol.TryParseAllowlistedCommand(cmd, out _));
        }
    }

    [TestMethod]
    public void RejectsUnknownAndNumericCommands()
    {
        Assert.IsFalse(GameBarIpcProtocol.TryParseAllowlistedCommand("ExecuteShell", out _));
        Assert.IsFalse(GameBarIpcProtocol.TryParseAllowlistedCommand("0", out _));
        Assert.IsFalse(GameBarIpcProtocol.TryParseAllowlistedCommand("999", out _));
        Assert.IsFalse(GameBarIpcProtocol.TryParseAllowlistedCommand("", out _));
        Assert.IsFalse(GameBarIpcProtocol.TryParseAllowlistedCommand(null, out _));
    }

    [TestMethod]
    public void RequestDeserializationValidatesVersionRequestIdAndAllowlist()
    {
        var validRequest = GameBarIpcProtocol.CreateRequest(
            GameBarIpcCommand.SetPerformanceMode,
            new SetPerformanceModePayload(0x04),
            requestId: "req-1");
        string json = GameBarIpcProtocol.SerializeLine(validRequest);

        Assert.IsTrue(GameBarIpcProtocol.TryDeserializeRequest(json, out var parsed, out var errCode, out _));
        Assert.IsNotNull(parsed);
        Assert.IsNull(errCode);
        Assert.AreEqual("req-1", parsed.RequestId);
        Assert.IsTrue(GameBarIpcProtocol.TryDeserializePayload<SetPerformanceModePayload>(parsed, out var payload, out _));
        Assert.AreEqual((byte)0x04, payload!.Mode);

        string wrongVersionJson = """{"version":2,"requestId":"req-2","command":"GetStateSnapshot"}""";
        Assert.IsFalse(GameBarIpcProtocol.TryDeserializeRequest(wrongVersionJson, out _, out errCode, out _));
        Assert.AreEqual(GameBarIpcErrorCodes.UnsupportedVersion, errCode);

        string unknownCmdJson = """{"version":1,"requestId":"req-3","command":"RunArbitraryCode"}""";
        Assert.IsFalse(GameBarIpcProtocol.TryDeserializeRequest(unknownCmdJson, out _, out errCode, out _));
        Assert.AreEqual(GameBarIpcErrorCodes.UnknownCommand, errCode);

        string missingReqIdJson = """{"version":1,"requestId":"","command":"GetStateSnapshot"}""";
        Assert.IsFalse(GameBarIpcProtocol.TryDeserializeRequest(missingReqIdJson, out _, out errCode, out _));
        Assert.AreEqual(GameBarIpcErrorCodes.InvalidRequest, errCode);
    }

    [TestMethod]
    public void ValidatesHardwareInputRanges()
    {
        Assert.IsTrue(GameBarIpcProtocol.ValidatePerformanceMode(0x06, out _));
        Assert.IsTrue(GameBarIpcProtocol.ValidatePerformanceMode(0x05, out _));
        Assert.IsFalse(GameBarIpcProtocol.ValidatePerformanceMode(0x02, out _));

        Assert.IsTrue(GameBarIpcProtocol.ValidateCpuPowerLimits(65, 140, 56, out _));
        Assert.IsFalse(GameBarIpcProtocol.ValidateCpuPowerLimits(4, 140, 56, out _));
        Assert.IsFalse(GameBarIpcProtocol.ValidateCpuPowerLimits(150, 140, 56, out _));
        Assert.IsFalse(GameBarIpcProtocol.ValidateCpuPowerLimits(65, 301, 56, out _));
        Assert.IsFalse(GameBarIpcProtocol.ValidateCpuPowerLimits(65, 140, 450, out _));

        Assert.IsTrue(GameBarIpcProtocol.ValidateCpuBoost(0, out _));
        Assert.IsTrue(GameBarIpcProtocol.ValidateCpuBoost(6, out _));
        Assert.IsFalse(GameBarIpcProtocol.ValidateCpuBoost(-1, out _));
        Assert.IsFalse(GameBarIpcProtocol.ValidateCpuBoost(7, out _));

        Assert.IsTrue(GameBarIpcProtocol.ValidateGpuPowerLimit(null, 175, out _));
        Assert.IsTrue(GameBarIpcProtocol.ValidateGpuPowerLimit(140, 175, out _));
        Assert.IsFalse(GameBarIpcProtocol.ValidateGpuPowerLimit(4, 175, out _));
        Assert.IsFalse(GameBarIpcProtocol.ValidateGpuPowerLimit(180, 175, out _));

        Assert.IsTrue(GameBarIpcProtocol.ValidateFanMode(FanControlMode.Custom, 60, 75, out _));
        Assert.IsFalse(GameBarIpcProtocol.ValidateFanMode((FanControlMode)99, null, null, out _));
        Assert.IsFalse(GameBarIpcProtocol.ValidateFanMode(FanControlMode.Custom, 101, 50, out _));
        Assert.IsFalse(GameBarIpcProtocol.ValidateFanMode(FanControlMode.Custom, 50, -1, out _));
    }

    [TestMethod]
    public void ResponseAndStateChangedEventSerializeAsLineDelimitedJson()
    {
        var snapshot = new GameBarStateSnapshot
        {
            PerformanceMode = 0x04,
            PerformanceModeName = "Performance",
            CpuPl1Watts = 75,
            CpuPl2Watts = 140,
            CpuTauSeconds = 56,
            CpuBoostMode = 2,
            GpuPowerLimitWatts = 150,
            FanMode = FanControlMode.Auto,
            IsOverlayVisible = true,
            ActiveSession = new GameBarActiveSession
            {
                IsActive = true,
                GameName = "Cyberpunk 2077",
                ProcessName = "Cyberpunk2077.exe",
                HasSavedProfile = true
            }
        };

        var response = GameBarCommandResponse.Ok("req-10", state: snapshot);
        string responseJson = GameBarIpcProtocol.SerializeLine(response);
        Assert.DoesNotContain("\n", responseJson);
        var decodedResponse = System.Text.Json.JsonSerializer.Deserialize<GameBarCommandResponse>(responseJson, GameBarIpcProtocol.JsonOptions);
        Assert.IsNotNull(decodedResponse);
        Assert.IsTrue(decodedResponse.Success);
        Assert.AreEqual("req-10", decodedResponse.RequestId);
        Assert.AreEqual("Cyberpunk 2077", decodedResponse.State?.ActiveSession.GameName);

        var evt = new GameBarStateChangedEvent
        {
            Reason = "ModeChanged",
            State = snapshot
        };
        string evtJson = GameBarIpcProtocol.SerializeLine(evt);
        Assert.DoesNotContain("\n", evtJson);
        var decodedEvt = System.Text.Json.JsonSerializer.Deserialize<GameBarStateChangedEvent>(evtJson, GameBarIpcProtocol.JsonOptions);
        Assert.IsNotNull(decodedEvt);
        Assert.AreEqual(GameBarIpcProtocol.EventNameStateChanged, decodedEvt.EventName);
        Assert.AreEqual("ModeChanged", decodedEvt.Reason);
    }
}
