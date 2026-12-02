using System.Text.RegularExpressions;
using Microsoft.Playwright;
using WhatsAppSender.Core;

namespace WhatsAppSender.Browser;

public sealed class WebSender : IWebSender, IAsyncDisposable
{
    private static readonly Uri Production = new("https://web.whatsapp.com/");
    private readonly Uri _site;
    private readonly string _profile;
    private readonly bool _headless;
    private readonly SemaphoreSlim _gate = new(1);
    private IPlaywright? _playwright;
    private IBrowserContext? _context;
    private IPage? _page;

    internal WebSender(string profile, Uri site, bool headless)
    {
        if (site != Production && !site.IsLoopback) throw new ArgumentException("Для тестов допускается только локальный сервер.");
        _profile = profile;
        _site = site;
        _headless = headless;
    }

    public WebSender(string profile) : this(profile, Production, false) { }

    public async Task OpenAsync()
    {
        await _gate.WaitAsync();
        try
        {
            if (_page is { IsClosed: false }) { await _page.BringToFrontAsync(); return; }
            await CloseCoreAsync();
            _playwright = await Playwright.CreateAsync();
            _context = await _playwright.Chromium.LaunchPersistentContextAsync(_profile, new()
            {
                Headless = _headless,
                ChromiumSandbox = OperatingSystem.IsWindows(),
                Channel = "chromium",
                Timeout = 20000
            });
            _context.SetDefaultTimeout(3500);
            _page = _context.Pages.FirstOrDefault() ?? await _context.NewPageAsync();
            await NavigateAsync(_page, _site);
        }
        finally { _gate.Release(); }
    }

    internal async Task CompleteFixtureLoginAsync()
    {
        if (!_site.IsLoopback) throw new InvalidOperationException();
        await _page!.GetByRole(AriaRole.Button, new() { Name = "Connect fixture" }).ClickAsync();
        await _page.Locator("#pane-side").WaitForAsync();
    }

    public async Task<Connection> StateAsync()
    {
        if (!await _gate.WaitAsync(0)) return Connection.Loading;
        try { return await InspectAsync(_page); }
        catch (PlaywrightException) { return _page is { IsClosed: false } ? Connection.Offline : Connection.Closed; }
        finally { _gate.Release(); }
    }

    private async Task<Connection> InspectAsync(IPage? page)
    {
        if (page == null || page.IsClosed) return Connection.Closed;
        if (!Uri.TryCreate(page.Url, UriKind.Absolute, out var url) || url.GetLeftPart(UriPartial.Authority) != _site.GetLeftPart(UriPartial.Authority))
            return Connection.Unsupported;
        if (!await page.EvaluateAsync<bool>("navigator.onLine")) return Connection.Offline;
        if (await HasTextAsync(page, @"(account.{0,60}(restricted|banned)|temporarily banned|too many messages|spam activity|can't use WhatsApp|аккаунт.{0,60}(ограничен|заблокирован)|слишком много сообщений)"))
            return Connection.Restricted;
        if (await HasTextAsync(page, @"^(computer not connected|phone not connected|trying to reach phone|reconnecting|нет подключения|телефон не подключ[её]н|подключение прервано)[.!…]*$"))
            return Connection.Offline;
        if (await VisibleAsync(page.Locator("[data-ref] canvas, canvas[aria-label*='QR'], [data-testid='qrcode']"))
            || await HasTextAsync(page, @"(scan the qr code|отсканируйте qr-код|log into whatsapp web)"))
            return Connection.Login;
        if (await VisibleAsync(page.Locator("#pane-side"))) return Connection.Ready;
        return Connection.Loading;
    }

