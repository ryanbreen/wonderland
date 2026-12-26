//! Whether macOS trusts the certificate of a server. Its own authorities, what
//! the user and the administrator added or refused in the keychain, and the
//! dates after which it stops trusting an authority are behind SecTrust, and
//! no file has all of them. Signatures follow Security/SecTrust.h,
//! Security/SecCertificate.h, Security/SecPolicy.h, and the CoreFoundation
//! headers in the macOS SDK.
use std::{
    ffi::{c_char, c_void, CStr},
    io, ptr,
    sync::OnceLock,
};

/// Any CoreFoundation object.
type Object = *const c_void;
/// CFStringBuiltInEncodings in CFString.h.
const UTF8: u32 = 0x0800_0100;

struct Calls {
    /// # Safety
    /// The object is live, and the caller owns it.
    release: unsafe extern "C" fn(Object),
    /// # Safety
    /// The pointer has as many bytes as the size says.
    data: unsafe extern "C" fn(Object, *const u8, isize) -> Object,
    /// # Safety
    /// The pointer has as many bytes as the size says.
    string: unsafe extern "C" fn(Object, *const u8, isize, u32, u8) -> Object,
    /// # Safety
    /// The pointer has as many live objects as the size says, and the last
    /// argument is `keep`.
    array: unsafe extern "C" fn(Object, *const Object, isize, Object) -> Object,
    /// kCFTypeArrayCallBacks, which keeps what is in an array.
    keep: Object,
    /// # Safety
    /// The second argument is a live CFData.
    certificate: unsafe extern "C" fn(Object, Object) -> Object,
    /// # Safety
    /// The object is a live CFString.
    policy: unsafe extern "C" fn(u8, Object) -> Object,
    /// # Safety
    /// The objects are a live array of certificates and a live policy.
    trust: unsafe extern "C" fn(Object, Object, *mut Object) -> i32,
    /// # Safety
    /// The object is a live SecTrust.
    fetch: unsafe extern "C" fn(Object, u8) -> i32,
    /// # Safety
    /// The object is a live SecTrust.
    evaluate: unsafe extern "C" fn(Object, *mut Object) -> bool,
}
// SAFETY: [A23] The functions can be called from any thread, and the one pointer is to a constant
// of the system. Every object that `trust` makes stays in that call, on one thread, so no two
// threads share one that changes.
unsafe impl Send for Calls {}
// SAFETY: [A23] As above.
unsafe impl Sync for Calls {}

/// Only a program that checks a certificate needs the framework, so load it
/// then, not at the start of every command.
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
    const PATH: &CStr = c"/System/Library/Frameworks/Security.framework/Security";
    static CALLS: OnceLock<Option<Calls>> = OnceLock::new();
    let load = || {
        // SAFETY: [A22] The path is a C string, and the image stays loaded.
        let image = unsafe { dlopen(PATH.as_ptr(), LAZY) };
        if image.is_null() {
            return None;
        }
        let find = |name: &CStr| {
            // SAFETY: [A22] The handle is open and the name is a C string. The search covers
            // CoreFoundation, on which the framework depends.
            let found = unsafe { dlsym(image, name.as_ptr()) };
            (!found.is_null()).then_some(found)
        };
        macro_rules! call {
            ($name:literal) => {{
                let found = find($name)?;
                // SAFETY: [A22] Each symbol is the function that the headers declare with the
                // signature of its field in Calls.
                unsafe { std::mem::transmute::<*mut c_void, _>(found) }
            }};
        }
        Some(Calls {
            release: call!(c"CFRelease"),
            data: call!(c"CFDataCreate"),
            string: call!(c"CFStringCreateWithBytes"),
            array: call!(c"CFArrayCreate"),
            keep: find(c"kCFTypeArrayCallBacks")?,
            certificate: call!(c"SecCertificateCreateWithData"),
            policy: call!(c"SecPolicyCreateSSL"),
            trust: call!(c"SecTrustCreateWithCertificates"),
            fetch: call!(c"SecTrustSetNetworkFetchAllowed"),
            evaluate: call!(c"SecTrustEvaluateWithError"),
        })
    };
    CALLS.get_or_init(load).as_ref()
}

/// An object that this side has to release.
struct Owned(Object, &'static Calls);
impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: [A23] A Create function returned the object, and this is its only owner.
        unsafe { (self.1.release)(self.0) }
    }
}

/// Whether the system trusts the first certificate, in DER, as that of the
/// host. The others can lead from it to an authority. Nothing is fetched from
/// the network.
pub fn system_trusts(chain: &[Vec<u8>], host: &str) -> io::Result<bool> {
    let failed = || io::Error::other("the system cannot check certificates");
    let calls = calls().ok_or_else(failed)?;
    let own = |object: Object| {
        let object = (!object.is_null()).then_some(object);
        object.map(|object| Owned(object, calls)).ok_or_else(failed)
    };
    let none = ptr::null();
    let mut certificates = Vec::new();
    for (at, der) in chain.iter().enumerate() {
        // SAFETY: [A23] The bytes are alive during the call, which copies them.
        let data = own(unsafe { (calls.data)(none, der.as_ptr(), der.len() as isize) })?;
        // SAFETY: [A23] The argument is a CFData.
        let certificate = own(unsafe { (calls.certificate)(none, data.0) });
        match certificate {
            Ok(certificate) => certificates.push(certificate),
            // Without its own certificate, the server has shown nothing.
            Err(_) if at == 0 => return Ok(false),
            Err(_) => {}
        }
    }
    if certificates.is_empty() {
        return Ok(false);
    }
    let objects: Vec<Object> = certificates.iter().map(|owned| owned.0).collect();
    let (size, keep) = (objects.len() as isize, calls.keep);
    // SAFETY: [A23] The array has this many live objects, and it keeps them.
    let list = own(unsafe { (calls.array)(none, objects.as_ptr(), size, keep) })?;
    let size = host.len() as isize;
    // SAFETY: [A23] The bytes are alive during the call, which copies them.
    let name = own(unsafe { (calls.string)(none, host.as_ptr(), size, UTF8, 0) })?;
    // SAFETY: [A23] The argument is a CFString. The first one asks for the policy for the
    // certificate of a server.
    let policy = own(unsafe { (calls.policy)(1, name.0) })?;
    let mut trust = none;
    // SAFETY: [A23] The arguments are an array of certificates, a policy, and a place for the
    // result, which stays null when the call fails.
    let status = unsafe { (calls.trust)(list.0, policy.0, &mut trust) };
    let trust = own(trust)?;
    // SAFETY: [A23] The argument is the trust object from above.
    if status != 0 || unsafe { (calls.fetch)(trust.0, 0) } != 0 {
        return Err(failed());
    }
    let mut reason = none;
    // SAFETY: [A23] As above. The call can leave an error object to release.
    let trusted = unsafe { (calls.evaluate)(trust.0, &mut reason) };
    drop(own(reason));
    Ok(trusted)
}

#[test]
fn a_stranger_is_not_trusted() {
    // The checks of real chains are in bu-tls, which can make certificates.
    assert!(!system_trusts(&[], "example.test").unwrap());
    assert!(!system_trusts(&[vec![0x30, 0]], "example.test").unwrap());
}
