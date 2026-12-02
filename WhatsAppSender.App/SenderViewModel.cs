using System;
using System.Collections.Generic;
using System.Collections.ObjectModel;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Input;
using System.Windows.Threading;
using Microsoft.Win32;
using WhatsAppSender.Browser;
using WhatsAppSender.Core;
using WhatsAppSender.Database;
using WhatsAppSender.Excel;
using WhatsAppSender.Infrastructure;

namespace WhatsAppSender.App;

public sealed class SenderViewModel : Observable
{
    private readonly LocalFiles _files = new();
    private readonly Store _store;
    private readonly WebSender _browser;
    private readonly Dispatcher _ui = Dispatcher.CurrentDispatcher;
    private readonly CancellationTokenSource _shutdown = new();
    private CancellationTokenSource _operation = new();
    private readonly DispatcherTimer _timer;
    private Task _worker = Task.CompletedTask;
    private bool _ready, _initializing = true, _busy, _closing, _tick;
    private volatile bool _paused;
    private volatile bool _dirty = true;
    private List<Job> _history = [];
    private List<Campaign> _campaigns = [];
    private List<Contact> _contacts = [];
    private List<Template> _templates = [];
    private List<string> _optouts = [];
    private List<Job> _queue = [];
    private string _body = "", _status = "Загрузка локальных данных…", _connection = "Браузер закрыт";
    private string _historySearch = "", _contactSearch = "", _groupFilter = "";
    private string _preview = "", _stats = "", _elapsed = "00:00:00";
    private string _region = "KZ";
    private int _intervalSeconds = 10;
    private bool _renameContacts;
    private bool _dark = true;
    private double _progress;
    private Contact? _selectedContact;
    private Campaign? _selectedCampaign;
    private Template? _selectedTemplate;
    private StatusChoice? _historyStatus;
    private DateTimeOffset? _activeSince;
    private Connection _lastConnection = Connection.Closed;
    private int _duplicates, _draftVersion, _savedDraftVersion;
    private bool _queueFailed;
    private long _confirmedLaunchVersion = -1;
    private DateTime? _scheduleDate;
    private string _scheduleTime = "09:00";
    private string _campaignName = "Рассылка";
    private string _templateName = "";
    private string _testNumber = "";
    private string _optoutNumber = "";
    private string _groupName = "";

