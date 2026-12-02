using Microsoft.AspNetCore.Builder;
using Microsoft.AspNetCore.Hosting;
using Microsoft.AspNetCore.Http;
using Microsoft.Extensions.Logging;
using ClosedXML.Excel;
using WhatsAppSender.Browser;
using WhatsAppSender.Core;
using WhatsAppSender.Database;
using WhatsAppSender.Excel;
using Xunit;

namespace WhatsAppSender.Tests;

public sealed class FunctionalTests : IDisposable
{
    private readonly string _directory = Directory.CreateTempSubdirectory("wa-sender-").FullName;
    private string FilePath(string name) => Path.Combine(_directory, name);

    [Theory]
    [InlineData("8 (701) 123-45-67", "+77011234567")]
    [InlineData("7011234567", "+77011234567")]
    [InlineData("007 701 123 45 67", "+77011234567")]
    [InlineData("+1 (415) 555-2671", "+14155552671")]
    [InlineData("701123", null)]
    [InlineData("ORDER-7011234567", null)]
    public void NormalizesNumbers(string input, string? expected) => Assert.Equal(expected, Content.NormalizePhone(input));

    [Fact]
    public void ImportsWorkbookAndConservativelyMergesConsent()
    {
        var path = FilePath("orders.xlsx");
        using (var workbook = new XLWorkbook())
        {
            var sheet = workbook.AddWorksheet("Заказы");
            sheet.Cell("A1").InsertData(new[]
            {
                new[] { "Имя", "Телефон", "Согласие", "Заказ" },
                new[] { "Лев", "87011234567", "да", "K-12" },
                new[] { "Лев", "+77011234567", "", "K-12" },
                new[] { "Ира", "неизвестен", "да", "K-18" }
            });
            workbook.AddWorksheet("Второй лист");
            workbook.SaveAs(path);
        }
        var sheets = ContactImport.File(path);
        Assert.Equal(2, sheets.Count);
        var data = sheets[0];
        Assert.Equal(1, data.DetectPhone("KZ"));
        var result = data.Import(1, 0, 2, "KZ", "Покупатели");
        var contact = Assert.Single(result.Contacts);
        Assert.False(contact.Consent);
        Assert.Equal(1, result.Duplicates);
        Assert.Equal(1, result.Invalid);
        Assert.Equal("Здравствуйте, Лев!\nВаш заказ K-12.", Content.Render("Здравствуйте, {Имя}!\nВаш заказ {заказ}.", contact));
        Assert.Throws<FormatException>(() => Content.Render("{НеизвестноеПоле}", contact));
    }

    [Fact]
    public void ParsesQuotedMultilineCsvAndHeaderlessClipboard()
    {
        var sheet = ContactImport.Delimited("Телефон;Имя;Согласие\n+77011234567;\"Лев;\nМ.\";yes");
        Assert.Equal("Лев;\nМ.", Assert.Single(sheet.Rows)[1].Replace("\r\n", "\n"));
        var raw = ContactImport.Delimited("+77011234567\n+14155552671");
        Assert.Equal(2, raw.Rows.Length);
        Assert.All(raw.Import(0, -1, -1, "KZ", "").Contacts, c => Assert.False(c.Consent));
    }

    [Fact]
    public void RecoveryNeverRetriesInterruptedJob()
    {
        var path = FilePath("queue.sqlite");
        var store = new Store(path);
        store.Initialize();
        var contact = new Contact("+77011234567", "Лев", new(), true);
        var item = (contact, new Message("Текст", []), JobStatus.Pending, "");
        var campaign = store.CreateCampaign("Тест", DateTimeOffset.Now, 0, [item]);
        Assert.NotNull(store.Claim());
        store = new Store(path);
        store.Initialize();
        Assert.Null(store.Claim());
        Assert.Equal(JobStatus.Unknown, Assert.Single(store.Jobs(campaign)).Status);
        var duplicate = store.CreateCampaign("Повтор", DateTimeOffset.Now, 0, [item]);
        Assert.Equal(JobStatus.Skipped, Assert.Single(store.Jobs(duplicate)).Status);
        Assert.Null(store.Claim());
    }

