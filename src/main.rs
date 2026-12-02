#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use chrono::{Local, TimeZone};
use eframe::egui::{self, Color32, RichText, ScrollArea};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use whatsapp_sender_pro::{
    browser::State,
    data::{Contact, Job, Message, Status, personalize, phone},
    queue::{Command, Event, Snapshot, Worker, locations, scheduled},
    table::Sheet,
};

const ICON: &[u8] = include_bytes!("../assets/icon.rgba");

#[cfg(windows)]
struct Tray {
    icon: tray_icon::TrayIcon,
    show: tray_icon::menu::MenuItem,
    exit: tray_icon::menu::MenuItem,
    hidden: bool,
}

#[cfg(windows)]
impl Tray {
    fn new() -> anyhow::Result<Self> {
        use tray_icon::menu::{Menu, MenuItem};
        let show = MenuItem::new("Открыть", true, None);
        let exit = MenuItem::new("Выход", true, None);
        let menu = Menu::new();
        menu.append_items(&[&show, &exit])?;
        let icon = tray_icon::Icon::from_rgba(ICON.to_vec(), 32, 32)?;
        let tray = tray_icon::TrayIconBuilder::new()
            .with_icon(icon)
            .with_tooltip("WhatsApp Sender Pro")
            .with_menu(Box::new(menu))
            .build()?;
        tray.set_visible(false)?;
        Ok(Self {
            icon: tray,
            show,
            exit,
            hidden: false,
        })
    }

    fn poll(&mut self, context: &egui::Context) {
        use egui::ViewportCommand as C;
        if !self.hidden && context.input(|i| i.viewport().minimized == Some(true)) {
            self.hidden = true;
            let _ = self.icon.set_visible(true);
            context.send_viewport_cmd(C::Visible(false));
        }
        while let Ok(event) = tray_icon::menu::MenuEvent::receiver().try_recv() {
            if &event.id == self.show.id() {
                self.hidden = false;
                let _ = self.icon.set_visible(false);
                context.send_viewport_cmd(C::Visible(true));
                context.send_viewport_cmd(C::Minimized(false));
                context.send_viewport_cmd(C::Focus);
            } else if &event.id == self.exit.id() {
                context.send_viewport_cmd(C::Close);
            }
        }
        if self.hidden {
            context.request_repaint_after(Duration::from_millis(250));
        }
    }
}

const PAGES: &[&str] = &[
    "Главная",
    "Новая рассылка",
    "Контакты",
    "Шаблоны",
    "Очередь",
    "История",
    "WhatsApp",
    "Настройки",
];

struct App {
    worker: Worker,
    root: PathBuf,
    page: usize,
    snapshot: Option<Snapshot>,
    connection: State,
    notice: String,
    draft: Message,
    interval: u64,
    dark: bool,
    saved_at: Option<Instant>,
    campaign_name: String,
    due: String,
    campaign: Option<i64>,
    sheets: Vec<Sheet>,
    sheet: usize,
    number_column: usize,
    name_column: Option<usize>,
    import_group: String,
    source: String,
    attachment: String,
    file_input: String,
    test_number: String,
    contact_query: String,
    group_query: String,
    selected: Option<String>,
    optout: String,
    group: String,
    region: String,
    template_name: String,
    history_query: String,
    history_status: Option<Status>,
    history_reverse: bool,
    output: String,
    preview: String,
    confirmation: Option<(String, Command)>,
    #[cfg(windows)]
    tray: Option<Tray>,
    #[cfg(windows)]
    mica: Option<bool>,
}

