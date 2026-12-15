// Derived from RaptorSense (https://github.com/aaronparayil/RaptorSense, commit 5fa59de)
// Copyright (C) 2026 aaronparayil and RaptorSense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

using System.Net;
using System.Text;
using PreySense.Lighting.Profiles;

namespace PreySense.Tests.LightingEngine;

[TestClass]
public sealed class SharedAnimationTests
{
    public TestContext TestContext { get; set; } = null!;

    string folder = null!;

    [TestInitialize]
    public void Setup() => folder = Directory.CreateTempSubdirectory("preysense-shared-").FullName;

    [TestCleanup]
    public void Cleanup()
    {
        if (Directory.Exists(folder)) Directory.Delete(folder, recursive: true);
    }

    [TestMethod]
    [DataRow("raptorsense://add-animation/neon-rain", "neon-rain")]
    [DataRow("raptorsense://add-animation/neon-rain/", "neon-rain")]
    [DataRow("RaptorSense://Add-Animation/Neon-Rain", "neon-rain")]
    [DataRow("raptorsense://add-animation/neon-rain.json", "neon-rain")]
    [DataRow("raptorsense://add-animation/neon-rain?from=site", "neon-rain")]
    [DataRow("raptorsense%3A%2F%2Fadd-animation%2Fsweep", "sweep")]
    [DataRow("  raptorsense://add-animation/a1  ", "a1")]
    public void AcceptsTheWebsitesLinks(string link, string slug) =>
        Assert.AreEqual(slug, SharedAnimations.SlugFromLink(link));

    [TestMethod]
    [DataRow(null)]
    [DataRow("")]
    [DataRow("https://aaronparayil.github.io/RaptorSense/animations/sweep.json")]
    [DataRow("raptorsense://add-animation/")]
    [DataRow("raptorsense://add-animation/../profiles/last")]
    [DataRow("raptorsense://add-animation/..%2F..%2Fsecret")]
    [DataRow("raptorsense://add-animation/https://evil.example/x")]
    [DataRow("raptorsense://add-animation/a b")]
    [DataRow("raptorsense://add-animation/-starts-with-dash")]
    [DataRow("raptorsense://delete-everything/sweep")]
    [DataRow("--minimized")]
    public void RefusesAnythingElse(string? link) =>
        Assert.IsNull(SharedAnimations.SlugFromLink(link));

    [TestMethod]
    public void ALinkRoundTrips() =>
        Assert.AreEqual("rainbow-drift", SharedAnimations.SlugFromLink(SharedAnimations.LinkFor("rainbow-drift")));

    [TestMethod]
    public async Task ReadsTheListNewestFirstAndSkipsNonsense()
    {
        var site = new PretendSite
        {
            ["animations/index.json"] = """
                [
                  { "file": "sweep.json", "name": "Sweep", "author": "RaptorSense", "about": "A sweep.", "frames": 21, "music": null, "added": "2026-11-20" },
                  { "file": "../evil.json", "name": "Evil", "author": "x", "frames": 1 },
                  { "file": "no-name.json", "name": "", "author": "x", "frames": 1 },
                  "not an object",
                  { "file": "beat-rain.json", "name": "Beat rain", "author": "Someone", "frames": 8, "music": "beat", "added": "2026-11-21" }
                ]
                """,
        };
        using var http = SharedAnimations.CreateClient(site);
        var list = await SharedAnimations.ListAsync(http, TestContext.CancellationToken);

        CollectionAssert.AreEqual(new[] { "beat-rain", "sweep" }, list.Select(a => a.Slug).ToArray());
        Assert.AreEqual("beat", list[0].Music);
        Assert.IsNull(list[1].Music);
        Assert.AreEqual("A sweep.", list[1].About);
        Assert.IsTrue(site.Asked.All(uri => uri.ToString().StartsWith(SharedAnimations.Site.ToString(), StringComparison.Ordinal)));
    }

    [TestMethod]
    public async Task AddsAFileFromTheWebsiteCleanedAndWithoutReplacingOneAlreadyThere()
    {
        var site = new PretendSite
        {
            ["animations/neon-rain.json"] = "\uFEFF" + """
                { "Name": "Neon rain", "Frames": [ { "Hold": 999, "Fade": 0.2, "Keys": { "q": "#00FF00", "NoSuchKey": "FF0000" } } ], "Music": "BEAT" }
                """,
        };
        using var http = SharedAnimations.CreateClient(site);
        AnimationStore.Save(new() { Name = "Neon rain", Frames = [new()] }, folder);

        var added = await SharedAnimations.AddAsync(http, "neon-rain", folder, TestContext.CancellationToken);

        Assert.AreEqual("Neon rain 2", added.Name);
        Assert.AreEqual("beat", added.Music);
        var frame = added.Frames.Single();
        Assert.AreEqual(60, frame.Hold);
        CollectionAssert.AreEquivalent(new Dictionary<string, string> { ["Q"] = "00FF00" }, frame.Keys);
        Assert.IsNotNull(AnimationStore.Load("Neon rain 2", folder));
        Assert.AreEqual(new Uri(SharedAnimations.Site, "animations/neon-rain.json"), site.Asked.Single());
    }

    [TestMethod]
    public async Task SaysPlainlyWhenItIsGoneTooBigOrNotAnAnimation()
    {
        var site = new PretendSite
        {
            ["animations/huge.json"] = new string(' ', (int)AnimationStore.MaxImportBytes + 10),
            ["animations/junk.json"] = "<html>not json</html>",
        };
        using var http = SharedAnimations.CreateClient(site);
        var cancel = TestContext.CancellationToken;

        var gone = await Assert.ThrowsExactlyAsync<InvalidDataException>(() => SharedAnimations.AddAsync(http, "missing", folder, cancel));
        StringAssert.Contains(gone.Message, "isn't on the website");
        await Assert.ThrowsExactlyAsync<InvalidDataException>(() => SharedAnimations.AddAsync(http, "huge", folder, cancel));
        await Assert.ThrowsExactlyAsync<InvalidDataException>(() => SharedAnimations.AddAsync(http, "junk", folder, cancel));
        await Assert.ThrowsExactlyAsync<InvalidDataException>(() => SharedAnimations.AddAsync(http, "../escape", folder, cancel));
        Assert.IsEmpty(AnimationStore.List(folder));
    }

    sealed class PretendSite : HttpMessageHandler
    {
        readonly Dictionary<string, string> files = [];
        public List<Uri> Asked { get; } = [];

        public string this[string path] { set => files[new Uri(SharedAnimations.Site, path).ToString()] = value; }

        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken)
        {
            Asked.Add(request.RequestUri!);
            Assert.IsTrue(request.Headers.UserAgent.Any(p => p.Product?.Name == "PreySense"));
            return Task.FromResult(files.TryGetValue(request.RequestUri!.ToString(), out var body)
                ? new HttpResponseMessage(HttpStatusCode.OK) { Content = new StringContent(body, Encoding.UTF8, "application/json") }
                : new HttpResponseMessage(HttpStatusCode.NotFound));
        }
    }
}
