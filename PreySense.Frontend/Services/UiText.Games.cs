namespace PreySense.Frontend.Services;

internal static partial class UiText
{
    static UiText()
    {
        Chinese["Game Profiles"] = "游戏配置";
        Hindi["Game Profiles"] = "गेम प्रोफ़ाइल";
        Spanish["Game Profiles"] = "Perfiles de juego";
        French["Game Profiles"] = "Profils de jeu";
        Turkish["Game Profiles"] = "Oyun Profilleri";
        AddLightingDirections();
        AddFanDiagnostics();
        Chinese["LCD Overdrive"] = "LCD 响应加速";
        Hindi["LCD Overdrive"] = "LCD ओवरड्राइव";
        Spanish["LCD Overdrive"] = "Sobremarcha LCD";
        French["LCD Overdrive"] = "Overdrive LCD";
        Turkish["LCD Overdrive"] = "LCD Overdrive";
        AddLightingSettings();
        Add(Chinese, "游戏", "添加游戏", "移除", "电源配置", "选择游戏可执行文件");
        Add(Hindi, "गेम", "गेम जोड़ें", "हटाएँ", "पावर प्रोफ़ाइल", "गेम की निष्पादन योग्य फ़ाइल चुनें");
        Add(Spanish, "Juegos", "Añadir juego", "Eliminar", "Perfil de energía", "Seleccionar el ejecutable del juego");
        Add(French, "Jeux", "Ajouter un jeu", "Supprimer", "Profil d’alimentation", "Choisir l’exécutable du jeu");
        Add(Turkish, "Oyunlar", "Oyun Ekle", "Kaldır", "Güç Profili", "Oyun yürütülebilir dosyasını seçin");
        Chinese["CPU Boost Tuning"] = "CPU 睿频调校";
        Hindi["CPU Boost Tuning"] = "CPU बूस्ट ट्यूनिंग";
        Spanish["CPU Boost Tuning"] = "Ajuste de CPU Boost";
        French["CPU Boost Tuning"] = "Réglage CPU Boost";
        Turkish["CPU Boost Tuning"] = "CPU Boost Ayarı";
        Chinese["Apply CPU boost"] = "应用 CPU 睿频";
        Hindi["Apply CPU boost"] = "CPU बूस्ट लागू करें";
        Spanish["Apply CPU boost"] = "Aplicar boost de CPU";
        French["Apply CPU boost"] = "Appliquer le boost CPU";
        Turkish["Apply CPU boost"] = "CPU boost uygula";

        string[] extraKeys =
        [
            "No overlay slots configured. Click 'Add Slot' to add metrics.",
            "Tuning is busy. Try again in a moment.",
            "Turn on Hardware Tuning first.",
            "Reset Mode",
            "Set CPU limits and time limit before applying.",
            "Hardware Discrete GPU",
            "Aggressive",
            "Efficient Enabled",
            "Efficient Aggressive",
            "Aggressive At Guaranteed",
            "Efficient Aggressive At Guaranteed",
            "Apply CPU power limits",
            "Apply GPU power limits",
            "Another power limit ({0} W) is currently overriding PreySense's GPU power limit.",
            "CPU Throttle Reason",
            "Orientation",
            "Horizontal",
            "Vertical",
            "Columns",
            "Show Labels",
            "Show CPU Metrics",
            "Show GPU Metrics",
            "Add Column",
            "Add Row",
            "Row {0}",
            "Col {0}",
            "Graph Placement",
            "Inline",
            "Beneath",
            "Overlay Settings",
            "Show Frame Time Graph",
            "Background",
            "Continuous",
            "Split",
            "Add Slot",
            "Slot {0}",
            "Entry Gap",
            "Show Headers",
            "Style",
            "Gap",
        ];
        string[][] extraText =
        [
            [
                "未配置浮窗指标栏。点击“添加栏”以添加指标。",
                "调校繁忙，请稍后再试。",
                "请先开启硬件调校。",
                "重置模式",
                "应用前请设置 CPU 限制和时间限制。",
                "硬件独立显卡",
                "激进",
                "高效启用",
                "高效激进",
                "保证频率下激进",
                "保证频率下高效激进",
                "应用 CPU 功耗限制",
                "应用 GPU 功耗限制",
                "另一个功耗限制（{0} W）当前正在覆盖 PreySense 的 GPU 功耗上限。",
                "CPU 降频原因",
                "排列方向",
                "水平",
                "垂直",
                "列数",
                "显示标签",
                "显示 CPU 指标",
                "显示 GPU 指标",
                "添加列",
                "添加行",
                "第 {0} 行",
                "第 {0} 列",
                "图表位置",
                "行内",
                "下方",
                "浮窗设置",
                "显示帧时间图表",
                "背景",
                "连续",
                "分段",
                "添加槽位",
                "槽位 {0}",
                "条目间距",
                "显示标题",
                "样式",
                "间距",
            ],
            [
                "कोई ओवरले स्लॉट कॉन्फ़िगर नहीं है। मेट्रिक्स जोड़ने के लिए 'स्लॉट जोड़ें' पर क्लिक करें।",
                "ट्यूनिंग व्यस्त है। कुछ देर बाद पुनः प्रयास करें।",
                "पहले हार्डवेयर ट्यूनिंग चालू करें।",
                "मोड रीसेट करें",
                "लागू करने से पहले CPU सीमाएँ और समय सीमा सेट करें।",
                "हार्डवेयर डिस्क्रीट GPU",
                "आक्रामक",
                "कुशल सक्षम",
                "कुशल आक्रामक",
                "गारंटीड पर आक्रामक",
                "गारंटीड पर कुशल आक्रामक",
                "CPU पावर सीमाएँ लागू करें",
                "GPU पावर सीमाएँ लागू करें",
                "एक अन्य पावर सीमा ({0} W) वर्तमान में PreySense की GPU पावर कैप को ओवरराइड कर रही है।",
                "CPU थ्रॉटल कारण",
                "दिशा",
                "क्षैतिज",
                "लंबवत",
                "कॉलम",
                "लेबल दिखाएँ",
                "CPU मेट्रिक्स दिखाएँ",
                "GPU मेट्रिक्स दिखाएँ",
                "कॉलम जोड़ें",
                "पंक्ति जोड़ें",
                "पंक्ति {0}",
                "कॉलम {0}",
                "ग्राफ़ स्थान",
                "इनलाइन",
                "नीचे",
                "ओवरले सेटिंग्स",
                "फ़्रेम टाइम ग्राफ़ दिखाएँ",
                "पृष्ठभूमि",
                "सतत",
                "विभाजित",
                "स्लॉट जोड़ें",
                "स्लॉट {0}",
                "एंट्री गैप",
                "हेडर दिखाएँ",
                "शैली",
                "गैप",
            ],
            [
                "No hay ranuras configuradas. Haz clic en 'Añadir ranura' para agregar métricas.",
                "El ajuste está ocupado. Inténtalo de nuevo en un momento.",
                "Activa primero el ajuste de hardware.",
                "Restablecer modo",
                "Configura los límites de CPU y el límite de tiempo antes de aplicar.",
                "GPU dedicada por hardware",
                "Agresivo",
                "Eficiente activado",
                "Eficiente agresivo",
                "Agresivo en garantizado",
                "Eficiente agresivo en garantizado",
                "Aplicar límites de potencia de CPU",
                "Aplicar límites de potencia de GPU",
                "Otro límite de potencia ({0} W) está anulando actualmente el límite de GPU de PreySense.",
                "Motivo de limitación de CPU",
                "Orientación",
                "Horizontal",
                "Vertical",
                "Columnas",
                "Mostrar etiquetas",
                "Mostrar métricas de CPU",
                "Mostrar métricas de GPU",
                "Añadir columna",
                "Añadir fila",
                "Fila {0}",
                "Col {0}",
                "Ubicación del gráfico",
                "En línea",
                "Debajo",
                "Ajustes de superposición",
                "Mostrar gráfico de tiempo de fotograma",
                "Fondo",
                "Continuo",
                "Dividido",
                "Añadir ranura",
                "Ranura {0}",
                "Espacio entre entradas",
                "Mostrar encabezados",
                "Estilo",
                "Espacio",
            ],
            [
                "Aucun emplacement configuré. Cliquez sur « Ajouter un emplacement » pour ajouter des mesures.",
                "Le réglage est occupé. Réessayez dans un instant.",
                "Activez d’abord le réglage matériel.",
                "Réinitialiser le mode",
                "Définissez les limites CPU et la limite de temps avant d’appliquer.",
                "GPU dédié matériel",
                "Agressif",
                "Efficace activé",
                "Efficace agressif",
                "Agressif au garanti",
                "Efficace agressif au garanti",
                "Appliquer les limites de puissance CPU",
                "Appliquer les limites de puissance GPU",
                "Une autre limite de puissance ({0} W) remplace actuellement la limite GPU de PreySense.",
                "Raison de limitation CPU",
                "Orientation",
                "Horizontal",
                "Vertical",
                "Colonnes",
                "Afficher les étiquettes",
                "Afficher les mesures CPU",
                "Afficher les mesures GPU",
                "Ajouter une colonne",
                "Ajouter une ligne",
                "Ligne {0}",
                "Col {0}",
                "Position du graphique",
                "En ligne",
                "En dessous",
                "Paramètres de superposition",
                "Afficher le graphique du temps d'image",
                "Arrière-plan",
                "Continu",
                "Séparé",
                "Ajouter un emplacement",
                "Emplacement {0}",
                "Espacement des entrées",
                "Afficher les en-têtes",
                "Style",
                "Écart",
            ],
        ];
        var extraTables = new[] { Chinese, Hindi, Spanish, French };
        for (int lang = 0; lang < extraTables.Length; lang++)
            for (int i = 0; i < extraKeys.Length; i++)
                extraTables[lang][extraKeys[i]] = extraText[lang][i];
    }

    private static void Add(Dictionary<string, string> table, string games, string add, string remove,
        string profile, string executable)
    {
        table["Games"] = games;
        table["Add"] = add;
        table["Remove"] = remove;
        table["Power Profile"] = profile;
        table["Select a game executable"] = executable;
    }
}