impl App {
    fn new(context: &egui::Context, root: PathBuf, binary: PathBuf) -> Self {
        context.set_visuals(theme(true));
        let context = context.clone();
        Self {
            worker: Worker::start(root.clone(), binary, move || context.request_repaint()),
            root,
            page: 0,
            snapshot: None,
            connection: State::Closed,
            notice: "Открывается локальная база…".into(),
            draft: Message::default(),
            interval: 10,
            dark: true,
            saved_at: None,
            campaign_name: "Рассылка".into(),
            due: String::new(),
            campaign: None,
            sheets: Vec::new(),
            sheet: 0,
            number_column: 0,
            name_column: None,
            import_group: String::new(),
            source: String::new(),
            attachment: String::new(),
            file_input: String::new(),
            test_number: String::new(),
            contact_query: String::new(),
            group_query: String::new(),
            selected: None,
            optout: String::new(),
            group: String::new(),
            region: "KZ".into(),
            template_name: String::new(),
            history_query: String::new(),
            history_status: None,
            history_reverse: false,
            output: String::new(),
            preview: String::new(),
            confirmation: None,
            #[cfg(windows)]
            tray: None,
            #[cfg(windows)]
            mica: None,
        }
    }

    fn send(&mut self, cmd: Command) {
        self.worker.send(cmd);
    }

    fn confirm(&mut self, title: impl Into<String>, cmd: Command) {
        self.confirmation = Some((title.into(), cmd));
    }

    fn accept_events(&mut self, context: &egui::Context) {
        while let Ok(event) = self.worker.events.try_recv() {
            match event {
                Event::Data(snapshot) => {
                    if self.campaign.is_none() {
                        self.campaign = snapshot.campaigns.first().map(|c| c.id);
                    }
                    self.snapshot = Some(snapshot);
                }
                Event::Settings(draft, interval, dark, region) => {
                    self.saved_at = None;
                    self.draft = draft;
                    self.interval = interval;
                    self.dark = dark;
                    self.region = region;
                    context.set_visuals(theme(dark));
                    self.notice.clear();
                }
                Event::Sheets(sheets) => {
                    self.sheets = sheets;
                    self.sheet = 0;
                    self.detect_columns();
                    if self.sheets.is_empty() {
                        self.notice = "Файл не содержит листов".into();
                    }
                }
                Event::State(state) => {
                    #[cfg(windows)]
                    if matches!(
                        state,
                        State::Restricted | State::Offline | State::Unsupported
                    ) || (self.connection == State::Ready
                        && matches!(state, State::Closed | State::Login))
                    {
                        std::thread::spawn(move || {
                            let _ = notify_rust::Notification::new()
                                .summary("WhatsApp Sender Pro")
                                .body(state.label())
                                .show();
                        });
                    }
                    self.connection = state;
                }
                Event::Notice(message) => self.notice = message,
            }
        }
    }

    fn detect_columns(&mut self) {
        if let Some(sheet) = self.sheets.get(self.sheet) {
            (self.number_column, self.name_column) = sheet.columns(&self.region);
        }
    }

    fn changed(&mut self, ui: &egui::Ui) {
        self.saved_at = Some(Instant::now());
        ui.ctx().request_repaint_after(Duration::from_millis(600));
    }

    fn save(&mut self) {
        self.send(Command::Draft(
            self.draft.clone(),
            self.interval,
            self.dark,
            self.region.clone(),
        ));
        self.saved_at = None;
    }

    fn launch(&mut self, test: bool) {
        let result = (|| -> anyhow::Result<_> {
            let mut message = self.draft.clone();
            let contacts = if test {
                let number = phone(&self.test_number, &self.region)
                    .ok_or_else(|| anyhow::anyhow!("Введите собственный номер"))?;
                message.rename_contact = false;
                let mut contact = self
                    .snapshot
                    .as_ref()
                    .and_then(|s| {
                        s.contacts
                            .iter()
                            .find(|c| Some(&c.phone) == self.selected.as_ref())
                    })
                    .cloned()
                    .unwrap_or_default();
                contact.phone = number;
                contact.excluded = false;
                vec![contact]
            } else {
                self.filtered_contacts().into_iter().cloned().collect()
            };
            let due = scheduled(if test { "" } else { &self.due })?;
            let name = if test {
                "Тест".into()
            } else {
                self.campaign_name.clone()
            };
            let label = if test {
                format!("Отправить тест на {}?", contacts[0].phone)
            } else {
                format!(
                    "Поставить в очередь {} контактов{}?",
                    contacts.len(),
                    if message.rename_contact {
                        " с обновлением имён в WhatsApp"
                    } else {
                        ""
                    }
                )
            };
            Ok((label, Command::Create(name, due, contacts, message)))
        })();
        match result {
            Ok((label, cmd)) => {
                self.save();
                self.confirm(label, cmd);
            }
            Err(error) => self.notice = error.to_string(),
        }
    }

