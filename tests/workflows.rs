use anyhow::Result;
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use whatsapp_sender_pro::{
    browser::{Browser, State},
    data::{Contact, Job, Message, Status, Store, now, personalize, phone},
    table,
};

#[test]
fn import_and_report_round_trip() -> Result<()> {
    let sheets = table::from_text(
        "№;клиенты;номера\n1;Кофейня;87011234567\n2;Филиал;77011234567\n3;Некорректный;123",
    )?;
    let (number, name) = sheets[0].columns("KZ");
    assert_eq!((number, name), (2, Some(1)));
    let (contacts, duplicates, invalid) = sheets[0].contacts(number, name, "KZ", "Заказы");
    assert_eq!((contacts.len(), duplicates, invalid), (1, 1, 1));
    assert_eq!(contacts[0].phone, "+77011234567");
    assert_eq!(
        personalize("Здравствуйте, {КЛИЕНТЫ}!", &contacts[0])?,
        "Здравствуйте, Кофейня!"
    );
    assert!(personalize("{неизвестное}", &contacts[0]).is_err());
    assert_eq!(phone("+14155552671", "KZ").as_deref(), Some("+14155552671"));

    let temp = tempfile::tempdir()?;
    let mut workbook = rust_xlsxwriter::Workbook::new();
    let worksheet = workbook.add_worksheet();
    worksheet
        .write_string(0, 0, "клиенты")?
        .write_string(0, 1, "номера")?
        .write_string(1, 0, "Кофейня")?
        .write_number(1, 1, 77011234567_f64)?;
    workbook.save(temp.path().join("contacts.xlsx"))?;
    let sheets = table::open(&temp.path().join("contacts.xlsx"))?;
    assert_eq!(
        sheets[0].contacts(1, Some(0), "KZ", "").0[0].phone,
        "+77011234567"
    );
    table::report(&temp.path().join("report.csv"), &[])?;
    table::report(&temp.path().join("report.xlsx"), &[])?;
    Ok(())
}

#[test]
fn import_preserves_initial_quoted_and_invalid_rows() -> Result<()> {
    let sheets = table::from_text("\n\"Coffee Phone, чай, десерт\";77011234567\nКафе;77011234568")?;
    let (contacts, duplicates, invalid) = sheets[0].contacts(1, Some(0), "KZ", "");
    assert_eq!((contacts.len(), duplicates, invalid), (2, 0, 0));
    assert_eq!(contacts[0].name, "Coffee Phone, чай, десерт");
    let sheets = table::from_text("12A45\n+77011234567")?;
    let (contacts, _, invalid) = sheets[0].contacts(0, None, "KZ", "");
    assert_eq!((contacts.len(), invalid), (1, 1));
    Ok(())
}

#[test]
fn legacy_records_optout_and_recovery() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("sender.sqlite");
    let mut store = Store::open(&path)?;
    store.0.execute("INSERT INTO contacts VALUES(?1,?2)", [
        "+77011234567", r#"{"Phone":"+77011234567","Name":"Клиент","Fields":{"Компания":"Магазин"},"Consent":false,"Group":"","Excluded":false}"#
    ])?;
    let contacts = store.contacts()?;
    let template = Message {
        text: "Заказ для {Имя}".into(),
        ..Default::default()
    };
    let id = store.create_campaign("Тест", now(), 0, &contacts, &template)?;
    store.enable(id, false)?;
    assert!(store.claim()?.is_none());
    store.enable(id, true)?;
    assert_eq!(store.claim()?.unwrap().message.text, "Заказ для Клиент");
    drop(store);

    let mut store = Store::open(&path)?;
    assert_eq!(store.jobs()?[0].status, Status::Unknown);
    assert!(!store.campaigns()?[0].enabled);
    store.create_campaign(
        "Повтор",
        now(),
        0,
        &contacts,
        &Message {
            rename_contact: true,
            ..template
        },
    )?;
    assert_eq!(store.jobs()?[0].status, Status::Skipped);
    let future = now() + 60_000;
    store.create_campaign(
        "Другая кампания",
        future,
        0,
        &contacts,
        &Message {
            text: "Другое сообщение".into(),
            ..Default::default()
        },
    )?;
    assert!(store.claim()?.is_none());
    store.optout(&contacts[0].phone, true)?;
    assert_eq!(store.jobs()?[0].status, Status::Skipped);
    let backup = temp.path().join("backup.sqlite");
    store.backup(&backup)?;
    assert_eq!(Store::open(&backup)?.optouts()?, store.optouts()?);
    Ok(())
}

