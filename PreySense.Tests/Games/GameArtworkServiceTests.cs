using System.Net;
using PreySense.Core.Configuration;
using PreySense.Core.Games;
using PreySense.Mode;

namespace PreySense.Tests.Games;

[TestClass]
public class GameArtworkServiceTests
{
    // Minimal headers with dimensions for tests that exercise Core without a bitmap decoder.
    private static readonly byte[] ValidJpeg =
        [0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x03, 0x84, 0x02, 0x58, 0x01, 0x01, 0x11, 0x00, 0xFF, 0xD9];
    private static readonly byte[] ValidPng = CreatePngWithDimensions(600, 900);

    [TestMethod]
    public async Task FailedRefreshKeepsCachedArtwork()
    {
        string directory = Directory.CreateTempSubdirectory("preysense-art-refresh-").FullName;
        try
        {
            string cached = Path.Combine(directory, "steam_730.jpg");
            await File.WriteAllBytesAsync(cached, ValidJpeg);
            var handler = new StubHttpHandler(_ => new HttpResponseMessage(HttpStatusCode.NotFound));
            using var http = new HttpClient(handler);
            using var service = new GameArtworkService(directory, http, () => null);
            var profile = new GameProfile { SteamAppId = 730, CachedArtworkPath = cached };

            Assert.AreEqual(cached, await service.ResolveArtworkAsync(profile, new GamesConfig(), refresh: true));
            Assert.IsGreaterThan(0, handler.RequestCount);
            CollectionAssert.AreEqual(ValidJpeg, await File.ReadAllBytesAsync(cached));
            Assert.AreEqual(cached, await service.ResolveArtworkAsync(profile, new GamesConfig()));
        }
        finally { Directory.Delete(directory, recursive: true); }
    }

    [TestMethod]
    public async Task ResolvesCustomArtworkBeforeSteamAndDownloadsCdnWhenCached()
    {
        string root = Path.Combine(Path.GetTempPath(), "preysense-art-" + Guid.NewGuid().ToString("N"));
        string cacheDir = Path.Combine(root, "cache");
        Directory.CreateDirectory(root);

        try
        {
            string customPath = Path.Combine(root, "custom.png");
            File.WriteAllBytes(customPath, ValidPng);

            var handler = new StubHttpHandler(_ => new HttpResponseMessage(HttpStatusCode.OK)
            {
                Content = new ByteArrayContent(ValidJpeg)
            });

            using var http = new HttpClient(handler);
            using var service = new GameArtworkService(cacheDir, http, () => null);

            // 1) Custom artwork wins
            var customProfile = new GameProfile
            {
                SteamAppId = 1091500,
                CustomArtworkPath = customPath
            };
            string? resolvedCustom = await service.ResolveArtworkAsync(customProfile, new GamesConfig());
            Assert.AreEqual(customPath, resolvedCustom);
            Assert.AreEqual(0, handler.RequestCount);

            // 2) Steam CDN downloads and caches when CustomArtworkPath is absent
            var cdnProfile = new GameProfile { SteamAppId = 1091500 };
            string? resolvedCdn = await service.ResolveArtworkAsync(cdnProfile, new GamesConfig());
            Assert.IsNotNull(resolvedCdn);
            Assert.IsTrue(File.Exists(resolvedCdn));
            Assert.AreEqual(1, handler.RequestCount);

            // 3) ClearCache removes cached file
            service.ClearCache();
            Assert.IsFalse(File.Exists(resolvedCdn));
        }
        finally
        {
            Directory.Delete(root, recursive: true);
        }
    }

    [TestMethod]
    public async Task RespectsArtworkCacheDisabledAndIgnoresCorruptCachedFiles()
    {
        string root = Path.Combine(Path.GetTempPath(), "preysense-art-off-" + Guid.NewGuid().ToString("N"));
        string cacheDir = Path.Combine(root, "cache");
        Directory.CreateDirectory(cacheDir);

        try
        {
            var handler = new StubHttpHandler(_ => new HttpResponseMessage(HttpStatusCode.OK)
            {
                Content = new ByteArrayContent(ValidJpeg)
            });

            using var http = new HttpClient(handler);
            using var service = new GameArtworkService(cacheDir, http, () => null);

            // Disabled cache: no HTTP calls, returns null when no custom or local Steam art exists
            var profile = new GameProfile { SteamAppId = 730 };
            string? disabledResult = await service.ResolveArtworkAsync(profile, new GamesConfig { ArtworkCacheEnabled = false });
            Assert.IsNull(disabledResult);
            Assert.AreEqual(0, handler.RequestCount);

            // A successful download atomically replaces the corrupt cache file.
            string corruptFile = Path.Combine(cacheDir, "steam_730.jpg");
            File.WriteAllBytes(corruptFile, [0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08]);

            string? recovered = await service.ResolveArtworkAsync(profile, new GamesConfig { ArtworkCacheEnabled = true });
            Assert.IsNotNull(recovered);
            Assert.IsTrue(File.Exists(recovered));
            Assert.AreEqual(1, handler.RequestCount);
        }
        finally
        {
            Directory.Delete(root, recursive: true);
        }
    }