    public async Task<SendResult> SendAsync(Job job, CancellationToken stop)
    {
        await _gate.WaitAsync();
        var clicked = false;
        try
        {
            stop.ThrowIfCancellationRequested();
            if (await InspectAsync(_page) != Connection.Ready)
                return new(JobStatus.Failed, "WhatsApp Web недоступен. Проверьте окно браузера.", true);
            var page = _page!;
            foreach (var file in job.Message.Files)
                if (!File.Exists(file)) return new(JobStatus.Failed, $"Файл недоступен: {Path.GetFileName(file)}.");
            var phone = job.Phone.TrimStart('+');
            if (!Regex.IsMatch(phone, "^[1-9][0-9]{6,14}$"))
                return new(JobStatus.Failed, "Некорректный международный номер.");
            await NavigateAsync(page, new Uri(_site, $"send?phone={phone}"));
            var composer = page.Locator("#main footer [contenteditable='true'][role='textbox']");
            var ready = await WaitAsync(async () =>
            {
                var connection = await InspectAsync(page);
                if (connection is Connection.Login or Connection.Offline or Connection.Restricted or Connection.Closed or Connection.Unsupported)
                    throw new WebStateException(connection.ToString());
                if (await InvalidNumberAsync(page)) return true;
                return connection == Connection.Ready && await VisibleAsync(composer);
            }, TimeSpan.FromSeconds(30), stop);
            if (!ready) return new(JobStatus.Failed, "Чат не загрузился или интерфейс изменился.", true);
            if (await InvalidNumberAsync(page)) return new(JobStatus.Skipped, "Номер недоступен в WhatsApp.");
            await RequireClearUiAsync(page);
            if (job.Message.RenameContact)
            {
                await SaveContactNameAsync(page, job.Name, stop);
                await RequireClearUiAsync(page);
            }
            if (!string.IsNullOrWhiteSpace(job.Message.Text))
            {
                await composer.FillAsync(job.Message.Text);
                await SendPartAsync(page, page.Locator("#main footer").GetByRole(AriaRole.Button, new() { NameRegex = SendLabel }),
                    () => clicked = true, stop);
            }

            foreach (var file in job.Message.Files)
            {
                stop.ThrowIfCancellationRequested();
                await RequireClearUiAsync(page);
                var attach = page.Locator("#main footer").GetByRole(AriaRole.Button,
                    new() { NameRegex = new Regex(@"^(Attach|Прикрепить|Вложить)$", RegexOptions.IgnoreCase) });
                await attach.ClickAsync();
                var media = MediaExtensions.Contains(Path.GetExtension(file));
                var menu = page.GetByText(media ? new Regex(@"^(Photos (and|&) videos|Фото и видео)$", RegexOptions.IgnoreCase)
                    : new Regex(@"^(Document|Документ)$", RegexOptions.IgnoreCase));
                var chooser = await page.RunAndWaitForFileChooserAsync(() => menu.ClickAsync(), new() { Timeout = 5000 });
                await chooser.SetFilesAsync(file);
                var previewSend = page.GetByRole(AriaRole.Button, new() { NameRegex = SendLabel })
                    .And(page.Locator("body :not(footer *)"));
                await previewSend.WaitForAsync();
                await SendPartAsync(page, previewSend, () => clicked = true, stop, attachmentPreview: true);
            }
            return new(JobStatus.Sent);
        }
        catch (OperationCanceledException)
        {
            return clicked ? new(JobStatus.Unknown, "Остановлено после нажатия кнопки отправки. Проверьте чат.", true)
                : new(JobStatus.Skipped, "Остановлено до отправки.");
        }
        catch (Exception error) when (error is PlaywrightException or System.TimeoutException or WebStateException)
        {
            var reason = error is WebStateException ? error.Message : "Интерфейс WhatsApp не подтвердил операцию.";
            return new(clicked ? JobStatus.Unknown : JobStatus.Failed,
                clicked ? $"{reason} Проверьте чат вручную, возможна частичная отправка." : reason, true);
        }
        finally { _gate.Release(); }
    }

