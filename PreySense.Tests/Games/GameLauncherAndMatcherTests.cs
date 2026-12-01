using PreySense.Core.Games;
using PreySense.Mode;

namespace PreySense.Tests.Games;

[TestClass]
public class GameLauncherAndMatcherTests
{
    [TestMethod]
    public void LauncherNeverPassesCliArgumentsToSteamUriOrUrlShortcuts()
    {
        var steamProfile = new GameProfile
        {
            ExecutablePath = @"D:\Steam\steamapps\common\Game\game.exe",
            LaunchTarget = "steam://rungameid/12345",
            LaunchArguments = "-fullscreen -dx12",
            RunAsAdministrator = true
        };

        var steamReq = GameLauncher.BuildLaunchRequest(steamProfile);
        Assert.AreEqual("steam://rungameid/12345", steamReq.Target);
        Assert.AreEqual(string.Empty, steamReq.Arguments);
        Assert.IsTrue(steamReq.IsUriOrShortcut);
        Assert.IsFalse(steamReq.RunAsAdministrator);

        var urlProfile = new GameProfile
        {
            LaunchTarget = @"C:\Users\Test\Desktop\MyGame.url",
            LaunchArguments = "--should-be-stripped",
            RunAsAdministrator = true
        };

        var urlReq = GameLauncher.BuildLaunchRequest(urlProfile);
        Assert.AreEqual(string.Empty, urlReq.Arguments);
        Assert.IsTrue(urlReq.IsUriOrShortcut);
        Assert.IsFalse(urlReq.RunAsAdministrator);
    }

    [TestMethod]
    public void LauncherPreservesArgumentsWorkingDirAndAdminOverrideForDirectExe()
    {
        var exeProfile = new GameProfile
        {
            ExecutablePath = @"D:\Games\MyGame\bin\game.exe",
            LaunchArguments = "-novid",
            RunAsAdministrator = false
        };

        var req = GameLauncher.BuildLaunchRequest(exeProfile, runAsAdminOverride: true);
        Assert.AreEqual(@"D:\Games\MyGame\bin\game.exe", req.Target);
        Assert.AreEqual("-novid", req.Arguments);
        Assert.AreEqual(@"D:\Games\MyGame\bin", req.WorkingDirectory);
        Assert.IsFalse(req.IsUriOrShortcut);
        Assert.IsTrue(req.RunAsAdministrator);
    }

    [TestMethod]
    public void LauncherReturnsFailureWhenTargetDoesNotExist()
    {
        var launcher = new GameLauncher();
        var result = launcher.Launch(new GameProfile
        {
            ExecutablePath = @"Z:\NonExistent\MissingGame_12345.exe"
        });

        Assert.IsFalse(result.Success);
        Assert.IsFalse(string.IsNullOrWhiteSpace(result.ErrorMessage));
    }

    [TestMethod]
    public void MatcherPrefersFullNormalizedPathThenFilenameAcrossRuntimeExecutables()
    {
        var primary = new GameProfile
        {
            Id = "p1",
            ExecutablePath = @"D:\Games\Alpha\launcher.exe",
            RuntimeExecutables = [@"D:\Games\Alpha\bin\Alpha-Win64-Shipping.exe"],
            PowerMode = 5,
            Enabled = true
        };
        var secondarySameName = new GameProfile
        {
            Id = "p2",
            ExecutablePath = @"E:\Other\Alpha-Win64-Shipping.exe",
            PowerMode = 4,
            Enabled = true
        };
        var disabled = new GameProfile
        {
            Id = "p3",
            ExecutablePath = @"D:\Games\Disabled\disabled.exe",
            PowerMode = 5,
            Enabled = false
        };

        var matcher = new GameProfileMatcher([primary, secondarySameName, disabled]);

        // Exact full path beats earlier filename match
        Assert.AreSame(secondarySameName, matcher.Match(@"e:\other\ALPHA-WIN64-SHIPPING.EXE"));

        // RuntimeExecutable exact path match
        Assert.AreSame(primary, matcher.Match(@"D:\Games\Alpha\bin\Alpha-Win64-Shipping.exe"));

        // Filename fallback when full path differs
        Assert.AreSame(primary, matcher.Match(@"C:\Temp\Alpha-Win64-Shipping.exe"));

        // Disabled profile ignored
        Assert.IsNull(matcher.Match(@"D:\Games\Disabled\disabled.exe"));
    }

    [TestMethod]
    public void NormalizeLaunchTargetOverrideCollapsesDuplicateExeAndPreservesOverrides()
    {
        const string exe = @"D:\Games\Alpha\game.exe";

        Assert.IsNull(PreySense.Frontend.Views.GameConfigWindow.NormalizeLaunchTargetOverride(null, exe));
        Assert.IsNull(PreySense.Frontend.Views.GameConfigWindow.NormalizeLaunchTargetOverride("   ", exe));
        Assert.IsNull(PreySense.Frontend.Views.GameConfigWindow.NormalizeLaunchTargetOverride(exe, exe));
        Assert.IsNull(PreySense.Frontend.Views.GameConfigWindow.NormalizeLaunchTargetOverride(@"d:\games\alpha\GAME.EXE", exe));
        Assert.IsNull(PreySense.Frontend.Views.GameConfigWindow.NormalizeLaunchTargetOverride(@"D:\Games\Alpha\bin\..\game.exe", exe));

        Assert.AreEqual("steam://rungameid/12345",
            PreySense.Frontend.Views.GameConfigWindow.NormalizeLaunchTargetOverride("steam://rungameid/12345", exe));
        Assert.AreEqual("com.epicgames.launcher://apps/app-1?action=launch",
            PreySense.Frontend.Views.GameConfigWindow.NormalizeLaunchTargetOverride("com.epicgames.launcher://apps/app-1?action=launch", exe));
        Assert.AreEqual(@"D:\Games\Alpha\launcher.exe",
            PreySense.Frontend.Views.GameConfigWindow.NormalizeLaunchTargetOverride(@"D:\Games\Alpha\launcher.exe", exe));
    }
}