    public SenderViewModel()
    {
        _store = new(_files.Database);
        _browser = new(_files.Profile);
        ImportFile = Action(async () =>
        {
            var dialog = new OpenFileDialog { Filter = "Контакты|*.xls;*.xlsx;*.csv;*.txt" };
            if (dialog.ShowDialog() == true) await ImportPathCoreAsync(dialog.FileName);
        });
        ImportClipboard = Action(async () =>
        {
            var text = Clipboard.GetText();
            await ImportAsync(await Task.Run(() => new List<Sheet> { ContactImport.Delimited(text) }));
        });
        Attach = Action(() =>
        {
            var dialog = new OpenFileDialog { Filter = "Все файлы|*.*", Multiselect = true };
            if (dialog.ShowDialog() == true)
                foreach (var file in dialog.FileNames.Where(file => !Attachments.Contains(file)))
                    Attachments.Add(file);
            return Task.CompletedTask;
        });
        RemoveAttachment = Action(() =>
        {
            if (SelectedAttachment != null) Attachments.Remove(SelectedAttachment);
            return Task.CompletedTask;
        });
        PreviewMessage = Action(() =>
        {
            Preview = Content.Render(Body, SelectedContact ?? VisibleContacts.FirstOrDefault() ?? new(TestNumber, "", new(), true));
            return Task.CompletedTask;
        });
        OpenWhatsApp = Action(async () => { await _browser.OpenAsync(); await UpdateConnectionAsync(); });
        SignOut = Action(async () => { await SuspendAsync(); await _browser.SignOutAsync(); await UpdateConnectionAsync(); });
        ForgetSession = Action(async () =>
        {
            if (!Confirm("Удалить локальный профиль Chromium и завершить работу очереди?")) return;
            await SuspendAsync(); await _browser.ForgetAsync(); await UpdateConnectionAsync();
        });
        Start = Action(() => CreateAsync(false), () => !_queueFailed);
        Test = Action(() => CreateAsync(true), () => !_queueFailed);
        Pause = Action(async () =>
        {
            _paused = true;
            if (SelectedCampaign is { } campaign) await Task.Run(() => _store.Enable(campaign.Id, false));
            _dirty = true;
            Status = "Пауза. Текущая операция завершится.";
        });
        Resume = Action(async () =>
        {
            var campaign = SelectedCampaign;
            if (campaign == null) throw new InvalidOperationException("Выберите кампанию в разделе «Очередь».");
            await EnsureConnectedAsync();
            await Task.Run(() => _store.Enable(campaign.Id, true));
            RenewOperation();
            _paused = false;
            _dirty = true;
            Status = "Очередь продолжена.";
        }, () => !_queueFailed);
        Stop = Action(async () =>
        {
            var campaign = SelectedCampaign;
            await SuspendAsync();
            if (campaign != null) await Task.Run(() => _store.Stop(campaign.Id));
            _dirty = true;
            Status = "Очередь остановлена. Невыполненные задания выбранной кампании пропущены.";
        });
        SaveTemplate = Action(async () =>
        {
            if (string.IsNullOrWhiteSpace(TemplateName)) throw new InvalidOperationException("Введите имя шаблона.");
            var template = new Template(TemplateName.Trim(), CurrentMessage());
            await Task.Run(() => _store.SaveTemplate(template));
            Templates = await Task.Run(_store.Templates);
            Status = "Шаблон сохранён.";
        });
        OpenTemplate = Action(() =>
        {
            if (SelectedTemplate is { } template)
            {
                TemplateName = template.Name;
                LoadMessage(template.Message);
                Status = "Шаблон загружен в редактор.";
            }
            return Task.CompletedTask;
        });
        DeleteTemplate = Action(async () =>
        {
            if (SelectedTemplate is not { } template || !Confirm($"Удалить шаблон «{template.Name}»?")) return;
            await Task.Run(() => _store.DeleteTemplate(template.Name));
            Templates = await Task.Run(_store.Templates);
        });
        SaveDraft = Action(async () => { await SaveDraftAsync(); Status = "Черновик сохранён."; });
        ChangeExclusion = Action(() => ChangeContactAsync(contact => contact with { Excluded = !contact.Excluded }));
        ChangeConsent = Action(async () =>
        {
            if (SelectedContact is { Consent: false } && !Confirm("Подтверждаете, что этот получатель дал согласие?")) return;
            await ChangeContactAsync(contact => contact with { Consent = !contact.Consent });
        });
        SetGroup = Action(() => ChangeContactAsync(contact => contact with { Group = GroupName.Trim() }));
        AddOptout = Action(() => SetOptoutAsync(true));
        RemoveOptout = Action(() => SetOptoutAsync(false));
        Export = Action(async () =>
        {
            var dialog = new SaveFileDialog { Filter = "Excel|*.xlsx|CSV|*.csv", FileName = "Отчёт" };
            if (dialog.ShowDialog() != true) return;
            var jobs = VisibleHistory.Select(item => item.Job).ToArray();
            await Task.Run(() => Report.Export(dialog.FileName, jobs));
            Status = $"Отчёт сохранён, строк: {jobs.Length}.";
        });
        Backup = Action(async () =>
        {
            var dialog = new SaveFileDialog { Filter = "База SQLite|*.sqlite", FileName = $"WhatsAppSender-{DateTime.Today:yyyy-MM-dd}.sqlite" };
            if (dialog.ShowDialog() != true) return;
            if (Path.GetFullPath(dialog.FileName).Equals(_files.Database, StringComparison.OrdinalIgnoreCase))
                throw new InvalidOperationException("Укажите другой путь для резервной копии.");
            await Task.Run(() => _store.Backup(dialog.FileName));
            Status = "Резервная копия сохранена.";
        });
        ShowLog = Action(() =>
        {
            Process.Start(new ProcessStartInfo("explorer.exe", Directory.Exists(_files.Root) && File.Exists(_files.Log)
                ? $"/select,\"{_files.Log}\"" : $"\"{_files.Root}\"") { UseShellExecute = true });
            return Task.CompletedTask;
        });
        Diagnostics = Action(async () =>
        {
            await UpdateConnectionAsync();
            Status = $"WhatsApp: {ConnectionLabel}. База: {Path.GetFileName(_files.Database)}.";
        });
        ClearData = Action(ClearAsync);
        Attachments.CollectionChanged += (_, _) => _draftVersion++;
        _timer = new DispatcherTimer { Interval = TimeSpan.FromSeconds(2) };
        _timer.Tick += async (_, _) =>
        {
            if (_tick || !_ready || _closing || _busy) return;
            _tick = true;
            try
            {
                await UpdateConnectionAsync();
                if (_dirty) await RefreshQueueAsync();
                if (_draftVersion != _savedDraftVersion) await SaveDraftAsync();
                if (_activeSince is { } since) Elapsed = FormatDuration(DateTimeOffset.Now - since);
            }
            catch (Exception error) { Error(error); }
            finally { _tick = false; }
        };
    }

