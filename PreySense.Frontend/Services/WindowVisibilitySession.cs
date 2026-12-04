namespace PreySense.Frontend.Services;

/// <summary>
/// Flyout hide/show revision tracking. UI-thread-owned; no native window calls.
/// </summary>
internal sealed class WindowVisibilitySession
{
    public long Revision { get; private set; }
    public bool IsHidden { get; private set; } = true;
    public bool IsOpening { get; private set; }
    public bool IsClosing { get; private set; }
    private bool _hasHadForeground;

    public bool BeginHide()
    {
        if (IsHidden && !IsOpening) return false;
        IsHidden = true;
        IsOpening = false;
        IsClosing = true;
        _hasHadForeground = false;
        Revision++;
        return true;
    }

    public void CompleteHide(long revision)
    {
        if (revision != Revision) return;
        IsClosing = false;
    }

    public long BeginShow()
    {
        IsHidden = false;
        IsClosing = false;
        IsOpening = true;
        _hasHadForeground = false;
        return ++Revision;
    }

    public void CompleteShow(long revision)
    {
        if (revision != Revision) return;
        IsOpening = false;
    }

    public void RecordForeground(bool? applicationForeground)
    {
        if (!IsHidden && applicationForeground == true)
            _hasHadForeground = true;
    }

    public bool ShouldAutoHide(long revision, bool? applicationForeground, bool requirePriorForeground = true)
    {
        if (revision != Revision) return false;
        RecordForeground(applicationForeground);
        return CanAutoHide(revision) && (!requirePriorForeground || _hasHadForeground) && applicationForeground == false;
    }

    public bool CanAutoHide(long revision) =>
        revision == Revision && !IsHidden && !IsOpening && !IsClosing;
}

/// <summary>
/// Coordinates mutually exclusive Group A (Dashboard and ordinary feature windows)
/// and Group B (Game Launcher / Game Tuning flyouts).
/// </summary>
internal sealed class FlyoutGroupCoordinator
{
    public WindowVisibilitySession Dashboard { get; } = new();
    public WindowVisibilitySession QuickGaming { get; } = new();

    public void PrepareShowGroupA(Action dismissQuickGaming)
    {
        if (!QuickGaming.IsHidden || QuickGaming.IsClosing)
            dismissQuickGaming();
    }

    public void PrepareShowGroupB(Action hideGroupA) => hideGroupA();
}