    private async Task SaveContactNameAsync(IPage page, string name, CancellationToken stop)
    {
        if (string.IsNullOrWhiteSpace(name)) throw new WebStateException("Не задано имя контакта.");
        var header = page.Locator("#main header");
        var contactInfo = header.GetByRole(AriaRole.Button, new()
        {
            NameRegex = new Regex(@"^(Contact info|Информация о контакте|Данные контакта)$", RegexOptions.IgnoreCase)
        })
            .Filter(new() { Visible = true });
        try
        {
            if (await contactInfo.CountAsync() == 0)
                contactInfo = header.Locator("[data-testid='conversation-info-header-chat-title']").Filter(new() { Visible = true });
            if (await contactInfo.CountAsync() == 0)
                contactInfo = header.Locator("span[title]").Filter(new() { Visible = true });
            stop.ThrowIfCancellationRequested();
            await contactInfo.ClickAsync();

            var editorAction = page.GetByRole(AriaRole.Button, new()
            {
                NameRegex = new Regex(@"^(Add (new )?contact|Add to contacts|Edit (contact|name)|Добавить (новый )?контакт|Добавить в контакты|Редактировать (контакт|имя)|Изменить (контакт|имя))$", RegexOptions.IgnoreCase)
            }).Filter(new() { Visible = true });
            stop.ThrowIfCancellationRequested();
            await editorAction.ClickAsync();
            var first = page.GetByRole(AriaRole.Textbox, new()
            {
                NameRegex = new Regex(@"^(First name|Given name|Name|Имя)$", RegexOptions.IgnoreCase)
            }).Filter(new() { Visible = true });
            var last = page.GetByRole(AriaRole.Textbox, new()
            {
                NameRegex = new Regex(@"^(Last name|Family name|Фамилия)$", RegexOptions.IgnoreCase)
            }).Filter(new() { Visible = true });
            await first.FillAsync(name);
            if (await VisibleAsync(last)) await last.FillAsync("");

            var save = page.GetByRole(AriaRole.Button, new()
            {
                NameRegex = new Regex(@"^(Save( contact)?|Done|Сохранить( контакт)?|Готово)$", RegexOptions.IgnoreCase)
            }).Filter(new() { Visible = true });
            if (await InspectAsync(page) != Connection.Ready || await VisibleAsync(page.Locator("[role='alertdialog']")))
                throw new WebStateException("WhatsApp показал предупреждение перед сохранением контакта.");
            stop.ThrowIfCancellationRequested();
            await save.ClickAsync();

            var updatedTitle = header.GetByText(name, new() { Exact = true });
            if (!await WaitAsync(async () =>
                {
                    if (await InspectAsync(page) != Connection.Ready)
                        throw new WebStateException("Связь с WhatsApp прервана при сохранении контакта.");
                    return !await VisibleAsync(first) && await VisibleAsync(updatedTitle);
                }, TimeSpan.FromSeconds(10), stop))
                throw new WebStateException("WhatsApp не подтвердил новое имя контакта. Проверьте адресную книгу.");
        }
        catch (Exception error) when (error is PlaywrightException or System.TimeoutException)
        {
            throw new WebStateException("Не удалось подтвердить сохранение имени в адресной книге WhatsApp. Проверьте окно браузера.");
        }
    }

    private async Task SendPartAsync(IPage page, ILocator button, Action markClicked, CancellationToken stop, bool attachmentPreview = false)
    {
        // Only a newly added outgoing bubble with a WhatsApp checkmark can confirm this operation.
        var outgoing = page.Locator("#main [data-id^='true_']");
        var before = (await outgoing.EvaluateAllAsync<string[]>("nodes => nodes.map(node => node.dataset.id)")).ToHashSet();
        await RequireClearUiAsync(page, attachmentPreview);
        stop.ThrowIfCancellationRequested();
        await button.ClickAsync(new() { Trial = true });
        stop.ThrowIfCancellationRequested();
        await RequireClearUiAsync(page, attachmentPreview);
        markClicked();
        await button.ClickAsync();
        var confirmed = await WaitAsync(async () =>
        {
            var connection = await InspectAsync(page);
            if (connection != Connection.Ready) throw new WebStateException("Связь с WhatsApp прервана или появилось ограничение.");
            var ids = await outgoing.Filter(new() { Has = page.Locator("[data-icon='msg-check'],[data-icon='msg-dblcheck']").Filter(new() { Visible = true }) })
                .EvaluateAllAsync<string[]>("nodes => nodes.filter(node => node.getClientRects().length).map(node => node.dataset.id)");
            return ids.Any(id => !before.Contains(id));
        }, TimeSpan.FromSeconds(20), stop);
        if (!confirmed) throw new WebStateException("У нового сообщения нет видимой отметки об отправке.");
    }