    [TestMethod]
    public async Task SteamStoreSearch_ConfidentMatchDownloadsCachesAndHitsCacheOnSecondCall()
    {
        string root = Path.Combine(Path.GetTempPath(), "preysense-art-search-" + Guid.NewGuid().ToString("N"));
        string cacheDir = Path.Combine(root, "cache");
        Directory.CreateDirectory(root);

        try
        {
            var handler = new StubHttpHandler(req =>
            {
                string url = req.RequestUri?.ToString() ?? string.Empty;
                if (url.Contains("store.steampowered.com/api/storesearch/", StringComparison.OrdinalIgnoreCase))
                {
                    return new HttpResponseMessage(HttpStatusCode.OK)
                    {
                        Content = new StringContent("""
                        {
                          "total": 2,
                          "items": [
                            { "type": "app", "name": "The Witcher 3: Wild Hunt - Soundtrack", "id": 999999 },
                            { "type": "app", "name": "The Witcher® 3: Wild Hunt", "id": 292030 }
                          ]
                        }
                        """)
                    };
                }

                if (url.Contains("/292030/library_600x900_2x.jpg", StringComparison.OrdinalIgnoreCase))
                {
                    return new HttpResponseMessage(HttpStatusCode.OK)
                    {
                        Content = new ByteArrayContent(ValidJpeg)
                    };
                }

                return new HttpResponseMessage(HttpStatusCode.NotFound);
            });

            using var http = new HttpClient(handler);
            using var service = new GameArtworkService(cacheDir, http, () => null);

            var profile = new GameProfile
            {
                DisplayName = "The Witcher 3: Wild Hunt",
                ExecutablePath = @"C:\Games\Witcher3\witcher3.exe"
            };

            string? resolved = await service.ResolveArtworkAsync(profile, new GamesConfig());
            Assert.IsNotNull(resolved);
            Assert.IsTrue(File.Exists(resolved));
            Assert.AreEqual(2, handler.RequestCount); // 1 storesearch + 1 library_600x900_2x.jpg (2:3 portrait preferred)

            // Second call should hit local cache with zero HTTP requests
            string? cached = await service.ResolveArtworkAsync(profile, new GamesConfig());
            Assert.AreEqual(resolved, cached);
            Assert.AreEqual(2, handler.RequestCount);
        }
        finally
        {
            Directory.Delete(root, recursive: true);
        }
    }

    [TestMethod]
    public async Task SteamStoreSearch_RejectsMismatchAndReturnsNullWhenNoExeIcon()
    {
        string root = Path.Combine(Path.GetTempPath(), "preysense-art-mismatch-" + Guid.NewGuid().ToString("N"));
        string cacheDir = Path.Combine(root, "cache");
        Directory.CreateDirectory(root);

        try
        {
            var handler = new StubHttpHandler(req =>
            {
                string url = req.RequestUri?.ToString() ?? string.Empty;
                if (url.Contains("store.steampowered.com/api/storesearch/", StringComparison.OrdinalIgnoreCase))
                {
                    return new HttpResponseMessage(HttpStatusCode.OK)
                    {
                        Content = new StringContent("""
                        {
                          "total": 2,
                          "items": [
                            { "type": "app", "name": "Hades II", "id": 1145350 },
                            { "type": "app", "name": "Hades Soundtrack", "id": 1145360 }
                          ]
                        }
                        """)
                    };
                }

                return new HttpResponseMessage(HttpStatusCode.OK)
                {
                    Content = new ByteArrayContent(ValidJpeg)
                };
            });

            using var http = new HttpClient(handler);
            using var service = new GameArtworkService(cacheDir, http, () => null);

            var profile = new GameProfile
            {
                DisplayName = "Hades",
                ExecutablePath = @"C:\NonExistent\Hades.exe"
            };

            string? resolved = await service.ResolveArtworkAsync(profile, new GamesConfig());
            Assert.IsNull(resolved);
            Assert.AreEqual(1, handler.RequestCount); // Only storesearch; no image fetched
        }
        finally
        {
            Directory.Delete(root, recursive: true);
        }
    }

    [TestMethod]
    public void SteamGridDb_ScorePrefersHigherResolutionAtTheSameAspectRatio()
    {
        long exact = GameArtworkService.ScoreSteamGridDbCandidate(communityScore: 3, width: 600, height: 900);
        long twoX = GameArtworkService.ScoreSteamGridDbCandidate(communityScore: 50, width: 1200, height: 1800);
        long mismatched = GameArtworkService.ScoreSteamGridDbCandidate(communityScore: 100, width: 460, height: 215);
        Assert.IsGreaterThan(exact, twoX);
        Assert.IsGreaterThan(mismatched, twoX);
    }

    [TestMethod]
    public async Task SteamCdn_PrefersPortraitCapsuleMatchingArtworkFrameAspect()
    {
        string root = Directory.CreateTempSubdirectory("preysense-art-portrait-").FullName;
        try
        {
            var requestedUrls = new List<string>();
            var handler = new StubHttpHandler(req =>
            {
                string url = req.RequestUri?.ToString() ?? string.Empty;
                requestedUrls.Add(url);
                return new HttpResponseMessage(HttpStatusCode.OK)
                {
                    Content = new ByteArrayContent(ValidJpeg)
                };
            });

            using var http = new HttpClient(handler);
            using var service = new GameArtworkService(root, http, () => null);
            var profile = new GameProfile { SteamAppId = 1091500 };

            string? resolved = await service.ResolveArtworkAsync(profile, new GamesConfig());
            Assert.IsNotNull(resolved);
            Assert.HasCount(1, requestedUrls);
            StringAssert.Contains(requestedUrls[0], "/1091500/library_600x900_2x.jpg");
        }
        finally { Directory.Delete(root, recursive: true); }
    }

