using System.Net;
using PreySense.Core.Configuration;
using PreySense.Core.Games;
using PreySense.Mode;

namespace PreySense.Tests.Games;

[TestClass]
public class GameArtworkServiceTests
{
    private static readonly byte[] ValidJpeg = [0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46, 0x49, 0x46];
    private static readonly byte[] ValidPng = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00];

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

            // Corrupt cached file is deleted and re-fetched when cache is enabled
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
