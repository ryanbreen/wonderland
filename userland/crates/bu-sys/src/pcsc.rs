//! The service of macOS for smart cards: the functions of the PC/SC Workgroup, as Microsoft's
//! documentation of winscard describes them, in the PCSC framework.
//!
//! The numbers of these functions have 32 bits here and 64 bits elsewhere. Each one goes as a whole
//! register with zeros above it, and each place for one has 64 bits that are zero before, so both
//! are right on these processors, which keep the lowest byte first.
use std::{
    ffi::{c_char, c_void, CStr, CString},
    ptr,
    sync::OnceLock,
};

/// What a function answers when it did not do its work, such as 0x8010000c without a card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refused(pub u32);
type Result<T> = std::result::Result<T, Refused>;
const NO_SERVICE: Refused = Refused(0x8010_001d);
const NO_READERS: u32 = 0x8010_002e;
const INVALID: Refused = Refused(0x8010_0004);

type Word = u64;
struct Calls {
    /// # Safety
    /// The last argument has room for a word.
    establish: unsafe extern "C" fn(Word, *const c_void, *const c_void, *mut Word) -> u32,
    /// # Safety
    /// The context is open.
    release: unsafe extern "C" fn(Word) -> u32,
    /// # Safety
    /// The third argument has as much room as the word behind the last says.
    list: unsafe extern "C" fn(Word, *const c_char, *mut u8, *mut Word) -> u32,
    /// # Safety
    /// The name is a C string, and each of the last two has room for a word.
    connect: unsafe extern "C" fn(Word, *const c_char, Word, Word, *mut Word, *mut Word) -> u32,
    /// # Safety
    /// The last argument has room for a word.
    reconnect: unsafe extern "C" fn(Word, Word, Word, Word, *mut Word) -> u32,
    /// # Safety
    /// The handle is open.
    disconnect: unsafe extern "C" fn(Word, Word) -> u32,
    /// # Safety
    /// The handle is open.
    begin: unsafe extern "C" fn(Word) -> u32,
    /// # Safety
    /// Both buffers have as much room as the word behind each of them says, and the words between
    /// them are there.
    status: unsafe extern "C" fn(
        Word,
        *mut u8,
        *mut Word,
        *mut Word,
        *mut Word,
        *mut u8,
        *mut Word,
    ) -> u32,
    /// # Safety
    /// The second argument is the constant of the protocol, the third has as many bytes as the
    /// fourth says, and the sixth has as much room as the word behind the last says.
    transmit: unsafe extern "C" fn(
        Word,
        *const c_void,
        *const u8,
        Word,
        *mut c_void,
        *mut u8,
        *mut Word,
    ) -> u32,
    /// The constants for the two protocols.
    kinds: [*const c_void; 2],
}
// SAFETY: The functions can be called from any thread, and the two pointers are to constants of
// the framework, which stays loaded.
unsafe impl Send for Calls {}
// SAFETY: As above.
unsafe impl Sync for Calls {}

/// Only a program that wants a card needs the framework.
#[allow(
    clippy::missing_transmute_annotations,
    reason = "each field has the type"
)]
fn calls() -> Option<&'static Calls> {
    extern "C" {
        fn dlopen(path: *const c_char, mode: i32) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }
    /// RTLD_LAZY in dlfcn.h.
    const LAZY: i32 = 1;
    const PATH: &CStr = c"/System/Library/Frameworks/PCSC.framework/PCSC";
    static CALLS: OnceLock<Option<Calls>> = OnceLock::new();
    let load = || {
        // SAFETY: The path is a C string, and the image stays loaded.
        let image = unsafe { dlopen(PATH.as_ptr(), LAZY) };
        if image.is_null() {
            return None;
        }
        let find = |name: &CStr| {
            // SAFETY: The handle is open and the name is a C string.
            let found = unsafe { dlsym(image, name.as_ptr()) };
            (!found.is_null()).then_some(found)
        };
        macro_rules! call {
            ($name:literal) => {{
                let found = find($name)?;
                // SAFETY: Each symbol is the function that the documentation
                // declares with the signature of its field in Calls.
                unsafe { std::mem::transmute::<*mut c_void, _>(found) }
            }};
        }
        let constant = |name: &CStr| {
            let place = find(name)?.cast::<*const c_void>();
            // SAFETY: The symbol is a pointer to a constant.
            Some(unsafe { place.read() }).filter(|own| !own.is_null())
        };
        Some(Calls {
            establish: call!(c"SCardEstablishContext"),
            release: call!(c"SCardReleaseContext"),
            list: call!(c"SCardListReaders"),
            connect: call!(c"SCardConnect"),
            reconnect: call!(c"SCardReconnect"),
            disconnect: call!(c"SCardDisconnect"),
            begin: call!(c"SCardBeginTransaction"),
            status: call!(c"SCardStatus"),
            transmit: call!(c"SCardTransmit"),
            kinds: [constant(c"g_rgSCardT0Pci")?, constant(c"g_rgSCardT1Pci")?],
        })
    };
    CALLS.get_or_init(load).as_ref()
}
fn done(code: u32) -> Result<()> {
    match code {
        0 => Ok(()),
        code => Err(Refused(code)),
    }
}

