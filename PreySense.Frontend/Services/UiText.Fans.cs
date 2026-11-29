namespace PreySense.Frontend.Services;

internal static partial class UiText
{
    private static void AddFanDiagnostics()
    {
        Chinese["Fan Boost"] = "风扇增强";
        Chinese["{0} Fan Boost"] = "{0} 风扇增强";
        Chinese["Estimated RPM"] = "预计 RPM";
        Chinese["Request"] = "请求";
        Chinese["Measure"] = "测量";

        Hindi["Fan Boost"] = "फ़ैन बूस्ट";
        Hindi["{0} Fan Boost"] = "{0} फ़ैन बूस्ट";
        Hindi["Estimated RPM"] = "अनुमानित RPM";
        Hindi["Request"] = "अनुरोध";
        Hindi["Measure"] = "मापें";

        Spanish["Fan Boost"] = "Refuerzo del ventilador";
        Spanish["{0} Fan Boost"] = "Refuerzo del ventilador de {0}";
        Spanish["Estimated RPM"] = "RPM estimados";
        Spanish["Request"] = "Solicitud";
        Spanish["Measure"] = "Medir";

        French["Fan Boost"] = "Boost du ventilateur";
        French["{0} Fan Boost"] = "Boost du ventilateur {0}";
        French["Estimated RPM"] = "RPM estimés";
        French["Request"] = "Demande";
        French["Measure"] = "Mesurer";

        Turkish["Fan Boost"] = "Fan artışı";
        Turkish["{0} Fan Boost"] = "{0} fan artışı";
        Turkish["Estimated RPM"] = "Tahmini RPM";
        Turkish["Request"] = "İstek";
        Turkish["Measure"] = "Ölç";

        foreach (var table in new[] { Chinese, Hindi, Spanish, French, Turkish })
        {
            table["CPU Fan Boost"] = string.Format(table["{0} Fan Boost"], "CPU");
            table["GPU Fan Boost"] = string.Format(table["{0} Fan Boost"], "GPU");
        }
    }
}
