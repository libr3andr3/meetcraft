// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Whose key a name was the first time. The directory could one day say that `ana` is another
//! key; whoever has talked to her before notices.

use crate::records::{NameRecord, full_name};
use crate::{Result, lock};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

pub struct Contacts {
    file: Option<PathBuf>,
    known: Mutex<BTreeMap<String, String>>,
}

impl Contacts {
    /// Kept in `file`, one `name fingerprint` on a line.
    pub fn open(file: PathBuf) -> Result<Contacts> {
        let text = match std::fs::read_to_string(&file) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("{}: {e}", file.display())),
        };
        let known = text.lines().filter_map(|l| l.split_once(' ')).map(|(n, p)| (n.to_string(), p.trim().to_string())).collect();
        Ok(Contacts { file: Some(file), known: Mutex::new(known) })
    }

    pub fn in_memory() -> Contacts {
        Contacts { file: None, known: Mutex::default() }
    }

    /// Is this who it was last time, and who was `asked` for? Remembered when new.
    pub fn check(&self, record: &NameRecord, asked: Option<&str>) -> Result<()> {
        let (name, print) = (full_name(&record.name), record.fingerprint());
        if asked.is_some_and(|a| a != print) {
            return Err(format!("{name} is not who the address says: its key is {print}. Don't go on before asking them some other way."));
        }
        let mut known = lock(&self.known);
        match known.get(&record.name) {
            Some(k) if *k == print => return Ok(()),
            Some(k) => {
                return Err(format!(
                    "{name} has another key than before ({k} then, {print} now). They may have a new computer, or someone may be passing for them: ask them some other way, then forget the old one."
                ));
            }
            None => known.insert(record.name.clone(), print),
        };
        self.save(&known)
    }

    /// Take whatever key the name has next.
    pub fn forget(&self, label: &str) -> Result<bool> {
        let mut known = lock(&self.known);
        let had = known.remove(label).is_some();
        self.save(&known)?;
        Ok(had)
    }

    fn save(&self, known: &BTreeMap<String, String>) -> Result<()> {
        let Some(file) = &self.file else { return Ok(()) };
        let text: String = known.iter().map(|(n, p)| format!("{n} {p}\n")).collect();
        let new = file.with_extension("new");
        std::fs::write(&new, text).and_then(|()| std::fs::rename(&new, file)).map_err(|e| format!("{}: {e}", file.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Identity;

    #[test]
    fn a_changed_key_is_noticed() {
        let (ana, eve) = (Identity::new().unwrap(), Identity::new().unwrap());
        let hers = NameRecord::new(&ana, "ana", vec![], 0);
        let other = NameRecord::new(&eve, "ana", vec![], 0);
        let c = Contacts::in_memory();
        assert!(c.check(&other, Some(&ana.fingerprint())).is_err());
        c.check(&hers, Some(&ana.fingerprint())).unwrap();
        c.check(&hers, None).unwrap();
        assert!(c.check(&other, None).unwrap_err().contains("another key"));
        assert!(c.forget("ana").unwrap());
        c.check(&other, None).unwrap();
    }
}