/// A place at the service.
pub struct Service {
    calls: &'static Calls,
    own: Word,
}
impl Service {
    pub fn open() -> Result<Self> {
        /// SCARD_SCOPE_SYSTEM.
        const SYSTEM: Word = 2;
        let calls = calls().ok_or(NO_SERVICE)?;
        let mut own = 0;
        // SAFETY: The word is live, and the two pointers are to be null.
        done(unsafe { (calls.establish)(SYSTEM, ptr::null(), ptr::null(), &raw mut own) })?;
        Ok(Self { calls, own })
    }
    /// The names of the readers.
    pub fn readers(&self) -> Result<Vec<Vec<u8>>> {
        let mut room = vec![0; 8192];
        let mut size = room.len() as Word;
        // SAFETY: Without groups all are meant, and the buffer has the size.
        let code =
            unsafe { (self.calls.list)(self.own, ptr::null(), room.as_mut_ptr(), &raw mut size) };
        if code == NO_READERS {
            return Ok(Vec::new());
        }
        done(code)?;
        room.truncate(size as usize);
        let all = room.split(|b| *b == 0).filter(|name| !name.is_empty());
        Ok(all.map(<[u8]>::to_vec).collect())
    }
    /// Connect with the card in a reader. `alone` lets no other program have it at the same time.
    pub fn connect(self, name: &[u8], alone: bool) -> std::result::Result<Card, (Self, Refused)> {
        let Ok(name) = CString::new(name) else {
            return Err((self, INVALID));
        };
        let (mut card, mut protocol) = (0, 0);
        // SAFETY: The context is open, the name is a C string, and both words are live.
        let code = unsafe {
            (self.calls.connect)(
                self.own,
                name.as_ptr(),
                share(alone),
                ANY,
                &raw mut card,
                &raw mut protocol,
            )
        };
        match done(code) {
            Ok(()) => Ok(Card {
                service: self,
                own: card,
                protocol,
                alone,
            }),
            Err(why) => Err((self, why)),
        }
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        // SAFETY: The context is open, and this is its only owner.
        unsafe { (self.calls.release)(self.own) };
    }
}
/// SCARD_SHARE_EXCLUSIVE and SCARD_SHARE_SHARED.
fn share(alone: bool) -> Word {
    if alone {
        1
    } else {
        2
    }
}
/// Both SCARD_PROTOCOL_T0, which is 1, and SCARD_PROTOCOL_T1, which is 2.
const ANY: Word = 3;
/// SCARD_RESET_CARD.
const RESET: Word = 1;

/// A connection with a card.
pub struct Card {
    service: Service,
    own: Word,
    protocol: Word,
    alone: bool,
}
impl Card {
    /// Whether it speaks T=1.
    pub fn has_blocks(&self) -> bool {
        self.protocol == 2
    }
    pub fn reset(&mut self) -> Result<()> {
        let mode = share(self.alone);
        let to = &raw mut self.protocol;
        // SAFETY: The connection is open, and the word is live.
        done(unsafe { (self.service.calls.reconnect)(self.own, mode, ANY, RESET, to) })
    }
    /// Keep the other programs that share the card from it until this one leaves it.
    pub fn begin(&mut self) -> Result<()> {
        // SAFETY: The connection is open.
        done(unsafe { (self.service.calls.begin)(self.own) })
    }
    /// The card's answer to its reset, if it is still the one of this connection.
    pub fn answer(&mut self) -> Result<Vec<u8>> {
        let (mut name, mut raw) = (vec![0; 1024], vec![0; 64]);
        let (mut size, mut state, mut protocol) = (name.len() as Word, 0, 0);
        let mut most = raw.len() as Word;
        // SAFETY: The connection is open, both buffers have their sizes, and the words are live.
        done(unsafe {
            (self.service.calls.status)(
                self.own,
                name.as_mut_ptr(),
                &raw mut size,
                &raw mut state,
                &raw mut protocol,
                raw.as_mut_ptr(),
                &raw mut most,
            )
        })?;
        raw.truncate(most as usize);
        Ok(raw)
    }
    pub fn transmit(&mut self, command: &[u8]) -> Result<Vec<u8>> {
        // The longest answer of a card, and its status.
        let mut raw = vec![0; 65538];
        let mut size = raw.len() as Word;
        let calls = self.service.calls;
        // SAFETY: The connection is open, the constant is that of its protocol, no answer about
        // the protocol is wanted, and both buffers have their sizes.
        let code = unsafe {
            (calls.transmit)(
                self.own,
                calls.kinds[usize::from(self.has_blocks())],
                command.as_ptr(),
                command.len() as Word,
                ptr::null_mut(),
                raw.as_mut_ptr(),
                &raw mut size,
            )
        };
        let good = done(code);
        if good.is_err() {
            crate::wipe(&mut raw);
        }
        good?;
        raw.truncate(size as usize);
        Ok(raw)
    }
}
impl Drop for Card {
    /// The card forgets its PIN. That ends what `begin` began, too.
    fn drop(&mut self) {
        // SAFETY: The connection is open, and this is its only owner.
        unsafe { (self.service.calls.disconnect)(self.own, RESET) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_at_the_service() {
        // Whether there is a reader is not known here, but no reader has this name.
        let own = Service::open().unwrap();
        own.readers().unwrap();
        let why = own.connect(b"no such reader", true).err().unwrap().1;
        assert_eq!(why.0 >> 16, 0x8010, "{why:?}");
    }
}
