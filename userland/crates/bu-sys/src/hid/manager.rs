//! The devices of macOS, behind the HID manager of its IOKit framework: IOKit/hid/IOHIDManager.h,
//! IOKit/hid/IOHIDDevice.h, IOKit/IOKitLib.h, and the CoreFoundation headers in the macOS SDK.
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    ffi::{c_char, c_void, CStr},
    io::{self, ErrorKind},
    ptr,
    sync::OnceLock,
    time::{Duration, Instant},
};

/// Any CoreFoundation object.
type Object = *const c_void;
/// What a function of IOKit answers, with 0 for success.
type Code = i32;
/// # Safety
/// The first argument is the `State` of the device, and the report has as many bytes as the last says.
type OnReport = unsafe extern "C" fn(*mut c_void, Code, *mut c_void, i32, u32, *mut u8, isize);
/// # Safety
/// The first argument is the `State` of the device.
type OnRemoval = unsafe extern "C" fn(*mut c_void, Code, *mut c_void);

struct Calls {
    /// # Safety
    /// The object is live, and the caller owns it.
    release: unsafe extern "C" fn(Object),
    /// # Safety
    /// The pointer has as many bytes as the size says.
    string: unsafe extern "C" fn(Object, *const u8, isize, u32, u8) -> Object,
    /// # Safety
    /// The pointer is to a number of the kind that the second argument names.
    number: unsafe extern "C" fn(Object, isize, *const c_void) -> Object,
    /// # Safety
    /// The two pointers have as many live objects as the size says, and the last arguments are `keep`.
    dictionary:
        unsafe extern "C" fn(Object, *const Object, *const Object, isize, Object, Object) -> Object,
    /// kCFTypeDictionaryKeyCallBacks and kCFTypeDictionaryValueCallBacks, which keep what is in one.
    keep: [Object; 2],
    /// # Safety
    /// The object is a live CFSet.
    count: unsafe extern "C" fn(Object) -> isize,
    /// # Safety
    /// The object is a live CFSet, and the pointer has room for as many objects as it has.
    values: unsafe extern "C" fn(Object, *mut Object),
    /// # Safety
    /// Any thread can call it. The object is the thread's own, and not the caller's.
    current: unsafe extern "C" fn() -> Object,
    /// # Safety
    /// The object is a live CFString.
    run: unsafe extern "C" fn(Object, f64, u8) -> i32,
    /// # Safety
    /// The first argument is null or an allocator.
    manager: unsafe extern "C" fn(Object, u32) -> Object,
    /// # Safety
    /// The objects are a live manager and a live CFDictionary.
    want: unsafe extern "C" fn(Object, Object),
    /// # Safety
    /// The object is a live manager.
    devices: unsafe extern "C" fn(Object) -> Object,
    /// # Safety
    /// The object is a live device. The answer lives as long as it does.
    service: unsafe extern "C" fn(Object) -> u32,
    /// # Safety
    /// The second argument has room for a number.
    identity: unsafe extern "C" fn(u32, *mut u64) -> Code,
    /// # Safety
    /// The first argument is null or an allocator.
    device: unsafe extern "C" fn(Object, u32) -> Object,
    /// # Safety
    /// The object is a live device.
    open: unsafe extern "C" fn(Object, u32) -> Code,
    /// # Safety
    /// The object is a live device that is open.
    close: unsafe extern "C" fn(Object, u32) -> Code,
    /// # Safety
    /// The objects are a live device, a live run loop, and a live CFString.
    join: unsafe extern "C" fn(Object, Object, Object),
    /// # Safety
    /// As for `join`.
    leave: unsafe extern "C" fn(Object, Object, Object),
    /// # Safety
    /// The object is a live device. The buffer has as many bytes as the size says, and it and the last
    /// argument live until the device has left its run loop.
    on_report: unsafe extern "C" fn(Object, *mut u8, isize, OnReport, *mut c_void),
    /// # Safety
    /// The object is a live device, and the last argument lives until it has left its run loop.
    on_removal: unsafe extern "C" fn(Object, OnRemoval, *mut c_void),
    /// # Safety
    /// The object is a live device that is open, and the pointer has as many bytes as the size says.
    set: unsafe extern "C" fn(Object, i32, isize, *const u8, isize) -> Code,
}
// SAFETY: The functions can be called from any thread, and the two pointers are to constants of the
// system. Every object that `all` makes stays in that call, and a `Device` stays on its thread.
unsafe impl Send for Calls {}
// SAFETY: As above.
unsafe impl Sync for Calls {}