    fn filtered_contacts(&self) -> Vec<&Contact> {
        let search = self.contact_query.to_lowercase();
        let group = self.group_query.to_lowercase();
        self.snapshot
            .as_ref()
            .map(|s| {
                s.contacts
                    .iter()
                    .filter(|c| {
                        (c.name.to_lowercase().contains(&search) || c.phone.contains(&search))
                            && c.group.to_lowercase().contains(&group)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn import_controls(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if ui.button("Импорт Excel / CSV").clicked() {
                if let Some(path) = pick(false, "Импорт таблицы", "") {
                    self.send(Command::Load(path));
                }
                #[cfg(not(windows))]
                {
                    self.notice = "Введите путь к таблице или перетащите файл в окно".into();
                }
            }
            ui.text_edit_singleline(&mut self.source)
                .on_hover_text("Путь к таблице");
            if ui.button("Открыть путь").clicked() && !self.source.trim().is_empty() {
                self.send(Command::Load(PathBuf::from(self.source.trim())));
            }
        });
        ui.collapsing("Импорт из буфера", |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut self.file_input)
                    .desired_width(f32::INFINITY)
                    .desired_rows(3)
                    .hint_text("Вставьте строки из Excel"),
            );
            if ui.button("Разобрать таблицу").clicked() {
                self.send(Command::Paste(self.file_input.clone()));
            }
        });
    }