    public event Action<string>? Notification;
    public event Action<bool>? ThemeChanged;
    public ICommand ImportFile { get; }
    public ICommand ImportClipboard { get; }
    public ICommand Attach { get; }
    public ICommand RemoveAttachment { get; }
    public ICommand PreviewMessage { get; }
    public ICommand OpenWhatsApp { get; }
    public ICommand SignOut { get; }
    public ICommand ForgetSession { get; }
    public ICommand Start { get; }
    public ICommand Pause { get; }
    public ICommand Resume { get; }
    public ICommand Stop { get; }
    public ICommand Test { get; }
    public ICommand SaveTemplate { get; }
    public ICommand OpenTemplate { get; }
    public ICommand DeleteTemplate { get; }
    public ICommand SaveDraft { get; }
    public ICommand ChangeExclusion { get; }
    public ICommand ChangeConsent { get; }
    public ICommand SetGroup { get; }
    public ICommand AddOptout { get; }
    public ICommand RemoveOptout { get; }
    public ICommand Export { get; }
    public ICommand Backup { get; }
    public ICommand ShowLog { get; }
    public ICommand Diagnostics { get; }
    public ICommand ClearData { get; }

    public ObservableCollection<string> Attachments { get; } = [];
    public string? SelectedAttachment { get; set; }
    public string Body { get => _body; set { Set(ref _body, value); _draftVersion++; } }
    public string Status { get => _status; private set => Set(ref _status, value); }
    public string ConnectionLabel { get => _connection; private set => Set(ref _connection, value); }
    public string Preview { get => _preview; private set => Set(ref _preview, value); }
    public string Stats { get => _stats; private set => Set(ref _stats, value); }
    public string Elapsed { get => _elapsed; private set => Set(ref _elapsed, value); }
    public double Progress { get => _progress; private set => Set(ref _progress, value); }
    public int[] Intervals { get; } = [1, 5, 10, 15, 30, 60, 120, 300];
    public int IntervalSeconds
    {
        get => _intervalSeconds;
        set { Set(ref _intervalSeconds, value); _draftVersion++; }
    }
    public bool RenameContacts
    {
        get => _renameContacts;
        set { Set(ref _renameContacts, value); _draftVersion++; }
    }
    public string Region { get => _region; set { Set(ref _region, value); _draftVersion++; } }
    public string CampaignName { get => _campaignName; set => Set(ref _campaignName, value); }
    public DateTime? ScheduleDate { get => _scheduleDate; set => Set(ref _scheduleDate, value); }
    public string ScheduleTime { get => _scheduleTime; set => Set(ref _scheduleTime, value); }
    public string TemplateName { get => _templateName; set => Set(ref _templateName, value); }
    public string TestNumber { get => _testNumber; set => Set(ref _testNumber, value); }
    public string OptoutNumber { get => _optoutNumber; set => Set(ref _optoutNumber, value); }
    public string GroupName { get => _groupName; set => Set(ref _groupName, value); }
    public string? SelectedOptout { get; set; }
    public bool Dark
    {
        get => _dark;
        set { Set(ref _dark, value); ThemeChanged?.Invoke(value); _draftVersion++; }
    }

