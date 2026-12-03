use anyhow::{Result, anyhow};
use chrono::Utc;
use regex::Regex;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
    sync::LazyLock,
};

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Contact {
    pub phone: String,
    pub name: String,
    pub fields: BTreeMap<String, String>,
    pub group: String,
    pub excluded: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Message {
    pub text: String,
    pub files: Vec<String>,
    pub rename_contact: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i64)]
pub enum Status {
    Pending = 0,
    Active,
    Sent,
    Failed,
    Skipped,
    Unknown,
}

impl Status {
    pub fn from_db(value: i64) -> Self {
        match value {
            0 => Self::Pending,
            1 => Self::Active,
            2 => Self::Sent,
            3 => Self::Failed,
            4 => Self::Skipped,
            _ => Self::Unknown,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "В очереди",
            Self::Active => "В работе",
            Self::Sent => "Отправлено",
            Self::Failed => "Ошибка",
            Self::Skipped => "Пропущено",
            Self::Unknown => "Результат неизвестен",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Job {
    pub id: i64,
    pub campaign: i64,
    pub phone: String,
    pub name: String,
    pub message: Message,
    pub status: Status,
    pub updated: Option<i64>,
    pub reason: String,
}

#[derive(Clone, Debug)]
pub struct Campaign {
    pub id: i64,
    pub name: String,
    pub due: i64,
    pub enabled: bool,
    pub duplicates: i64,
    pub started: Option<i64>,
}

pub fn now() -> i64 {
    Utc::now().timestamp_millis()
}

pub fn phone(value: &str, region: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty()
        || !value
            .chars()
            .all(|c| c.is_ascii_digit() || c.is_whitespace() || "+().-".contains(c))
    {
        return None;
    }
    let digits: String = value.chars().filter(char::is_ascii_digit).collect();
    let formatted = if let Some(international) = value.strip_prefix("00") {
        format!("+{international}")
    } else if region == "KZ"
        && !value.starts_with('+')
        && digits.len() == 11
        && matches!(digits.as_bytes()[0], b'7' | b'8')
    {
        format!("+7{}", &digits[1..])
    } else {
        value.to_owned()
    };
    let number = phonenumber::parse(region.parse().ok(), formatted).ok()?;
    number
        .is_valid()
        .then(|| number.format().mode(phonenumber::Mode::E164).to_string())
}

pub fn personalize(template: &str, contact: &Contact) -> Result<String> {
    static VARIABLES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{([^{}\r\n]+)\}").unwrap());
    let mut result = String::new();
    let mut offset = 0;
    for captures in VARIABLES.captures_iter(template) {
        let full = captures.get(0).unwrap();
        result.push_str(&template[offset..full.start()]);
        let field = &captures[1];
        let key = field.to_lowercase();
        let value = contact
            .fields
            .iter()
            .find(|(k, _)| k.to_lowercase() == key)
            .map(|(_, v)| v.as_str());
        result.push_str(match (value, key.as_str()) {
            (Some(s), _) => s,
            (None, "имя" | "клиент" | "клиенты") => &contact.name,
            (None, "номер") => &contact.phone,
            _ => return Err(anyhow!("Неизвестное поле «{field}»")),
        });
        offset = full.end();
    }
    result.push_str(&template[offset..]);
    Ok(result)
}

pub struct Store(pub Connection);

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let mut db = Connection::open(path)?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.execute_batch(include_str!("schema.sql"))?;
        let tx = db.transaction()?;
        tx.execute(
            "UPDATE campaigns SET enabled=0 WHERE id IN (SELECT campaign FROM jobs WHERE status=1)",
            [],
        )?;
        tx.execute("UPDATE jobs SET status=5,updated=?1,reason='Приложение завершилось во время отправки. Проверьте чат.' WHERE status=1", [now()])?;
        tx.commit()?;
        Ok(Self(db))
    }

    pub fn contacts(&self) -> Result<Vec<Contact>> {
        let mut statement = self
            .0
            .prepare("SELECT payload FROM contacts ORDER BY phone")?;
        let rows = statement.query_map([], |r| r.get::<_, String>(0))?;
        rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
    }

    pub fn save_contacts(&mut self, contacts: &[Contact], import: bool) -> Result<()> {
        let tx = self.0.transaction()?;
        for contact in contacts {
            let mut contact = contact.clone();
            if import {
                let previous: Option<String> = tx
                    .query_row(
                        "SELECT payload FROM contacts WHERE phone=?1",
                        [&contact.phone],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(value) = previous {
                    contact.excluded |= serde_json::from_str::<Contact>(&value)?.excluded;
                }
            }
            tx.execute(
                "INSERT OR REPLACE INTO contacts VALUES(?1,?2)",
                params![contact.phone, serde_json::to_string(&contact)?],
            )?;
            if contact.excluded {
                Self::skip(&tx, &contact.phone, "Контакт исключён.")?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    fn skip(db: &Connection, phone: &str, reason: &str) -> Result<()> {
        db.execute(
            "UPDATE jobs SET status=4,updated=?1,reason=?2 WHERE phone=?3 AND status=0",
            params![now(), reason, phone],
        )?;
        Ok(())
    }

    pub fn optouts(&self) -> Result<HashSet<String>> {
        let mut stmt = self.0.prepare("SELECT phone FROM optouts")?;
        Ok(stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn optout(&mut self, phone: &str, blocked: bool) -> Result<()> {
        let tx = self.0.transaction()?;
        if blocked {
            tx.execute("INSERT OR IGNORE INTO optouts VALUES(?1)", [phone])?;
            Self::skip(&tx, phone, "Получатель отказался от сообщений.")?;
        } else {
            tx.execute("DELETE FROM optouts WHERE phone=?1", [phone])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .0
            .query_row("SELECT value FROM settings WHERE key=?1", [key], |r| {
                r.get(0)
            })
            .optional()?)
    }

    pub fn setting_set(&self, key: &str, value: &str) -> Result<()> {
        self.0.execute(
            "INSERT OR REPLACE INTO settings VALUES(?1,?2)",
            [key, value],
        )?;
        Ok(())
    }

    pub fn templates(&self) -> Result<Vec<(String, Message)>> {
        let mut stmt = self
            .0
            .prepare("SELECT name,payload FROM templates ORDER BY name")?;
        stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .map(|row| {
                let (name, text) = row?;
                Ok((name, serde_json::from_str(&text)?))
            })
            .collect()
    }

    pub fn template(&self, name: &str, message: Option<Message>) -> Result<()> {
        if name.trim().is_empty() {
            return Err(anyhow!("Введите название шаблона"));
        }
        if let Some(message) = message {
            self.0.execute(
                "INSERT OR REPLACE INTO templates VALUES(?1,?2)",
                params![name, serde_json::to_string(&message)?],
            )?;
        } else {
            self.0
                .execute("DELETE FROM templates WHERE name=?1", [name])?;
        }
        Ok(())
    }

    pub fn create_campaign(
        &mut self,
        name: &str,
        due: i64,
        duplicates: i64,
        contacts: &[Contact],
        message: &Message,
    ) -> Result<i64> {
        if message.text.trim().is_empty() && message.files.is_empty() {
            return Err(anyhow!("Введите сообщение или добавьте вложение"));
        }
        if contacts.is_empty() {
            return Err(anyhow!("Выборка получателей пуста"));
        }
        let blocked = self.optouts()?;
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO campaigns(name,due,enabled,duplicates) VALUES(?1,?2,1,?3)",
            params![name, due, duplicates],
        )?;
        let id = tx.last_insert_rowid();
        let mut seen = HashSet::new();
        for contact in contacts {
            if !seen.insert(&contact.phone) {
                continue;
            }
            let mut payload = message.clone();
            let (mut status, mut reason) = if blocked.contains(&contact.phone) || contact.excluded {
                (Status::Skipped, "Отказ или исключение.".to_owned())
            } else if payload.rename_contact && contact.name.trim().is_empty() {
                (
                    Status::Failed,
                    "Для переименования заполните имя клиента.".to_owned(),
                )
            } else {
                match personalize(&payload.text, contact) {
                    Ok(text) if !text.trim().is_empty() || !payload.files.is_empty() => {
                        payload.text = text;
                        (Status::Pending, String::new())
                    }
                    Ok(_) => (
                        Status::Failed,
                        "Сообщение пустое после подстановки.".to_owned(),
                    ),
                    Err(error) => (Status::Failed, error.to_string()),
                }
            };
            let payload = serde_json::to_string(&payload)?;
            if status == Status::Pending && tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM jobs WHERE phone=?1 AND status IN (0,1,5) AND json_extract(payload,'$.Text')=json_extract(?2,'$.Text') AND json_extract(payload,'$.Files')=json_extract(?2,'$.Files'))",
                params![contact.phone, payload], |r| r.get::<_, bool>(0))? {
                status = Status::Skipped;
                reason = "Сообщение уже ожидает отправки или его результат неизвестен.".into();
            }
            tx.execute("INSERT INTO jobs(campaign,phone,name,payload,status,updated,reason) VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![id, contact.phone, contact.name, payload, status as i64, (status != Status::Pending).then(now), reason])?;
        }
        tx.commit()?;
        Ok(id)
    }

    pub fn campaigns(&self) -> Result<Vec<Campaign>> {
        let mut stmt = self
            .0
            .prepare("SELECT c.id,c.name,c.due,c.enabled,c.duplicates,t.started FROM campaigns c LEFT JOIN campaign_timing t ON t.campaign=c.id ORDER BY c.id DESC")?;
        Ok(stmt
            .query_map([], |r| {
                Ok(Campaign {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    due: r.get(2)?,
                    enabled: r.get(3)?,
                    duplicates: r.get(4)?,
                    started: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn read_job(row: &rusqlite::Row<'_>) -> rusqlite::Result<Job> {
        let payload: String = row.get(4)?;
        let message = serde_json::from_str(&payload).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                4,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?;
        Ok(Job {
            id: row.get(0)?,
            campaign: row.get(1)?,
            phone: row.get(2)?,
            name: row.get(3)?,
            message,
            status: Status::from_db(row.get(5)?),
            updated: row.get(6)?,
            reason: row.get(7)?,
        })
    }

    pub fn jobs(&self) -> Result<Vec<Job>> {
        let mut stmt = self.0.prepare("SELECT id,campaign,phone,name,payload,status,updated,reason FROM jobs ORDER BY id DESC")?;
        Ok(stmt
            .query_map([], Self::read_job)?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn claim(&self) -> Result<Option<Job>> {
        Ok(self.0.query_row(
            "UPDATE jobs SET status=1,updated=?1 WHERE id=(SELECT jobs.id FROM jobs JOIN campaigns ON campaigns.id=jobs.campaign
             WHERE jobs.status=0 AND campaigns.enabled=1 AND campaigns.due<=?1 ORDER BY campaigns.due,jobs.id LIMIT 1)
             RETURNING id,campaign,phone,name,payload,status,updated,reason", [now()], Self::read_job).optional()?)
    }

    pub fn finish(&self, id: i64, status: Status, reason: &str) -> Result<()> {
        self.0.execute(
            "UPDATE jobs SET status=?1,updated=?2,reason=?3 WHERE id=?4 AND status=1",
            params![status as i64, now(), reason, id],
        )?;
        Ok(())
    }

    pub fn enable(&self, campaign: i64, active: bool) -> Result<()> {
        self.0.execute(
            "UPDATE campaigns SET enabled=?1 WHERE id=?2",
            params![active, campaign],
        )?;
        Ok(())
    }

    pub fn resume(&mut self, campaign: i64) -> Result<()> {
        let tx = self.0.transaction()?;
        // This legacy error was recorded before the contact card opened or Send was clicked.
        tx.execute(
            "UPDATE jobs AS old SET status=0,updated=NULL,reason='' WHERE old.campaign=?1 AND old.status=3
             AND old.reason='Сверка получателя перед изменением контакта или отправкой: WhatsApp показал диалог. Проверьте браузер.'
             AND NOT EXISTS(SELECT 1 FROM optouts WHERE phone=old.phone)
             AND NOT EXISTS(SELECT 1 FROM contacts WHERE phone=old.phone AND json_extract(payload,'$.Excluded')=1)
             AND NOT EXISTS(SELECT 1 FROM jobs AS other WHERE other.phone=old.phone AND other.id<>old.id
                 AND (other.status IN (0,1,5) OR (other.status=2 AND other.id>old.id))
                 AND json_extract(other.payload,'$.Text')=json_extract(old.payload,'$.Text')
                 AND json_extract(other.payload,'$.Files')=json_extract(old.payload,'$.Files'))",
            [campaign],
        )?;
        tx.execute("UPDATE campaigns SET enabled=1 WHERE id=?1", [campaign])?;
        tx.commit()?;
        Ok(())
    }

    pub fn pause_all(&self) -> Result<()> {
        self.0.execute("UPDATE campaigns SET enabled=0", [])?;
        Ok(())
    }

    pub fn stop(&mut self, campaign: i64) -> Result<()> {
        let tx = self.0.transaction()?;
        tx.execute("UPDATE campaigns SET enabled=0 WHERE id=?1", [campaign])?;
        tx.execute("UPDATE jobs SET status=4,updated=?1,reason='Кампания остановлена.' WHERE campaign=?2 AND status=0", params![now(), campaign])?;
        tx.commit()?;
        Ok(())
    }

    pub fn backup(&self, path: &Path) -> Result<()> {
        let mut target = Connection::open(path)?;
        rusqlite::backup::Backup::new(&self.0, &mut target)?.run_to_completion(
            16,
            std::time::Duration::from_millis(10),
            None,
        )?;
        Ok(())
    }

    pub fn clear(&self) -> Result<()> {
        self.0.execute_batch("BEGIN; DELETE FROM campaigns; DELETE FROM contacts; DELETE FROM optouts; DELETE FROM templates; DELETE FROM settings; COMMIT; VACUUM; PRAGMA wal_checkpoint(TRUNCATE)")?;
        Ok(())
    }
}
