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