    public Contact? SelectedContact { get => _selectedContact; set => Set(ref _selectedContact, value); }
    public Template? SelectedTemplate { get => _selectedTemplate; set => Set(ref _selectedTemplate, value); }
    public List<Template> Templates { get => _templates; private set => Set(ref _templates, value); }
    public List<string> Optouts { get => _optouts; private set => Set(ref _optouts, value); }
    public List<Campaign> Campaigns { get => _campaigns; private set => Set(ref _campaigns, value); }
    public Campaign? SelectedCampaign
    {
        get => _selectedCampaign;
        set
        {
            if (Equals(_selectedCampaign, value)) return;
            var changedId = _selectedCampaign?.Id != value?.Id;
            Set(ref _selectedCampaign, value);
            if (changedId) _dirty = true;
        }
    }
    public string HistorySearch { get => _historySearch; set { Set(ref _historySearch, value); Change(nameof(VisibleHistory)); } }
    public string ContactSearch { get => _contactSearch; set { Set(ref _contactSearch, value); Change(nameof(VisibleContacts)); } }
    public string GroupFilter { get => _groupFilter; set { Set(ref _groupFilter, value); Change(nameof(VisibleContacts)); } }
    public List<Contact> VisibleContacts => _contacts.Where(c =>
        (string.IsNullOrWhiteSpace(GroupFilter) || Has(c.Group, GroupFilter)) &&
        (Has(c.Phone, ContactSearch) || Has(c.Name, ContactSearch))).ToList();
    public List<StatusChoice> HistoryStatuses { get; } = [new(null, "Все статусы"), .. Enum.GetValues<JobStatus>()
        .Where(s => s > JobStatus.InProgress).Select(s => new StatusChoice(s, Report.Label(s)))];
    public StatusChoice? HistoryStatus { get => _historyStatus; set { Set(ref _historyStatus, value); Change(nameof(VisibleHistory)); } }
    public List<JobRow> VisibleHistory => _history.Where(j => (HistoryStatus?.Value == null || j.Status == HistoryStatus.Value) &&
        (Has(j.Phone, HistorySearch) || Has(j.Name, HistorySearch) || Has(j.Message.Text, HistorySearch)
            || Has(j.Reason, HistorySearch))).Select(j => new JobRow(j)).ToList();
    public List<JobRow> Queue => _queue.Select(j => new JobRow(j)).ToList();

    public async Task InitializeAsync()
    {
        try
        {
            await Task.Run(_store.Initialize);
            var saved = await Task.Run(() => (_store.Setting("draft"), _store.Setting("theme"), _store.Setting("region"), _store.Setting("interval")));
            if (saved.Item1 != null && JsonSerializer.Deserialize<Message>(saved.Item1) is { } draft) LoadMessage(draft);
            Dark = saved.Item2 != "light";
            Region = saved.Item3 ?? "KZ";
            IntervalSeconds = int.TryParse(saved.Item4, out var seconds) ? (Intervals.Contains(seconds) ? seconds : 10) : 10;
            _savedDraftVersion = _draftVersion;
            await RefreshContactsAsync();
            Templates = await Task.Run(_store.Templates);
            await RefreshQueueAsync();
            var runner = new QueueRunner(_browser, _store.HasDue, _store.Claim, _store.Finish, _store.DisableAll, _files.Record);
            runner.Changed += () => _dirty = true;
            runner.Notice += notice => _ui.InvokeAsync(() => { Status = notice; Notification?.Invoke(notice); });
            _worker = Task.Run(() => runner.RunAsync(_shutdown.Token, () => _operation.Token, () => _paused, () => TimeSpan.FromSeconds(Volatile.Read(ref _intervalSeconds))));
            _ = _worker.ContinueWith(_ => _ui.InvokeAsync(() =>
            {
                if (_closing) return;
                _queueFailed = true;
                CommandManager.InvalidateRequerySuggested();
            }), TaskScheduler.Default);
            _ready = true;
            _timer.Start();
            Status = "Данные загружены.";
            CommandManager.InvalidateRequerySuggested();
        }
        catch (Exception error) { Error(error); }
        finally { _initializing = false; }
    }

    private ICommand Action(Func<Task> action, Func<bool>? extra = null) =>
        new UiCommand(() => ExclusiveAsync(action), Error, () => _ready && !_busy && !_closing && (extra?.Invoke() ?? true));

    private async Task ExclusiveAsync(Func<Task> action)
    {
        if (!_ready || _busy || _closing) return;
        _busy = true;
        CommandManager.InvalidateRequerySuggested();
        try { await action(); }
        finally { _busy = false; CommandManager.InvalidateRequerySuggested(); }
    }

    public async Task ImportPathAsync(string path)
    {
        try { await ExclusiveAsync(() => ImportPathCoreAsync(path)); }
        catch (Exception error) { Error(error); }
    }

    private async Task ImportPathCoreAsync(string path) =>
        await ImportAsync(await Task.Run(() => ContactImport.File(path)));

