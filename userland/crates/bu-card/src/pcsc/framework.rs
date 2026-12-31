//! The way to a card by the PCSC framework of macOS.
use super::{block::MOST, fault, Fault, Result, Way, SHARED};
use bu_secret::Secret;
use bu_sys::pcsc;

impl From<pcsc::Refused> for Fault {
    fn from(own: pcsc::Refused) -> Self {
        fault(own.0)
    }
}
pub fn readers() -> Vec<String> {
    let all = pcsc::Service::open().and_then(|own| own.readers());
    let all = all.unwrap_or_default().into_iter();
    all.filter_map(|own| String::from_utf8(own).ok()).collect()
}
pub fn way(name: &str) -> Result<Box<dyn Way>> {
    Ok(Box::new(Framework {
        name: name.into(),
        card: None,
    }))
}
struct Framework {
    name: String,
    card: Option<pcsc::Card>,
}
impl Framework {
    fn card(&mut self) -> Result<&mut pcsc::Card> {
        self.card.as_mut().ok_or(Fault::Gone)
    }
}
impl Way for Framework {
    fn connect(&mut self) -> Result<()> {
        if self.card.is_some() {
            return Ok(());
        }
        let name = self.name.as_bytes();
        // The system itself shares a card that it knows, and has to wait then.
        let own = match pcsc::Service::open()?.connect(name, true) {
            Err((service, pcsc::Refused(SHARED))) => {
                let mut own = service.connect(name, false).map_err(|own| own.1)?;
                own.begin()?;
                own
            }
            own => own.map_err(|own| own.1)?,
        };
        self.card = Some(own);
        Ok(())
    }
    fn reset(&mut self) -> Result<()> {
        Ok(self.card()?.reset()?)
    }
    fn answer(&mut self) -> Result<Vec<u8>> {
        Ok(self.card()?.answer()?)
    }
    fn has_blocks(&self) -> bool {
        self.card.as_ref().is_some_and(pcsc::Card::has_blocks)
    }
    fn transmit(&mut self, command: &[u8]) -> Result<Secret> {
        let mut raw = Secret(vec![0; MOST]);
        let size = self.card()?.transmit(command, &mut raw.0)?;
        raw.cut(size);
        Ok(raw)
    }
    fn leave(&mut self) {
        self.card = None;
    }
}
