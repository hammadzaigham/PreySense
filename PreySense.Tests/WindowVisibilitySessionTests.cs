using PreySense.Frontend.Services;

namespace PreySense.Tests;

[TestClass]
public class WindowVisibilitySessionTests
{
    [TestMethod]
    public void DuplicateHide_IsIdempotent()
    {
        var session = new WindowVisibilitySession();
        long shown = session.BeginShow();
        session.CompleteShow(shown);
        Assert.IsTrue(session.BeginHide());
        Assert.IsFalse(session.BeginHide());
        Assert.IsTrue(session.IsHidden);
        Assert.IsTrue(session.IsClosing);
    }

    [TestMethod]
    public void AlreadyHidden_BeginHide_IsNoOp()
    {
        var session = new WindowVisibilitySession();
        Assert.IsTrue(session.IsHidden);
        Assert.IsFalse(session.BeginHide());
        Assert.IsFalse(session.IsClosing);
    }

    [TestMethod]
    public void StaleClickAwayEvent_CannotHideANewerShowRequest()
    {
        var session = new WindowVisibilitySession();
        long clickAwayRevision = session.Revision;
        long showRevision = session.BeginShow();
        Assert.IsFalse(session.CanAutoHide(showRevision));
        session.CompleteShow(showRevision);
        Assert.IsFalse(session.CanAutoHide(clickAwayRevision));
        Assert.IsTrue(session.CanAutoHide(showRevision));
    }

    [TestMethod]
    public void OverlappingShows_OnlyLatestCompletionCanReleaseOpenGuard()
    {
        var session = new WindowVisibilitySession();
        session.BeginHide();
        session.CompleteHide(session.Revision);
        long first = session.BeginShow();
        long second = session.BeginShow();
        session.CompleteShow(first);
        Assert.IsTrue(session.IsOpening);
        session.CompleteShow(second);
        Assert.IsFalse(session.IsOpening);
    }

    [TestMethod]
    public void ExplicitHideDuringShow_IsNotUndoneByOldCompletion()
    {
        var session = new WindowVisibilitySession();
        long showing = session.BeginShow();
        session.BeginHide();
        session.CompleteShow(showing);
        Assert.IsTrue(session.IsHidden);
        Assert.IsFalse(session.IsOpening);
        Assert.IsFalse(session.CanAutoHide(session.Revision));
    }

    [TestMethod]
    public void ForegroundAcquiredDuringOpeningSurvivesUntilTheTransitionCompletes()
    {
        var session = new WindowVisibilitySession();
        long showing = session.BeginShow();
        session.RecordForeground(true);
        Assert.IsFalse(session.ShouldAutoHide(showing, false));
        session.CompleteShow(showing);
        Assert.IsTrue(session.ShouldAutoHide(showing, false));
    }

    [TestMethod]
    public void DashboardHidesOnExternalFocusAfterOpeningEvenWhenActivationWasDenied()
    {
        var session = new WindowVisibilitySession();
        long showing = session.BeginShow();
        Assert.IsFalse(session.ShouldAutoHide(showing, false, requirePriorForeground: false));
        session.CompleteShow(showing);
        Assert.IsFalse(session.ShouldAutoHide(showing, true, requirePriorForeground: false));
        Assert.IsTrue(session.ShouldAutoHide(showing, false, requirePriorForeground: false));
    }

    [TestMethod]
    public void ReversingHideCannotCommitTheOlderAnimation()
    {
        var session = new WindowVisibilitySession();
        long firstShow = session.BeginShow();
        session.CompleteShow(firstShow);
        Assert.IsTrue(session.BeginHide());
        long interruptedHide = session.Revision;

        long latestShow = session.BeginShow();
        session.CompleteHide(interruptedHide);
        Assert.IsFalse(session.IsHidden);
        Assert.IsTrue(session.IsOpening);
        session.CompleteShow(latestShow);
        Assert.IsTrue(session.CanAutoHide(latestShow));
    }

    [TestMethod]
    public void ShowBeforeWindowsActivatesTheApp_DoesNotImmediatelyHide()
    {
        var session = new WindowVisibilitySession();
        long revision = session.BeginShow();
        session.CompleteShow(revision);
        Assert.IsFalse(session.ShouldAutoHide(revision, false));
        Assert.IsFalse(session.ShouldAutoHide(revision, null));
        Assert.IsFalse(session.ShouldAutoHide(revision, true));
        Assert.IsTrue(session.ShouldAutoHide(revision, false));
    }