    [TestMethod]
    public async Task SteamGridDb_SelectsHighestScoredTrustedPortraitGridAndFallsBackOnInvalidKey()
    {
        string root = Directory.CreateTempSubdirectory("preysense-art-sgdb-").FullName;
        try
        {
            string? downloadedUrl = null;
            var handler = new StubHttpHandler(req =>
            {
                string url = req.RequestUri?.ToString() ?? string.Empty;
                if (url.Contains("steamgriddb.com/api/v2/search/autocomplete/", StringComparison.OrdinalIgnoreCase))
                {
                    if (req.Headers.Authorization?.Parameter == "bad-key")
                        return new HttpResponseMessage(HttpStatusCode.Unauthorized);

                    return new HttpResponseMessage(HttpStatusCode.OK)
                    {
                        Content = new StringContent("""
                        {
                          "success": true,
                          "data": [
                            { "id": 100, "name": "Elden Ring: Shadow of the Erdtree" },
                            { "id": 200, "name": "ELDEN RING" }
                          ]
                        }
                        """)
                    };
                }

                if (url.Contains("steamgriddb.com/api/v2/grids/game/200", StringComparison.OrdinalIgnoreCase))
                {
                    Assert.DoesNotContain("dimensions=", url);
                    StringAssert.Contains(url, "mimes=image/png,image/jpeg");
                    return new HttpResponseMessage(HttpStatusCode.OK)
                    {
                        Content = new StringContent("""
                        {
                          "success": true,
                          "data": [
                            { "score": 10, "url": "https://evil.example/grid.png" },
                            { "score": 3, "url": "https://cdn2.steamgriddb.com/grid/low.jpg" },
                            { "score": 8, "url": "https://cdn2.steamgriddb.com/grid/best.png?v=1" }
                          ]
                        }
                        """)
                    };
                }

                if (url.StartsWith("https://cdn2.steamgriddb.com/grid/best.png", StringComparison.OrdinalIgnoreCase))
                {
                    Assert.IsNull(req.Headers.Authorization);
                    downloadedUrl = url;
                    return new HttpResponseMessage(HttpStatusCode.OK) { Content = new ByteArrayContent(ValidPng) };
                }

                return new HttpResponseMessage(HttpStatusCode.NotFound);
            });

            using var http = new HttpClient(handler);
            using var service = new GameArtworkService(root, http, () => null);

            var profile = new GameProfile { DisplayName = "Elden Ring", ExecutablePath = @"C:\Games\ER\eldenring.exe" };
            string? resolved = await service.ResolveArtworkAsync(profile, new GamesConfig { SteamGridDbApiKey = "valid-key" });
            Assert.IsNotNull(resolved);
            Assert.IsTrue(resolved.EndsWith(".png", StringComparison.OrdinalIgnoreCase));
            Assert.AreEqual("https://cdn2.steamgriddb.com/grid/best.png?v=1", downloadedUrl);

            // Invalid API key returns null gracefully when fallback also has no match
            var profile2 = new GameProfile { DisplayName = "Unknown Indie", ExecutablePath = @"C:\Games\Indie\indie.exe" };
            string? failed = await service.ResolveArtworkAsync(profile2, new GamesConfig { SteamGridDbApiKey = "bad-key" });
            Assert.IsNull(failed);
        }
        finally { Directory.Delete(root, recursive: true); }
    }

    [TestMethod]
    public async Task Refresh_KeepsPreviousExtensionAvailableToOtherReaders()
    {
        string root = Directory.CreateTempSubdirectory("preysense-art-sibling-").FullName;
        try
        {
            var profile = new GameProfile { DisplayName = "Elden Ring", ExecutablePath = @"C:\Games\ER\eldenring.exe" };
            string stableId = GameArtworkService.GetStableProfileId(profile);
            string staleJpg = Path.Combine(root, $"{stableId}.jpg");
            await File.WriteAllBytesAsync(staleJpg, ValidJpeg);

            var handler = new StubHttpHandler(req =>
            {
                string url = req.RequestUri?.ToString() ?? string.Empty;
                if (url.Contains("search/autocomplete/", StringComparison.OrdinalIgnoreCase))
                    return new HttpResponseMessage(HttpStatusCode.OK)
                    {
                        Content = new StringContent("""{"success":true,"data":[{"id":200,"name":"Elden Ring"}]}""")
                    };
                if (url.Contains("grids/game/200", StringComparison.OrdinalIgnoreCase))
                    return new HttpResponseMessage(HttpStatusCode.OK)
                    {
                        Content = new StringContent("""{"success":true,"data":[{"score":5,"url":"https://cdn2.steamgriddb.com/grid/new.png"}]}""")
                    };
                if (url.Contains("cdn2.steamgriddb.com/grid/new.png", StringComparison.OrdinalIgnoreCase))
                    return new HttpResponseMessage(HttpStatusCode.OK) { Content = new ByteArrayContent(ValidPng) };
                return new HttpResponseMessage(HttpStatusCode.NotFound);
            });

            using var http = new HttpClient(handler);
            using var service = new GameArtworkService(root, http, () => null);

            string? refreshed = await service.ResolveArtworkAsync(profile, new GamesConfig { SteamGridDbApiKey = "k" }, refresh: true);
            Assert.IsNotNull(refreshed);
            Assert.IsTrue(refreshed.EndsWith(".png", StringComparison.OrdinalIgnoreCase));
            CollectionAssert.AreEqual(ValidJpeg, await File.ReadAllBytesAsync(staleJpg));
        }
        finally { Directory.Delete(root, recursive: true); }
    }

