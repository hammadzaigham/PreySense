using Microsoft.Win32;

namespace PreySense.Core.Hardware;

/// <summary>SMBIOS product name for model-gated hardware features.</summary>
public static class AcerModel
{
    private static readonly Lazy<string> Product = new(() => ReadBiosString("SystemProductName"), true);
    private static readonly Lazy<string> Board = new(() => ReadBiosString("BaseBoardProduct"), true);

    /// <summary>SMBIOS system product name, e.g. "Predator PHN16-73"; empty when unavailable.</summary>
    public static string ProductName => Product.Value;
    public static string BoardProduct => Board.Value;

    /// <summary>Returns whether the SMBIOS product name identifies an Acer Predator Helios Neo model.</summary>
    public static bool IsNeoModel(string? model)
    {
        if (string.IsNullOrWhiteSpace(model))
            return false;

        string trimmed = model.Trim();
        if (trimmed.StartsWith("Predator ", StringComparison.OrdinalIgnoreCase))
            trimmed = trimmed["Predator ".Length..].TrimStart();

        return trimmed.StartsWith("PHN", StringComparison.OrdinalIgnoreCase)
            || trimmed.Contains("Helios Neo", StringComparison.OrdinalIgnoreCase);
    }

    /// <summary>
    /// Returns whether the SMBIOS product name identifies a Predator Helios model with the
    /// continuous mirrored rear Dynamic Bar (PH16-72 / PH18-72), preserving PH16-71 and Helios Neo previews.
    /// </summary>
    public static bool IsContinuousHeliosLightBarModel(string? model)
    {
        if (string.IsNullOrWhiteSpace(model))
            return false;

        string trimmed = model.Trim();
        if (trimmed.StartsWith("Predator ", StringComparison.OrdinalIgnoreCase))
            trimmed = trimmed["Predator ".Length..].TrimStart();

        return trimmed.StartsWith("PH16-72", StringComparison.OrdinalIgnoreCase)
            || trimmed.StartsWith("PH18-72", StringComparison.OrdinalIgnoreCase);
    }

    /// <summary>Recognizes a platform from SMBIOS identity independently of hardware capability checks.</summary>
    internal static string? RecognizePlatform(string model, string boardProduct)
    {
        const string predatorPrefix = "Predator ";
        string modelId = model.Trim();
        if (modelId.StartsWith(predatorPrefix, StringComparison.OrdinalIgnoreCase))
            modelId = modelId[predatorPrefix.Length..].TrimStart();

        return string.Equals(modelId, HardwareDefinitions.Platforms.Phn16sI51ModelId, StringComparison.OrdinalIgnoreCase) &&
            string.Equals(boardProduct.Trim(), HardwareDefinitions.Platforms.Phn16sI51BoardProduct, StringComparison.OrdinalIgnoreCase)
                ? HardwareDefinitions.Platforms.Phn16sI51BoardProduct
                : null;
    }

    private static string ReadBiosString(string name)
    {
        try
        {
            using var key = Registry.LocalMachine.OpenSubKey(@"HARDWARE\DESCRIPTION\System\BIOS");
            return (key?.GetValue(name) as string)?.Trim() ?? string.Empty;
        }
        catch
        {
            return string.Empty;
        }
    }
}
