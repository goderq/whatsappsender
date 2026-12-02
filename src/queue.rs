use crate::{
    browser::{Browser, State},
    data::{Campaign, Contact, Job, Message, Store, now, phone},
    table::{self, Sheet},
};
use anyhow::{Result, anyhow};
use fs2::FileExt;
use std::{
    collections::HashSet,
    fs::{File, OpenOptions},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

pub struct Snapshot {
    pub contacts: Vec<Contact>,
    pub jobs: Vec<Job>,
    pub campaigns: Vec<Campaign>,
    pub templates: Vec<(String, Message)>,
    pub blocked: HashSet<String>,
}

pub enum Event {
    Data(Snapshot),
    Settings(Message, u64, bool, String),
    Sheets(Vec<Sheet>),
    State(State),
    Notice(String),
}

pub enum Command {
    Load(PathBuf),
    Paste(String),
    Import(Sheet, usize, Option<usize>, String, String),
    Edit(Contact),
    Block(String, String, bool),
    Create(String, i64, Vec<Contact>, Message),
    Pause(i64),
    Resume(i64),
    Stop(i64),
    Open,
    Logout,
    Forget,
    Draft(Message, u64, bool, String),
    Template(String, Option<Message>),
    Export(PathBuf, Vec<Job>),
    Backup(PathBuf),
    Clear,
    Exit,
}

pub struct Worker {
    pub commands: mpsc::Sender<Command>,
    pub events: mpsc::Receiver<Event>,
    pub stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl Worker {
    pub fn start(root: PathBuf, app: PathBuf, wake: impl Fn() + Send + 'static) -> Self {
        let (commands, receive) = mpsc::channel();
        let (publish, events) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let token = stop.clone();
        let handle = thread::spawn(move || {
            let emit = |event| {
                let _ = publish.send(event);
                wake();
            };
            if let Err(error) = run(&root, &app, receive, &token, &emit) {
                emit(Event::Notice(error.to_string()));
            }
        });
        Self {
            commands,
            events,
            stop,
            handle: Some(handle),
        }
    }

    pub fn send(&self, command: Command) {
        if matches!(
            command,
            Command::Stop(_) | Command::Logout | Command::Forget | Command::Clear | Command::Exit
        ) {
            self.stop.store(true, Ordering::Release);
        }
        let _ = self.commands.send(command);
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.send(Command::Exit);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

pub fn locations() -> Result<(PathBuf, PathBuf)> {
    let exe = std::env::current_exe()?;
    let app = exe
        .parent()
        .ok_or_else(|| anyhow!("Папка приложения недоступна"))?
        .to_owned();
    let root = if app.join("portable.flag").is_file() {
        app.join("Data")
    } else if let Some(path) = std::env::var_os("LOCALAPPDATA") {
        PathBuf::from(path).join("WhatsAppSenderPro")
    } else {
        let home = std::env::var_os("HOME").ok_or_else(|| anyhow!("Папка данных недоступна"))?;
        PathBuf::from(home).join(".local/share/WhatsAppSenderPro")
    };
    Ok((root, app))
}

fn lock(root: &Path) -> Result<File> {
    std::fs::create_dir_all(root)?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join("sender.lock"))?;
    FileExt::try_lock_exclusive(&file)
        .map_err(|_| anyhow!("Папка данных уже используется другим экземпляром"))?;
    Ok(file)
}

fn refresh(store: &Store, emit: &impl Fn(Event)) -> Result<()> {
    emit(Event::Data(Snapshot {
        contacts: store.contacts()?,
        jobs: store.jobs()?,
        campaigns: store.campaigns()?,
        templates: store.templates()?,
        blocked: store.optouts()?,
    }));
    Ok(())
}

fn run(
    root: &Path,
    app: &Path,
    commands: mpsc::Receiver<Command>,
    stop: &AtomicBool,
    emit: &impl Fn(Event),
) -> Result<()> {
    let _lock = lock(root)?;
    let mut store = Store::open(&root.join("sender.sqlite"))?;
    let mut browser = Browser::new(app, root.join("Browser"));
    let mut interval = store
        .setting("interval")?
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(10)
        .clamp(1, 3600);
    let dark = store.setting("theme")?.as_deref() != Some("light");
    let draft = store
        .setting("draft")?
        .map(|s| serde_json::from_str(&s))
        .transpose()?
        .unwrap_or_default();
    emit(Event::Settings(
        draft,
        interval,
        dark,
        store.setting("region")?.unwrap_or_else(|| "KZ".into()),
    ));
    refresh(&store, emit)?;
    let mut earliest = Instant::now();
    let mut previous_state = State::Closed;
    let mut duplicates = 0;
    loop {
        match commands.recv_timeout(Duration::from_millis(400)) {
            Ok(Command::Exit) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Ok(command) => {
                let outcome = (|| -> Result<bool> {
                    match command {
                        Command::Load(path) => {
                            emit(Event::Sheets(table::open(&path)?));
                            return Ok(false);
                        }
                        Command::Paste(text) => {
                            emit(Event::Sheets(table::from_text(&text)?));
                            return Ok(false);
                        }
                        Command::Import(sheet, number, name, region, group) => {
                            let (contacts, dups, invalid) =
                                sheet.contacts(number, name, &region, &group);
                            duplicates = dups;
                            store.save_contacts(&contacts, true)?;
                            emit(Event::Notice(format!(
                                "Импортировано {}. Дубликаты: {dups}. Некорректные номера: {invalid}.",
                                contacts.len()
                            )));
                        }
                        Command::Edit(contact) => store.save_contacts(&[contact], false)?,
                        Command::Block(value, region, blocked) => {
                            let number = phone(&value, &region)
                                .ok_or_else(|| anyhow!("Введите корректный телефон"))?;
                            store.optout(&number, blocked)?;
                        }
                        Command::Create(name, due, contacts, draft) => {
                            let id =
                                store.create_campaign(&name, due, duplicates, &contacts, &draft)?;
                            emit(Event::Notice(format!(
                                "Кампания №{id} поставлена в очередь"
                            )));
                        }
                        Command::Pause(id) => store.enable(id, false)?,
                        Command::Resume(id) => {
                            if browser.state() != State::Ready {
                                return Err(anyhow!("Сначала откройте и проверьте WhatsApp Web"));
                            }
                            store.enable(id, true)?;
                        }
                        Command::Stop(id) => store.stop(id)?,
                        Command::Open => {
                            emit(Event::State(State::Loading));
                            browser.open()?;
                        }
                        Command::Logout => {
                            store.pause_all()?;
                            browser.logout()?;
                        }
                        Command::Forget => {
                            store.pause_all()?;
                            browser.forget()?;
                        }
                        Command::Draft(draft, seconds, dark, region) => {
                            interval = seconds.clamp(1, 3600);
                            store.setting_set("draft", &serde_json::to_string(&draft)?)?;
                            store.setting_set("interval", &interval.to_string())?;
                            store.setting_set("theme", if dark { "dark" } else { "light" })?;
                            store.setting_set("region", &region)?;
                            return Ok(false);
                        }
                        Command::Template(name, message) => store.template(&name, message)?,
                        Command::Export(path, jobs) => {
                            table::report(&path, &jobs)?;
                            emit(Event::Notice("Отчёт сохранён".into()));
                            return Ok(false);
                        }
                        Command::Backup(path) => {
                            store.backup(&path)?;
                            emit(Event::Notice("Резервная копия сохранена".into()));
                            return Ok(false);
                        }
                        Command::Clear => {
                            browser.forget()?;
                            store.clear()?;
                            let log = root.join("errors.log");
                            if log.exists() {
                                std::fs::remove_file(log)?;
                            }
                            interval = 10;
                            emit(Event::Settings(
                                Message::default(),
                                interval,
                                true,
                                "KZ".into(),
                            ));
                        }
                        Command::Exit => unreachable!(),
                    }
                    Ok(true)
                })();
                stop.store(false, Ordering::Release);
                match outcome {
                    Ok(true) => refresh(&store, emit)?,
                    Ok(false) => (),
                    Err(error) => {
                        record_error(root, &error.to_string());
                        emit(Event::Notice(error.to_string()));
                        refresh(&store, emit)?;
                    }
                }
                continue;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => (),
        }
        let state = browser.state();
        if state != previous_state {
            emit(Event::State(state));
            if matches!(
                state,
                State::Restricted | State::Offline | State::Unsupported
            ) || (previous_state == State::Ready
                && matches!(state, State::Closed | State::Login))
            {
                store.pause_all()?;
                emit(Event::Notice(format!(
                    "Очередь приостановлена. {}",
                    state.label()
                )));
                refresh(&store, emit)?;
            }
            previous_state = state;
        }
        if state != State::Ready || Instant::now() < earliest || stop.load(Ordering::Acquire) {
            continue;
        }
        if let Some(job) = store.claim()? {
            refresh(&store, emit)?;
            let outcome = browser.send(&job, stop);
            store.finish(job.id, outcome.status, &outcome.reason)?;
            if outcome.halt {
                store.pause_all()?;
                record_error(root, &outcome.reason);
                emit(Event::Notice(outcome.reason));
            }
            refresh(&store, emit)?;
            earliest = Instant::now() + Duration::from_secs(interval);
        }
    }
    Ok(())
}

pub fn scheduled(value: &str) -> Result<i64> {
    if value.trim().is_empty() {
        return Ok(now());
    }
    use chrono::{Local, NaiveDateTime, TimeZone};
    let parsed = NaiveDateTime::parse_from_str(value.trim(), "%Y-%m-%d %H:%M")?;
    Ok(Local
        .from_local_datetime(&parsed)
        .single()
        .ok_or_else(|| anyhow!("Местное время неоднозначно"))?
        .timestamp_millis())
}

fn record_error(root: &Path, message: &str) {
    use std::io::Write;
    let path = root.join("errors.log");
    if path.metadata().is_ok_and(|info| info.len() > 2_000_000) {
        let _ = std::fs::remove_file(&path);
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(
            file,
            "{} {}",
            chrono::Local::now().to_rfc3339(),
            message.replace(['\r', '\n'], " ")
        );
    }
}