    fn import_dialog(&mut self, context: &egui::Context) {
        if self.sheets.is_empty() {
            return;
        }
        let mut open = true;
        let mut commit = false;
        egui::Window::new("Предпросмотр таблицы")
            .open(&mut open)
            .default_width(720.0)
            .show(context, |ui| {
                let earlier = self.sheet;
                egui::ComboBox::from_label("Лист")
                    .selected_text(&self.sheets[self.sheet].title)
                    .show_ui(ui, |ui| {
                        for (i, sheet) in self.sheets.iter().enumerate() {
                            ui.selectable_value(&mut self.sheet, i, &sheet.title);
                        }
                    });
                if earlier != self.sheet {
                    self.detect_columns();
                }
                let sheet = &self.sheets[self.sheet];
                ui.horizontal_wrapped(|ui| {
                    egui::ComboBox::from_label("Номер")
                        .selected_text(
                            sheet
                                .headers
                                .get(self.number_column)
                                .map(String::as_str)
                                .unwrap_or("—"),
                        )
                        .show_ui(ui, |ui| {
                            for (i, name) in sheet.headers.iter().enumerate() {
                                ui.selectable_value(&mut self.number_column, i, name);
                            }
                        });
                    egui::ComboBox::from_label("Имя")
                        .selected_text(
                            self.name_column
                                .and_then(|i| sheet.headers.get(i))
                                .map(String::as_str)
                                .unwrap_or("Без имени"),
                        )
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.name_column, None, "Без имени");
                            for (i, name) in sheet.headers.iter().enumerate() {
                                ui.selectable_value(&mut self.name_column, Some(i), name);
                            }
                        });
                    ui.label("Группа");
                    ui.text_edit_singleline(&mut self.import_group);
                });
                ui.label(format!("Строк в листе: {}", sheet.rows.len()));
                ScrollArea::both().max_height(220.0).show(ui, |ui| {
                    egui::Grid::new("import-preview")
                        .striped(true)
                        .show(ui, |ui| {
                            for header in &sheet.headers {
                                ui.strong(header);
                            }
                            ui.end_row();
                            for row in sheet.rows.iter().take(25) {
                                for i in 0..sheet.headers.len() {
                                    ui.label(row.get(i).map(String::as_str).unwrap_or(""));
                                }
                                ui.end_row();
                            }
                        });
                });
                commit = ui
                    .add_enabled(
                        !sheet.headers.is_empty(),
                        egui::Button::new("Импортировать"),
                    )
                    .clicked();
            });
        if commit {
            let sheet = self.sheets.swap_remove(self.sheet);
            self.send(Command::Import(
                sheet,
                self.number_column,
                self.name_column,
                self.region.clone(),
                self.import_group.clone(),
            ));
            self.file_input.clear();
        }
        if commit || !open {
            self.sheets.clear();
        }
    }

    fn editor(&mut self, ui: &mut egui::Ui) {
        self.import_controls(ui);
        ui.separator();
        ui.heading("Сообщение");
        if ui
            .add(
                egui::TextEdit::multiline(&mut self.draft.text)
                    .desired_rows(5)
                    .desired_width(f32::INFINITY)
                    .hint_text("Здравствуйте, {Имя}!"),
            )
            .changed()
        {
            self.changed(ui);
        }
        ui.label("Формат WhatsApp: *полужирный*  _курсив_  ~зачёркнутый~  `моноширинный`");
        ui.horizontal_wrapped(|ui| {
            if ui.button("Выбрать вложение").clicked()
                && let Some(path) = pick(false, "Вложение", "")
            {
                self.attachment = path.to_string_lossy().into_owned();
            }
            ui.text_edit_singleline(&mut self.attachment)
                .on_hover_text("Путь к вложению");
            if ui.button("Добавить вложение").clicked() && !self.attachment.trim().is_empty()
            {
                self.draft.files.push(std::mem::take(&mut self.attachment));
                self.changed(ui);
            }
            if ui.button("Предпросмотр").clicked() {
                let sample = self
                    .filtered_contacts()
                    .into_iter()
                    .find(|c| Some(&c.phone) == self.selected.as_ref())
                    .or_else(|| self.filtered_contacts().into_iter().next());
                self.preview = match sample {
                    Some(contact) => personalize(&self.draft.text, contact)
                        .unwrap_or_else(|error| error.to_string()),
                    None => self.draft.text.clone(),
                };
            }
        });
        let mut remove = None;
        for (index, file) in self.draft.files.iter().enumerate() {
            ui.horizontal(|ui| {
                if ui.small_button("×").clicked() {
                    remove = Some(index);
                }
                ui.label(file);
            });
        }
        if let Some(index) = remove {
            self.draft.files.remove(index);
            self.changed(ui);
        }
        if !self.preview.is_empty() {
            ui.group(|ui| {
                ui.label(&self.preview);
            });
        }
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            if ui
                .checkbox(
                    &mut self.draft.rename_contact,
                    "Сохранить имена в контактах WhatsApp",
                )
                .changed()
            {
                self.changed(ui);
            }
            ui.label("Пауза между получателями, сек.");
            if ui
                .add(egui::DragValue::new(&mut self.interval).range(1..=3600))
                .changed()
            {
                self.changed(ui);
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.campaign_name)
                    .desired_width(150.0)
                    .hint_text("Название кампании"),
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.due)
                    .desired_width(175.0)
                    .hint_text("ГГГГ-ММ-ДД ЧЧ:ММ"),
            )
            .on_hover_text("Оставьте пустым для отправки сразу");
            if ui.button("Создать кампанию").clicked() {
                self.launch(false);
            }
            if ui.button("Сохранить черновик").clicked() {
                self.save();
            }
        });
    }

    fn contacts(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.contact_query).hint_text("Телефон или имя"),
            );
            ui.add(egui::TextEdit::singleline(&mut self.group_query).hint_text("Фильтр по группе"));
        });
        let contacts = self.filtered_contacts();
        ui.label(format!("Контактов в выборке: {}", contacts.len()));
        let mut selected = None;
        ScrollArea::vertical()
            .id_salt("contacts")
            .max_height(250.0)
            .show_rows(ui, 24.0, contacts.len(), |ui, rows| {
                for index in rows {
                    let c = contacts[index];
                    let blocked = self
                        .snapshot
                        .as_ref()
                        .is_some_and(|s| s.blocked.contains(&c.phone));
                    let marker = if blocked {
                        " • отказ"
                    } else if c.excluded {
                        " • исключён"
                    } else {
                        ""
                    };
                    if ui
                        .selectable_label(
                            self.selected.as_ref() == Some(&c.phone),
                            format!("{}   {}   {}{}", c.phone, c.name, c.group, marker),
                        )
                        .clicked()
                    {
                        selected = Some(c.clone());
                    }
                }
            });
        if let Some(c) = selected {
            self.optout.clone_from(&c.phone);
            self.group.clone_from(&c.group);
            self.selected = Some(c.phone);
        }
        if self.page == 2 {
            let edit = self
                .snapshot
                .as_ref()
                .and_then(|s| {
                    s.contacts
                        .iter()
                        .find(|c| self.selected.as_ref() == Some(&c.phone))
                })
                .cloned();
            ui.horizontal_wrapped(|ui| {
                if let Some(c) = edit {
                    if ui
                        .button(if c.excluded {
                            "Вернуть в выборку"
                        } else {
                            "Исключить"
                        })
                        .clicked()
                    {
                        self.send(Command::Edit(Contact {
                            excluded: !c.excluded,
                            ..c.clone()
                        }));
                    }
                    ui.add(egui::TextEdit::singleline(&mut self.group).hint_text("Группа"));
                    if ui.button("Назначить группу").clicked() {
                        self.send(Command::Edit(Contact {
                            group: self.group.clone(),
                            ..c
                        }));
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.optout)
                        .hint_text("Номер для списка отказов"),
                );
                if ui.button("Добавить отказ").clicked() {
                    self.send(Command::Block(
                        self.optout.clone(),
                        self.region.clone(),
                        true,
                    ));
                }
                if ui.button("Снять отказ").clicked() {
                    self.confirm(
                        "Убрать номер из списка отказов?",
                        Command::Block(self.optout.clone(), self.region.clone(), false),
                    );
                }
            });
            ui.collapsing("Список отказов", |ui| {
                if let Some(snapshot) = &self.snapshot {
                    let mut numbers: Vec<_> = snapshot.blocked.iter().collect();
                    numbers.sort();
                    ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                        for number in numbers {
                            if ui.small_button(number).clicked() {
                                self.optout = number.clone();
                            }
                        }
                    });
                }
            });
        }
    }

    fn templates(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.template_name).hint_text("Название шаблона"),
            );
            if ui.button("Сохранить черновик как шаблон").clicked() {
                self.send(Command::Template(
                    self.template_name.clone(),
                    Some(self.draft.clone()),
                ));
            }
        });
        let mut load = None;
        let mut remove = None;
        if let Some(data) = &self.snapshot {
            for (name, message) in &data.templates {
                ui.horizontal(|ui| {
                    if ui.button("Загрузить").clicked() {
                        load = Some(message.clone());
                    }
                    if ui.button("Удалить").clicked() {
                        remove = Some(name.clone());
                    }
                    ui.label(name);
                });
            }
        }
        if let Some(message) = load {
            self.draft = message;
            self.page = 1;
            self.changed(ui);
        }
        if let Some(name) = remove {
            self.confirm(
                format!("Удалить шаблон «{name}»?"),
                Command::Template(name, None),
            );
        }
    }

    fn queue(&mut self, ui: &mut egui::Ui, compact: bool) {
        let current = self
            .snapshot
            .as_ref()
            .and_then(|s| s.campaigns.iter().find(|c| Some(c.id) == self.campaign));
        let caption = current
            .map(|c| format!("#{} {}", c.id, c.name))
            .unwrap_or_else(|| "Нет кампаний".into());
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("campaign-selection")
                .selected_text(caption)
                .show_ui(ui, |ui| {
                    if let Some(data) = &self.snapshot {
                        for item in &data.campaigns {
                            ui.selectable_value(
                                &mut self.campaign,
                                Some(item.id),
                                format!("#{} {}", item.id, item.name),
                            );
                        }
                    }
                });
            if let Some(id) = self.campaign {
                if ui.button("Пауза").clicked() {
                    self.send(Command::Pause(id));
                }
                if ui.button("Продолжить").clicked() {
                    self.send(Command::Resume(id));
                }
                if ui.button("Стоп").clicked() {
                    self.confirm("Остановить выбранную кампанию?", Command::Stop(id));
                }
            }
        });
        let Some(data) = &self.snapshot else {
            return;
        };
        let jobs: Vec<_> = data
            .jobs
            .iter()
            .filter(|j| Some(j.campaign) == self.campaign)
            .collect();
        let count = |status| jobs.iter().filter(|j| j.status == status).count();
        let pending = count(Status::Pending) + count(Status::Active);
        if let Some(c) = data.campaigns.iter().find(|c| Some(c.id) == self.campaign) {
            ui.label(format!(
                "Запуск: {}   ·   {}   ·   Дубликаты при импорте: {}",
                time_label(Some(c.due)),
                if c.enabled {
                    "Включена"
                } else {
                    "Приостановлена"
                },
                c.duplicates
            ));
        }
        if let Some(start) = data
            .campaigns
            .iter()
            .find(|c| Some(c.id) == self.campaign)
            .and_then(|c| c.started)
        {
            let active = count(Status::Active) > 0;
            let end = if active {
                ui.ctx().request_repaint_after(Duration::from_secs(1));
                whatsapp_sender_pro::data::now()
            } else {
                jobs.iter()
                    .filter_map(|job| job.updated)
                    .max()
                    .unwrap_or(start)
            };
            let elapsed = (end - start).max(0) / 1000;
            ui.label(format!(
                "Прошло {:02}:{:02}:{:02}",
                elapsed / 3600,
                (elapsed / 60) % 60,
                elapsed % 60
            ));
        }
        ui.label(format!("Всего {}   ·   Обработано {}   ·   Отправлено {}   ·   Ошибки {}   ·   Пропущено {}   ·   Неизвестно {}   ·   Осталось {}",
            jobs.len(), jobs.len() - pending, count(Status::Sent), count(Status::Failed), count(Status::Skipped), count(Status::Unknown), pending));
        ui.add(
            egui::ProgressBar::new((jobs.len() - pending) as f32 / jobs.len().max(1) as f32)
                .show_percentage(),
        );
        if !compact {
            job_rows(ui, "queue", &jobs);
        }
    }

    fn history(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.history_query)
                    .hint_text("Поиск по имени, номеру или тексту"),
            );
            egui::ComboBox::from_id_salt("history-status")
                .selected_text(
                    self.history_status
                        .map(Status::label)
                        .unwrap_or("Все статусы"),
                )
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.history_status, None, "Все статусы");
                    for status in [
                        Status::Sent,
                        Status::Failed,
                        Status::Skipped,
                        Status::Unknown,
                    ] {
                        ui.selectable_value(&mut self.history_status, Some(status), status.label());
                    }
                });
            ui.checkbox(&mut self.history_reverse, "Сначала старые");
        });
        let query = self.history_query.to_lowercase();
        let mut jobs: Vec<_> = self
            .snapshot
            .as_ref()
            .map(|data| {
                data.jobs
                    .iter()
                    .filter(|j| {
                        !matches!(j.status, Status::Pending | Status::Active)
                            && self.history_status.is_none_or(|s| j.status == s)
                            && (j.phone.contains(&query)
                                || j.name.to_lowercase().contains(&query)
                                || j.message.text.to_lowercase().contains(&query))
                    })
                    .collect()
            })
            .unwrap_or_default();
        jobs.sort_by_key(|j| (j.updated, j.id));
        if !self.history_reverse {
            jobs.reverse();
        }
        let mut export = None;
        for (label, suffix) in [("Экспорт Excel", "xlsx"), ("Экспорт CSV", "csv")] {
            if ui.button(label).clicked() {
                export = pick(true, label, suffix);
            }
        }
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.output)
                    .hint_text("Путь отчёта .xlsx или .csv"),
            );
            if ui.button("Сохранить в указанный путь").clicked() && !self.output.trim().is_empty()
            {
                export = Some(PathBuf::from(self.output.trim()));
            }
        });
        job_rows(ui, "history", &jobs);
        if let Some(path) = export {
            self.send(Command::Export(path, jobs.into_iter().cloned().collect()));
        }
    }

    fn connection_page(&mut self, ui: &mut egui::Ui) {
        ui.label(self.connection.label());
        ui.horizontal_wrapped(|ui| {
            if ui.button("Открыть WhatsApp Web").clicked() {
                self.send(Command::Open);
            }
            if ui.button("Выйти из аккаунта").clicked() {
                self.confirm(
                    "Выйти из аккаунта и приостановить очередь?",
                    Command::Logout,
                );
            }
            if ui.button("Удалить локальную сессию").clicked() {
                self.confirm(
                    "Удалить профиль Chromium для входа в другой аккаунт?",
                    Command::Forget,
                );
            }
        });
        ui.label("При первом подключении отсканируйте QR-код в открывшемся окне Chromium.");
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.test_number).hint_text("Ваш номер в WhatsApp"),
            );
            if ui.button("Тестовая отправка").clicked() {
                self.launch(true);
            }
        });
    }

    fn settings(&mut self, ui: &mut egui::Ui) {
        if ui.checkbox(&mut self.dark, "Тёмная тема").changed() {
            ui.ctx().set_visuals(theme(self.dark));
            self.changed(ui);
        }
        ui.horizontal(|ui| {
            ui.label("Регион номера");
            if ui.text_edit_singleline(&mut self.region).changed() {
                self.changed(ui);
            }
        });
        ui.label(format!("Локальные данные: {}", self.root.display()));
        ui.horizontal_wrapped(|ui| {
            if ui.button("Резервная копия SQLite").clicked() {
                let path = pick(true, "Резервная копия", "sqlite").unwrap_or_else(|| {
                    self.root.join(format!(
                        "backup-{}.sqlite",
                        Local::now().format("%Y%m%d-%H%M%S")
                    ))
                });
                if path != self.root.join("sender.sqlite") {
                    self.send(Command::Backup(path));
                }
            }
            if ui.button("Открыть журнал").clicked() {
                let path = self.root.join("errors.log");
                #[cfg(windows)]
                if path.is_file() {
                    let _ = std::process::Command::new("notepad.exe").arg(&path).spawn();
                }
                self.notice = if path.is_file() {
                    path.display().to_string()
                } else {
                    "Журнал пока пуст".into()
                };
            }
            if ui.button("Удалить локальные данные").clicked() {
                self.confirm(
                    "Удалить историю, контакты, шаблоны и локальную сессию?",
                    Command::Clear,
                );
            }
        });
        ui.label("Ctrl+O — импорт, Ctrl+S — черновик, Ctrl+Shift+P — пауза");
    }
}

