using System.Security.Cryptography;
using System.Text;

namespace PreySense.Core.Configuration;

/// <summary>DPAPI CurrentUser string protect/unprotect helpers for configuration values.</summary>
internal static class DpapiStringProtector
{
    public static string ProtectToBase64(string plaintext)
    {
        ArgumentException.ThrowIfNullOrEmpty(plaintext);
        byte[] plain = Encoding.UTF8.GetBytes(plaintext);
        byte[] protectedBytes = ProtectedData.Protect(plain, optionalEntropy: null, DataProtectionScope.CurrentUser);
        return Convert.ToBase64String(protectedBytes);
    }

    public static string UnprotectFromBase64(string protectedBase64)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(protectedBase64);
        byte[] protectedBytes = Convert.FromBase64String(protectedBase64.Trim());
        byte[] plain = ProtectedData.Unprotect(protectedBytes, optionalEntropy: null, DataProtectionScope.CurrentUser);
        return Encoding.UTF8.GetString(plain);
    }
}