    [TestMethod]
    public void ReopeningRequiresNewForegroundOwnershipBeforeAutoHide()
    {
        var session = new WindowVisibilitySession();
        long first = session.BeginShow();
        session.CompleteShow(first);
        session.RecordForeground(true);
        Assert.IsTrue(session.ShouldAutoHide(first, false));
        session.BeginHide();
        session.CompleteHide(session.Revision);
        long second = session.BeginShow();
        session.CompleteShow(second);
        Assert.IsFalse(session.ShouldAutoHide(first, true));
        Assert.IsFalse(session.ShouldAutoHide(second, false));
    }

    [TestMethod]
    public void TransientForegroundGap_DoesNotHideUntilHadForeground()
    {
        var session = new WindowVisibilitySession();
        session.RecordForeground(true);
        long pendingHide = session.Revision;
        long opening = session.BeginShow();
        Assert.IsFalse(session.ShouldAutoHide(pendingHide, false));
        Assert.IsFalse(session.ShouldAutoHide(opening, false));
        session.CompleteShow(opening);
        Assert.IsFalse(session.ShouldAutoHide(opening, false), "A temporary foreground gap must not hide before activation.");
        session.RecordForeground(true);
        Assert.IsFalse(session.ShouldAutoHide(opening, true));
        Assert.IsTrue(session.ShouldAutoHide(opening, false), "Click-away must still hide after activation.");
    }

    [TestMethod]
    public void RepeatedShowHideCycles_DoNotLeaveStaleForegroundOrClosingState()
    {
        var session = new WindowVisibilitySession();
        for (int i = 0; i < 5; i++)
        {
            long rev = session.BeginShow();
            Assert.IsFalse(session.IsHidden);
            Assert.IsTrue(session.IsOpening);
            Assert.IsFalse(session.IsClosing);
            session.CompleteShow(rev);
            Assert.IsFalse(session.ShouldAutoHide(rev, false));
            session.RecordForeground(true);
            Assert.IsTrue(session.ShouldAutoHide(rev, false));

            Assert.IsTrue(session.BeginHide());
            Assert.IsTrue(session.IsHidden);
            Assert.IsTrue(session.IsClosing);
            session.CompleteHide(session.Revision);
            Assert.IsFalse(session.IsClosing);
        }
    }
}

[TestClass]
[DoNotParallelize]
public class AutoHideScopeTests
{
    [TestInitialize]
    public void ResetScope() => AutoHideScope.ResetForTests();

    [TestMethod]
    public void NestedEnter_ReleasesOnlyWhenAllDisposed()
    {
        Assert.IsFalse(AutoHideScope.IsSuppressed);
        var outer = AutoHideScope.Enter();
        Assert.IsTrue(AutoHideScope.IsSuppressed);
        var inner = AutoHideScope.Enter();
        Assert.IsTrue(AutoHideScope.IsSuppressed);
        inner.Dispose();
        Assert.IsTrue(AutoHideScope.IsSuppressed);
        outer.Dispose();
        Assert.IsFalse(AutoHideScope.IsSuppressed);
    }

    [TestMethod]
    public void Dispose_IsIdempotent()
    {
        var scope = AutoHideScope.Enter();
        scope.Dispose();
        scope.Dispose();
        Assert.IsFalse(AutoHideScope.IsSuppressed);
    }

    [TestMethod]
    public void UsingScope_ReleasesOnException()
    {
        Assert.IsFalse(AutoHideScope.IsSuppressed);
        try
        {
            using var _ = AutoHideScope.Enter();
            Assert.IsTrue(AutoHideScope.IsSuppressed);
            throw new InvalidOperationException("boom");
        }
        catch (InvalidOperationException)
        {
        }

        Assert.IsFalse(AutoHideScope.IsSuppressed);
    }

