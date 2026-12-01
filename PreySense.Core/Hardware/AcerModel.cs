using Microsoft.Win32;

namespace PreySense.Core.Hardware;

/// <summary>SMBIOS product name for model-gated hardware features.</summary>
public static class AcerModel
{
    private static readonly Lazy<string> Product = new(ReadProductName, true);

    /// <summary>SMBIOS system product name, e.g. "Predator PHN16-73"; empty when unavailable.</summary>
    public static string ProductName => Product.Value;

    private static string ReadProductName()
    {
        try
        {
            using var key = Registry.LocalMachine.OpenSubKey(@"HARDWARE\DESCRIPTION\System\BIOS");
            return (key?.GetValue("SystemProductName") as string)?.Trim() ?? string.Empty;
        }
        catch
        {
            return string.Empty;
        }
    }
}
