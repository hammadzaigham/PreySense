using System;
using System.Collections.Generic;
using System.Text.Json;
using System.Text.Json.Serialization;
using PreySense.Core.Driver;
using PreySense.Mode;

namespace PreySense.Core.Ipc;

/// <summary>
/// Strict allowlist of IPC commands supported by the PreySense Game Bar Named Pipe server.
/// </summary>
public enum GameBarIpcCommand
{
    GetStateSnapshot,
    GetCapabilities,
    GetActiveSession,
    SetPerformanceMode,
    SetCpuPowerLimits,
    SetCpuBoost,
    SetGpuPowerLimit,
    SetFanMode,
    SetMaxFan,
    SetOverlayVisibility,
    SaveActiveGameProfile,
    RestoreSavedGameProfile,
    RestoreGlobalConfig
}

/// <summary>
/// Constants, JSON serialization configuration, and input validation for the Game Bar IPC protocol.
/// </summary>
public static class GameBarIpcProtocol
{
    public const int ProtocolVersion = 1;
    public const string PipeName = "PreySense.GameBar.Ipc";
    public const string FullPipePath = @"\\.\pipe\PreySense.GameBar.Ipc";
    public const int MaxMessageBytes = 64 * 1024;

    public const string MessageTypeResponse = "response";
    public const string MessageTypeEvent = "event";
    public const string EventNameStateChanged = "StateChanged";