/// Only a program that wants such a device needs the framework, so load it then, not at the start of
/// every command.
#[allow(
    clippy::missing_transmute_annotations,
    reason = "each field has the type"
)]
fn calls() -> io::Result<&'static Calls> {
    extern "C" {
        fn dlopen(path: *const c_char, mode: i32) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }
    /// RTLD_LAZY in dlfcn.h.
    const LAZY: i32 = 1;
    const PATH: &CStr = c"/System/Library/Frameworks/IOKit.framework/IOKit";
    static CALLS: OnceLock<Option<Calls>> = OnceLock::new();
    let load = || {
        // SAFETY: The path is a C string, and the image stays loaded.
        let image = unsafe { dlopen(PATH.as_ptr(), LAZY) };
        if image.is_null() {
            return None;
        }
        let find = |name: &CStr| {
            // SAFETY: The handle is open and the name is a C string. The search covers
            // CoreFoundation, on which the framework depends.
            let found = unsafe { dlsym(image, name.as_ptr()) };
            (!found.is_null()).then_some(found)
        };
        macro_rules! call {
            ($name:literal) => {{
                let found = find($name)?;
                // SAFETY: Each symbol is the function that the headers declare with the signature
                // of its field in Calls.
                unsafe { std::mem::transmute::<*mut c_void, _>(found) }
            }};
        }
        Some(Calls {
            release: call!(c"CFRelease"),
            string: call!(c"CFStringCreateWithBytes"),
            number: call!(c"CFNumberCreate"),
            dictionary: call!(c"CFDictionaryCreate"),
            keep: [
                find(c"kCFTypeDictionaryKeyCallBacks")?,
                find(c"kCFTypeDictionaryValueCallBacks")?,
            ],
            count: call!(c"CFSetGetCount"),
            values: call!(c"CFSetGetValues"),
            current: call!(c"CFRunLoopGetCurrent"),
            run: call!(c"CFRunLoopRunInMode"),
            manager: call!(c"IOHIDManagerCreate"),
            want: call!(c"IOHIDManagerSetDeviceMatching"),
            devices: call!(c"IOHIDManagerCopyDevices"),
            service: call!(c"IOHIDDeviceGetService"),
            identity: call!(c"IORegistryEntryGetRegistryEntryID"),
            device: call!(c"IOHIDDeviceCreate"),
            open: call!(c"IOHIDDeviceOpen"),
            close: call!(c"IOHIDDeviceClose"),
            join: call!(c"IOHIDDeviceScheduleWithRunLoop"),
            leave: call!(c"IOHIDDeviceUnscheduleFromRunLoop"),
            on_report: call!(c"IOHIDDeviceRegisterInputReportCallback"),
            on_removal: call!(c"IOHIDDeviceRegisterRemovalCallback"),
            set: call!(c"IOHIDDeviceSetReport"),
        })
    };
    let calls = CALLS.get_or_init(load).as_ref();
    calls.ok_or_else(|| io::Error::other("macOS has no IOKit framework"))
}

/// An object that this side has to release.
struct Owned(Object, &'static Calls);
impl Owned {
    fn new(object: Object, calls: &'static Calls) -> io::Result<Self> {
        match object.is_null() {
            true => Err(ErrorKind::OutOfMemory.into()),
            false => Ok(Self(object, calls)),
        }
    }
    fn string(text: &str, calls: &'static Calls) -> io::Result<Self> {
        /// CFStringBuiltInEncodings in CFString.h.
        const UTF8: u32 = 0x0800_0100;
        // SAFETY: The bytes are live, and the call copies them.
        let own =
            unsafe { (calls.string)(ptr::null(), text.as_ptr(), text.len() as isize, UTF8, 0) };
        Self::new(own, calls)
    }
    fn number(value: i32, calls: &'static Calls) -> io::Result<Self> {
        /// kCFNumberSInt32Type.
        const INT: isize = 3;
        // SAFETY: The pointer is to a live number of this kind, which the call copies.
        let own = unsafe { (calls.number)(ptr::null(), INT, (&raw const value).cast()) };
        Self::new(own, calls)
    }
}
impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: A Create or Copy function returned the object, and this is its only owner.
        unsafe { (self.1.release)(self.0) }
    }
}

