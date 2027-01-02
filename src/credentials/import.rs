//! Reading the exports of other password managers: Bitwarden (its JSON or CSV), 1Password (CSV),
//! and any CSV whose first line names its columns (`name`, `url`, `username`, `password`,
//! `totp`, `notes`, or the names those two use).

use super::{check_host, name_from, totp, Kind, NewCredential, PolicyInput, Use};
use crate::error::AppError;
use cedar_vault::zeroize::Zeroizing;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashSet};

/// The most entries one import takes.
pub const MAX_ENTRIES: usize = 500;

/// One entry of an export, before it is a credential.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub title: String,
    pub url: String,
    pub username: String,
    pub password: String,
    pub totp: String,
    pub notes: String,
}

/// What was left out, and why.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub struct Skipped {
    pub title: String,
    pub reason: String,
}

fn bad(message: impl Into<String>) -> AppError {
    AppError::BadRequest(message.into())
}

/// The entries of an export. `format` is `bitwarden`, `1password` or `csv`; what the text is
/// (JSON or CSV) is seen from the text.
pub fn parse(format: &str, data: &str) -> Result<Vec<Entry>, AppError> {
    if !["bitwarden", "1password", "csv"].contains(&format) {
        return Err(bad("format is one of bitwarden, 1password, csv"));
    }
    let data = data.trim_start_matches('\u{feff}').trim();
    if data.is_empty() {
        return Err(bad("the export is empty"));
    }
    let entries = if data.starts_with('{') {
        if format != "bitwarden" {
            return Err(bad("that is JSON; only Bitwarden's JSON export is read (export CSV instead)"));
        }
        bitwarden_json(data)?
    } else {
        from_csv(data)?
    };
    if entries.len() > MAX_ENTRIES {
        return Err(bad(format!("the export has {} entries; at most {MAX_ENTRIES} are imported at once", entries.len())));
    }
    Ok(entries)
}

fn bitwarden_json(data: &str) -> Result<Vec<Entry>, AppError> {
    let doc: Value = serde_json::from_str(data).map_err(|e| bad(format!("the export is not valid JSON: {e}")))?;
    if doc["encrypted"].as_bool() == Some(true) {
        return Err(bad("that export is encrypted; export it from Bitwarden as unencrypted JSON (.json)"));
    }
    let items = doc["items"].as_array().ok_or_else(|| bad("the export has no items"))?;
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    Ok(items
        .iter()
        // Type 1 is a login; cards, identities and notes are left out.
        .filter(|item| item["type"].as_i64() == Some(1))
        .map(|item| Entry {
            title: text(&item["name"]),
            url: text(&item["login"]["uris"][0]["uri"]),
            username: text(&item["login"]["username"]),
            password: text(&item["login"]["password"]),
            totp: text(&item["login"]["totp"]),
            notes: text(&item["notes"]),
        })
        .collect())
}

fn from_csv(data: &str) -> Result<Vec<Entry>, AppError> {
    let mut rows = csv(data)?.into_iter();
    let header: Vec<String> = rows.next().ok_or_else(|| bad("the export is empty"))?.iter().map(|h| h.trim().to_ascii_lowercase().replace([' ', '-'], "_")).collect();
    let column = |names: &[&str]| header.iter().position(|h| names.contains(&h.as_str()));
    let title = column(&["name", "title"]);
    let url = column(&["url", "login_uri", "website", "uri"]);
    let username = column(&["username", "login_username", "user", "email"]);
    let password = column(&["password", "login_password"]).ok_or_else(|| bad("the first line has to name the columns, and one of them has to be password"))?;
    let totp = column(&["totp", "otpauth", "login_totp", "one_time_password"]);
    let notes = column(&["notes", "note"]);
    // Bitwarden's CSV has logins and notes in one file.
    let kind = column(&["type"]);
    let cell = |row: &[String], at: Option<usize>| at.and_then(|i| row.get(i)).map(|c| c.trim().to_string()).unwrap_or_default();
    Ok(rows
        .filter(|row| row.iter().any(|c| !c.trim().is_empty()))
        .filter(|row| kind.is_none_or(|i| row.get(i).is_none_or(|t| t.trim().is_empty() || t.trim().eq_ignore_ascii_case("login"))))
        .map(|row| Entry {
            title: cell(&row, title),
            url: cell(&row, url),
            username: cell(&row, username),
            password: cell(&row, Some(password)),
            totp: cell(&row, totp),
            notes: cell(&row, notes),
        })
        .collect())
}

