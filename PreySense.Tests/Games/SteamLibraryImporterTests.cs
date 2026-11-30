using PreySense.Core.Games;
using PreySense.Mode;

namespace PreySense.Tests.Games;

[TestClass]
public class SteamLibraryImporterTests
{
    [TestMethod]
    public void ParsesModernAndLegacyLibraryFoldersVdf()
    {
        const string vdf = """
        "libraryfolders"
        {
            "0"
            {
                "path"      "C:\\Program Files (x86)\\Steam"
                "label"     ""
                "apps"
                {
                    "228980"    "12345"
                }
            }
            "1"
            {
                "path"      "D:\\SteamLibrary"
            }
        }
        """;

        var paths = SteamLibraryImporter.ParseLibraryFoldersVdf(vdf);
        CollectionAssert.AreEqual(
            new[] { @"C:\Program Files (x86)\Steam", @"D:\SteamLibrary" },
            paths.ToList());
    }

    [TestMethod]
    public void ParsesAppManifestAcfAndBuildsSteamLaunchUri()
    {
        const string acf = """
        "AppState"
        {
            "appid"     "1091500"
            "Universe"  "1"
            "name"      "Cyberpunk 2077"
            "installdir"    "Cyberpunk 2077"
        }
        """;

        var manifest = SteamLibraryImporter.ParseAppManifestAcf(acf, @"D:\SteamLibrary");
        Assert.IsNotNull(manifest);
        Assert.AreEqual(1091500, manifest.SteamAppId);
        Assert.AreEqual("Cyberpunk 2077", manifest.Name);
        Assert.AreEqual(@"D:\SteamLibrary\steamapps\common\Cyberpunk 2077", manifest.InstallDirectory);
    }

    [TestMethod]
    public async Task ImportsInstalledGamesWithLocalLibraryCacheArtworkAndDuplicateFlag()
    {
        string steamRoot = Path.Combine(Path.GetTempPath(), "preysense-steam-" + Guid.NewGuid().ToString("N"));
        string steamApps = Path.Combine(steamRoot, "steamapps");
        string commonGame = Path.Combine(steamApps, "common", "Hades");
        string libCache = Path.Combine(steamRoot, "appcache", "librarycache", "1145360");
        Directory.CreateDirectory(commonGame);
        Directory.CreateDirectory(libCache);

        try
        {
            File.WriteAllText(Path.Combine(steamApps, "libraryfolders.vdf"),
                $$"""
                "libraryfolders"
                {
                    "0"
                    {
                        "path" "{{steamRoot.Replace("\\", "\\\\")}}"
                    }
                }
                """);

            File.WriteAllText(Path.Combine(steamApps, "appmanifest_1145360.acf"),
                """
                "AppState"
                {
                    "appid" "1145360"
                    "name" "Hades"
                    "installdir" "Hades"
                }
                """);

            // Steamworks Common Redistributables (228980) should be skipped
            File.WriteAllText(Path.Combine(steamApps, "appmanifest_228980.acf"),
                """
                "AppState"
                {
                    "appid" "228980"
                    "name" "Steamworks Common Redistributables"
                    "installdir" "Steamworks Shared"
                }
                """);

            string artFile = Path.Combine(libCache, "library_600x900_2x.jpg");
            File.WriteAllBytes(artFile, [0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46]);
            File.WriteAllBytes(Path.Combine(commonGame, "Hades.exe"), new byte[1024]);

            var existing = new[] { new GameProfile { Id = "hades-1", SteamAppId = 1145360 } };
            var importer = new SteamLibraryImporter();
            var games = await importer.ImportInstalledGamesAsync(steamRoot, existing);

            Assert.HasCount(1, games);
            var hades = games[0];
            Assert.AreEqual(1145360, hades.SteamAppId);
            Assert.AreEqual("Hades", hades.Name);
            Assert.AreEqual("steam://rungameid/1145360", hades.LaunchUri);
            Assert.AreEqual(artFile, hades.LocalArtworkPath);
            Assert.IsTrue(hades.AlreadyExists);
            Assert.AreEqual("hades-1", hades.ExistingProfileId);
        }
        finally
        {
            Directory.Delete(steamRoot, recursive: true);
        }
    }
}