/// What went wrong, by the numbers of IOKit/IOReturn.h.
fn done(code: Code) -> io::Result<()> {
    let other = |kind, text: &str| Err(io::Error::new(kind, text));
    match code as u32 {
        0 => Ok(()),
        // kIOReturnNotPermitted and kIOReturnNotPrivileged.
        0xe000_02e2 | 0xe000_02c1 => other(
            ErrorKind::PermissionDenied,
            "macOS does not let this program use the device. To allow it, turn on your terminal \
             under Privacy & Security, Input Monitoring, in System Settings",
        ),
        // kIOReturnExclusiveAccess.
        0xe000_02c5 => other(
            ErrorKind::ResourceBusy,
            "another program has the device for itself",
        ),
        // kIOReturnNoDevice, kIOReturnNotOpen, kIOReturnOffline, and kIOReturnNotAttached.
        0xe000_02c0 | 0xe000_02cd | 0xe000_02d7 | 0xe000_02d9 => Err(gone()),
        // kIOReturnTimeout.
        0xe000_02d6 => Err(ErrorKind::TimedOut.into()),
        code => other(ErrorKind::Other, &format!("IOKit gave error {code:#x}")),
    }
}
fn gone() -> io::Error {
    io::Error::new(ErrorKind::NotConnected, "the device is gone")
}

/// Run something for each device with this usage, which has its number in the registry of IOKit and
/// its service. The end of the first one that has an answer is the end of all.
fn each<T>(
    calls: &'static Calls,
    [page, usage]: [i32; 2],
    mut then: impl FnMut(u64, u32) -> Option<T>,
) -> io::Result<Option<T>> {
    // SAFETY: The null allocator is the usual one.
    let manager = Owned::new(unsafe { (calls.manager)(ptr::null(), 0) }, calls)?;
    let keys = [
        Owned::string("DeviceUsagePage", calls)?,
        Owned::string("DeviceUsage", calls)?,
    ];
    let values = [Owned::number(page, calls)?, Owned::number(usage, calls)?];
    let wish = {
        let (keys, values) = (keys.each_ref().map(|k| k.0), values.each_ref().map(|v| v.0));
        let [keep_key, keep_value] = calls.keep;
        // SAFETY: Both arrays have two live objects, which the dictionary keeps.
        let own = unsafe {
            (calls.dictionary)(
                ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                2,
                keep_key,
                keep_value,
            )
        };
        Owned::new(own, calls)?
    };
    // SAFETY: Both objects are live.
    unsafe { (calls.want)(manager.0, wish.0) };
    // SAFETY: The manager is live. Without a device there is no set.
    let Ok(set) = Owned::new(unsafe { (calls.devices)(manager.0) }, calls) else {
        return Ok(None);
    };
    // SAFETY: The set is live.
    let size = unsafe { (calls.count)(set.0) };
    let mut all = vec![ptr::null(); size.max(0) as usize];
    // SAFETY: There is room for each member, and the set does not change.
    unsafe { (calls.values)(set.0, all.as_mut_ptr()) };
    for device in all {
        // SAFETY: The set keeps the device.
        let service = unsafe { (calls.service)(device) };
        let mut number = 0;
        // SAFETY: The number is live.
        if unsafe { (calls.identity)(service, &raw mut number) } != 0 {
            continue;
        }
        if let Some(own) = then(number, service) {
            return Ok(Some(own));
        }
    }
    Ok(None)
}
/// The devices with this page and usage, by their numbers in the registry of IOKit, which "hidutil
/// list" shows. A number is of use until the device is unplugged.
pub fn all(usage: [i32; 2]) -> io::Result<Vec<u64>> {
    let mut found = Vec::new();
    each(calls()?, usage, |number, _| -> Option<()> {
        found.push(number);
        None
    })?;
    found.sort_unstable();
    Ok(found)
}

/// What the functions below share with the `Device`. They run on its thread, in `receive` alone.
struct State {
    came: RefCell<VecDeque<Vec<u8>>>,
    gone: Cell<bool>,
}
/// # Safety
/// As `OnReport` says.
unsafe extern "C" fn on_report(
    state: *mut c_void,
    code: Code,
    _: *mut c_void,
    _: i32,
    _: u32,
    report: *mut u8,
    size: isize,
) {
    if code != 0 || report.is_null() {
        return;
    }
    // SAFETY: The device has left its run loop before its State goes, and nobody has a `&mut` to it.
    let state = unsafe { &*state.cast::<State>() };
    // SAFETY: The system wrote so many bytes there, and changes them only after this returns.
    let own = unsafe { std::slice::from_raw_parts(report, size.max(0) as usize) };
    state.came.borrow_mut().push_back(own.to_vec());
}
/// # Safety
/// As `OnRemoval` says.
unsafe extern "C" fn on_removal(state: *mut c_void, _: Code, _: *mut c_void) {
    // SAFETY: As in `on_report`.
    unsafe { &*state.cast::<State>() }.gone.set(true);
}

