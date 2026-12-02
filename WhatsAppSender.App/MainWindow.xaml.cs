using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using Forms = System.Windows.Forms;

namespace WhatsAppSender.App;

public partial class MainWindow : Window
{
    private readonly SenderViewModel _model;
    private readonly Forms.NotifyIcon _tray;
    private bool _exit;

    public MainWindow()
    {
        InitializeComponent();
        _model = new SenderViewModel();
        DataContext = _model;
        InputBindings.Add(new KeyBinding(_model.ImportFile, Key.O, ModifierKeys.Control));
        InputBindings.Add(new KeyBinding(_model.SaveDraft, Key.S, ModifierKeys.Control));
        InputBindings.Add(new KeyBinding(_model.Pause, Key.P, ModifierKeys.Control | ModifierKeys.Shift));
        using var iconStream = Application.GetResourceStream(new Uri("app.ico", UriKind.Relative)).Stream;
        using var icon = new System.Drawing.Icon(iconStream);
        var trayIcon = (System.Drawing.Icon)icon.Clone();
        var menu = new Forms.ContextMenuStrip();
        menu.Items.Add("Открыть", null, (_, _) => Dispatcher.Invoke(Restore));
        menu.Items.Add("Выход", null, (_, _) => Dispatcher.Invoke(Close));
        _tray = new Forms.NotifyIcon { Text = "WhatsApp Sender Pro", Icon = trayIcon, ContextMenuStrip = menu };
        _tray.DoubleClick += (_, _) => Dispatcher.Invoke(Restore);
        _model.Notification += message =>
        {
            _tray.Visible = true;
            _tray.ShowBalloonTip(5000, "WhatsApp Sender Pro", message, Forms.ToolTipIcon.Warning);
        };
        _model.ThemeChanged += ApplyTheme;
        Loaded += async (_, _) => await _model.InitializeAsync();
        StateChanged += (_, _) =>
        {
            if (WindowState != WindowState.Minimized) return;
            _tray.Visible = true;
            Hide();
        };
        Closing += OnClosing;
        Closed += (_, _) => { _tray.Dispose(); menu.Dispose(); trayIcon.Dispose(); };
    }

    private void Restore()
    {
        Show();
        WindowState = WindowState.Normal;
        Activate();
    }

    private async void OnClosing(object? sender, CancelEventArgs e)
    {
        if (_exit) return;
        e.Cancel = true;
        try
        {
            if (!await _model.ShutdownAsync()) return;
            _exit = true;
            Close();
        }
        catch (Exception error) { MessageBox.Show(error.Message); }
    }

    private async void OnDrop(object sender, DragEventArgs e)
    {
        if (e.Data.GetData(DataFormats.FileDrop) is string[] { Length: > 0 } files)
            await _model.ImportPathAsync(files[0]);
    }

    private void ApplyTheme(bool dark)
    {
        string[] keys = ["Surface", "Panel", "Field", "Line", "Ink", "Muted", "Accent", "AccentInk"];
        string[] values = dark
            ? ["#101915", "#192720", "#101C16", "#30483B", "#EFFAF3", "#AAC3B5", "#76E2AF", "#07301D"]
            : ["#EAF1EC", "#F9FCFA", "#F0F7F2", "#C7D9CE", "#15271E", "#496456", "#126843", "#FFFFFF"];
        for (var i = 0; i < keys.Length; i++)
            Resources[keys[i]] = new SolidColorBrush((Color)ColorConverter.ConvertFromString(values[i]));
        if (!OperatingSystem.IsWindowsVersionAtLeast(10, 0, 22621)) return;
        var hwnd = new WindowInteropHelper(this).Handle;
        var darkMode = dark ? 1 : 0;
        var backdrop = 2;
        _ = DwmSetWindowAttribute(hwnd, 20, ref darkMode, sizeof(int));
        if (DwmSetWindowAttribute(hwnd, 38, ref backdrop, sizeof(int)) != 0) return;
        var margins = new Margins { Left = -1 };
        if (DwmExtendFrameIntoClientArea(hwnd, ref margins) == 0 && HwndSource.FromHwnd(hwnd) is { CompositionTarget: { } target })
        {
            target.BackgroundColor = Colors.Transparent;
            Background = Brushes.Transparent;
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct Margins { public int Left, Right, Top, Bottom; }
    [DllImport("dwmapi.dll")]
    private static extern int DwmSetWindowAttribute(IntPtr hwnd, int attribute, ref int value, int size);
    [DllImport("dwmapi.dll")]
    private static extern int DwmExtendFrameIntoClientArea(IntPtr hwnd, ref Margins margins);
}