/// CSV as RFC 4180 has it: fields in quotes may hold commas, line breaks and doubled quotes.
fn csv(data: &str) -> Result<Vec<Vec<String>>, AppError> {
    let mut rows = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = data.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                c => field.push(c),
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => quoted = true,
            ',' => row.push(std::mem::take(&mut field)),
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            c => field.push(c),
        }
    }
    if quoted {
        return Err(bad("the export ends inside a quoted field"));
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    Ok(rows)
}

/// Turn entries into logins for `owner`. `taken` are the names in use; each new one is added to
/// it. An entry that can't become a credential is reported, not an error.
pub fn credentials(owner: &str, entries: Vec<Entry>, taken: &mut HashSet<String>) -> (Vec<NewCredential>, Vec<Skipped>) {
    let mut made = Vec::new();
    let mut skipped = Vec::new();
    for entry in entries {
        let title = if entry.title.is_empty() { entry.url.clone() } else { entry.title.clone() };
        let skip = |reason: &str| Skipped { title: title.clone(), reason: reason.into() };
        if entry.password.is_empty() {
            skipped.push(skip("it has no password"));
            continue;
        }
        if entry.password.len() > super::MAX_VALUE || entry.notes.len() > super::MAX_VALUE {
            skipped.push(skip("its password or its notes are too long"));
            continue;
        }
        let mut fields = BTreeMap::new();
        fields.insert("password".to_string(), Zeroizing::new(entry.password.clone()));
        let mut note = None;
        if !entry.totp.is_empty() {
            if totp::now(&entry.totp).is_ok() {
                fields.insert(totp::FIELD.to_string(), Zeroizing::new(entry.totp.clone()));
            } else {
                note = Some("its one-time code secret could not be read and was left out");
            }
        }
        // Notes often hold answers to security questions: kept as a secret, not shown.
        if !entry.notes.is_empty() {
            fields.insert("notes".to_string(), Zeroizing::new(entry.notes.clone()));
        }
        let host = check_host(&entry.url);
        let mut about = Map::new();
        if !entry.username.is_empty() {
            about.insert("username".into(), json!(entry.username.chars().take(super::MAX_META_VALUE).collect::<String>()));
        }
        if !entry.url.is_empty() {
            about.insert("url".into(), json!(entry.url.chars().take(super::MAX_META_VALUE).collect::<String>()));
        }
        let base = name_from(&title);
        let mut name = base.clone();
        let mut n = 2;
        while taken.contains(&name) {
            let suffix = format!("-{n}");
            name = format!("{}{suffix}", base.chars().take(super::MAX_NAME - suffix.len()).collect::<String>());
            n += 1;
        }
        taken.insert(name.clone());
        // Without an address there is no place it may be typed: saved, but not used until the
        // owner names its host.
        let policy = match &host {
            Some(host) => PolicyInput { hosts: Some(vec![host.clone()]), uses: Some(vec![Use::Type]), ..Default::default() },
            None => PolicyInput { uses: Some(vec![]), ..Default::default() },
        };
        if host.is_none() {
            note = note.or(Some("it has no website address, so it is saved but not used until you name its host"));
        }
        if let Some(reason) = note {
            skipped.push(Skipped { title: title.clone(), reason: format!("imported, but {reason}") });
        }
        made.push(NewCredential {
            owner: owner.to_string(),
            kind: Kind::Login,
            name,
            label: title.chars().filter(|c| !c.is_control()).take(super::MAX_LABEL).collect(),
            meta: about,
            fields,
            policy,
            expires_at: None,
        });
    }
    (made, skipped)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_with_quotes_commas_and_line_breaks() {
        let rows = csv("a,b,c\r\n\"x, y\",\"say \"\"hi\"\"\",\"two\nlines\"\nlast,,").unwrap();
        assert_eq!(rows, vec![vec!["a", "b", "c"], vec!["x, y", "say \"hi\"", "two\nlines"], vec!["last", "", ""]]);
        assert!(csv("a,\"open").is_err());
    }

    #[test]
    fn a_bitwarden_csv() {
        let data = "folder,favorite,type,name,notes,fields,reprompt,login_uri,login_username,login_password,login_totp\n\
                    ,,login,My Bank,\"pin, 1234\",,0,https://login.bank.example/start,alice,hunter2,GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ\n\
                    ,,note,Wifi,the password is x,,0,,,,\n";
        let entries = parse("bitwarden", data).unwrap();
        assert_eq!(entries.len(), 1, "the note is left out");
        assert_eq!(entries[0], Entry { title: "My Bank".into(), url: "https://login.bank.example/start".into(), username: "alice".into(), password: "hunter2".into(), totp: "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ".into(), notes: "pin, 1234".into() });
    }

    #[test]
    fn a_bitwarden_json() {
        let data = json!({ "encrypted": false, "items": [
            { "type": 1, "name": "Shop", "notes": null, "login": { "uris": [{ "uri": "https://shop.example" }], "username": "a@b.c", "password": "pw", "totp": null } },
            { "type": 2, "name": "A note" },
        ]})
        .to_string();
        let entries = parse("bitwarden", &data).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!((entries[0].title.as_str(), entries[0].url.as_str(), entries[0].password.as_str()), ("Shop", "https://shop.example", "pw"));
        assert!(parse("bitwarden", &json!({ "encrypted": true, "items": [] }).to_string()).is_err());
        assert!(parse("1password", &data).is_err());
    }

    #[test]
    fn a_1password_csv() {
        let data = "Title,Url,Username,Password,OTPAuth,Favorite,Archived,Tags,Notes\nMail,https://mail.example/,bob,s3cret,,false,false,,\n";
        let entries = parse("1password", data).unwrap();
        assert_eq!(entries[0], Entry { title: "Mail".into(), url: "https://mail.example/".into(), username: "bob".into(), password: "s3cret".into(), ..Default::default() });
        assert!(parse("csv", "title,url\nx,y\n").is_err(), "no password column");
        assert!(parse("lastpass", data).is_err());
    }

    #[test]
    fn entries_become_logins_bound_to_their_host() {
        let entries = vec![
            Entry { title: "My Bank".into(), url: "https://login.bank.example/start".into(), username: "alice".into(), password: "pw1".into(), totp: "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ".into(), notes: "pin".into() },
            Entry { title: "My Bank".into(), url: "".into(), password: "pw2".into(), ..Default::default() },
            Entry { title: "Empty".into(), ..Default::default() },
        ];
        let mut taken = HashSet::from(["my-bank".to_string()]);
        let (made, skipped) = credentials("owner", entries, &mut taken);
        assert_eq!(made.len(), 2);
        assert_eq!(made[0].name, "my-bank-2", "the name was taken");
        assert_eq!(made[0].policy.hosts.as_deref(), Some(&["login.bank.example".to_string()][..]));
        assert_eq!(made[0].fields.keys().map(String::as_str).collect::<Vec<_>>(), ["notes", "password", "totp"]);
        assert_eq!(made[0].meta["username"], "alice");
        assert_eq!(made[1].name, "my-bank-3");
        assert_eq!(made[1].policy.uses.as_deref(), Some(&[][..]), "nowhere to type it yet");
        assert_eq!(skipped.len(), 2);
        assert!(skipped[0].reason.starts_with("imported, but"));
        assert_eq!(skipped[1], Skipped { title: "Empty".into(), reason: "it has no password".into() });
    }
}