    [Fact]
    public void ScheduledJobsRespectNewOptoutsAndReportsPreserveStatus()
    {
        var store = new Store(FilePath("queue.sqlite"));
        store.Initialize();
        var contact = new Contact("+77011234567", "Лев", new(), true);
        var campaign = store.CreateCampaign("Расписание", DateTimeOffset.Now.AddHours(1), 0,
            [(contact, new Message("=1+1", []), JobStatus.Pending, "")]);
        Assert.False(store.HasDue());
        Assert.Null(store.Claim());
        store.OptOut(contact.Phone, true);
        var jobs = store.Jobs(campaign);
        Assert.Equal(JobStatus.Skipped, Assert.Single(jobs).Status);
        Report.Export(FilePath("report.csv"), jobs);
        Assert.Contains("\"'=1+1\"", File.ReadAllText(FilePath("report.csv")));
        Report.Export(FilePath("report.xlsx"), jobs);
        using var output = new XLWorkbook(FilePath("report.xlsx"));
        Assert.Equal("Пропущено", output.Worksheet(1).Cell("F2").GetString());
        Assert.False(output.Worksheet(1).Cell("C2").HasFormula);
        store.Backup(FilePath("backup.sqlite"));
        Assert.Equal(contact.Phone, Assert.Single(new Store(FilePath("backup.sqlite")).Optouts()));
    }

    [Fact]
    public async Task PausedRunnerDoesNotClaimAndFinishesTerminalResults()
    {
        var store = new Store(FilePath("queue.sqlite"));
        store.Initialize();
        var contact = new Contact("+77011234567", "Лев", new(), true);
        var campaign = store.CreateCampaign("Пауза", DateTimeOffset.Now, 0,
            [(contact, new Message("Текст", []), JobStatus.Pending, "")]);
        using var pause = new CancellationTokenSource();
        using var shutdown = new CancellationTokenSource(TimeSpan.FromSeconds(8));
        var completed = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var runner = new QueueRunner(new ImmediateSender(), store.HasDue, store.Claim,
            (job, result) => { store.Finish(job, result); completed.TrySetResult(); },
            store.DisableAll, error => completed.TrySetException(error));
        var worker = runner.RunAsync(shutdown.Token, () => shutdown.Token, () => !pause.IsCancellationRequested);
        Assert.Equal(JobStatus.Pending, Assert.Single(store.Jobs(campaign)).Status);
        pause.Cancel();
        await completed.Task.WaitAsync(shutdown.Token);
        Assert.Equal(JobStatus.Sent, Assert.Single(store.Jobs(campaign)).Status);
        Assert.NotNull(store.Started(campaign));
        shutdown.Cancel();
        await worker;
    }

    private sealed class ImmediateSender : IWebSender
    {
        public Task<Connection> StateAsync() => Task.FromResult(Connection.Ready);
        public Task<SendResult> SendAsync(Job job, CancellationToken stop) => Task.FromResult(new SendResult(JobStatus.Sent));
    }

    [Fact]
    public async Task PlaywrightUsesVisibleUiForSessionTextAttachmentsAndRestrictions()
    {
        await using var web = await Fixture.StartAsync();
        var profile = FilePath("profile");
        await using (var first = new WebSender(profile, web.Uri, headless: true))
        {
            await first.OpenAsync();
            Assert.Equal(Connection.Login, await first.StateAsync());
            await first.CompleteFixtureLoginAsync();
            Assert.Equal(Connection.Ready, await first.StateAsync());
        }

        await using var browser = new WebSender(profile, web.Uri, headless: true);
        await browser.OpenAsync();
        Assert.Equal(Connection.Ready, await browser.StateAsync());
        var file = FilePath("order.pdf");
        await File.WriteAllTextAsync(file, "%PDF-1.7");
        var job = new Job(1, 1, "+77011234567", "", new("Первая строка\nВторая строка", [file]), JobStatus.Pending, null, "");
        Assert.Equal(JobStatus.Sent, (await browser.SendAsync(job, default)).Status);
        var skipped = await browser.SendAsync(job with { Phone = "+77011234568" }, default);
        Assert.Equal(JobStatus.Skipped, skipped.Status);
        var restricted = await browser.SendAsync(job with { Phone = "+77011234569" }, default);
        Assert.True(restricted.Halt);
        Assert.Equal(JobStatus.Failed, restricted.Status);
        Assert.Equal(Connection.Restricted, await browser.StateAsync());
    }