    private async Task ImportAsync(List<Sheet> sheets)
    {
        var dialog = new ImportWindow(sheets, Region) { Owner = Application.Current.MainWindow };
        if (dialog.ShowDialog() != true || dialog.Options is not { } options) return;
        var result = await Task.Run(() => options.Sheet.Import(options.Phone, options.Name, options.Consent, Region, options.Group));
        var existing = _contacts.Select(c => c.Phone).ToHashSet();
        _duplicates = result.Duplicates + result.Contacts.Count(c => existing.Contains(c.Phone));
        await Task.Run(() => _store.SaveContacts(result.Contacts, importing: true));
        await RefreshContactsAsync();
        _dirty = true;
        Status = $"Импортировано {result.Contacts.Count}. Неверных строк {result.Invalid}. Дубликатов {_duplicates}.";
    }

    private async Task RefreshContactsAsync()
    {
        (_contacts, Optouts) = await Task.Run(() => (_store.Contacts(), _store.Optouts()));
        Change(nameof(VisibleContacts));
    }

    private async Task ChangeContactAsync(Func<Contact,Contact> edit)
    {
        if (SelectedContact is not { } contact) throw new InvalidOperationException("Выберите контакт в таблице.");
        var changed = edit(contact);
        await Task.Run(() => _store.SaveContacts([changed]));
        await RefreshContactsAsync();
        _dirty = true;
        Status = $"Обновлён контакт {changed.Phone}.";
    }

    private async Task SetOptoutAsync(bool blocked)
    {
        var phone = Content.NormalizePhone(blocked ? OptoutNumber : SelectedOptout ?? OptoutNumber, Region)
            ?? throw new FormatException("Введите номер получателя.");
        if (!blocked && !Confirm("Убрать номер из списка отказов?")) return;
        await Task.Run(() => _store.OptOut(phone, blocked));
        await RefreshContactsAsync();
        _dirty = true;
        Status = blocked ? "Номер добавлен в список отказов." : "Запись об отказе удалена.";
    }

    private async Task CreateAsync(bool test)
    {
        var source = CurrentMessage();
        if (string.IsNullOrWhiteSpace(source.Text) && source.Files.Length == 0)
            throw new InvalidOperationException("Добавьте текст или вложение.");
        if (source.Files.Any(file => !File.Exists(file))) throw new IOException("Одно из вложений недоступно.");
        var due = DateTimeOffset.Now;
        if (!test && ScheduleDate is { } date)
        {
            if (!TimeOnly.TryParseExact(ScheduleTime, "HH:mm", CultureInfo.InvariantCulture, DateTimeStyles.None, out var time))
                throw new FormatException("Введите время в формате ЧЧ:ММ.");
            var local = date.Date.Add(time.ToTimeSpan());
            if (TimeZoneInfo.Local.IsInvalidTime(local) || TimeZoneInfo.Local.IsAmbiguousTime(local))
                throw new FormatException("Выберите однозначное локальное время.");
            due = new(local);
            if (due <= DateTimeOffset.Now) throw new InvalidOperationException("Укажите будущую дату и время.");
        }
        List<Contact> recipients;
        Contact? sample = SelectedContact;
        if (test)
        {
            var phone = Content.NormalizePhone(TestNumber, Region) ?? throw new FormatException("Введите собственный номер.");
            recipients = [new(phone, sample?.Name ?? "", new(), true)];
        }
        else
        {
            recipients = VisibleContacts;
            if (recipients.Count == 0) throw new InvalidOperationException("Нет получателей в текущей выборке.");
        }
        var rename = !test && RenameContacts;
        var denied = Optouts.ToHashSet();
        var entries = await Task.Run(() => recipients.Select(contact =>
        {
            if (denied.Contains(contact.Phone) || !contact.Consent || contact.Excluded)
                return (contact, source, JobStatus.Skipped, "Отказ, исключение или отсутствие согласия.");
            try
            {
                if (rename && string.IsNullOrWhiteSpace(contact.Name))
                    throw new FormatException("Для переименования заполните столбец «клиенты».");
                var renderContact = test && sample != null ? sample : contact;
                var rendered = Content.Render(source.Text, renderContact);
                if (string.IsNullOrWhiteSpace(rendered) && source.Files.Length == 0)
                    throw new FormatException("Текст после подстановки пуст.");
                return (contact, new Message(rendered, source.Files, rename), JobStatus.Pending, "");
            }
            catch (FormatException error) { return (contact, source, JobStatus.Failed, error.Message); }
        }).ToList());
        var count = entries.Count(item => item.Item3 == JobStatus.Pending);
        var launchVersion = HashCode.Combine(_draftVersion, ContactSearch, GroupFilter, CampaignName, ScheduleDate, ScheduleTime, TestNumber, test);
        if (count > 0)
        {
            var renameNotice = rename ? "\nИмена контактов WhatsApp будут обновлены перед отправкой." : "";
            var repeat = _confirmedLaunchVersion == launchVersion ? "\nЭта выборка уже запускалась из текущего черновика." : "";
            if (!Confirm((test ? $"Отправить тест на ваш номер {recipients[0].Phone}?"
                : $"Создать кампанию для {count} получателей с согласием? Время: {due:dd.MM.yyyy HH:mm}.") + renameNotice + repeat)) return;
            if (test || ScheduleDate == null) await EnsureConnectedAsync();
        }
        var title = test ? "Тестовая отправка" : (string.IsNullOrWhiteSpace(CampaignName) ? "Рассылка" : CampaignName.Trim());
        var id = await Task.Run(() => _store.CreateCampaign(title, due, test ? 0 : _duplicates, entries));
        _confirmedLaunchVersion = launchVersion;
        RenewOperation();
        _paused = false;
        await RefreshQueueAsync(id);
        Status = count > 0 ? $"Кампания «{title}» создана." : "Кампания сохранена. Нет сообщений, готовых к отправке.";
    }