    [TestMethod]
    public void ArtworkDecodeHelper_DecodesValidPngFromDisk()
    {
        // Minimal valid 1x1 PNG
        byte[] oneByOnePng = Convert.FromBase64String(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2ZkAAAAASUVORK5CYII=");
        string root = Directory.CreateTempSubdirectory("preysense-art-decode-").FullName;
        try
        {
            string file = Path.Combine(root, "sample.png");
            File.WriteAllBytes(file, oneByOnePng);

            var bitmap = PreySense.Frontend.ViewModels.ArtworkDecodeHelper.LoadFrozenBitmap(file, decodeWidth: 320);
            Assert.IsNotNull(bitmap, "ArtworkDecodeHelper.LoadFrozenBitmap must decode a valid image without throwing.");
            Assert.IsTrue(bitmap.IsFrozen);
            var source = Assert.IsInstanceOfType<System.Windows.Media.Imaging.BitmapSource>(bitmap);
            Assert.AreEqual(1, source.PixelWidth, "LoadFrozenBitmap must not upscale artwork smaller than decodeWidth.");
        }
        finally { Directory.Delete(root, recursive: true); }
    }

    [TestMethod]
    public async Task PortraitArtwork_RefreshRetainsExistingValidPortrait_WhenReplacementFails()
    {
        string root = Directory.CreateTempSubdirectory("preysense-art-variants-").FullName;
        try
        {
            byte[] portraitPng = BuildPngWithDimensions(600, 900);
            byte[] landscapePng = BuildPngWithDimensions(460, 215);
            var profile = new GameProfile { Id = "variant-test", DisplayName = "Variant Test", SteamAppId = 424242 };
            var handler = new StubHttpHandler(req =>
            {
                string url = req.RequestUri!.ToString();
                if (url.Contains("library_600x900", StringComparison.OrdinalIgnoreCase))
                    return new HttpResponseMessage(HttpStatusCode.OK) { Content = new ByteArrayContent(portraitPng) };
                if (url.Contains("header.jpg", StringComparison.OrdinalIgnoreCase))
                    return new HttpResponseMessage(HttpStatusCode.OK) { Content = new ByteArrayContent(landscapePng) };
                return new HttpResponseMessage(HttpStatusCode.NotFound);
            });

            using var http = new HttpClient(handler);
            using var service = new GameArtworkService(root, http, () => null);

            string? portraitPath = await service.ResolveArtworkAsync(profile, new GamesConfig());

            Assert.IsNotNull(portraitPath);
            Assert.IsTrue(GameArtworkService.IsPortraitImageFile(portraitPath));
            Assert.IsFalse(GameArtworkService.IsLandscapeImageFile(portraitPath));

            // If refresh runs when portrait CDN returns 404, existing valid portrait cover is retained and not replaced by header.jpg.
            profile.CachedArtworkPath = portraitPath;
            var failPortraitHandler = new StubHttpHandler(req =>
            {
                string url = req.RequestUri!.ToString();
                if (url.Contains("header.jpg", StringComparison.OrdinalIgnoreCase))
                    return new HttpResponseMessage(HttpStatusCode.OK) { Content = new ByteArrayContent(landscapePng) };
                return new HttpResponseMessage(HttpStatusCode.NotFound);
            });
            using var failHttp = new HttpClient(failPortraitHandler);
            using var failService = new GameArtworkService(root, failHttp, () => null);
            string? refreshedPortrait = await failService.ResolveArtworkAsync(profile, new GamesConfig(), refresh: true);
            Assert.AreEqual(portraitPath, refreshedPortrait);
            Assert.IsTrue(File.Exists(portraitPath));
            Assert.IsTrue(GameArtworkService.IsPortraitImageFile(portraitPath));
        }
        finally { Directory.Delete(root, recursive: true); }
    }

    [TestMethod]
    public void BuildSearchTitleCandidates_NormalizesSuffixes_AndIsPortraitRejectsSquareAndLandscape()
    {
        var profile = new GameProfile
        {
            DisplayName = "Call of Duty: Modern Warfare - Single Player",
            InstallDirectory = @"D:\Games\Call of Duty Modern Warfare",
            ExecutablePath = @"D:\Games\Call of Duty Modern Warfare\ModernWarfare.exe"
        };
        var candidates = GameArtworkService.BuildSearchTitleCandidates(profile);
        Assert.AreEqual("Call of Duty: Modern Warfare", candidates[0]);
        Assert.IsTrue(candidates.Contains("Call of Duty Modern Warfare"));

        string root = Directory.CreateTempSubdirectory("preysense-art-dim-").FullName;
        try
        {
            string square = Path.Combine(root, "sq.png");
            string landscape = Path.Combine(root, "land.png");
            string portrait = Path.Combine(root, "port.png");
            File.WriteAllBytes(square, BuildPngWithDimensions(500, 500));
            File.WriteAllBytes(landscape, BuildPngWithDimensions(460, 215));
            File.WriteAllBytes(portrait, BuildPngWithDimensions(600, 900));

            Assert.IsFalse(GameArtworkService.IsPortraitImageFile(square));
            Assert.IsFalse(GameArtworkService.IsPortraitImageFile(landscape));
            Assert.IsTrue(GameArtworkService.IsPortraitImageFile(portrait));
        }
        finally { Directory.Delete(root, recursive: true); }
    }

    private static byte[] BuildPngWithDimensions(int width, int height)
    {
        byte[] png = new byte[26];
        Array.Copy(ValidPng, png, ValidPng.Length);
        png[16] = (byte)((width >> 24) & 0xFF);
        png[17] = (byte)((width >> 16) & 0xFF);
        png[18] = (byte)((width >> 8) & 0xFF);
        png[19] = (byte)(width & 0xFF);
        png[20] = (byte)((height >> 24) & 0xFF);
        png[21] = (byte)((height >> 16) & 0xFF);
        png[22] = (byte)((height >> 8) & 0xFF);
        png[23] = (byte)(height & 0xFF);
        return png;
    }

    [TestMethod]
    public async Task SteamStoreSearch_PrefersAppDetailsHeaderOverTinyThumbnail()
    {
        string root = Directory.CreateTempSubdirectory("preysense-art-appdetails-").FullName;
        try
        {
            string? downloadedUrl = null;
            var handler = new StubHttpHandler(req =>
            {
                string url = req.RequestUri?.ToString() ?? string.Empty;
                if (url.Contains("store.steampowered.com/api/storesearch/", StringComparison.OrdinalIgnoreCase))
                {
                    return new HttpResponseMessage(HttpStatusCode.OK)
                    {
                        Content = new StringContent("""
                        {
                          "total": 1,
                          "items": [
                            {
                              "type": "app",
                              "name": "Call of Duty®: Modern Warfare® 4",
                              "id": 4435490,
                              "tiny_image": "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/4435490/hash1/capsule_231x87.jpg"
                            }
                          ]
                        }
                        """)
                    };
                }

                if (url.Contains("store.steampowered.com/api/appdetails?appids=4435490", StringComparison.OrdinalIgnoreCase))
                {
                    return new HttpResponseMessage(HttpStatusCode.OK)
                    {
                        Content = new StringContent("""
                        {
                          "4435490": {
                            "success": true,
                            "data": {
                              "header_image": "https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/4435490/hash2/header.jpg"
                            }
                          }
                        }
                        """)
                    };
                }

                if (url.Contains("/hash2/header.jpg", StringComparison.OrdinalIgnoreCase))
                {
                    downloadedUrl = url;
                    return new HttpResponseMessage(HttpStatusCode.OK) { Content = new ByteArrayContent(ValidJpeg) };
                }

                return new HttpResponseMessage(HttpStatusCode.NotFound);
            });

            using var http = new HttpClient(handler);
            using var service = new GameArtworkService(root, http, () => null);
            var profile = new GameProfile
            {
                DisplayName = "Call of Duty Modern Warfare 4",
                ExecutablePath = @"D:\Games\Call of Duty Modern Warfare 4\cod.exe"
            };

            string? portraitResult = await service.ResolveArtworkAsync(profile, new GamesConfig());
            Assert.IsTrue(portraitResult is null || portraitResult.EndsWith(".ico", StringComparison.OrdinalIgnoreCase),
                "Portrait artwork resolution must not fall back to landscape header/tiny_image.");
            Assert.IsNull(downloadedUrl, "Portrait artwork resolution must not download landscape header.jpg.");
        }
        finally { Directory.Delete(root, recursive: true); }
    }

    [TestMethod]
    public void TitleMatching_ConservativeSequelAware_PreventsMismatchesAndAllowsEditions()
    {
        // Reject sequels
        Assert.IsFalse(GameArtworkService.IsConfidentTitleMatch("Hades", "Hades II"));
        Assert.IsFalse(GameArtworkService.IsConfidentTitleMatch("Hades II", "Hades"));
        Assert.IsFalse(GameArtworkService.IsConfidentTitleMatch("Portal", "Portal 2"));
        Assert.IsFalse(GameArtworkService.IsConfidentTitleMatch("Call of Duty", "Call of Duty: Modern Warfare 4"));

        // Reject soundtracks / DLC / extras
        Assert.IsFalse(GameArtworkService.IsConfidentTitleMatch("Hades", "Hades Soundtrack"));
        Assert.IsFalse(GameArtworkService.IsConfidentTitleMatch("The Witcher 3: Wild Hunt", "The Witcher 3: Wild Hunt - Soundtrack"));
        Assert.IsFalse(GameArtworkService.IsConfidentTitleMatch("Cyberpunk 2077", "Cyberpunk 2077 REDmod"));

        // Allow conservative edition qualifiers
        Assert.IsTrue(GameArtworkService.IsConfidentTitleMatch("Hades", "Hades: Deluxe Edition"));
        Assert.IsTrue(GameArtworkService.IsConfidentTitleMatch("The Witcher 3: Wild Hunt GOTY", "The Witcher 3: Wild Hunt"));

        // Exact match always beats prefix/edition match regardless of order
        int idx = GameArtworkService.SelectBestTitleMatchIndex(
            "Call of Duty®",
            ["Call of Duty®: Modern Warfare® 4", "Call of Duty®: Deluxe Edition", "Call of Duty®"]);
        Assert.AreEqual(2, idx);
    }

    [TestMethod]
    public async Task SteamGridDb_NeverForwardsAuthorizationToCdnOrAcrossRedirects()
    {
        string root = Directory.CreateTempSubdirectory("preysense-art-auth-").FullName;
        try
        {
            var handler = new StubHttpHandler(req =>
            {
                string url = req.RequestUri?.ToString() ?? string.Empty;
                if (url.StartsWith("https://www.steamgriddb.com/api/v2/grids/steam/730", StringComparison.OrdinalIgnoreCase))
                {
                    Assert.AreEqual("Bearer", req.Headers.Authorization?.Scheme);
                    Assert.AreEqual("secret-token", req.Headers.Authorization?.Parameter);
                    return new HttpResponseMessage(HttpStatusCode.OK)
                    {
                        Content = new StringContent("""{"success":true,"data":[{"score":9,"url":"https://cdn2.steamgriddb.com/grid/redirect-start.png"}]}""")
                    };
                }

                if (url == "https://cdn2.steamgriddb.com/grid/redirect-start.png")
                {
                    Assert.IsNull(req.Headers.Authorization, "Authorization must never be sent to image CDN.");
                    var redirect = new HttpResponseMessage(HttpStatusCode.Redirect);
                    redirect.Headers.Location = new Uri("https://cdn2.steamgriddb.com/grid/final.png");
                    return redirect;
                }

                if (url == "https://cdn2.steamgriddb.com/grid/final.png")
                {
                    Assert.IsNull(req.Headers.Authorization, "Authorization must never be forwarded across CDN redirects.");
                    return new HttpResponseMessage(HttpStatusCode.OK) { Content = new ByteArrayContent(ValidPng) };
                }

                return new HttpResponseMessage(HttpStatusCode.NotFound);
            });

            using var http = new HttpClient(handler);
            using var service = new GameArtworkService(root, http, () => null);
            var profile = new GameProfile { SteamAppId = 730, DisplayName = "Counter-Strike 2" };

            string? resolved = await service.ResolveArtworkAsync(profile, new GamesConfig { SteamGridDbApiKey = "secret-token" });
            Assert.IsNotNull(resolved);
            Assert.IsTrue(resolved.EndsWith(".png", StringComparison.OrdinalIgnoreCase));
        }
        finally { Directory.Delete(root, recursive: true); }
    }

    [TestMethod]
    public async Task UndecodableDownload_DoesNotOverwriteValidCachedArtwork()
    {
        string root = Directory.CreateTempSubdirectory("preysense-art-decode-guard-").FullName;
        try
        {
            byte[] validPortraitPng = Convert.FromBase64String(
                "iVBORw0KGgoAAAANSUhEUgAAAAEAAAACCAIAAAAW4yFwAAAADklEQVR4nGMwSJjAAMQACEgCQStAOpQAAAAASUVORK5CYII=");
            string existing = Path.Combine(root, "steam_730.png");
            await File.WriteAllBytesAsync(existing, validPortraitPng);

            // Server returns bytes with a valid JPEG header (FF D8 FF) that cannot be decoded by WPF.
            var handler = new StubHttpHandler(_ => new HttpResponseMessage(HttpStatusCode.OK)
            {
                Content = new ByteArrayContent(ValidJpeg)
            });

            using var http = new HttpClient(handler);
            using var service = new GameArtworkService(
                root,
                http,
                () => null,
                imageDecodeValidator: PreySense.Frontend.ViewModels.ArtworkDecodeHelper.CanDecode);
            var profile = new GameProfile { SteamAppId = 730, CachedArtworkPath = existing };

            string? refreshed = await service.ResolveArtworkAsync(profile, new GamesConfig(), refresh: true);
            Assert.AreEqual(existing, refreshed, "An undecodable download must leave the existing artwork usable.");
            Assert.IsTrue(File.Exists(existing), "Valid existing cached artwork must remain intact.");
            CollectionAssert.AreEqual(validPortraitPng, await File.ReadAllBytesAsync(existing));
        }
        finally { Directory.Delete(root, recursive: true); }
    }

    [TestMethod]
    public void ResolveSteamPath_ForceRefreshAndClearCache_ReevaluatesCachedPath()
    {
        string tempSteam = Directory.CreateTempSubdirectory("preysense-steam-path-").FullName;
        try
        {
            using var service = new GameArtworkService();
            var resolvedField = typeof(GameArtworkService).GetField("_steamPathResolved",
                System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)!;
            var cachedField = typeof(GameArtworkService).GetField("_cachedSteamPath",
                System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)!;

            // Simulate a cached path that no longer exists on disk -> must re-evaluate even without forceRefresh.
            string deletedPath = Path.Combine(tempSteam, "deleted-steam-dir");
            cachedField.SetValue(service, deletedPath);
            resolvedField.SetValue(service, true);
            string? afterMissing = service.ResolveSteamPath(forceRefresh: false);
            Assert.AreNotEqual(deletedPath, afterMissing);
            Assert.IsTrue((bool)resolvedField.GetValue(service)!);

            // Simulate ClearCache -> resets _steamPathResolved so next lookup re-discovers.
            cachedField.SetValue(service, tempSteam);
            resolvedField.SetValue(service, true);
            Assert.AreEqual(tempSteam, service.ResolveSteamPath(forceRefresh: false));

            service.ClearCache();
            Assert.IsFalse((bool)resolvedField.GetValue(service)!);

            // forceRefresh: true always re-discovers even when cached directory exists.
            cachedField.SetValue(service, tempSteam);
            resolvedField.SetValue(service, true);
            string? refreshed = service.ResolveSteamPath(forceRefresh: true);
            Assert.AreNotEqual(tempSteam, refreshed);
        }
        finally { Directory.Delete(tempSteam, recursive: true); }
    }

    [TestMethod]
    public async Task SteamCdn_DoesNotFallBackToHeaderWhen600x900Missing()
    {
        string root = Directory.CreateTempSubdirectory("preysense-art-fallback-").FullName;
        try
        {
            var requestedUrls = new List<string>();
            var handler = new StubHttpHandler(req =>
            {
                string url = req.RequestUri?.ToString() ?? string.Empty;
                requestedUrls.Add(url);
                if (url.EndsWith("/header.jpg", StringComparison.OrdinalIgnoreCase))
                    return new HttpResponseMessage(HttpStatusCode.OK) { Content = new ByteArrayContent(ValidJpeg) };

                return new HttpResponseMessage(HttpStatusCode.NotFound);
            });

            using var http = new HttpClient(handler);
            using var service = new GameArtworkService(root, http, () => null);
            var profile = new GameProfile { SteamAppId = 1091500 };

            string? resolved = await service.ResolveArtworkAsync(profile, new GamesConfig());
            Assert.IsNull(resolved, "Portrait resolution must return null rather than falling back to landscape header.jpg.");
            Assert.IsTrue(requestedUrls.Any(u => u.EndsWith("/library_600x900_2x.jpg", StringComparison.OrdinalIgnoreCase)));
            Assert.IsTrue(requestedUrls.Any(u => u.EndsWith("/library_600x900.jpg", StringComparison.OrdinalIgnoreCase)));
            Assert.IsTrue(requestedUrls.Any(u => u.EndsWith("/library_capsule.jpg", StringComparison.OrdinalIgnoreCase)));
            Assert.IsFalse(requestedUrls.Any(u => u.EndsWith("/header.jpg", StringComparison.OrdinalIgnoreCase)));
        }
        finally { Directory.Delete(root, recursive: true); }
    }

    [TestMethod]
    public async Task AutomaticLandscapeCache_RefreshesToPortraitAndNeverFallsBackToLandscape()
    {
        string root = Directory.CreateTempSubdirectory("preysense-art-landscape-refresh-").FullName;
        try
        {
            // Minimal valid PNG bytes with explicit IHDR dimensions (460x215 landscape vs 600x900 portrait).
            byte[] landscapePng = CreatePngWithDimensions(460, 215);
            byte[] portraitPng = CreatePngWithDimensions(600, 900);

            string cachedLandscape = Path.Combine(root, "steam_730.png");
            await File.WriteAllBytesAsync(cachedLandscape, landscapePng);

            // 1) Landscape automatic cache triggers portrait fetch and replaces with portrait.
            var portraitHandler = new StubHttpHandler(req =>
            {
                string url = req.RequestUri?.ToString() ?? string.Empty;
                if (url.Contains("/730/library_600x900_2x.jpg", StringComparison.OrdinalIgnoreCase))
                    return new HttpResponseMessage(HttpStatusCode.OK) { Content = new ByteArrayContent(portraitPng) };
                return new HttpResponseMessage(HttpStatusCode.NotFound);
            });

            using (var http = new HttpClient(portraitHandler))
            using (var service = new GameArtworkService(root, http, () => null))
            {
                var profile = new GameProfile { SteamAppId = 730, CachedArtworkPath = cachedLandscape };
                string? resolved = await service.ResolveArtworkAsync(profile, new GamesConfig());
                Assert.IsNotNull(resolved);
                Assert.IsGreaterThan(0, portraitHandler.RequestCount);
                Assert.IsFalse(GameArtworkService.IsLandscapeImageFile(resolved), "Refreshed artwork should be portrait.");
            }

            // 2) When portrait fetch fails, stale landscape cache is not returned as portrait artwork.
            foreach (string existing in Directory.GetFiles(root, "steam_730.*"))
                File.Delete(existing);
            await File.WriteAllBytesAsync(cachedLandscape, landscapePng);
            var offlineHandler = new StubHttpHandler(_ => new HttpResponseMessage(HttpStatusCode.NotFound));
            using (var http = new HttpClient(offlineHandler))
            using (var service = new GameArtworkService(root, http, () => null))
            {
                var profile = new GameProfile { SteamAppId = 730, CachedArtworkPath = cachedLandscape };
                string? resolved = await service.ResolveArtworkAsync(profile, new GamesConfig());
                Assert.IsNull(resolved, "Portrait resolution must not fall back to cached landscape artwork.");
                Assert.IsGreaterThan(0, offlineHandler.RequestCount);
            }

            // 3) Ignore a legacy landscape custom path while preserving the user's file and setting.
            string customLandscape = Path.Combine(root, "custom-wide.png");
            await File.WriteAllBytesAsync(customLandscape, landscapePng);
            var noCallHandler = new StubHttpHandler(_ => new HttpResponseMessage(HttpStatusCode.OK) { Content = new ByteArrayContent(portraitPng) });
            using (var http = new HttpClient(noCallHandler))
            using (var service = new GameArtworkService(root, http, () => null))
            {
                var profile = new GameProfile { SteamAppId = 730, CustomArtworkPath = customLandscape, CachedArtworkPath = cachedLandscape };
                string? resolved = await service.ResolveArtworkAsync(profile, new GamesConfig(), refresh: true);
                Assert.IsTrue(GameArtworkService.IsPortraitImageFile(resolved));
                Assert.AreEqual(customLandscape, profile.CustomArtworkPath);
                CollectionAssert.AreEqual(landscapePng, await File.ReadAllBytesAsync(customLandscape));
                Assert.IsGreaterThan(0, noCallHandler.RequestCount);
            }
        }
        finally { Directory.Delete(root, recursive: true); }
    }

    [TestMethod]
    public async Task ResolveArtwork_UsesAndCachesSteamGridDbIconOnlyAfterPortraitSourcesFail()
    {
        string root = Directory.CreateTempSubdirectory("preysense-art-icon-").FullName;
        try
        {
            var requested = new List<string>();
            var handler = new StubHttpHandler(request =>
            {
                string url = request.RequestUri!.AbsoluteUri;
                requested.Add(url);
                if (url.Contains("/icons/steam/730?", StringComparison.Ordinal))
                    return new HttpResponseMessage(HttpStatusCode.OK)
                    {
                        Content = new StringContent("""{"success":true,"data":[{"url":"https://cdn2.steamgriddb.com/icon/game.png","width":256,"height":256}]}""")
                    };
                if (url.EndsWith("/icon/game.png", StringComparison.Ordinal))
                    return new HttpResponseMessage(HttpStatusCode.OK)
                    {
                        Content = new ByteArrayContent(CreatePngWithDimensions(256, 256))
                    };
                return new HttpResponseMessage(HttpStatusCode.NotFound);
            });
            using var http = new HttpClient(handler);
            using var service = new GameArtworkService(root, http, () => null);
            var profile = new GameProfile { SteamAppId = 730 };
            var config = new GamesConfig { SteamGridDbApiKey = "fixture" };

            string? icon = await service.ResolveArtworkAsync(profile, config);
            Assert.IsTrue(GameArtworkService.IsFallbackIconPath(icon));
            int iconIndex = requested.FindIndex(url => url.Contains("/icons/steam/", StringComparison.Ordinal));
            Assert.IsGreaterThan(0, iconIndex);
            Assert.IsTrue(requested.Take(iconIndex).Any(url => url.Contains("library_600x900", StringComparison.Ordinal)));
            int requestCount = requested.Count;
            Assert.AreEqual(icon, await service.ResolveArtworkAsync(profile, config));
            Assert.HasCount(requestCount, requested);
        }
        finally { Directory.Delete(root, recursive: true); }
    }

    [TestMethod]
    public async Task Refresh_RejectsSmallerCoverAndKeepsHighResolutionCache()
    {
        string root = Directory.CreateTempSubdirectory("preysense-art-quality-").FullName;
        try
        {
            string existing = Path.Combine(root, "steam_730.png");
            byte[] highQuality = CreatePngWithDimensions(1200, 1800);
            await File.WriteAllBytesAsync(existing, highQuality);
            using var http = new HttpClient(new StubHttpHandler(_ => new HttpResponseMessage(HttpStatusCode.OK)
            {
                Content = new ByteArrayContent(CreatePngWithDimensions(600, 900))
            }));
            using var service = new GameArtworkService(root, http, () => null);
            var profile = new GameProfile { SteamAppId = 730, CachedArtworkPath = existing };

            Assert.AreEqual(existing, await service.ResolveArtworkAsync(profile, new GamesConfig(), refresh: true));
            CollectionAssert.AreEqual(highQuality, await File.ReadAllBytesAsync(existing));
        }
        finally { Directory.Delete(root, recursive: true); }
    }

    [TestMethod]
    public async Task ResolveArtwork_UsesVerifiedSteamClientIconWhenNoCoverIsAvailable()
    {
        string root = Directory.CreateTempSubdirectory("preysense-steam-icon-").FullName;
        try
        {
            string library = Directory.CreateDirectory(Path.Combine(root, "appcache", "librarycache", "730")).FullName;
            string icon = Path.Combine(library, new string('a', 40) + ".jpg");
            byte[] square = CreatePngWithDimensions(64, 64);
            await File.WriteAllBytesAsync(icon, square);
            var handler = new StubHttpHandler(_ => new HttpResponseMessage(HttpStatusCode.NotFound));
            using var http = new HttpClient(handler);
            using var service = new GameArtworkService(Path.Combine(root, "covers"), http, () => root);
            var profile = new GameProfile { SteamAppId = 730 };

            string? resolved = await service.ResolveArtworkAsync(profile, new GamesConfig());
            Assert.IsNotNull(resolved);
            StringAssert.EndsWith(resolved, "steam_730_steam_icon.jpg");
            Assert.IsTrue(GameArtworkService.IsFallbackIconPath(resolved));
            CollectionAssert.AreEqual(square, await File.ReadAllBytesAsync(resolved));
            int requestCount = handler.RequestCount;
            Assert.AreEqual(resolved, await service.ResolveArtworkAsync(profile, new GamesConfig()));
            Assert.AreEqual(requestCount, handler.RequestCount);
        }
        finally { Directory.Delete(root, recursive: true); }
    }

    [TestMethod]
    public async Task OldCachedIconRemainsAvailableAndCanBeUpgradedByConcurrentCoverRequests()
    {
        string root = Directory.CreateTempSubdirectory("preysense-art-old-icon-").FullName;
        try
        {
            string icon = Path.Combine(root, "steam_730_steam_icon.jpg");
            await File.WriteAllBytesAsync(icon, CreatePngWithDimensions(64, 64));
            File.SetLastWriteTimeUtc(icon, DateTime.UtcNow.AddYears(-1));
            var handler = new StubHttpHandler(_ => new HttpResponseMessage(HttpStatusCode.OK)
            {
                Content = new ByteArrayContent(CreatePngWithDimensions(480, 720))
            });
            using var http = new HttpClient(handler);
            using var first = new GameArtworkService(root, http, () => null);
            using var second = new GameArtworkService(root, http, () => null);
            var profile = new GameProfile { SteamAppId = 730, CachedArtworkPath = icon };

            Assert.AreEqual(icon, first.FindLocalArtwork(profile, new GamesConfig()));
            var results = await Task.WhenAll(first.ResolveArtworkAsync(profile), second.ResolveArtworkAsync(profile));
            Assert.AreEqual(1, handler.RequestCount);
            Assert.AreEqual(results[0], results[1]);
            Assert.IsTrue(GameArtworkService.IsPortraitImageFile(results[0]));
            Assert.IsTrue(File.Exists(icon));
        }
        finally { Directory.Delete(root, recursive: true); }
    }

    [TestMethod]
    public void ExtendedWebpPortraitIsRecognizedWithoutRemovingTheCacheFile()
    {
        string root = Directory.CreateTempSubdirectory("preysense-art-webp-").FullName;
        try
        {
            string path = Path.Combine(root, "steam_730.webp");
            byte[] header = "RIFF0000WEBPVP8X00000000000000"u8.ToArray();
            header[20] = 0;
            header[24] = 0xdf;
            header[25] = 1;
            header[26] = 0;
            header[27] = 0xcf;
            header[28] = 2;
            header[29] = 0;
            File.WriteAllBytes(path, header);
            using var service = new GameArtworkService(root, steamPathProvider: () => null);
            Assert.AreEqual(path, service.FindLocalArtwork(new GameProfile { SteamAppId = 730 }, null));
            Assert.IsTrue(File.Exists(path));
        }
        finally { Directory.Delete(root, recursive: true); }
    }

    [TestMethod]
    public async Task ManualCampaignProfile_UsesTitleSpecificHashedSteamPortrait()
    {
        string root = Directory.CreateTempSubdirectory("preysense-art-steam-assets-").FullName;
        try
        {
            const string revision = "c71bc2cb60e440d1a0d2435d0c06c4d4a4050edf";
            var handler = new StubHttpHandler(request =>
            {
                var url = request.RequestUri!;
                if (url.AbsolutePath.Contains("storesearch"))
                {
                    Assert.DoesNotContain("4 SP", Uri.UnescapeDataString(url.Query));
                    return new(HttpStatusCode.OK) { Content = new StringContent(
                        """{"items":[{"id":4435490,"name":"Call of Duty: Modern Warfare 4","type":"app"}]}""") };
                }
                if (url.AbsolutePath.Contains("GetItems"))
                    return new(HttpStatusCode.OK) { Content = new StringContent(
                        """{"response":{"store_items":[{"appid":4435490,"assets":{"library_capsule_2x":"REV/library_capsule_2x.jpg"}}]}}"""
                            .Replace("REV", revision)) };
                if (url.AbsolutePath.EndsWith($"{revision}/library_capsule_2x.jpg", StringComparison.Ordinal))
                    return new(HttpStatusCode.OK) { Content = new ByteArrayContent(ValidPng) };
                return new(HttpStatusCode.NotFound);
            });
            using var http = new HttpClient(handler);
            using var resolver = new GameArtworkService(root, http, () => null);
            var profile = new GameProfile { DisplayName = "Call of Duty: Modern Warfare 4 SP", ExecutablePath = @"D:\Games\MW4\sp26-cod.exe" };

            string? path = await resolver.ResolveArtworkAsync(profile);
            Assert.IsTrue(GameArtworkService.IsPortraitImageFile(path));
            int requests = handler.RequestCount;
            Assert.AreEqual(path, await resolver.ResolveArtworkAsync(profile));
            Assert.AreEqual(requests, handler.RequestCount);
        }
        finally { Directory.Delete(root, recursive: true); }
    }

    private static byte[] CreatePngWithDimensions(int width, int height)
    {
        byte[] png = new byte[24];
        byte[] sig = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, (byte)'I', (byte)'H', (byte)'D', (byte)'R'];
        sig.CopyTo(png, 0);
        System.Buffers.Binary.BinaryPrimitives.WriteInt32BigEndian(png.AsSpan(16, 4), width);
        System.Buffers.Binary.BinaryPrimitives.WriteInt32BigEndian(png.AsSpan(20, 4), height);
        return png;
    }

    private sealed class StubHttpHandler(Func<HttpRequestMessage, HttpResponseMessage> responder) : HttpMessageHandler
    {
        public int RequestCount { get; private set; }

        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken)
        {
            RequestCount++;
            return Task.FromResult(responder(request));
        }
    }
}
