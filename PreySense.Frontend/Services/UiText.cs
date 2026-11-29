using System.Collections.Generic;

namespace PreySense.Frontend.Services;

internal static partial class UiText
{
    public static readonly string[] Languages = ["en-US", "zh-CN", "hi-IN", "es-ES", "fr-FR", "tr-TR"];

    public static IReadOnlyDictionary<string, string>? For(string language) => language switch
    {
        "zh-CN" => Chinese,
        "hi-IN" => Hindi,
        "es-ES" => Spanish,
        "fr-FR" => French,
        "tr-TR" => Turkish,
        _ => null
    };

}