    [Fact]
    public void DetectsClientSpreadsheetHeadersAndRendersTheMessage()
    {
        var sheet = ContactImport.Delimited("№;клиенты;номера;Согласие\n1;Клиент из Excel;77011234567;да");
        Assert.Equal(1, sheet.DetectName());
        Assert.Equal(2, sheet.DetectPhone("KZ"));
        var contact = Assert.Single(sheet.Import(2, 1, 3, "KZ", "").Contacts);
        Assert.Equal("+77011234567", contact.Phone);
        Assert.Equal("Здравствуйте, Клиент из Excel!", Content.Render("Здравствуйте, {Имя}!", contact));
    }

    [Fact]
    public async Task PlaywrightSavesContactBeforeSending()
    {
        await using var web = await Fixture.StartAsync();
        await using var browser = new WebSender(FilePath("profile"), web.Uri, headless: true);
        await browser.OpenAsync();
        await browser.CompleteFixtureLoginAsync();
        var job = new Job(1, 1, "+77011234561", "Клиент из Excel",
            new("Первая строка\nВторая строка", [], RenameContact: true), JobStatus.Pending, null, "");
        Assert.Equal(JobStatus.Sent, (await browser.SendAsync(job, default)).Status);
        var failed = await browser.SendAsync(job with { Phone = "+77011234562" }, default);
        Assert.Equal(JobStatus.Failed, failed.Status);
        Assert.True(failed.Halt);
        Assert.Contains("сохранение имени", failed.Reason);
    }

    [Fact]
    public async Task RunnerWaitsBetweenRecipients()
    {
        using var shutdown = new CancellationTokenSource(TimeSpan.FromSeconds(8));
        var timer = System.Diagnostics.Stopwatch.StartNew();
        var timestamps = new List<TimeSpan>();
        var remaining = 2;
        var runner = new QueueRunner(new ImmediateSender(), () => remaining > 0,
            () => new Job(remaining--, 1, "+77011234561", "", new("Тест", []), JobStatus.Pending, null, ""),
            (_, _) => { timestamps.Add(timer.Elapsed); if (remaining == 0) shutdown.Cancel(); },
            () => { }, _ => { });
        await runner.RunAsync(shutdown.Token, () => shutdown.Token, () => false, () => TimeSpan.FromMilliseconds(150));
        Assert.Equal(2, timestamps.Count);
        Assert.True(timestamps[1] - timestamps[0] >= TimeSpan.FromMilliseconds(140));
    }

    [Fact]
    public async Task PlaywrightStopsAfterClickIfSessionExpires()
    {
        await using var web = await Fixture.StartAsync();
        await using var browser = new WebSender(FilePath("profile"), web.Uri, headless: true);
        await browser.OpenAsync();
        await browser.CompleteFixtureLoginAsync();
        var job = new Job(1, 1, "+77011234560", "", new("Тест", []), JobStatus.Pending, null, "");
        var result = await browser.SendAsync(job, default);
        Assert.Equal(JobStatus.Unknown, result.Status);
        Assert.True(result.Halt);
    }

    public void Dispose() => Directory.Delete(_directory, true);

    private sealed class Fixture : IAsyncDisposable
    {
        internal Uri Uri => new(_server.Urls.Single());
        private readonly WebApplication _server;

        private Fixture(WebApplication server) => _server = server;

