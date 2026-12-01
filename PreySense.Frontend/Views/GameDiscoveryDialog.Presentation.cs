using System.Windows;

namespace PreySense.Frontend.Views;

public partial class GameDiscoveryDialog
{
    private void RefreshResultPresentation()
    {
        bool hasResults = _candidates.Count > 0;
        bool empty = _hasCompletedDiscovery && !hasResults && ScanProgressBar.Visibility != Visibility.Visible;
        SelectionPanel.Visibility = ResultsPanel.Visibility = ConfirmButton.Visibility =
            hasResults ? Visibility.Visible : Visibility.Collapsed;
        EmptyPanel.Visibility = empty ? Visibility.Visible : Visibility.Collapsed;
        StatusPanel.Visibility = empty ? Visibility.Collapsed : Visibility.Visible;
        FoldersPanel.Visibility = _mode == GameDiscoveryMode.FolderScan && !empty
            ? Visibility.Visible : Visibility.Collapsed;
        DiscoveryFooter.Columns = hasResults ? 2 : 1;
    }
}
