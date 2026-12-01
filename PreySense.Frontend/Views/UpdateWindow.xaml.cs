using System;
using System.Diagnostics;
using System.Windows;
using System.Windows.Media;
using PreySense.Frontend.Services;

namespace PreySense.Frontend.Views;

public partial class UpdateWindow : Window
{
    private string? _renderedReleaseNotes;
    private string? _renderedReleaseTag;

    internal int NotesRenderCount { get; private set; }
    internal System.Windows.Documents.FlowDocument? CurrentNotesDocument => NotesViewer.Document;

    public UpdateWindow()
    {
        InitializeComponent();
        Title = $"PreySense • {Loc("Update", "Update")}";
        TitleBar.Subtitle = $" • {Loc("Update", "Update")}";
        TextWhatsNewHeader.Text = Loc("Update_Whats_New", "What's new");
        BtnViewFullNotes.Content = Loc("Update_View_Full_Notes", "View full release notes");

        UpdateCheckService.StateChanged += OnUpdateStateChanged;
        Closed += (_, _) =>
        {
            UpdateCheckService.StateChanged -= OnUpdateStateChanged;
            NotesViewer.Document = null;
            _renderedReleaseNotes = null;
            _renderedReleaseTag = null;
        };
        RefreshUi();
    }

    internal void RefreshUiForTests() => RefreshUi();

    private void OnUpdateStateChanged(object? sender, EventArgs e)
    {
        if (!Dispatcher.HasShutdownStarted)
            Dispatcher.InvokeAsync(RefreshUi);
    }

