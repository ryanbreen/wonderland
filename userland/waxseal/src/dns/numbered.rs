//! What is the same for all providers that give each record a number of its own. A record of ours
//! is made and deleted by itself, so those of others stay out of it.
use super::{Provider, Zone, Zones};
use crate::Failure;
use std::collections::BTreeMap;

/// What each of them does in its own way.
pub trait Service {
    const OWNER: &'static str;
    /// The number of a zone, if the account has one of this name.
    fn zone(&mut self, name: &str) -> Result<Option<String>, Failure>;
    /// Make a TXT record, and get its number if the answer has it.
    fn make(&mut self, zone: &Zone, name: &str, text: &str) -> Result<Option<String>, Failure>;
    /// The TXT records of a name: their numbers and texts.
    fn find(&mut self, zone: &Zone, name: &str) -> Result<Vec<(String, String)>, Failure>;
    /// Delete a record. One that is gone already is no error.
    fn delete(&mut self, zone: &Zone, id: &str) -> Result<(), Failure>;
}
pub struct Numbered<S> {
    service: S,
    zones: Zones,
    /// The numbers of the records that we made, by name and text.
    records: BTreeMap<(String, String), String>,
}
impl<S: Service> Numbered<S> {
    pub fn new(service: S) -> Self {
        Self {
            service,
            zones: Zones::new(S::OWNER),
            records: BTreeMap::new(),
        }
    }
    fn zone(&mut self, name: &str) -> Result<Zone, Failure> {
        self.zones.of(name, |zone| self.service.zone(zone))
    }
}
impl<S: Service> Provider for Numbered<S> {
    fn add(&mut self, name: &str, text: &str) -> Result<(), Failure> {
        let zone = self.zone(name)?;
        let made = self.service.make(&zone, name, text)?;
        self.records
            .extend(made.map(|id| ((name.into(), text.into()), id)));
        Ok(())
    }
    fn remove(&mut self, name: &str, text: &str) -> Result<(), Failure> {
        let zone = self.zone(name)?;
        let id = match self.records.remove(&(name.into(), text.into())) {
            Some(id) => Some(id),
            None => {
                let all = self.service.find(&zone, name)?;
                // Some give a text back in the quotes of a zone file.
                let mut all = all.into_iter();
                all.find(|(_, own)| own.trim_matches('"') == text)
                    .map(|(id, _)| id)
            }
        };
        match id {
            Some(id) => self.service.delete(&zone, &id),
            None => Ok(()),
        }
    }
}