    private async Task EnsureConnectedAsync()
    {
        await UpdateConnectionAsync();
        if (_lastConnection is Connection.Closed) { await _browser.OpenAsync(); await UpdateConnectionAsync(); }
        if (_lastConnection != Connection.Ready)
            throw new InvalidOperationException("Войдите в WhatsApp Web и дождитесь появления списка чатов.");
    }

    private void RenewOperation()
    {
        if (_operation.IsCancellationRequested) Interlocked.Exchange(ref _operation, new CancellationTokenSource());
    }

    private async Task SuspendAsync()
    {
        _paused = true;
        _operation.Cancel();
        await Task.Run(_store.DisableAll);
        _dirty = true;
    }

    private async Task RefreshQueueAsync(long? preferred = null)
    {
        _dirty = false;
        var selected = preferred ?? SelectedCampaign?.Id;
        var result = await Task.Run(() =>
        {
            var campaigns = _store.Campaigns();
            var campaign = campaigns.FirstOrDefault(c => c.Id == selected) ?? campaigns.FirstOrDefault();
            var jobs = campaign != null ? _store.Jobs(campaign.Id) : [];
            return (campaigns, campaign, jobs, history: _store.History(), started: campaign != null ? _store.Started(campaign.Id) : null);
        });
        var currentId = SelectedCampaign?.Id;
        if (preferred == null && currentId != selected) { _dirty = true; return; }
        if (!Campaigns.SequenceEqual(result.campaigns)) Campaigns = result.campaigns;
        SelectedCampaign = result.campaign;
        _queue = result.jobs;
        _history = result.history;
        Change(nameof(Queue));
        Change(nameof(VisibleHistory));
        var counts = _queue.GroupBy(job => job.Status).ToDictionary(group => group.Key, group => group.Count());
        int Count(JobStatus status) => counts.GetValueOrDefault(status);
        var pending = Count(JobStatus.Pending) + Count(JobStatus.InProgress);
        var processed = _queue.Count - pending;
        Progress = _queue.Count == 0 ? 0 : processed * 100.0 / _queue.Count;
        Stats = $"Всего {_queue.Count}   ·   Обработано {processed}   ·   Отправлено {Count(JobStatus.Sent)}   ·   Ошибки {Count(JobStatus.Failed)}   ·   Неизвестно {Count(JobStatus.Unknown)}   ·   Пропущено {Count(JobStatus.Skipped)}   ·   Осталось {pending}   ·   Дубликаты {result.campaign?.Duplicates ?? _duplicates}";
        _activeSince = null;
        Elapsed = "00:00:00";
        if (result.started is { } started)
        {
            var running = Count(JobStatus.InProgress) != 0 || (result.campaign?.Enabled == true && Count(JobStatus.Pending) != 0 && !_paused);
            if (running) _activeSince = started;
            var end = running ? DateTimeOffset.Now : _queue.Max(job => job.Updated) ?? started;
            Elapsed = FormatDuration(end - started);
        }
    }