/// The longest report that has room.
const LONGEST: usize = 4096;

/// An open device, which stays on the thread that opened it.
pub struct Device {
    own: Owned,
    /// The name of a way to run the loop of this thread in which only this device has a part.
    mode: Owned,
    /// Both come from `Box::into_raw`, because the system keeps them while the device is in the loop.
    state: *mut State,
    buffer: *mut [u8; LONGEST],
}
impl Device {
    /// Open the device with this usage and number.
    pub fn open(usage: [i32; 2], number: u64) -> io::Result<Self> {
        let calls = calls()?;
        let found = each(calls, usage, |own, service| {
            // SAFETY: The null allocator is the usual one, and `each` still has the service.
            (own == number).then(|| unsafe { (calls.device)(ptr::null(), service) })
        })?;
        let own = found.ok_or(ErrorKind::NotFound)?;
        let own = Owned::new(own, calls).map_err(|_| ErrorKind::NotFound)?;
        let mode = Owned::string("wonderland.hid", calls)?;
        // SAFETY: The device is live. Others can have it open, too.
        done(unsafe { (calls.open)(own.0, 0) })?;
        let state = Box::into_raw(Box::new(State {
            came: RefCell::new(VecDeque::new()),
            gone: Cell::new(false),
        }));
        let buffer = Box::into_raw(Box::new([0; LONGEST]));
        // SAFETY: The device, the loop of this thread, and the mode are live. The buffer has the size,
        // and it and the state live until `drop` has taken the device out of the loop.
        unsafe {
            (calls.on_report)(
                own.0,
                buffer.cast(),
                LONGEST as isize,
                on_report,
                state.cast(),
            );
            (calls.on_removal)(own.0, on_removal, state.cast());
            (calls.join)(own.0, (calls.current)(), mode.0);
        }
        Ok(Self {
            own,
            mode,
            state,
            buffer,
        })
    }
    fn state(&self) -> &State {
        // SAFETY: It lives as long as this does, and all of it is behind cells.
        unsafe { &*self.state }
    }
    /// Send a report that has no number.
    pub fn send(&mut self, report: &[u8]) -> io::Result<()> {
        /// kIOHIDReportTypeOutput.
        const OUTPUT: i32 = 1;
        if self.state().gone.get() {
            return Err(gone());
        }
        let (own, calls) = (self.own.0, self.own.1);
        // SAFETY: The device is open, and the bytes are live.
        done(unsafe { (calls.set)(own, OUTPUT, 0, report.as_ptr(), report.len() as isize) })
    }
    /// The next report, or None when none came in this time.
    pub fn receive(&mut self, wait: Duration) -> io::Result<Option<Vec<u8>>> {
        /// kCFRunLoopRunFinished: the loop has nothing to wait for.
        const FINISHED: i32 = 1;
        let since = Instant::now();
        loop {
            if let Some(report) = self.state().came.borrow_mut().pop_front() {
                return Ok(Some(report));
            }
            if self.state().gone.get() {
                return Err(gone());
            }
            let left = wait.saturating_sub(since.elapsed());
            // SAFETY: The mode is live, and nothing here has the queue borrowed.
            let ended = unsafe { (self.own.1.run)(self.mode.0, left.as_secs_f64(), 1) };
            if ended == FINISHED {
                self.state().gone.set(true);
            } else if left.is_zero() && self.state().came.borrow().is_empty() {
                return Ok(None);
            }
        }
    }
}
impl Drop for Device {
    fn drop(&mut self) {
        let (own, calls) = (self.own.0, self.own.1);
        // SAFETY: The device is open, and this is the thread whose loop it is in, because a Device has
        // pointers and so goes to no other one. When it has left the loop, nothing calls the two
        // functions any more, which run in that loop alone, and the two boxes have no other user.
        unsafe {
            (calls.leave)(own, (calls.current)(), self.mode.0);
            (calls.close)(own, 0);
            drop(Box::from_raw(self.state));
            drop(Box::from_raw(self.buffer));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_that_is_not_there() {
        // A page of a vendor that no device has.
        let usage = [0xff99, 0x77];
        assert_eq!(all(usage).unwrap(), []);
        let why = Device::open(usage, 1).err().unwrap();
        assert_eq!(why.kind(), ErrorKind::NotFound);
    }
}
