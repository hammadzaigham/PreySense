using System.Windows;

namespace PreySense.Frontend.Views;

public partial class FanSettingsWindow : Window
{
    public FanSettingsWindow()
    {
        InitializeComponent();
        PreySense.Frontend.Services.WindowTransition.PrepareModal(this);
        Closing += (_, _) =>
        {
            RowCpuMaxRpm.CommitText();
            RowGpuMaxRpm.CommitText();
        };
    }
}
