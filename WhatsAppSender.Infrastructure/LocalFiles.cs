namespace WhatsAppSender.Infrastructure;

public sealed class LocalFiles
{
    public string Root { get; }
    public string Profile => Path.Combine(Root, "Browser");
    public string Database => Path.Combine(Root, "sender.sqlite");
    public string Log => Path.Combine(Root, "errors.log");
    private readonly object _logLock = new();

    public LocalFiles()
    {
        var app = AppContext.BaseDirectory;
        Root = File.Exists(Path.Combine(app, "portable.flag"))
            ? Path.Combine(app, "Data")
            : Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "WhatsAppSenderPro");
        Directory.CreateDirectory(Root);
        var browsers = Path.Combine(app, "Browsers");
        if (Directory.Exists(browsers)) Environment.SetEnvironmentVariable("PLAYWRIGHT_BROWSERS_PATH", browsers);
    }

    public void Record(Exception error)
    {
        lock (_logLock)
        {
            try
            {
                // Playwright errors may include a phone number in a navigation URL.
                if (File.Exists(Log) && new FileInfo(Log).Length > 2_000_000) File.Delete(Log);
                File.AppendAllText(Log, $"{DateTimeOffset.Now:O} {error.GetType().Name} {error.StackTrace}{Environment.NewLine}");
            }
            catch (IOException) { }
            catch (UnauthorizedAccessException) { }
        }
    }
}