    private void RefreshUi()
    {
        var state = UpdateCheckService.State;
        var release = UpdateCheckService.AvailableRelease;

        PanelVersionMeta.Visibility = release is not null ? Visibility.Visible : Visibility.Collapsed;
        PanelReleaseNotes.Visibility = release is not null && state is UpdateState.UpdateAvailable or UpdateState.Downloading or UpdateState.Verifying or UpdateState.ReadyToInstall
            ? Visibility.Visible
            : Visibility.Collapsed;
        PanelProgress.Visibility = state is UpdateState.Checking or UpdateState.Downloading or UpdateState.Verifying
            ? Visibility.Visible
            : Visibility.Collapsed;

        if (release is not null)
        {
            if (!string.Equals(_renderedReleaseTag, release.TagName, StringComparison.Ordinal))
            {
                _renderedReleaseTag = release.TagName;
                TextCurrentVersionBadge.Text = UpdateCheckService.DisplayVersion;
                TextNewVersionBadge.Text = release.TagName.StartsWith('v') ? release.TagName : "v" + release.TagName;
                string sizeText = release.AssetSizeBytes is > 0 ? FormatBytes(release.AssetSizeBytes.Value) : "";
                string dateText = release.PublishedAt is { } dt ? dt.LocalDateTime.ToString("d") : "";
                TextSizeAndDate.Text = string.Join(" · ", new[] { sizeText, dateText }.Where(s => !string.IsNullOrEmpty(s)));
            }

            if (NotesViewer.Document is null || !string.Equals(_renderedReleaseNotes, release.ReleaseNotes, StringComparison.Ordinal))
            {
                _renderedReleaseNotes = release.ReleaseNotes;
                NotesViewer.Document = MarkdownNotesRenderer.Render(release.ReleaseNotes);
                NotesRenderCount++;
            }
        }
        else if (NotesViewer.Document is not null)
        {
            NotesViewer.Document = null;
            _renderedReleaseNotes = null;
            _renderedReleaseTag = null;
        }

        switch (state)
        {
            case UpdateState.Idle:
            case UpdateState.Checking:
                SetIcon("Lucide.RefreshCw", "AccentBrush");
                TextStatusTitle.Text = Loc("Update_Checking", "Checking for updates...");
                TextStatusSubtitle.Text = Loc("Update_Checking_Subtitle", "Contacting GitHub Releases for the latest stable version.");
                DownloadProgressBar.IsIndeterminate = true;
                TextProgressLeft.Text = Loc("Update_Checking_Short", "Checking...");
                TextProgressRight.Text = "";
                BtnSecondary.Content = Loc("Cancel", "Cancel");
                BtnSecondary.Visibility = Visibility.Visible;
                BtnPrimary.Visibility = Visibility.Collapsed;
                break;

            case UpdateState.UpToDate:
                SetIcon("Lucide.Check", "SuccessTextBrush");
                TextStatusTitle.Text = Loc("Update_Up_To_Date", "PreySense is up to date");
                TextStatusSubtitle.Text = LocalizationService.Format("Update_Version_Is_Latest_0", UpdateCheckService.DisplayVersion);
                BtnSecondary.Content = Loc("Close", "Close");
                BtnSecondary.Visibility = Visibility.Visible;
                BtnPrimary.Content = Loc("Update_Check_Again", "Check Again");
                BtnPrimary.Visibility = Visibility.Visible;
                break;

            case UpdateState.UpdateAvailable:
                SetIcon("Lucide.Download", "AccentBrush");
                TextStatusTitle.Text = Loc("Update_Available", "Update Available");
                TextStatusSubtitle.Text = Loc("Update_Available_Subtitle", "A newer stable version of PreySense is ready to download.");
                BtnSecondary.Content = Loc("Later", "Later");
                BtnSecondary.Visibility = Visibility.Visible;
                BtnPrimary.Content = Loc("Update_Now", "Update Now");
                BtnPrimary.Visibility = Visibility.Visible;
                break;

            case UpdateState.Downloading:
                SetIcon("Lucide.Download", "AccentBrush");
                TextStatusTitle.Text = Loc("Update_Downloading", "Downloading update...");
                TextStatusSubtitle.Text = release?.AssetName ?? "PreySense.exe";
                if (UpdateCheckService.TotalBytes is > 0)
                {
                    DownloadProgressBar.IsIndeterminate = false;
                    double pct = Math.Clamp(UpdateCheckService.BytesReceived * 100.0 / UpdateCheckService.TotalBytes.Value, 0, 100);
                    DownloadProgressBar.Value = pct;
                    TextProgressLeft.Text = $"{FormatBytes(UpdateCheckService.BytesReceived)} / {FormatBytes(UpdateCheckService.TotalBytes.Value)} ({pct:0}%)";
                }
                else
                {
                    DownloadProgressBar.IsIndeterminate = true;
                    TextProgressLeft.Text = FormatBytes(UpdateCheckService.BytesReceived);
                }
                string speed = UpdateCheckService.BytesPerSecond > 1024 ? $"{FormatBytes((long)UpdateCheckService.BytesPerSecond)}/s" : "";
                string eta = UpdateCheckService.EstimatedRemaining is { TotalSeconds: >= 1 } rem ? $"{(int)rem.TotalSeconds}s" : "";
                TextProgressRight.Text = string.Join(" · ", new[] { speed, eta }.Where(s => !string.IsNullOrEmpty(s)));
                BtnSecondary.Content = Loc("Cancel", "Cancel");
                BtnSecondary.Visibility = Visibility.Visible;
                BtnPrimary.Visibility = Visibility.Collapsed;
                break;

            case UpdateState.Verifying:
                SetIcon("Lucide.ShieldCheck", "AccentBrush");
                TextStatusTitle.Text = Loc("Update_Verifying", "Verifying package...");
                TextStatusSubtitle.Text = Loc("Update_Verifying_Subtitle", "Checking executable integrity before installation.");
                DownloadProgressBar.IsIndeterminate = true;
                TextProgressLeft.Text = Loc("Update_Verifying_Short", "Verifying...");
                TextProgressRight.Text = "";
                BtnSecondary.Visibility = Visibility.Collapsed;
                BtnPrimary.Visibility = Visibility.Collapsed;
                break;

            case UpdateState.ReadyToInstall:
                SetIcon("Lucide.Check", "SuccessTextBrush");
                TextStatusTitle.Text = Loc("Update_Ready", "Ready to install");
                TextStatusSubtitle.Text = Loc("Update_Ready_Subtitle", "PreySense will close cleanly, preserve your settings, and relaunch after updating.");
                BtnSecondary.Content = Loc("Later", "Later");
                BtnSecondary.Visibility = Visibility.Visible;
                BtnPrimary.Content = Loc("Update_Restart_Install", "Restart & Install");
                BtnPrimary.Visibility = Visibility.Visible;
                break;

            case UpdateState.Cancelled:
                SetIcon("Lucide.X", "TextSecondaryBrush");
                TextStatusTitle.Text = Loc("Update_Cancelled", "Update cancelled");
                TextStatusSubtitle.Text = Loc("Update_Cancelled_Subtitle", "Your current PreySense installation was not changed.");
                BtnSecondary.Content = Loc("Close", "Close");
                BtnSecondary.Visibility = Visibility.Visible;
                BtnPrimary.Content = Loc("Retry", "Retry");
                BtnPrimary.Visibility = Visibility.Visible;
                break;

            case UpdateState.Failed:
                SetIcon("Lucide.AlertTriangle", "WarningTextBrush");
                TextStatusTitle.Text = Loc("Update_Failed", "Update failed");
                TextStatusSubtitle.Text = UpdateCheckService.ErrorMessage ?? Loc("Update_Error_Generic", "Unable to complete the update.");
                BtnSecondary.Content = Loc("Close", "Close");
                BtnSecondary.Visibility = Visibility.Visible;
                BtnPrimary.Content = Loc("Retry", "Retry");
                BtnPrimary.Visibility = Visibility.Visible;
                break;
        }

        bool showSecondary = BtnSecondary.Visibility == Visibility.Visible;
        bool showPrimary = BtnPrimary.Visibility == Visibility.Visible;
        ButtonsPanel.Columns = showSecondary && showPrimary ? 2 : 1;
        ButtonsPanel.Visibility = showSecondary || showPrimary ? Visibility.Visible : Visibility.Collapsed;
    }