    private async Task RequireClearUiAsync(IPage page, bool attachmentPreview = false)
    {
        if (await InspectAsync(page) != Connection.Ready)
            throw new WebStateException("WhatsApp Web недоступен или показал ограничение.");
        if (await VisibleAsync(page.Locator("[role='alertdialog']")) ||
            (!attachmentPreview && await VisibleAsync(page.Locator("[role='dialog'][aria-modal='true']"))))
            throw new WebStateException("WhatsApp показал диалог. Проверьте браузер.");
    }

    public async Task ForgetAsync()
    {
        await _gate.WaitAsync();
        try
        {
            await CloseCoreAsync();
            if (Directory.Exists(_profile)) Directory.Delete(_profile, true);
        }
        finally { _gate.Release(); }
    }

    public async Task SignOutAsync()
    {
        await _gate.WaitAsync();
        try
        {
            var page = _page;
            if (await InspectAsync(page) != Connection.Ready)
                throw new InvalidOperationException("Для выхода из связанного устройства сначала подключите WhatsApp Web.");
            await page!.Locator("#side").GetByRole(AriaRole.Button, new()
            {
                NameRegex = new Regex("^(Menu|Меню)$", RegexOptions.IgnoreCase)
            }).ClickAsync();
            var label = new Regex("^(Log out|Выйти|Выход)$", RegexOptions.IgnoreCase);
            await page.GetByText(label).Filter(new() { Visible = true }).ClickAsync();
            var confirm = page.GetByRole(AriaRole.Button, new() { NameRegex = label });
            if (await VisibleAsync(confirm)) await confirm.ClickAsync();
            if (!await WaitAsync(async () => await InspectAsync(page) == Connection.Login, TimeSpan.FromSeconds(15), default))
                throw new InvalidOperationException("Выход не подтверждён. Проверьте окно WhatsApp.");
            await CloseCoreAsync();
            if (Directory.Exists(_profile)) Directory.Delete(_profile, true);
        }
        finally { _gate.Release(); }
    }

    private async Task CloseCoreAsync()
    {
        try { if (_context != null) await _context.CloseAsync(); }
        finally
        {
            _page = null;
            _context = null;
            _playwright?.Dispose();
            _playwright = null;
        }
    }

    public async ValueTask DisposeAsync()
    {
        await _gate.WaitAsync();
        try { await CloseCoreAsync(); }
        finally { _gate.Release(); }
    }

    private static async Task NavigateAsync(IPage page, Uri target)
    {
        var response = await page.GotoAsync(target.AbsoluteUri, new() { WaitUntil = WaitUntilState.DOMContentLoaded, Timeout = 20000 });
        if (response is { Ok: false }) throw new WebStateException($"Страница WhatsApp вернула HTTP {response.Status}.");
    }

    private static async Task<bool> WaitAsync(Func<Task<bool>> check, TimeSpan timeout, CancellationToken stop)
    {
        var timer = System.Diagnostics.Stopwatch.StartNew();
        while (timer.Elapsed < timeout)
        {
            stop.ThrowIfCancellationRequested();
            if (await check()) return true;
            await Task.Delay(350, stop);
        }
        return false;
    }

    private static async Task<bool> VisibleAsync(ILocator locator) => await locator.Filter(new() { Visible = true }).CountAsync() > 0;
    private static Task<bool> HasTextAsync(IPage page, string pattern) => VisibleAsync(page.GetByText(new Regex(pattern, RegexOptions.IgnoreCase)));
    private static Task<bool> InvalidNumberAsync(IPage page) =>
        HasTextAsync(page, @"(phone number shared via url is invalid|phone number.{0,50}not on whatsapp|номер телефона.{0,50}(недействителен|не зарегистрирован)|недопустимый номер телефона)");

    private static readonly Regex SendLabel = new("^(Send|Отправить)$", RegexOptions.IgnoreCase);
    private static readonly HashSet<string> MediaExtensions = new(StringComparer.OrdinalIgnoreCase)
        { ".jpg", ".jpeg", ".png", ".gif", ".webp", ".mp4", ".mov", ".webm" };
    private sealed class WebStateException(string message) : Exception(message);
}
