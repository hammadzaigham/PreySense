using System;
using System.Collections.Generic;
using System.Windows;

namespace PreySense.Frontend.Views
{
    public partial class CustomModalDialog : Window
    {
        private bool? _result;
        private bool _isDestructiveConfirm;
        private IReadOnlyList<string> _warningItems = Array.Empty<string>();
        public bool AllowClose { get; set; } = true;

        protected override void OnClosing(System.ComponentModel.CancelEventArgs e)
        {
            base.OnClosing(e);
            if (!AllowClose) e.Cancel = true;
        }

        public CustomModalDialog()
        {
            // Use the application's live theme. Standalone diagnostics/tests get a fallback
            // only when there is no application resource dictionary to inherit.
            if (Application.Current?.TryFindResource("AppWindowShellStyle") is null)
            {
                foreach (string name in new[] { "Colors", "Typography", "Spacing", "LucideIcons", "Controls" })
                    Resources.MergedDictionaries.Add(new ResourceDictionary
                    {
                        Source = new Uri($"pack://application:,,,/PreySense;component/Styles/{name}.xaml")
                    });
            }
            InitializeComponent();
            PreySense.Frontend.Services.WindowTransition.PrepareModal(this);
        }

        /// <summary>
        /// Shows the window modally and returns the choice recorded by its custom buttons.
        /// Keeping the result ourselves avoids assigning Window.DialogResult after WPF has
        /// already begun closing the borderless window.
        /// </summary>
        public new bool? ShowDialog()
        {
            using var _ = Services.AutoHideScope.Enter();
            if (Owner is null)
                WindowStartupLocation = WindowStartupLocation.CenterScreen;
            _result = null;
            base.ShowDialog();
            return _result;
        }

        public string HeaderSubtitle
        {
            get => HeaderBar.Subtitle;
            set => HeaderBar.Subtitle = value;
        }

        public string Message
        {
            get => MessageText.Text;
            set => MessageText.Text = value;
        }

        public string WarningTitle
        {
            get => WarningTitleText.Text;
            set => WarningTitleText.Text = value;
        }

        public string WarningMessage
        {
            get => WarningMessageText.Text;
            set
            {
                string text = value ?? string.Empty;
                WarningMessageText.Text = text;
                WarningMessageText.Visibility = string.IsNullOrWhiteSpace(text)
                    ? Visibility.Collapsed
                    : Visibility.Visible;
            }
        }

        public IReadOnlyList<string> WarningItems
        {
            get => _warningItems;
            set
            {
                var items = new List<string>();
                if (value is not null)
                {
                    var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                    foreach (string? item in value)
                    {
                        if (string.IsNullOrWhiteSpace(item))
                            continue;
                        string trimmed = item.Trim();
                        if (seen.Add(trimmed))
                            items.Add(trimmed);
                    }
                }

                _warningItems = items;
                if (items.Count > 0)
                {
                    if (string.IsNullOrWhiteSpace(WarningTitleText.Text))
                        WarningTitleText.Text = "Active NVIDIA GPU Applications";
                    WarningItemsList.ItemsSource = items;
                    WarningPanel.Visibility = Visibility.Visible;
                }
                else
                {
                    WarningItemsList.ItemsSource = null;
                    WarningPanel.Visibility = Visibility.Collapsed;
                }
            }
        }

        public string ConfirmText
        {
            get => ConfirmButton.Content?.ToString() ?? string.Empty;
            set => ConfirmButton.Content = value;
        }

        public string CancelText
        {
            get => CancelButton.Content?.ToString() ?? string.Empty;
            set => CancelButton.Content = value;
        }

        public bool IsDestructiveConfirm
        {
            get => _isDestructiveConfirm;
            set
            {
                _isDestructiveConfirm = value;
                ConfirmButton.SetResourceReference(StyleProperty, value ? "SubtleDangerButtonStyle" : "PrimaryButtonStyle");
            }
        }

        public bool ShowCancelButton
        {
            get => CancelButton.Visibility == Visibility.Visible;
            set
            {
                CancelButton.Visibility = value ? Visibility.Visible : Visibility.Collapsed;
                ButtonsPanel.Columns = value ? 2 : 1;
            }
        }

        private void ConfirmButton_Click(object sender, RoutedEventArgs e)
        {
            _result = true;
            Close();
        }

        private void CancelButton_Click(object sender, RoutedEventArgs e)
        {
            _result = false;
            Close();
        }

        private void CloseButton_Click(object sender, RoutedEventArgs e)
        {
            _result = null;
            Close();
        }
    }
}