#[test]
fn resuming_requeues_only_legacy_pre_send_dialog_failures() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut store = Store::open(&temp.path().join("resume.sqlite"))?;
    let contacts: Vec<_> = ["+77011234561", "+77011234562", "+77011234563"]
        .into_iter()
        .map(|phone| Contact {
            phone: phone.into(),
            ..Default::default()
        })
        .collect();
    let campaign = store.create_campaign(
        "Тест",
        now(),
        0,
        &contacts,
        &Message {
            text: "Тест".into(),
            ..Default::default()
        },
    )?;
    let legacy = "Сверка получателя перед изменением контакта или отправкой: WhatsApp показал диалог. Проверьте браузер.";
    let first = store.claim()?.unwrap();
    store.finish(first.id, Status::Failed, legacy)?;
    let second = store.claim()?.unwrap();
    store.finish(second.id, Status::Unknown, legacy)?;
    let third = store.claim()?.unwrap();
    store.finish(third.id, Status::Failed, legacy)?;
    store.optout(&third.phone, true)?;
    store.enable(campaign, false)?;
    assert!(store.claim()?.is_none());
    store.resume(campaign)?;
    assert_eq!(store.claim()?.unwrap().id, first.id);
    assert!(store.claim()?.is_none());
    Ok(())
}