    [TestMethod]
    public void ScopeExited_FiresOnlyWhenOutermostScopeDisposes()
    {
        int exitedCount = 0;
        AutoHideScope.ScopeExited += () => exitedCount++;

        var outer = AutoHideScope.Enter();
        var inner = AutoHideScope.Enter();
        inner.Dispose();
        Assert.AreEqual(0, exitedCount);
        inner.Dispose();
        Assert.AreEqual(0, exitedCount);

        outer.Dispose();
        Assert.AreEqual(1, exitedCount);
        outer.Dispose();
        Assert.AreEqual(1, exitedCount);
    }
}

[TestClass]
public class FlyoutGroupCoordinatorTests
{
    [TestMethod]
    public void OpeningGroupB_HidesGroupA_AndDismissingGroupBDoesNotReopenGroupA()
    {
        var coordinator = new FlyoutGroupCoordinator();
        long dashRev = coordinator.Dashboard.BeginShow();
        coordinator.Dashboard.CompleteShow(dashRev);

        bool featureWindowVisible = true;
        int reopenCalls = 0;

        coordinator.PrepareShowGroupB(() =>
        {
            if (coordinator.Dashboard.BeginHide())
                coordinator.Dashboard.CompleteHide(coordinator.Dashboard.Revision);
            featureWindowVisible = false;
        });

        long quickRev = coordinator.QuickGaming.BeginShow();
        coordinator.QuickGaming.CompleteShow(quickRev);

        Assert.IsTrue(coordinator.Dashboard.IsHidden);
        Assert.IsFalse(featureWindowVisible);
        Assert.IsFalse(coordinator.QuickGaming.IsHidden);

        // Dismissing Group B (Escape / Close / Predator+G / click-away) must not reopen Group A.
        Assert.IsTrue(coordinator.QuickGaming.BeginHide());
        coordinator.QuickGaming.CompleteHide(coordinator.QuickGaming.Revision);

        Assert.IsTrue(coordinator.QuickGaming.IsHidden);
        Assert.IsTrue(coordinator.Dashboard.IsHidden);
        Assert.IsFalse(featureWindowVisible);
        Assert.AreEqual(0, reopenCalls);
    }

    [TestMethod]
    public void OpeningGroupA_DismissesOpenOrClosingGroupB()
    {
        var coordinator = new FlyoutGroupCoordinator();
        long quickRev = coordinator.QuickGaming.BeginShow();
        coordinator.QuickGaming.CompleteShow(quickRev);

        int dismissCount = 0;
        coordinator.PrepareShowGroupA(() =>
        {
            dismissCount++;
            if (coordinator.QuickGaming.BeginHide())
                coordinator.QuickGaming.CompleteHide(coordinator.QuickGaming.Revision);
            else
                coordinator.QuickGaming.CompleteHide(coordinator.QuickGaming.Revision);
        });

        Assert.AreEqual(1, dismissCount);
        Assert.IsTrue(coordinator.QuickGaming.IsHidden);
        Assert.IsFalse(coordinator.QuickGaming.IsClosing);

        // Even while Group B is mid-exit (IsHidden=true, IsClosing=true), opening Group A dismisses it immediately.
        long quickRev2 = coordinator.QuickGaming.BeginShow();
        coordinator.QuickGaming.CompleteShow(quickRev2);
        Assert.IsTrue(coordinator.QuickGaming.BeginHide());
        Assert.IsTrue(coordinator.QuickGaming.IsClosing);

        coordinator.PrepareShowGroupA(() =>
        {
            dismissCount++;
            coordinator.QuickGaming.CompleteHide(coordinator.QuickGaming.Revision);
        });

        Assert.AreEqual(2, dismissCount);
        Assert.IsFalse(coordinator.QuickGaming.IsClosing);
    }

    [TestMethod]
    public void QuickGaming_InternalForegroundDoesNotAutoHide_ExternalClickAwayDoes()
    {
        var coordinator = new FlyoutGroupCoordinator();
        long quickRev = coordinator.QuickGaming.BeginShow();
        coordinator.QuickGaming.CompleteShow(quickRev);

        // Internal dropdown / tooltip / PreySense dialog keeps applicationForeground == true.
        Assert.IsFalse(coordinator.QuickGaming.ShouldAutoHide(quickRev, true));
        Assert.IsFalse(coordinator.QuickGaming.ShouldAutoHide(quickRev, true));

        // Clicking outside PreySense sends applicationForeground == false and triggers dismissal.
        Assert.IsTrue(coordinator.QuickGaming.ShouldAutoHide(quickRev, false));
    }
}