        public static async Task<Fixture> StartAsync()
        {
            var builder = WebApplication.CreateSlimBuilder();
            builder.Logging.ClearProviders();
            builder.WebHost.UseUrls("http://127.0.0.1:0");
            var server = builder.Build();
            server.MapGet("/{**path}", (HttpRequest request) =>
            {
                var phone = request.Query["phone"].ToString();
                var loggedIn = request.Cookies["fixture"] == "1";
                var body = !loggedIn ? """
                    <div data-ref="mock"><canvas aria-label="QR code" width="180" height="120"></canvas></div>
                    <button onclick="document.cookie='fixture=1;path=/;max-age=3600';location.reload()">Connect fixture</button>
                    """ : phone.LastOrDefault() switch
                {
                    '8' => "<aside id='pane-side'>Chats</aside><div>Phone number shared via URL is invalid</div>",
                    '9' => "<aside id='pane-side'>Chats</aside><div>Account temporarily restricted</div>",
                    _ => """
                        <aside id="pane-side">Chats</aside><main id="main">
                        <header><button aria-label="Contact info" onclick="document.getElementById('contact').hidden=false"><span id="contact-title">Старое имя</span></button></header>
                        <div id="messages"></div>
                        <footer><div contenteditable="true" role="textbox" aria-label="Message"></div>
                        <button aria-label="Send" onclick="sendText()">Send</button>
                        <button aria-label="Attach" onclick="document.getElementById('attach-menu').hidden=false">Attach</button></footer></main>
                        <div id="contact" hidden><button onclick="openContact()">Edit contact</button></div>
                        <div id="contact-form" hidden>
                          <input aria-label="First name" value="Старое имя"><input aria-label="Last name" value="Фамилия">
                          <button onclick="saveContact()">Save</button>
                        </div>
                        <div id="attach-menu" hidden><button onclick="document.getElementById('upload').click()">Document</button></div>
                        <input type="file" id="upload" hidden onchange="document.getElementById('preview').hidden=false;document.getElementById('attach-menu').hidden=true">
                        <div id="preview" hidden><button aria-label="Send" onclick="sendFile()">Send</button></div>
                        <script>
                        let next = 0;
                        function add(text) {
                          const bubble = document.createElement('div');
                          bubble.dataset.id = 'true_fixture_' + ++next;
                          bubble.textContent = text;
                          const mark = document.createElement('span');
                          mark.dataset.icon = 'msg-check';
                          mark.textContent = '✓';
                          bubble.append(mark);
                          document.getElementById('messages').append(bubble);
                        }
                        function openContact() {
                          if (location.search.endsWith('2')) return;
                          document.getElementById('contact-form').hidden = false;
                        }
                        function saveContact() {
                          const first = document.querySelector('[aria-label="First name"]');
                          const last = document.querySelector('[aria-label="Last name"]');
                          if (last.value !== '') return;
                          document.getElementById('contact-title').textContent = first.value;
                          document.getElementById('contact-form').hidden = true;
                          document.getElementById('contact').hidden = true;
                        }
                        function sendText() {
                          if (location.search.endsWith('1') && document.getElementById('contact-title').textContent !== 'Клиент из Excel') return;
                          if (location.search.endsWith('0')) {
                            document.body.innerHTML = '<canvas aria-label="QR code"></canvas>';
                            return;
                          }
                          const editor = document.querySelector('[contenteditable]');
                          if (editor.innerText !== 'Первая строка\nВторая строка') return;
                          add(editor.innerText);
                          editor.innerText = '';
                        }
                        function sendFile() {
                          const file = document.getElementById('upload').files[0];
                          if (file?.name !== 'order.pdf') return;
                          add(file.name);
                          document.getElementById('preview').hidden = true;
                        }
                        </script>
                        """
                };
                return Results.Content("<!DOCTYPE html><meta charset='utf-8'>" + body, "text/html; charset=utf-8");
            });
            await server.StartAsync();
            return new Fixture(server);
        }

        public ValueTask DisposeAsync() => _server.DisposeAsync();
    }
}