struct Fixture {
    url: String,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Fixture {
    fn start() -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let url = format!("http://{}/", listener.local_addr()?);
        let stop = Arc::new(AtomicBool::new(false));
        let signal = stop.clone();
        let thread = thread::spawn(move || {
            while !signal.load(Ordering::Acquire) {
                let Ok((mut stream, _)) = listener.accept() else {
                    thread::sleep(Duration::from_millis(20));
                    continue;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut first = String::new();
                let _ = BufReader::new(&stream).read_line(&mut first);
                if first.is_empty() {
                    continue;
                }
                let page = if first.contains("phone=77011234569") {
                    "<div role='alert'>Account temporarily restricted</div>"
                } else {
                    include_str!("whatsapp.html")
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    page.len(),
                    page
                );
            }
        });
        Ok(Self {
            url,
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.thread.take().unwrap().join();
    }
}

#[test]
#[ignore = "requires matching local Chromium and ChromeDriver"]
fn webdriver_checks_rename_attachments_and_platform_warning() -> Result<()> {
    let fixture = Fixture::start()?;
    let path = tempfile::tempdir()?;
    let driver = std::env::var_os("WA_TEST_CHROMEDRIVER")
        .map(PathBuf::from)
        .unwrap_or_else(|| "chromedriver".into());
    let chromium = std::env::var_os("WA_TEST_CHROMIUM").map(PathBuf::from);
    let mut browser = Browser::with_tools(
        path.path().join("profile"),
        driver,
        chromium,
        &fixture.url,
        true,
    );
    browser.open()?;
    assert_eq!(browser.state(), State::Ready);
    let contact = Contact {
        phone: "+77011234567".into(),
        name: "Клиент из Excel".into(),
        ..Default::default()
    };
    let file = path.path().join("order.pdf");
    std::fs::write(&file, b"%PDF")?;
    let job = Job {
        id: 1,
        campaign: 1,
        phone: contact.phone,
        name: contact.name,
        status: Status::Pending,
        message: Message {
            text: "Первая строка\nВторая строка".into(),
            files: vec![file.display().to_string()],
            rename_contact: true,
        },
        updated: None,
        reason: String::new(),
    };
    let stop = AtomicBool::new(false);
    let result = browser.send(&job, &stop);
    assert_eq!(result.status, Status::Sent, "{result:?}");
    let through_chat_menu = browser.send(
        &Job {
            phone: "+77011234563".into(),
            ..job.clone()
        },
        &stop,
    );
    assert_eq!(
        through_chat_menu.status,
        Status::Sent,
        "{through_chat_menu:?}"
    );
    let through_pencil = browser.send(
        &Job {
            phone: "+77011234564".into(),
            ..job.clone()
        },
        &stop,
    );
    assert_eq!(through_pencil.status, Status::Sent, "{through_pencil:?}");
    let already_saved = browser.send(
        &Job {
            phone: "+77011234565".into(),
            ..job.clone()
        },
        &stop,
    );
    assert_eq!(already_saved.status, Status::Sent, "{already_saved:?}");
    let rejected_input = browser.send(
        &Job {
            phone: "+77011234566".into(),
            ..job.clone()
        },
        &stop,
    );
    assert_eq!(rejected_input.status, Status::Failed);
    assert!(
        rejected_input.halt && rejected_input.reason.contains("Ввод имени контакта"),
        "{rejected_input:?}"
    );
    let rejected_save = browser.send(
        &Job {
            phone: "+77011234568".into(),
            ..job.clone()
        },
        &stop,
    );
    assert_eq!(rejected_save.status, Status::Failed);
    assert!(
        rejected_save.halt && rejected_save.reason.contains("Форма контакта не закрылась"),
        "{rejected_save:?}"
    );
    let failure = browser.send(
        &Job {
            phone: "+77011234562".into(),
            ..job.clone()
        },
        &stop,
    );
    assert_eq!(failure.status, Status::Failed);
    assert!(
        failure.halt && failure.reason.contains("Поле имени контакта"),
        "{failure:?}"
    );
    let media = path.path().join("picture.png");
    std::fs::write(&media, b"PNG")?;
    let media_and_text = browser.send(
        &Job {
            phone: "+77011234565".into(),
            message: Message {
                files: vec![media.display().to_string()],
                rename_contact: false,
                ..job.message.clone()
            },
            ..job.clone()
        },
        &stop,
    );
    assert_eq!(media_and_text.status, Status::Sent, "{media_and_text:?}");
    let empty = path.path().join("empty.pdf");
    std::fs::write(&empty, [])?;
    let missing_attachment = browser.send(
        &Job {
            message: Message {
                files: vec![empty.display().to_string()],
                ..job.message.clone()
            },
            ..job.clone()
        },
        &stop,
    );
    assert_eq!(missing_attachment.status, Status::Failed);
    assert!(
        missing_attachment.reason.contains("Вложение пустое"),
        "{missing_attachment:?}"
    );
    let wrong_number = browser.send(
        &Job {
            phone: "+77011234557".into(),
            ..job.clone()
        },
        &stop,
    );
    assert_eq!(wrong_number.status, Status::Failed);
    assert!(
        wrong_number.halt && wrong_number.reason.contains("Номер в карточке отличается"),
        "{wrong_number:?}"
    );
    let changed_chat = browser.send(
        &Job {
            phone: "+77011234561".into(),
            ..job.clone()
        },
        &stop,
    );
    assert_eq!(changed_chat.status, Status::Unknown);
    assert!(
        changed_chat.halt && changed_chat.reason.contains("Открытый чат изменился"),
        "{changed_chat:?}"
    );
    let unrelated_message = browser.send(
        &Job {
            phone: "+77011234560".into(),
            ..job.clone()
        },
        &stop,
    );
    assert_eq!(unrelated_message.status, Status::Unknown);
    assert!(unrelated_message.halt, "{unrelated_message:?}");
    for number in ["+77011234537", "+77011234547"] {
        let after_tip = browser.send(
            &Job {
                phone: number.into(),
                ..job.clone()
            },
            &stop,
        );
        assert_eq!(after_tip.status, Status::Sent, "{after_tip:?}");
    }
    let blocked_dialog = browser.send(
        &Job {
            phone: "+77011234597".into(),
            ..job.clone()
        },
        &stop,
    );
    assert_eq!(blocked_dialog.status, Status::Failed);
    assert!(blocked_dialog.halt && blocked_dialog.reason.contains("WhatsApp показал диалог"));
    browser.open()?;
    assert_eq!(browser.state(), State::Ready);
    let warning = browser.send(
        &Job {
            phone: "+77011234569".into(),
            ..job
        },
        &stop,
    );
    assert!(
        warning.halt,
        "{warning:?}, browser state {:?}",
        browser.state()
    );
    assert_eq!(browser.state(), State::Restricted);
    assert!(Path::new(&path.path().join("profile")).exists());
    Ok(())
}