    public static readonly JsonSerializerOptions JsonOptions = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
        PropertyNameCaseInsensitive = true,
        DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull,
        Converters = { new JsonStringEnumConverter() }
    };

    private static readonly Dictionary<string, GameBarIpcCommand> AllowlistedCommands =
        BuildAllowlist();

    private static Dictionary<string, GameBarIpcCommand> BuildAllowlist()
    {
        var map = new Dictionary<string, GameBarIpcCommand>(StringComparer.Ordinal);
        foreach (GameBarIpcCommand cmd in Enum.GetValues<GameBarIpcCommand>())
        {
            map[cmd.ToString()] = cmd;
        }
        return map;
    }

    public static bool TryParseAllowlistedCommand(string? commandName, out GameBarIpcCommand command)
    {
        if (string.IsNullOrWhiteSpace(commandName))
        {
            command = default;
            return false;
        }

        return AllowlistedCommands.TryGetValue(commandName.Trim(), out command);
    }

    public static IReadOnlyCollection<string> GetAllowlistedCommandNames() => AllowlistedCommands.Keys;

    public static string SerializeLine<T>(T message) =>
        JsonSerializer.Serialize(message, JsonOptions);

    public static bool TryDeserializeRequest(
        string? line,
        out GameBarCommandRequest? request,
        out string? errorCode,
        out string? errorMessage)
    {
        request = null;
        errorCode = null;
        errorMessage = null;

        if (string.IsNullOrWhiteSpace(line))
        {
            errorCode = GameBarIpcErrorCodes.InvalidRequest;
            errorMessage = "Request line cannot be empty.";
            return false;
        }

        if (System.Text.Encoding.UTF8.GetByteCount(line) > MaxMessageBytes)
        {
            errorCode = GameBarIpcErrorCodes.InvalidRequest;
            errorMessage = $"Request exceeds maximum size of {MaxMessageBytes} bytes.";
            return false;
        }

        try
        {
            request = JsonSerializer.Deserialize<GameBarCommandRequest>(line, JsonOptions);
        }
        catch (JsonException ex)
        {
            errorCode = GameBarIpcErrorCodes.InvalidRequest;
            errorMessage = $"Malformed JSON request: {ex.Message}";
            return false;
        }

        if (request is null)
        {
            errorCode = GameBarIpcErrorCodes.InvalidRequest;
            errorMessage = "Request payload deserialized to null.";
            return false;
        }

        if (request.Version != ProtocolVersion)
        {
            errorCode = GameBarIpcErrorCodes.UnsupportedVersion;
            errorMessage = $"Unsupported protocol version {request.Version}. Expected {ProtocolVersion}.";
            return false;
        }

        if (string.IsNullOrWhiteSpace(request.RequestId))
        {
            errorCode = GameBarIpcErrorCodes.InvalidRequest;
            errorMessage = "RequestId is required.";
            return false;
        }

        if (!TryParseAllowlistedCommand(request.Command, out _))
        {
            errorCode = GameBarIpcErrorCodes.UnknownCommand;
            errorMessage = $"Command '{request.Command}' is not allowlisted.";
            return false;
        }

        return true;
    }

    public static bool TryDeserializePayload<TPayload>(
        GameBarCommandRequest request,
        out TPayload? payload,
        out string? errorMessage) where TPayload : class
    {
        payload = null;
        errorMessage = null;

        if (request.Payload is not JsonElement element || element.ValueKind is JsonValueKind.Null or JsonValueKind.Undefined)
        {
            errorMessage = $"Command '{request.Command}' requires a payload.";
            return false;
        }

        try
        {
            payload = element.Deserialize<TPayload>(JsonOptions);
            if (payload is null)
            {
                errorMessage = $"Command '{request.Command}' payload cannot be null.";
                return false;
            }
            return true;
        }
        catch (JsonException ex)
        {
            errorMessage = $"Invalid payload for '{request.Command}': {ex.Message}";
            return false;
        }
    }

    public static GameBarCommandRequest CreateRequest<TPayload>(
        GameBarIpcCommand command,
        TPayload payload,
        string? requestId = null) where TPayload : class => new()
    {
        Version = ProtocolVersion,
        RequestId = string.IsNullOrWhiteSpace(requestId) ? Guid.NewGuid().ToString("N") : requestId,
        Command = command.ToString(),
        Payload = JsonSerializer.SerializeToElement(payload, JsonOptions)
    };

    public static GameBarCommandRequest CreateRequest(
        GameBarIpcCommand command,
        string? requestId = null) => new()
    {
        Version = ProtocolVersion,
        RequestId = string.IsNullOrWhiteSpace(requestId) ? Guid.NewGuid().ToString("N") : requestId,
        Command = command.ToString()
    };

    public static bool ValidatePerformanceMode(byte mode, out string? error)
    {
        if (!ProfileManager.IsSupportedMode(mode))
        {
            error = $"Unsupported performance mode 0x{mode:X2}. Allowed: 0x06 (Eco), 0x00 (Quiet), 0x01 (Balanced), 0x04 (Performance), 0x05 (Turbo).";
            return false;
        }

        error = null;
        return true;
    }

    public static bool ValidateCpuPowerLimits(int pl1Watts, int pl2Watts, int tauSeconds, out string? error)
    {
        if (pl1Watts is < 5 or > 300)
        {
            error = $"CPU PL1 ({pl1Watts} W) must be between 5 W and 300 W.";
            return false;
        }

        if (pl2Watts is < 5 or > 300)
        {
            error = $"CPU PL2 ({pl2Watts} W) must be between 5 W and 300 W.";
            return false;
        }

        if (pl2Watts < pl1Watts)
        {
            error = $"CPU PL2 ({pl2Watts} W) must be greater than or equal to PL1 ({pl1Watts} W).";
            return false;
        }

        if (tauSeconds is < 0 or > CpuPowerLimitConfiguration.InfiniteTauSliderValue)
        {
            error = $"CPU Tau ({tauSeconds} s) must be between 0 and {CpuPowerLimitConfiguration.InfiniteTauSliderValue} s.";
            return false;
        }

        error = null;
        return true;
    }

    public static bool ValidateCpuBoost(int boostMode, out string? error)
    {
        if (boostMode is < 0 or > 6)
        {
            error = $"CPU boost mode ({boostMode}) must be between 0 and 6.";
            return false;
        }

        error = null;
        return true;
    }

    public static bool ValidateGpuPowerLimit(int? watts, int maxWatts, out string? error)
    {
        if (!watts.HasValue)
        {
            error = null;
            return true;
        }

        int effectiveMax = maxWatts > 0
            ? Math.Min(maxWatts, GpuPowerLimitConfiguration.MaximumPowerLimitWatts)
            : GpuPowerLimitConfiguration.MaximumPowerLimitWatts;

        if (watts.Value < 5 || watts.Value > effectiveMax)
        {
            error = $"GPU power limit ({watts.Value} W) must be between 5 W and {effectiveMax} W.";
            return false;
        }

        error = null;
        return true;
    }

    public static bool ValidateFanMode(FanControlMode fanMode, int? cpuDutyPercent, int? gpuDutyPercent, out string? error)
    {
        if (!Enum.IsDefined(fanMode))
        {
            error = $"Unsupported fan mode '{fanMode}'.";
            return false;
        }

        if (cpuDutyPercent is < 0 or > 100)
        {
            error = $"CPU fan duty ({cpuDutyPercent}%) must be between 0% and 100%.";
            return false;
        }

        if (gpuDutyPercent is < 0 or > 100)
        {
            error = $"GPU fan duty ({gpuDutyPercent}%) must be between 0% and 100%.";
            return false;
        }

        error = null;
        return true;
    }
}

public static class GameBarIpcErrorCodes
{
    public const string UnsupportedVersion = "UnsupportedVersion";
    public const string InvalidRequest = "InvalidRequest";
    public const string UnknownCommand = "UnknownCommand";
    public const string ValidationFailed = "ValidationFailed";
    public const string ExecutionFailed = "ExecutionFailed";
    public const string NotSupported = "NotSupported";
}

public sealed record GameBarCommandRequest
{
    public int Version { get; init; } = GameBarIpcProtocol.ProtocolVersion;
    public string RequestId { get; init; } = string.Empty;
    public string Command { get; init; } = string.Empty;
    public JsonElement? Payload { get; init; }
}

