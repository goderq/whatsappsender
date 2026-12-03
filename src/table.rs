use crate::data::{Contact, Job, phone};
use anyhow::{Result, anyhow};
use calamine::{Reader, open_workbook_auto};
use chrono::{Local, TimeZone};
use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
};

#[derive(Debug)]
pub struct Sheet {
    pub title: String,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

fn sheet(title: String, mut rows: Vec<Vec<String>>) -> Sheet {
    rows.retain(|row| row.iter().any(|cell| !cell.trim().is_empty()));
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut headers = if rows.first().is_some_and(|row| {
        let has_phone_value = row.iter().any(|cell| {
            looks_like_number(cell) && cell.bytes().filter(u8::is_ascii_digit).count() >= 7
        });
        !has_phone_value
            && (row.iter().any(|cell| header_kind(cell).is_some())
                || (columns > 1 && !row.iter().any(|cell| looks_like_number(cell))))
    }) {
        rows.remove(0)
    } else {
        Vec::new()
    };
    headers.resize(columns, String::new());
    let mut known = HashSet::new();
    for (i, name) in headers.iter_mut().enumerate() {
        let base = if name.trim().is_empty() {
            format!("Поле {}", i + 1)
        } else {
            name.trim().to_owned()
        };
        *name = base.clone();
        let mut n = 2;
        while !known.insert(name.to_lowercase()) {
            *name = format!("{base} ({n})");
            n += 1;
        }
    }
    Sheet {
        title,
        headers,
        rows,
    }
}

fn header_kind(cell: &str) -> Option<&'static str> {
    let cell = cell.trim().to_lowercase();
    if cell.contains("телефон")
        || cell.contains("phone")
        || cell.contains("мобильн")
        || matches!(cell.as_str(), "номер" | "номера")
    {
        Some("phone")
    } else if matches!(
        cell.as_str(),
        "клиенты" | "клиент" | "имя" | "name" | "фио" | "ф.и.о."
    ) {
        Some("name")
    } else {
        None
    }
}

fn looks_like_number(cell: &str) -> bool {
    cell.chars().any(|ch| ch.is_ascii_digit())
        && cell
            .chars()
            .all(|ch| ch.is_ascii_digit() || ch.is_whitespace() || "+().-".contains(ch))
}

pub fn from_text(text: &str) -> Result<Vec<Sheet>> {
    let text = text.trim_start_matches('\u{feff}');
    let mut quoted = false;
    let mut counts = [0; 3];
    for byte in text.bytes() {
        match byte {
            b'"' => quoted = !quoted,
            b'\n' if !quoted && counts.iter().any(|&count| count != 0) => break,
            b'\t' if !quoted => counts[0] += 1,
            b';' if !quoted => counts[1] += 1,
            b',' if !quoted => counts[2] += 1,
            _ => (),
        }
    }
    let delimiter = b"\t;,"
        .iter()
        .copied()
        .zip(counts)
        .max_by_key(|(_, count)| *count)
        .unwrap()
        .0;
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(delimiter)
        .from_reader(text.as_bytes());
    let rows = reader
        .records()
        .map(|row| row.map(|r| r.iter().map(str::to_owned).collect()))
        .collect::<csv::Result<_>>()?;
    Ok(vec![sheet("Таблица".into(), rows)])
}

pub fn open(path: &Path) -> Result<Vec<Sheet>> {
    if matches!(
        path.extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str(),
        "xlsx" | "xls" | "xlsm" | "xlsb" | "ods"
    ) {
        let mut workbook = open_workbook_auto(path)?;
        workbook
            .sheet_names()
            .into_iter()
            .map(|title| {
                let range = workbook.worksheet_range(&title)?;
                Ok(sheet(
                    title,
                    range
                        .rows()
                        .map(|row| row.iter().map(ToString::to_string).collect())
                        .collect(),
                ))
            })
            .collect()
    } else {
        let bytes = std::fs::read(path)?;
        let text = if let Some((encoding, bom)) = encoding_rs::Encoding::for_bom(&bytes) {
            encoding.decode_without_bom_handling(&bytes[bom..]).0
        } else if let Ok(s) = std::str::from_utf8(&bytes) {
            s.into()
        } else {
            encoding_rs::WINDOWS_1251.decode(&bytes).0
        };
        from_text(&text)
    }
}

