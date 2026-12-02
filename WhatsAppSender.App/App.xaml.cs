using System;
using System.Threading;
using System.Windows;

namespace WhatsAppSender.App;

public partial class App : Application
{
    private Mutex? _instance;

    protected override void OnStartup(StartupEventArgs e)
    {
        _instance = new Mutex(true, @"Local\WhatsAppSenderPro", out var first);
        if (!first)
        {
            MessageBox.Show("WhatsApp Sender Pro уже запущен.");
            Shutdown();
            return;
        }
        base.OnStartup(e);
    }

    protected override void OnExit(ExitEventArgs e)
    {
        _instance?.Dispose();
        base.OnExit(e);
    }
}