    private async Task UpdateConnectionAsync()
    {
        var state = await _browser.StateAsync();
        if (_lastConnection == Connection.Ready && state is Connection.Offline or Connection.Restricted or Connection.Login or Connection.Unsupported or Connection.Closed)
        {
            await SuspendAsync();
            Status = "Очередь остановлена из-за изменения состояния WhatsApp.";
            Notification?.Invoke(Status);
        }
        if (state != Connection.Loading) _lastConnection = state;
        ConnectionLabel = state switch
        {
            Connection.Ready => "WhatsApp подключён", Connection.Login => "Ожидание QR-кода", Connection.Loading => "WhatsApp загружается или занят",
            Connection.Offline => "Нет соединения", Connection.Restricted => "Ограничение WhatsApp", Connection.Unsupported => "Страница не поддерживается",
            _ => "Браузер закрыт"
        };
    }

    private Message CurrentMessage() => new(Body, Attachments.ToArray());
    private void LoadMessage(Message value)
    {
        Body = value.Text;
        Attachments.Clear();
        foreach (var path in value.Files) Attachments.Add(path);
    }

    private async Task SaveDraftAsync()
    {
        var version = _draftVersion;
        var draft = JsonSerializer.Serialize(CurrentMessage());
        var theme = Dark ? "dark" : "light";
        var region = Region;
        var seconds = IntervalSeconds;
        await Task.Run(() => { _store.Set("draft", draft); _store.Set("theme", theme); _store.Set("region", region); _store.Set("interval", seconds.ToString(CultureInfo.InvariantCulture)); });
        _savedDraftVersion = version;
    }

    private async Task ClearAsync()
    {
        if (!Confirm("Удалить локальные контакты, очередь, историю, шаблоны, черновик, журнал и профиль браузера?")) return;
        await SuspendAsync();
        await _browser.ForgetAsync();
        await Task.Run(() =>
        {
            _store.Clear();
            if (File.Exists(_files.Log)) File.Delete(_files.Log);
        });
        _duplicates = 0;
        SelectedContact = null;
        SelectedCampaign = null;
        SelectedTemplate = null;
        SelectedOptout = null;
        OptoutNumber = TestNumber = GroupName = GroupFilter = ContactSearch = HistorySearch = TemplateName = "";
        CampaignName = "Рассылка";
        ScheduleDate = null;
        Preview = "";
        LoadMessage(new("", []));
        _savedDraftVersion = _draftVersion;
        Templates = [];
        await RefreshContactsAsync();
        await RefreshQueueAsync();
        _lastConnection = Connection.Closed;
        await UpdateConnectionAsync();
        Status = "Локальные данные очищены.";
    }

    public async Task<bool> ShutdownAsync()
    {
        if (_initializing || _busy || _tick || _closing) return false;
        _closing = true;
        _timer.Stop();
        _shutdown.Cancel();
        _operation.Cancel();
        try
        {
            await _worker;
            if (_ready && _draftVersion != _savedDraftVersion) await SaveDraftAsync();
        }
        catch (Exception error) { Error(error); }
        finally { await _browser.DisposeAsync(); }
        return true;
    }

    private void Error(Exception error)
    {
        _files.Record(error);
        Status = error is InvalidOperationException or FormatException or IOException
            ? error.Message : "Операция не выполнена. Подробности доступны в журнале.";
    }

    private static string FormatDuration(TimeSpan duration) => $"{(int)duration.TotalHours:00}:{duration.Minutes:00}:{duration.Seconds:00}";

    private static bool Confirm(string text) => MessageBox.Show(text, "WhatsApp Sender Pro",
        MessageBoxButton.YesNo, MessageBoxImage.Question, MessageBoxResult.No) == MessageBoxResult.Yes;
    private static bool Has(string value, string query) => value.Contains(query.Trim(), StringComparison.CurrentCultureIgnoreCase);
}

public sealed record StatusChoice(JobStatus? Value, string Label);
public sealed record JobRow(Job Job)
{
    public string Phone => Job.Phone;
    public string Name => Job.Name;
    public string Text => Job.Message.Text;
    public DateTime? Updated => Job.Updated?.LocalDateTime;
    public string Status => Report.Label(Job.Status);
    public string Reason => Job.Reason;
}