    private void SetIcon(string iconKey, string brushKey)
    {
        if (TryFindResource(iconKey) is Geometry g) StatusIcon.Data = g;
        StatusIcon.SetResourceReference(ForegroundProperty, brushKey);
    }

    private async void PrimaryButton_Click(object sender, RoutedEventArgs e)
    {
        switch (UpdateCheckService.State)
        {
            case UpdateState.UpToDate:
            case UpdateState.Cancelled:
            case UpdateState.Failed:
                if (UpdateCheckService.AvailableRelease is not null && UpdateCheckService.State == UpdateState.Cancelled)
                    await UpdateCheckService.DownloadUpdateAsync();
                else
                    await UpdateCheckService.CheckNowAsync(userInitiated: true);
                break;

            case UpdateState.UpdateAvailable:
                await UpdateCheckService.DownloadUpdateAsync();
                break;

            case UpdateState.ReadyToInstall:
                var main = Owner as MainWindow ?? Application.Current.MainWindow as MainWindow;
                if (!UpdateCheckService.TryInstallAndRestart(
                    () =>
                    {
                        if (main is null) return false;
                        main.QuitApplication();
                        return true;
                    },
                    out string? err,
                    validateShutdownReady: () => main is not null && !main.Dispatcher.HasShutdownStarted)
                    && !string.IsNullOrEmpty(err))
                {
                    TextStatusTitle.Text = Loc("Update_Failed", "Update failed");
                    TextStatusSubtitle.Text = err;
                }
                break;
        }
    }

    private void SecondaryButton_Click(object sender, RoutedEventArgs e)
    {
        if (UpdateCheckService.State is UpdateState.Checking or UpdateState.Downloading)
        {
            UpdateCheckService.CancelCurrentOperation();
            return;
        }
        if (UpdateCheckService.State == UpdateState.UpdateAvailable)
            UpdateCheckService.DismissAvailableUpdate();
        Close();
    }

    private void ViewFullNotes_Click(object sender, RoutedEventArgs e)
    {
        string url = UpdateCheckService.AvailableRelease?.HtmlUrl ?? UpdateCheckService.ReleasesUrl;
        if (UpdateCheckService.IsTrustedGitHubUrl(url))
        {
            try { Process.Start(new ProcessStartInfo { FileName = url, UseShellExecute = true }); }
            catch { }
        }
    }

    private void CloseButton_Click(object sender, RoutedEventArgs e) => Close();

    private static string FormatBytes(long bytes)
    {
        if (bytes >= 1024 * 1024) return $"{bytes / (1024.0 * 1024.0):0.0} MB";
        if (bytes >= 1024) return $"{bytes / 1024.0:0} KB";
        return $"{bytes} B";
    }

    private static string Loc(string key, string fallback)
    {
        string value = LocalizationService.Get(key);
        return string.Equals(value, key, StringComparison.Ordinal) ? fallback : value;
    }
}
