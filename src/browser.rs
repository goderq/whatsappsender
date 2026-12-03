use crate::data::{Job, Status};
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    net::{Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

const SITE: &str = "https://web.whatsapp.com/";
#[cfg(windows)]
fn browser_locale() -> &'static str {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
    // Windows LANGID packs the primary language into its lower ten bits.
    match unsafe { GetUserDefaultUILanguage() } {
        lang if lang & 0x03ff == 0x19 => "ru",
        0x0809 => "en-GB",
        _ => "en-US",
    }
}

#[cfg(not(windows))]
fn browser_locale() -> &'static str {
    match std::env::var("LANG").as_deref() {
        Ok(lang) if lang.starts_with("ru_") => "ru",
        Ok(lang) if lang.starts_with("en_GB") => "en-GB",
        _ => "en-US",
    }
}

const EDITOR: &str = "#main footer [contenteditable=true]";
const ELEMENT: &str = "element-6066-11e4-a52e-4f735466cecf";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Closed,
    Loading,
    Login,
    Ready,
    Offline,
    Restricted,
    Unsupported,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            Self::Closed => "Браузер закрыт",
            Self::Loading => "Загрузка WhatsApp Web",
            Self::Login => "Ожидание QR-кода",
            Self::Ready => "WhatsApp подключён",
            Self::Offline => "Нет соединения",
            Self::Restricted => "Предупреждение WhatsApp",
            Self::Unsupported => "Интерфейс не поддерживается",
        }
    }
}

#[derive(Debug)]
pub struct Outcome {
    pub status: Status,
    pub reason: String,
    pub halt: bool,
}

pub struct Browser {
    profile: PathBuf,
    driver: PathBuf,
    chromium: Option<PathBuf>,
    base: String,
    headless: bool,
    service: Option<Child>,
    endpoint: String,
    session: String,
    http: ureq::Agent,
}

impl Browser {
    pub fn new(app: &Path, profile: PathBuf) -> Self {
        let suffix = std::env::consts::EXE_SUFFIX;
        let path = app.join("Browsers").join(format!("chromedriver{suffix}"));
        let driver = if path.is_file() {
            path
        } else {
            format!("chromedriver{suffix}").into()
        };
        let chromium = app
            .join("Browsers")
            .join("Chromium")
            .join(format!("chrome{suffix}"));
        Self::with_tools(
            profile,
            driver,
            chromium.is_file().then_some(chromium),
            SITE,
            false,
        )
    }