impl Sheet {
    pub fn columns(&self, region: &str) -> (usize, Option<usize>) {
        let telephone = self
            .headers
            .iter()
            .position(|h| header_kind(h) == Some("phone"))
            .or_else(|| {
                (0..self.headers.len()).max_by_key(|&i| {
                    self.rows
                        .iter()
                        .take(100)
                        .filter(|r| r.get(i).is_some_and(|s| phone(s, region).is_some()))
                        .count()
                })
            })
            .unwrap_or(0);
        let name = self
            .headers
            .iter()
            .position(|h| header_kind(h) == Some("name"));
        (telephone, name)
    }

    pub fn contacts(
        &self,
        telephone: usize,
        name: Option<usize>,
        region: &str,
        group: &str,
    ) -> (Vec<Contact>, i64, i64) {
        let mut found = HashSet::new();
        let mut duplicates = 0;
        let mut invalid = 0;
        let mut contacts = Vec::new();
        for row in &self.rows {
            let Some(number) = row.get(telephone).and_then(|s| phone(s, region)) else {
                invalid += 1;
                continue;
            };
            if !found.insert(number.clone()) {
                duplicates += 1;
                continue;
            }
            let fields: BTreeMap<_, _> = self
                .headers
                .iter()
                .enumerate()
                .map(|(i, h)| (h.clone(), row.get(i).cloned().unwrap_or_default()))
                .collect();
            contacts.push(Contact {
                phone: number,
                name: name.and_then(|i| row.get(i)).cloned().unwrap_or_default(),
                fields,
                group: group.into(),
                excluded: false,
            });
        }
        (contacts, duplicates, invalid)
    }
}

pub fn report(path: &Path, jobs: &[Job]) -> Result<()> {
    let headers = [
        "Номер",
        "Имя",
        "Сообщение",
        "Дата",
        "Время",
        "Статус",
        "Причина ошибки",
    ];
    let cells = |job: &Job| {
        let stamp = job
            .updated
            .and_then(|v| Local.timestamp_millis_opt(v).single());
        [
            job.phone.clone(),
            job.name.clone(),
            job.message.text.clone(),
            stamp
                .map(|x| x.format("%Y-%m-%d").to_string())
                .unwrap_or_default(),
            stamp
                .map(|x| x.format("%H:%M:%S").to_string())
                .unwrap_or_default(),
            job.status.label().to_owned(),
            job.reason.clone(),
        ]
    };
    match path
        .extension()
        .and_then(|x| x.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("csv") => {
            use std::io::Write;
            let mut file = std::fs::File::create(path)?;
            file.write_all(&[0xef, 0xbb, 0xbf])?;
            let mut writer = csv::WriterBuilder::new().delimiter(b';').from_writer(file);
            writer.write_record(headers)?;
            for job in jobs {
                writer.write_record(cells(job).map(|s| {
                    if s.trim_start().starts_with(['=', '+', '-', '@']) {
                        format!("'{s}")
                    } else {
                        s
                    }
                }))?;
            }
            writer.flush()?;
        }
        Some("xlsx") => {
            let mut book = rust_xlsxwriter::Workbook::new();
            let tab = book.add_worksheet();
            tab.set_name("История")?;
            for (column, h) in headers.iter().enumerate() {
                tab.write_string(0, column as u16, *h)?;
            }
            for (row, job) in jobs.iter().enumerate() {
                for (column, cell) in cells(job).iter().enumerate() {
                    tab.write_string(row as u32 + 1, column as u16, cell)?;
                }
            }
            book.save(path)?;
        }
        _ => return Err(anyhow!("Укажите расширение .csv или .xlsx")),
    }
    Ok(())
}