impl eframe::App for App {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        self.accept_events(context);
        #[cfg(windows)]
        {
            if self.mica.is_none() {
                self.tray = Tray::new().ok();
            }
            if self.mica != Some(self.dark) {
                let _ = window_vibrancy::apply_mica(_frame, Some(self.dark));
                self.mica = Some(self.dark);
            }
            if let Some(tray) = &mut self.tray {
                tray.poll(context);
            }
        }
        if self
            .saved_at
            .is_some_and(|at| at.elapsed() >= Duration::from_millis(500))
        {
            self.save();
        }
        if self.saved_at.is_some() {
            context.request_repaint_after(Duration::from_millis(500));
        }
        if let Some(path) =
            context.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone()))
        {
            self.send(Command::Load(path));
        }
        if context.input(|i| i.modifiers.command && i.key_pressed(egui::Key::S)) {
            self.save();
        }
        if context.input(|i| i.modifiers.command && i.key_pressed(egui::Key::O))
            && let Some(path) = pick(false, "Импорт", "")
        {
            self.send(Command::Load(path));
        }
        if context
            .input(|i| i.modifiers.command && i.modifiers.shift && i.key_pressed(egui::Key::P))
            && let Some(id) = self.campaign
        {
            self.send(Command::Pause(id));
        }
        egui::SidePanel::left("navigation")
            .exact_width(206.0)
            .resizable(false)
            .show(context, |ui| {
                ui.add_space(16.0);
                ui.label(RichText::new("WhatsApp Sender Pro").size(18.0).strong());
                ui.weak(concat!("Версия ", env!("CARGO_PKG_VERSION")));
                ui.add_space(18.0);
                for (i, label) in PAGES.iter().enumerate() {
                    ui.selectable_value(&mut self.page, i, *label);
                    ui.add_space(6.0);
                }
                ui.separator();
                ui.label(self.connection.label());
                if self.connection != State::Ready && ui.button("Подключить WhatsApp").clicked()
                {
                    self.send(Command::Open);
                }
            });
        egui::TopBottomPanel::bottom("notice").show(context, |ui| {
            ui.label(&self.notice);
        });
        egui::CentralPanel::default().show(context, |ui| {
            ui.add_space(8.0);
            ui.heading(PAGES[self.page]);
            ui.add_space(9.0);
            ScrollArea::vertical()
                .id_salt(self.page)
                .auto_shrink([false; 2])
                .show(ui, |ui| match self.page {
                    0 => {
                        self.editor(ui);
                        self.queue(ui, true);
                        self.contacts(ui);
                    }
                    1 => self.editor(ui),
                    2 => {
                        self.import_controls(ui);
                        self.contacts(ui);
                    }
                    3 => self.templates(ui),
                    4 => self.queue(ui, false),
                    5 => self.history(ui),
                    6 => self.connection_page(ui),
                    _ => self.settings(ui),
                });
        });
        self.import_dialog(context);
        if let Some((title, _)) = &self.confirmation {
            let mut decision = None;
            egui::Window::new("Подтверждение")
                .collapsible(false)
                .resizable(false)
                .show(context, |ui| {
                    ui.label(title);
                    ui.horizontal(|ui| {
                        if ui.button("Подтвердить").clicked() {
                            decision = Some(true);
                        }
                        if ui.button("Отмена").clicked() {
                            decision = Some(false);
                        }
                    });
                });
            if let Some(yes) = decision
                && let Some((_, command)) = self.confirmation.take()
                && yes
            {
                self.send(command);
            }
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        if self.saved_at.is_some() {
            self.save();
        }
    }
}

