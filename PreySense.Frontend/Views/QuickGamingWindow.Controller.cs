using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Automation.Peers;
using System.Windows.Automation.Provider;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Threading;
using PreySense.Frontend.ViewModels;

namespace PreySense.Frontend.Views;

public partial class QuickGamingWindow
{
    private DispatcherTimer? _controllerTimer;
    private readonly ushort[] _priorControllerButtons = new ushort[4];
    private bool _primeController;

    private void InitializeLauncherController()
    {
        _controllerTimer = new DispatcherTimer(DispatcherPriority.Background) { Interval = TimeSpan.FromMilliseconds(65) };
        _controllerTimer.Tick += ReadController;
        Activated += (_, _) =>
        {
            _primeController = true;
            _controllerTimer.Start();
        };
        Deactivated += (_, _) => _controllerTimer.Stop();
    }

    private void ReadController(object? sender, EventArgs e)
    {
        const ushort up = 0x0001, down = 0x0002, left = 0x0004, right = 0x0008, back = 0x2000, confirm = 0x1000, favorite = 0x4000;
        ushort pressed = 0;
        for (uint controller = 0; controller < _priorControllerButtons.Length; controller++)
        {
            ushort current = 0;
            if (XInputGetState(controller, out var state) == 0)
            {
                current = state.Buttons;
                if (state.LeftX < -16000) current |= left;
                if (state.LeftX > 16000) current |= right;
                if (state.LeftY < -16000) current |= down;
                if (state.LeftY > 16000) current |= up;
            }
            pressed |= (ushort)(current & ~_priorControllerButtons[controller]);
            _priorControllerButtons[controller] = current;
        }

        if (_primeController)
        {
            _primeController = false;
            return;
        }
        if ((pressed & back) != 0)
            Close();
        else if ((pressed & favorite) != 0 && Keyboard.FocusedElement is DependencyObject favFocus && FindCardDataContext(favFocus) is { } card)
            ToggleFavorite(card);
        else if ((pressed & confirm) != 0)
        {
            if (Keyboard.FocusedElement is Controls.PortraitGameCard { DataContext: GameCardItem launchCard })
                TryLaunchCard(launchCard);
            else if (Keyboard.FocusedElement is Button { IsEnabled: true } button)
                (new ButtonAutomationPeer(button).GetPattern(PatternInterface.Invoke) as IInvokeProvider)?.Invoke();
        }
        else if ((pressed & up) != 0)
            MoveCardFocus(-1, 0);
        else if ((pressed & down) != 0)
            MoveCardFocus(1, 0);
        else if ((pressed & left) != 0)
            MoveCardFocus(0, -1);
        else if ((pressed & right) != 0)
            MoveCardFocus(0, 1);
    }

    private void MoveCardFocus(int rows, int columns)
    {
        Services.DashboardNavigationFocus.NotifyControllerNavigation();
        if (GameRows.Items.Count == 0)
        {
            if (EmptyLibraryPanel.IsVisible)
            {
                if (Keyboard.FocusedElement == AddGameButton && columns > 0)
                    ImportButton.Focus();
                else if (Keyboard.FocusedElement == ImportButton && columns < 0)
                    AddGameButton.Focus();
                else
                    AddGameButton.Focus();
            }
            else if (SearchBox.IsEnabled)
            {
                SearchBox.Focus();
            }
            return;
        }

        int row = 0, column = 0;
        if (Keyboard.FocusedElement is DependencyObject focused && FindCardDataContext(focused) is { } selected)
        {
            for (int i = 0; i < GameRows.Items.Count; i++)
            {
                int index = Array.IndexOf((GameCardItem[])GameRows.Items[i], selected);
                if (index < 0)
                    continue;
                row = i + rows;
                column = index + columns;
                break;
            }
        }
        if (row < 0)
        {
            SearchBox.Focus();
            return;
        }
        if (row >= GameRows.Items.Count || column < 0 || column >= 3)
            return;
        var cards = (GameCardItem[])GameRows.Items[row];
        FocusCardButton(row, Math.Min(column, cards.Length - 1));
    }

    private void FocusCardButton(int row, int column, bool favoriteButton = false)
    {
        GameRows.ScrollIntoView(GameRows.Items[row]);
        GameRows.UpdateLayout();
        if (GameRows.ItemContainerGenerator.ContainerFromIndex(row) is DependencyObject container &&
            FindVisualChild<ItemsControl>(container) is { } cards &&
            cards.ItemContainerGenerator.ContainerFromIndex(column) is DependencyObject card)
        {
            if (favoriteButton)
            {
                FindVisualChild<Button>(card, button =>
                    System.Windows.Automation.AutomationProperties.GetAutomationId(button).StartsWith("QuickGaming.Favorite.", StringComparison.Ordinal))?.Focus();
            }
            else
            {
                FindVisualChild<Controls.PortraitGameCard>(card)?.Focus();
            }
        }
    }

    private static GameCardItem? FindCardDataContext(DependencyObject element) => element switch
    {
        Controls.PortraitGameCard { DataContext: GameCardItem card } => card,
        FrameworkElement { DataContext: GameCardItem card } => card,
        _ => null
    };

    private static T? FindVisualChild<T>(DependencyObject root, Predicate<T>? match = null) where T : DependencyObject
    {
        for (int i = 0; i < VisualTreeHelper.GetChildrenCount(root); i++)
        {
            var child = VisualTreeHelper.GetChild(root, i);
            if (child is T candidate && (match is null || match(candidate)))
                return candidate;
            if (FindVisualChild(child, match) is { } descendant)
                return descendant;
        }
        return null;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct ControllerState
    {
        public uint Packet;
        public ushort Buttons;
        public byte LeftTrigger, RightTrigger;
        public short LeftX, LeftY, RightX, RightY;
    }

    [DllImport("xinput1_4.dll")]
    private static extern uint XInputGetState(uint controller, out ControllerState state);
}