    pub fn with_tools(
        profile: PathBuf,
        driver: PathBuf,
        chromium: Option<PathBuf>,
        base: &str,
        headless: bool,
    ) -> Self {
        assert!(base == SITE || base.starts_with("http://127.0.0.1:"));
        let http = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .proxy(None)
                .timeout_global(Some(Duration::from_secs(25)))
                .http_status_as_error(false)
                .build(),
        );
        Self {
            profile,
            driver,
            chromium,
            base: base.into(),
            headless,
            service: None,
            endpoint: String::new(),
            session: String::new(),
            http,
        }
    }

    fn request(&self, method: &str, route: &str, body: Option<Value>) -> Result<Value> {
        let url = format!("{}{route}", self.endpoint);
        let reply = match method {
            "GET" => self.http.get(url).call()?,
            "DELETE" => self.http.delete(url).call()?,
            _ => self
                .http
                .post(url)
                .send_json(body.unwrap_or_else(|| json!({})))?,
        };
        let status = reply.status();
        let data: Value = reply.into_body().read_json()?;
        if !status.is_success() {
            bail!(
                "Команда браузера завершилась ошибкой: {}",
                data["value"]["error"].as_str().unwrap_or("WebDriver")
            );
        }
        Ok(data["value"].clone())
    }

    fn command(&self, method: &str, route: &str, body: Option<Value>) -> Result<Value> {
        self.request(method, &format!("/session/{}{route}", self.session), body)
    }

    fn eval(&self, script: &str, args: Value) -> Result<Value> {
        self.command(
            "POST",
            "/execute/sync",
            Some(json!({"script":script,"args":args})),
        )
    }

    fn navigate(&self, url: &str) -> Result<()> {
        self.command("POST", "/url", Some(json!({"url":url})))?;
        Ok(())
    }

    pub fn open(&mut self) -> Result<()> {
        self.close();
        std::fs::create_dir_all(&self.profile)?;
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = socket.local_addr()?.port();
        drop(socket);
        let mut command = Command::new(&self.driver);
        command
            .arg(format!("--port={port}"))
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        self.service = Some(
            command
                .spawn()
                .context("Не удалось запустить ChromeDriver")?,
        );
        self.endpoint = format!("http://127.0.0.1:{port}");
        let result = (|| {
            self.wait(Duration::from_secs(5), &AtomicBool::new(false), || {
                Ok(self
                    .request("GET", "/status", None)
                    .is_ok_and(|v| v["ready"] == true))
            })?;
            let mut args = vec![
                format!("--user-data-dir={}", self.profile.display()),
                format!("--lang={}", browser_locale()),
            ];
            if self.headless {
                args.push("--headless=new".into());
            }
            if self.headless && self.base != SITE {
                args.push("--no-sandbox".into());
            }
            let mut options = json!({"args":args});
            if let Some(binary) = &self.chromium {
                options["binary"] = json!(binary);
            }
            let response = self.request("POST", "/session", Some(json!({"capabilities":{"alwaysMatch":{
                "browserName":"chrome", "pageLoadStrategy":"eager", "timeouts":{"pageLoad":20000,"script":5000},
                "goog:chromeOptions":options
            }}})))?;
            self.session = response["sessionId"]
                .as_str()
                .ok_or_else(|| anyhow!("ChromeDriver не вернул идентификатор окна"))?
                .into();
            self.navigate(&self.base)
        })();
        if result.is_err() {
            self.close();
        }
        result
    }

    pub fn close(&mut self) {
        if !self.session.is_empty() {
            let _ = self.command("DELETE", "", None);
            self.session.clear();
        }
        if let Some(mut process) = self.service.take() {
            let _ = process.kill();
            let _ = process.wait();
        }
    }

    pub fn forget(&mut self) -> Result<()> {
        self.close();
        if self.profile.exists() {
            std::fs::remove_dir_all(&self.profile)?;
        }
        Ok(())
    }

    pub fn state(&self) -> State {
        if self.session.is_empty() {
            return State::Closed;
        }
        let value = self.eval(include_str!("dom-state.js"), json!([self.base]));
        match value.as_ref().ok().and_then(Value::as_str) {
            Some("ready") => State::Ready,
            Some("login") => State::Login,
            Some("loading") => State::Loading,
            Some("offline") => State::Offline,
            Some("restricted") => State::Restricted,
            Some("unsupported") => State::Unsupported,
            _ => State::Closed,
        }
    }

    fn element(&self, selector: &str, names: &[&str]) -> Result<Option<Value>> {
        let value = self.eval(include_str!("dom-element.js"), json!([selector, names]))?;
        Ok(value.get(ELEMENT).map(|_| value.clone()))
    }

    fn find(&self, selector: &str, names: &[&str], stop: &AtomicBool) -> Result<Value> {
        let mut found = None;
        self.wait(Duration::from_secs(5), stop, || {
            found = self.element(selector, names)?;
            Ok(found.is_some())
        })?;
        found.ok_or_else(|| anyhow!("Элемент интерфейса не найден"))
    }

    fn id(value: &Value) -> &str {
        value[ELEMENT]
            .as_str()
            .expect("WebDriver element identifier")
    }

    fn click(&self, element: &Value) -> Result<()> {
        self.command(
            "POST",
            &format!("/element/{}/click", Self::id(element)),
            None,
        )?;
        Ok(())
    }

    fn names(&self, names: &[&str], stop: &AtomicBool) -> Result<Value> {
        self.find("button,[role=button],[role=menuitem]", names, stop)
    }

    fn guard(&self, stop: &AtomicBool, allow_dialog: bool) -> Result<()> {
        let inspect = || {
            if stop.load(Ordering::Acquire) {
                bail!("Операция остановлена");
            }
            let state = self.state();
            if state != State::Ready {
                bail!("Состояние WhatsApp: {}", state.label());
            }
            let dialog = self.eval(include_str!("dom-dialog.js"), json!([allow_dialog]))?;
            if dialog == "blocked" {
                bail!("WhatsApp показал диалог. Проверьте браузер.");
            }
            Ok(dialog)
        };
        let tip = inspect()?;
        if tip.get(ELEMENT).is_some() {
            self.click(&tip).context("Закрытие подсказки о звонках")?;
            self.wait(Duration::from_secs(3), stop, || Ok(inspect()?.is_null()))
                .context("Подсказка о звонках осталась открытой")?;
        }
        Ok(())
    }

    fn wait(
        &self,
        duration: Duration,
        stop: &AtomicBool,
        mut check: impl FnMut() -> Result<bool>,
    ) -> Result<()> {
        let began = Instant::now();
        loop {
            if stop.load(Ordering::Acquire) {
                bail!("Операция остановлена");
            }
            if check()? {
                return Ok(());
            }
            if began.elapsed() >= duration {
                bail!("Интерфейс WhatsApp не подтвердил операцию");
            }
            thread::sleep(Duration::from_millis(250));
        }
    }

    fn type_text(&self, field: &Value, text: &str, stop: &AtomicBool) -> Result<()> {
        self.eval(
            r"
            const [field, text] = arguments;
            field.focus();
            const range = document.createRange();
            range.selectNodeContents(field);
            const selection = getSelection();
            selection.removeAllRanges();
            selection.addRange(range);
            document.execCommand('insertText', false, text);
        ",
            json!([field, text]),
        )?;
        self.wait(Duration::from_secs(3), stop, || {
            Ok(self.eval(
                r"
                const [field, text] = arguments;
                const normalize = value => value.replace(/\r\n?/g, '\n').replaceAll('\u00a0', ' ');
                return normalize(field.innerText) === normalize(text);
            ",
                json!([field, text]),
            )? == true)
        })
        .context("Не удалось подтвердить введённый текст")
    }

    fn contact_field_matches(&self, action: &str, labels: &[&str], text: &str) -> Result<bool> {
        let Some(field) = self.control(action, labels)? else {
            return Ok(false);
        };
        Ok(self.eval(
            r"
            const [field, expected] = arguments;
            const normalize = value => value.normalize('NFC').replace(/\s+/g, ' ').trim();
            return normalize(field.value ?? field.innerText ?? '') === normalize(expected);
        ",
            json!([field, text]),
        )? == true)
    }

    fn write_contact_field(
        &self,
        action: &str,
        labels: &[&str],
        text: &str,
        stop: &AtomicBool,
    ) -> Result<()> {
        if self.contact_field_matches(action, labels, text)? {
            return Ok(());
        }
        self.guard(stop, true)?;
        let field = self.wait_control(action, labels, stop)?;
        self.eval(r"
            const field = arguments[0];
            field.focus();
            if (field.matches('input,textarea')) {
                field.select();
            } else {
                const range = document.createRange();
                range.selectNodeContents(field);
                const selection = getSelection();
                selection.removeAllRanges();
                selection.addRange(range);
            }
            if (document.activeElement !== field) throw new Error('Contact field did not receive focus');
        ", json!([field]))?;
        if text.is_empty() {
            self.eval("document.execCommand('delete', false, null)", json!([]))?;
        } else {
            self.command(
                "POST",
                "/goog/cdp/execute",
                Some(json!({
                    "cmd": "Input.insertText", "params": { "text": text }
                })),
            )?;
        }
        self.wait(Duration::from_secs(4), stop, || {
            self.contact_field_matches(action, labels, text)
        })
        .context("WhatsApp не сохранил введённое значение в поле")
    }

    fn control(&self, action: &str, names: &[&str]) -> Result<Option<Value>> {
        let value = self.eval(include_str!("dom-contact.js"), json!([action, names]))?;
        Ok(value.get(ELEMENT).is_some().then_some(value))
    }

    fn wait_control(&self, action: &str, names: &[&str], stop: &AtomicBool) -> Result<Value> {
        let mut control = None;
        self.wait(Duration::from_secs(8), stop, || {
            control = self.control(action, names)?;
            Ok(control.is_some())
        })?;
        control.ok_or_else(|| anyhow!("Элемент интерфейса не найден"))
    }

    fn contact_ui_summary(&self) -> String {
        self.eval(include_str!("dom-contact.js"), json!(["diagnostics", []]))
            .map(|value| format!("Состояние элементов WhatsApp: {value}"))
            .unwrap_or_else(|_| "Элементы окна WhatsApp недоступны".into())
    }

    fn verify_contact(&self, number: &str, keep_open: bool, stop: &AtomicBool) -> Result<()> {
        let inspect = |area| {
            self.eval(
                include_str!("dom-contact.js"),
                json!(["phone", [number, area]]),
            )
        };
        if !keep_open && inspect("header")? == "match" {
            return Ok(());
        }
        let contact = self
            .wait_control("open", &[], stop)
            .context("Открытие карточки контакта")?;
        self.guard(stop, false)?;
        self.click(&contact).context("Открытие карточки контакта")?;
        self.wait(Duration::from_secs(8), stop, || {
            self.guard(stop, true)?;
            let result = inspect("card")?;
            if result == "different" {
                bail!("Номер в карточке отличается от получателя в очереди");
            }
            Ok(result == "match")
        })
        .context("Не удалось подтвердить номер получателя в карточке контакта")?;
        if !keep_open {
            let close = self
                .wait_control("close", &[], stop)
                .context("Кнопка закрытия карточки контакта")?;
            self.click(&close).context("Закрытие карточки контакта")?;
        }
        Ok(())
    }

    fn rename(&self, name: &str, stop: &AtomicBool) -> Result<()> {
        let edit = [
            "Edit contact",
            "Edit name",
            "Edit contact info",
            "Update contact",
            "Add contact",
            "Add to contacts",
            "Create new contact",
            "Редактировать контакт",
            "Изменить контакт",
            "Изменить имя",
            "Добавить контакт",
            "Добавить новый контакт",
            "Редактировать данные контакта",
            "Изменить данные контакта",
            "Обновить контакт",
            "Добавить в контакты",
            "Создать контакт",
        ];
        let opened = Instant::now();
        let mut option = None;
        let mut menu_opened = false;
        self.wait(Duration::from_secs(8), stop, || {
            self.guard(stop, true)?;
            option = self.control("edit", &edit)?;
            if option.is_none()
                && !menu_opened
                && let Some(menu) = self.control("menu", &[])?
            {
                self.click(&menu)?;
                menu_opened = true;
            }
            Ok(option.is_some() || opened.elapsed() >= Duration::from_secs(4))
        })
        .context("Поиск редактирования в карточке контакта")?;
        if option.is_none() {
            if let Some(close) = self.control("close", &[])? {
                self.click(&close)
                    .context("Закрытие карточки перед открытием меню чата")?;
            }
            let menu = self.wait_control("chat-menu", &[], stop).with_context(|| {
                format!(
                    "В карточке нет команды редактирования. Меню в шапке чата не найдено. {}",
                    self.contact_ui_summary()
                )
            })?;
            self.guard(stop, true)?;
            self.click(&menu).context("Открытие меню в шапке чата")?;
            option = Some(self.wait_control("edit", &edit, stop).context(
                "WhatsApp не показал добавление или изменение контакта в меню карточки и чата",
            )?);
        }
        self.guard(stop, true)?;
        self.click(&option.unwrap())
            .context("Открытие формы контакта")?;

        let first_names = ["First name", "Given name", "Имя", "Имя контакта"];
        let last_names = ["Last name", "Family name", "Фамилия"];
        self.wait_control("first", &first_names, stop)
            .context("Поле имени контакта")?;
        let has_last = self.control("last", &last_names)?.is_some();
        let unchanged = self.contact_field_matches("first", &first_names, name)?
            && (!has_last || self.contact_field_matches("last", &last_names, "")?);
        let back = if unchanged {
            self.control("editor-back", &[])?
        } else {
            None
        };
        if let Some(back) = back {
            self.guard(stop, true)?;
            self.click(&back)
                .context("Возврат из формы с уже сохранённым именем")?;
        } else {
            self.write_contact_field("first", &first_names, name, stop)
                .context("Ввод имени контакта")?;
            if has_last {
                self.write_contact_field("last", &last_names, "", stop)
                    .context("Очистка поля фамилии")?;
            }
            let save = self
                .wait_control(
                    "save",
                    &[
                        "Save",
                        "Save contact",
                        "Save changes",
                        "Done",
                        "Сохранить",
                        "Сохранить контакт",
                        "Сохранить изменения",
                        "Готово",
                    ],
                    stop,
                )
                .context("Кнопка сохранения контакта")?;
            self.guard(stop, true)?;
            if !self.contact_field_matches("first", &first_names, name)?
                || (has_last && !self.contact_field_matches("last", &last_names, "")?)
            {
                bail!("Имя в форме изменилось перед сохранением");
            }
            self.click(&save)
                .context("Нажатие кнопки сохранения контакта")?;
        }
        self.wait(Duration::from_secs(15), stop, || {
            self.guard(stop, true)?;
            Ok(self.control("first", &first_names)?.is_none())
        })
        .context("Форма контакта не закрылась после сохранения")?;
        if let Some(close) = self.control("close", &[])? {
            self.click(&close).context("Закрытие карточки контакта")?;
        }
        self.wait(Duration::from_secs(10), stop, || {
            self.guard(stop, true)?;
            Ok(self.control("title", &[name])?.is_some())
        })
        .context("Новое имя не подтверждено в шапке чата")
    }

    fn send_snapshot(&self, expected: &str, kind: &str) -> Result<Value> {
        self.eval(include_str!("dom-send.js"), json!([expected, kind]))
    }

    fn send_part(
        &self,
        button: &Value,
        stop: &AtomicBool,
        chat: &Value,
        expected: (&str, &str),
        clicked: &mut bool,
    ) -> Result<()> {
        let (expected, kind) = expected;
        self.guard(stop, kind != "text")?;
        let before = self.send_snapshot(expected, kind)?;
        if before["chat"] != *chat {
            bail!("Открытый чат изменился до отправки");
        }
        let previous = before["bubbles"]
            .as_array()
            .ok_or_else(|| anyhow!("Не удалось прочитать исходящие сообщения"))?;
        let previous_matches = previous
            .iter()
            .filter(|bubble| bubble["matches"] == true)
            .count();
        let previous_keys: HashSet<_> = previous
            .iter()
            .filter_map(|bubble| bubble["key"].as_str())
            .collect();
        let previous_elements: HashSet<_> = previous
            .iter()
            .map(|bubble| Self::id(&bubble["element"]))
            .collect();
        if stop.load(Ordering::Acquire) {
            bail!("Операция остановлена");
        }
        *clicked = true;
        self.click(button)?;
        self.wait(Duration::from_secs(20), stop, || {
            self.guard(stop, kind != "text")?;
            let current = self.send_snapshot(expected, kind)?;
            if current["chat"] != *chat {
                bail!("Открытый чат изменился после нажатия кнопки отправки");
            }
            let bubbles = current["bubbles"]
                .as_array()
                .ok_or_else(|| anyhow!("Не удалось прочитать исходящие сообщения"))?;
            let more_matches = bubbles
                .iter()
                .filter(|bubble| bubble["matches"] == true)
                .count()
                > previous_matches;
            let mut new_matches = bubbles.iter().filter(|bubble| {
                bubble["matches"] == true
                    && !previous_elements.contains(Self::id(&bubble["element"]))
                    && !bubble["key"]
                        .as_str()
                        .is_some_and(|key| previous_keys.contains(key))
            });
            let Some(candidate) = new_matches.next() else {
                return Ok(false);
            };
            Ok(new_matches.next().is_none()
                && candidate["confirmed"] == true
                && (!candidate["key"].is_null() || more_matches))
        })
    }

    pub fn send(&self, job: &Job, stop: &AtomicBool) -> Outcome {
        let mut clicked = false;
        let result = (|| -> Result<Status> {
            self.guard(stop, false)?;
            let number = job
                .phone
                .strip_prefix('+')
                .ok_or_else(|| anyhow!("Международный номер должен начинаться с +"))?;
            if number.len() < 7 || number.len() > 15 || !number.bytes().all(|b| b.is_ascii_digit())
            {
                bail!("Неверный номер");
            }
            for filename in &job.message.files {
                let file = std::fs::metadata(filename)
                    .with_context(|| format!("Файл вложения недоступен: {filename}"))?;
                if !file.is_file() || file.len() == 0 {
                    bail!("Вложение пустое или не является файлом: {filename}");
                }
                if file.len() > 2_000_000_000 {
                    bail!("Размер вложения превышает 2 ГБ: {filename}");
                }
            }
            if job.message.text.trim().is_empty() && job.message.files.is_empty() {
                bail!("Сообщение и список вложений пусты");
            }
            let previous_document = self
                .eval("return performance.timeOrigin", json!([]))
                .context("Подготовка перехода к чату")?;
            self.navigate(&format!("{}send?phone={number}", self.base))
                .context("Переход к чату по номеру")?;
            self.wait(Duration::from_secs(8), stop, || {
                Ok(self.eval("return performance.timeOrigin", json!([]))? != previous_document)
            })
            .context("Ожидание открытия нового чата")?;
            let mut invalid = false;
            self.wait(Duration::from_secs(25), stop, || {
                match self.state() {
                    State::Loading => return Ok(false),
                    State::Ready => (),
                    state => bail!("Состояние WhatsApp: {}", state.label()),
                }
                invalid = self.eval("return [...document.querySelectorAll('[role=alert],[role=alertdialog],[role=dialog]')].some(e => e.getClientRects().length && /phone number shared via url is invalid|недействительный номер|номер телефона.*не зарегистрирован/i.test(e.innerText))", json!([]))? == true;
                Ok(invalid || self.element(EDITOR, &[])?.is_some())
            }).context("Ожидание поля сообщения в чате")?;
            if invalid {
                return Ok(Status::Skipped);
            }
            self.verify_contact(number, job.message.rename_contact, stop)
                .context("Сверка получателя перед изменением контакта или отправкой")?;
            if job.message.rename_contact {
                self.rename(&job.name, stop)
                    .context("Переименование контакта")?;
            }
            let chat = self.send_snapshot("", "text")?["chat"].clone();
            if chat.is_null() {
                bail!("Не удалось определить заголовок открытого чата");
            }
            let send = ["Send", "Отправить"];
            if !job.message.text.trim().is_empty() {
                self.guard(stop, false)?;
                let editor = self
                    .find(EDITOR, &[], stop)
                    .context("Поиск поля сообщения")?;
                self.type_text(&editor, &job.message.text, stop)
                    .context("Ввод сообщения")?;
                let button = self
                    .wait_control("send", &send, stop)
                    .context("Кнопка отправки сообщения")?;
                self.send_part(
                    &button,
                    stop,
                    &chat,
                    (&job.message.text, "text"),
                    &mut clicked,
                )
                .context("Подтверждение отправки сообщения")?;
            }
            for path in &job.message.files {
                self.guard(stop, false)?;
                let attach = self
                    .wait_control("attach", &["Attach", "Прикрепить", "Вложить"], stop)
                    .context("Кнопка вложения в чате")?;
                self.click(&attach)?;
                let absolute = std::path::absolute(path)?;
                let media = matches!(
                    absolute
                        .extension()
                        .and_then(|v| v.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase()
                        .as_str(),
                    "jpg" | "jpeg" | "png" | "gif" | "webp" | "mp4" | "mov" | "webm"
                );
                let filename = absolute
                    .file_name()
                    .and_then(|name| name.to_str())
                    .ok_or_else(|| anyhow!("Неподдерживаемое имя файла"))?;
                let source = absolute
                    .to_str()
                    .ok_or_else(|| anyhow!("Неподдерживаемый путь вложения"))?;
                let input = self
                    .wait_control("file", &[if media { "media" } else { "document" }], stop)
                    .context("Поле выбора вложения")?;
                let preview_before = self.control("preview-send", &send)?;
                if preview_before.is_some() {
                    bail!("Откройте чат без активного предпросмотра вложения");
                }
                self.guard(stop, false)?;
                self.command(
                    "POST",
                    &format!("/element/{}/value", Self::id(&input)),
                    Some(json!({"text":source})),
                )
                .context("Загрузка файла в WhatsApp")?;
                let button = self
                    .wait_control("preview-send", &send, stop)
                    .context("Кнопка отправки в предпросмотре вложения")?;
                self.send_part(
                    &button,
                    stop,
                    &chat,
                    (filename, if media { "media" } else { "document" }),
                    &mut clicked,
                )
                .with_context(|| format!("Подтверждение отправки вложения «{filename}»"))?;
            }
            Ok(Status::Sent)
        })();
        match result {
            Ok(status) => Outcome {
                status,
                reason: if status == Status::Skipped {
                    "Номер недоступен в WhatsApp.".into()
                } else {
                    String::new()
                },
                halt: false,
            },
            Err(error) => Outcome {
                status: if clicked {
                    Status::Unknown
                } else if stop.load(Ordering::Acquire) {
                    Status::Pending
                } else {
                    Status::Failed
                },
                reason: if clicked {
                    format!("{error:#}. Проверьте чат перед повтором.")
                } else {
                    format!("{error:#}")
                },
                halt: clicked || !stop.load(Ordering::Acquire),
            },
        }
    }

    pub fn logout(&mut self) -> Result<()> {
        let stop = AtomicBool::new(false);
        self.guard(&stop, false)?;
        let menu = self.find("#side button,#side [role=button]", &["Menu", "Меню"], &stop)?;
        self.click(&menu)?;
        self.click(&self.names(&["Log out", "Выход", "Выйти"], &stop)?)?;
        if let Ok(button) = self.find(
            "[role=dialog] button,[role=dialog] [role=button]",
            &["Log out", "Выйти"],
            &stop,
        ) {
            self.click(&button)?;
        }
        self.wait(Duration::from_secs(12), &stop, || {
            Ok(self.state() == State::Login)
        })
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.close();
    }
}