fn theme(dark: bool) -> egui::Visuals {
    let mut visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    visuals.selection.bg_fill = if dark {
        Color32::from_rgb(31, 92, 66)
    } else {
        Color32::from_rgb(138, 205, 166)
    };
    visuals
}

fn time_label(stamp: Option<i64>) -> String {
    stamp
        .and_then(|ms| Local.timestamp_millis_opt(ms).single())
        .map(|t| t.format("%d.%m.%Y %H:%M").to_string())
        .unwrap_or_default()
}

fn job_rows(ui: &mut egui::Ui, id: &str, jobs: &[&Job]) {
    ScrollArea::vertical()
        .id_salt(id)
        .max_height(450.0)
        .show_rows(ui, 27.0, jobs.len(), |ui, range| {
            for row in range {
                let job = jobs[row];
                let shown = if job.reason.is_empty() {
                    &job.message.text
                } else {
                    &job.reason
                };
                let text = shown.replace('\n', " ");
                let abbreviated: String = text.chars().take(90).collect();
                ui.label(format!(
                    "{}  {}  {}  {}  {}",
                    time_label(job.updated),
                    job.phone,
                    job.name,
                    job.status.label(),
                    abbreviated
                ))
                .on_hover_text(format!("{}\n{}", job.message.text, job.reason));
            }
        });
}

#[cfg(windows)]
fn pick(save: bool, title: &str, extension: &str) -> Option<PathBuf> {
    let dialog = rfd::FileDialog::new().set_title(title);
    if save {
        dialog
            .add_filter(extension, &[extension])
            .set_file_name(format!("WhatsAppSenderPro.{extension}"))
            .save_file()
    } else {
        dialog.pick_file()
    }
}

#[cfg(not(windows))]
fn pick(_: bool, _: &str, _: &str) -> Option<PathBuf> {
    None
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (root, binary) = locations()?;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1240.0, 820.0])
            .with_min_inner_size([860.0, 620.0])
            .with_icon(egui::IconData {
                rgba: ICON.to_vec(),
                width: 32,
                height: 32,
            }),
        ..Default::default()
    };
    eframe::run_native(
        "WhatsApp Sender Pro",
        options,
        Box::new(|context| Ok(Box::new(App::new(&context.egui_ctx, root, binary)))),
    )
    .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    Ok(())
}