public sealed record GameBarCommandResponse
{
    public string Type { get; init; } = GameBarIpcProtocol.MessageTypeResponse;
    public int Version { get; init; } = GameBarIpcProtocol.ProtocolVersion;
    public string RequestId { get; init; } = string.Empty;
    public bool Success { get; init; }
    public string? ErrorCode { get; init; }
    public string? ErrorMessage { get; init; }
    public GameBarStateSnapshot? State { get; init; }
    public GameBarCapabilities? Capabilities { get; init; }
    public GameBarActiveSession? ActiveSession { get; init; }

    public static GameBarCommandResponse Ok(
        string requestId,
        GameBarStateSnapshot? state = null,
        GameBarCapabilities? capabilities = null,
        GameBarActiveSession? activeSession = null) => new()
    {
        RequestId = requestId,
        Success = true,
        State = state,
        Capabilities = capabilities,
        ActiveSession = activeSession
    };

    public static GameBarCommandResponse Fail(
        string requestId,
        string errorCode,
        string errorMessage) => new()
    {
        RequestId = requestId,
        Success = false,
        ErrorCode = errorCode,
        ErrorMessage = errorMessage
    };
}

public sealed record GameBarStateChangedEvent
{
    public string Type { get; init; } = GameBarIpcProtocol.MessageTypeEvent;
    public int Version { get; init; } = GameBarIpcProtocol.ProtocolVersion;
    public string EventName { get; init; } = GameBarIpcProtocol.EventNameStateChanged;
    public string? Reason { get; init; }
    public GameBarStateSnapshot State { get; init; } = new();
}

public sealed record GameBarActiveSession
{
    public bool IsActive { get; init; }
    public string? GameName { get; init; }
    public string? ProcessName { get; init; }
    public bool HasSavedProfile { get; init; }
    public bool HasTemporaryOverrides { get; init; }
}

public sealed record GameBarStateSnapshot
{
    public byte PerformanceMode { get; init; } = 0x01;
    public string PerformanceModeName { get; init; } = "Balanced";
    public bool IsCustomTuning { get; init; }
    public int CpuPl1Watts { get; init; }
    public int CpuPl2Watts { get; init; }
    public int CpuTauSeconds { get; init; }
    public int CpuBoostMode { get; init; }
    public int? GpuPowerLimitWatts { get; init; }
    public FanControlMode FanMode { get; init; } = FanControlMode.Auto;
    public bool IsMaxFanEnabled { get; init; }
    public int ManualCpuFanDutyPercent { get; init; }
    public int ManualGpuFanDutyPercent { get; init; }
    public bool IsOverlayVisible { get; init; }
    public GameBarActiveSession ActiveSession { get; init; } = new();
    public DateTimeOffset TimestampUtc { get; init; } = DateTimeOffset.UtcNow;
}

public sealed record GameBarCapabilities
{
    public int ProtocolVersion { get; init; } = GameBarIpcProtocol.ProtocolVersion;
    public byte[] SupportedPerformanceModes { get; init; } = [0x06, 0x00, 0x01, 0x04, 0x05];
    public bool CpuPowerLimitsSupported { get; init; } = true;
    public int CpuPl1MinWatts { get; init; } = 5;
    public int CpuPl1MaxWatts { get; init; } = 300;
    public int CpuPl2MinWatts { get; init; } = 5;
    public int CpuPl2MaxWatts { get; init; } = 300;
    public int[] SupportedTauStepsSeconds { get; init; } = CpuPowerLimitConfiguration.TauSliderSteps;
    public bool CpuBoostSupported { get; init; } = true;
    public int CpuBoostMinMode { get; init; }
    public int CpuBoostMaxMode { get; init; } = 6;
    public bool GpuPowerLimitSupported { get; init; } = true;
    public int GpuMinWatts { get; init; } = 5;
    public int GpuMaxWatts { get; init; } = GpuPowerLimitConfiguration.MaximumPowerLimitWatts;
    public bool FanControlSupported { get; init; } = true;
    public int FanDutyMinPercent { get; init; }
    public int FanDutyMaxPercent { get; init; } = 100;
    public bool OverlaySupported { get; init; } = true;
    public bool GameProfilesSupported { get; init; } = true;
}

public sealed record SetPerformanceModePayload(byte Mode);
public sealed record SetCpuPowerLimitsPayload(int Pl1Watts, int Pl2Watts, int TauSeconds);
public sealed record SetCpuBoostPayload(int BoostMode);
public sealed record SetGpuPowerLimitPayload(int? Watts);
public sealed record SetFanModePayload(FanControlMode FanMode, int? CpuDutyPercent = null, int? GpuDutyPercent = null);
public sealed record SetMaxFanPayload(bool Enabled);
public sealed record SetOverlayVisibilityPayload(bool Visible);
