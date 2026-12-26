//! The Raindrop token in the user's Keychain: one generic password, on this Mac only, never
//! synchronised. Never called by a test or a test run (see `raindrop::token_source`).
//!
//! It is the login keychain: the "when unlocked" attribute is asked for, but macOS enforces it
//! only for apps signed with an entitlement, which an ad-hoc signed one cannot have.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::{NSData, NSDictionary, NSString};
use std::ffi::c_void;

const SERVICE: &str = "local.murmur-reader.raindrop";
const ACCOUNT: &str = "token";

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    static kSecClass: &'static NSString;
    static kSecClassGenericPassword: &'static NSString;
    static kSecAttrService: &'static NSString;
    static kSecAttrAccount: &'static NSString;
    static kSecAttrAccessible: &'static NSString;
    static kSecAttrAccessibleWhenUnlockedThisDeviceOnly: &'static NSString;
    static kSecValueData: &'static NSString;
    static kSecReturnData: &'static NSString;
    static kSecMatchLimit: &'static NSString;
    static kSecMatchLimitOne: &'static NSString;
    fn SecItemAdd(attributes: *const c_void, result: *mut *mut c_void) -> i32;
    fn SecItemCopyMatching(query: *const c_void, result: *mut *mut c_void) -> i32;
    fn SecItemUpdate(query: *const c_void, attributes: *const c_void) -> i32;
    fn SecItemDelete(query: *const c_void) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFBooleanTrue: &'static AnyObject;
}

const NOT_FOUND: i32 = -25300;
const DUPLICATE: i32 = -25299;

type Query = Retained<NSDictionary<NSString, AnyObject>>;

fn dictionary(pairs: &[(&NSString, &AnyObject)]) -> Query {
    let (keys, values): (Vec<&NSString>, Vec<&AnyObject>) = pairs.iter().copied().unzip();
    NSDictionary::from_slices(&keys, &values)
}

fn raw(q: &Query) -> *const c_void {
    Retained::as_ptr(q).cast()
}

/// What says which item is meant, and then whatever else.
fn item(more: &[(&NSString, &AnyObject)]) -> Query {
    let (service, account) = (NSString::from_str(SERVICE), NSString::from_str(ACCOUNT));
    // SAFETY: constants of the Security framework, there for the life of the process.
    let mut pairs: Vec<(&NSString, &AnyObject)> = unsafe { vec![(kSecClass, kSecClassGenericPassword), (kSecAttrService, &service), (kSecAttrAccount, &account)] };
    pairs.extend_from_slice(more);
    dictionary(&pairs)
}

/// None if there is none; an error if it may not be had now, as when the question is refused.
pub fn read() -> Result<Option<Vec<u8>>, ()> {
    // SAFETY: a query of the documented shape; what comes back is a CFData we own.
    unsafe {
        let query = item(&[(kSecReturnData, kCFBooleanTrue), (kSecMatchLimit, kSecMatchLimitOne)]);
        let mut out: *mut c_void = std::ptr::null_mut();
        match SecItemCopyMatching(raw(&query), &mut out) {
            0 => Retained::from_raw(out.cast::<NSData>()).map(|d| Some(d.to_vec())).ok_or(()),
            NOT_FOUND => Ok(None),
            _ => Err(()),
        }
    }
}

pub fn save(token: &[u8]) -> Result<(), ()> {
    let data = NSData::with_bytes(token);
    // SAFETY: as above; nothing is asked back.
    unsafe {
        let new = item(&[(kSecValueData, &data), (kSecAttrAccessible, kSecAttrAccessibleWhenUnlockedThisDeviceOnly)]);
        match SecItemAdd(raw(&new), std::ptr::null_mut()) {
            0 => Ok(()),
            DUPLICATE => {
                let change = dictionary(&[(kSecValueData, &data)]);
                if SecItemUpdate(raw(&item(&[])), raw(&change)) == 0 { Ok(()) } else { Err(()) }
            }
            _ => Err(()),
        }
    }
}

pub fn delete() -> Result<(), ()> {
    // SAFETY: as above.
    match unsafe { SecItemDelete(raw(&item(&[]))) } {
        0 | NOT_FOUND => Ok(()),
        _ => Err(()),
    }
}
