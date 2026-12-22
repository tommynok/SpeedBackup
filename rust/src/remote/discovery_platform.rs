//! Optional platform libraries. Missing ABI or trust store fails closed.
use super::*;
use std::{
    ffi::{c_char, c_void, CStr, CString},
    sync::OnceLock,
};
type P = *mut c_void;
type S = *const c_char;
#[link(name = "dl")]
extern "C" {
    fn dlopen(name: S, flags: i32) -> P;
    fn dlsym(h: P, name: S) -> P;
    fn dlclose(h: P) -> i32;
}
macro_rules! api {
 ($name:ident,$lib:literal, $($sym:ident($($arg:ty),*) -> $ret:ty),+ $(,)?)=>{
 #[allow(non_snake_case)]
 struct $name{$($sym:unsafe extern "C" fn($($arg),*)->$ret),+}
 impl $name{
 fn get()->Option<&'static Self>{
 static API:OnceLock<Option<$name>>=OnceLock::new();
 API.get_or_init(||unsafe{
 let h=dlopen(concat!($lib,"\0").as_ptr().cast(),2);
 if h.is_null(){return None}
 // A successful load lives as long as the cached function pointers.
 Some(Self{$($sym:{
 let p=dlsym(h,concat!(stringify!($sym),"\0").as_ptr().cast());
 if p.is_null(){dlclose(h);return None}
 std::mem::transmute::<P,unsafe extern "C" fn($($arg),*)->$ret>(p)
 }),+})
 }).as_ref()
 }
 }
 }
}
api!(Ssl,"libssl.so",
 TLS_client_method()->P,SSL_CTX_new(P)->P,SSL_CTX_free(P)->(),
 SSL_CTX_set_verify(P,i32,P)->(),SSL_CTX_get_cert_store(P)->P,
 BIO_new_mem_buf(P,i32)->P,BIO_free(P)->i32,PEM_read_bio_X509(P,P,P,P)->P,
 X509_STORE_add_cert(P,P)->i32,X509_free(P)->(),
 SSL_new(P)->P,SSL_free(P)->(),SSL_set_fd(P,i32)->i32,
 SSL_get0_param(P)->P,X509_VERIFY_PARAM_set1_ip_asc(P,S)->i32,
 SSL_connect(P)->i32,SSL_get_error(P,i32)->i32,SSL_get_verify_result(P)->std::ffi::c_long,
 SSL_read(P,P,i32)->i32,SSL_write(P,*const c_void,i32)->i32,ERR_clear_error()->()
);
pub(super) fn tls_available() -> bool {
    Ssl::get().is_some()
}
fn invalid() -> io::Error {
    io::Error::other("platform TLS unavailable")
}
pub(super) struct Context(P, &'static Ssl);
impl Drop for Context {
    fn drop(&mut self) {
        unsafe { (self.1.SSL_CTX_free)(self.0) }
    }
}
// Android's BoringSSL permits concurrent SSL_new on an immutable context.
unsafe impl Send for Context {}
unsafe impl Sync for Context {}
pub(super) type Trust = OnceLock<io::Result<Context>>;
impl Context {
    pub(super) fn load(limit: &Limit) -> io::Result<Self> {
        let api = Ssl::get().ok_or_else(invalid)?;
        unsafe {
            let p = (api.SSL_CTX_new)((api.TLS_client_method)());
            if p.is_null() {
                return Err(invalid());
            }
            let ctx = Self(p, api);
            (api.SSL_CTX_set_verify)(p, 1, std::ptr::null_mut());
            let store = (api.SSL_CTX_get_cert_store)(p);
            if store.is_null() {
                return Err(invalid());
            }
            let dir = "/apex/com.android.conscrypt/cacerts";
            let dir = if std::path::Path::new(dir).is_dir() {
                dir
            } else {
                "/system/etc/security/cacerts"
            };
            let mut count = 0;
            for file in std::fs::read_dir(dir)? {
                limit.check()?;
                let file = file?;
                if !file.file_type()?.is_file() {
                    continue;
                }
                let Ok(bytes) = std::fs::read(file.path()) else {
                    continue;
                };
                let bio =
                    (api.BIO_new_mem_buf)(bytes.as_ptr().cast_mut().cast(), bytes.len() as i32);
                if bio.is_null() {
                    continue;
                }
                let cert = (api.PEM_read_bio_X509)(
                    bio,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                );
                (api.BIO_free)(bio);
                if !cert.is_null() {
                    count += (api.X509_STORE_add_cert)(store, cert);
                    (api.X509_free)(cert);
                }
            }
            if count == 0 {
                return Err(invalid());
            }
            Ok(ctx)
        }
    }
}
pub(super) struct Session<'a>(P, &'static Ssl, &'a TcpStream);
impl Drop for Session<'_> {
    fn drop(&mut self) {
        unsafe { (self.1.SSL_free)(self.0) }
    }
}
impl<'a> Session<'a> {
    pub(super) fn new(
        stream: &'a TcpStream,
        ip: Ipv4Addr,
        trust: &Trust,
        limit: &Limit,
    ) -> io::Result<Self> {
        let ctx = trust
            .get_or_init(|| Context::load(limit))
            .as_ref()
            .map_err(|_| invalid())?;
        let a = ctx.1;
        let name = CString::new(ip.to_string())?;
        unsafe {
            let ssl = (a.SSL_new)(ctx.0);
            if ssl.is_null() {
                return Err(invalid());
            }
            let session = Self(ssl, a, stream);
            let param = (a.SSL_get0_param)(ssl);
            if param.is_null()
                || (a.X509_VERIFY_PARAM_set1_ip_asc)(param, name.as_ptr()) != 1
                || (a.SSL_set_fd)(ssl, stream.as_raw_fd()) != 1
            {
                return Err(invalid());
            }
            let done = session.call(limit, || (a.SSL_connect)(ssl));
            if (a.SSL_get_verify_result)(ssl) != 0 {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            if done? != 1 {
                return Err(invalid());
            }
            Ok(session)
        }
    }
    fn call(&self, limit: &Limit, mut f: impl FnMut() -> i32) -> io::Result<usize> {
        loop {
            limit.check()?;
            unsafe {
                (self.1.ERR_clear_error)();
                let n = f();
                if n > 0 {
                    return Ok(n as usize);
                }
                match (self.1.SSL_get_error)(self.0, n) {
                    2 => limit.wait(self.2, 1)?,
                    3 => limit.wait(self.2, 4)?,
                    6 => return Ok(0),
                    _ => return Err(invalid()),
                }
            }
        }
    }
    pub(super) fn read(&self, limit: &Limit, b: &mut [u8]) -> io::Result<usize> {
        self.call(limit, || unsafe {
            (self.1.SSL_read)(self.0, b.as_mut_ptr().cast(), b.len() as i32)
        })
    }
    pub(super) fn write(&self, limit: &Limit, b: &[u8]) -> io::Result<usize> {
        self.call(limit, || unsafe {
            (self.1.SSL_write)(self.0, b.as_ptr().cast(), b.len() as i32)
        })
    }
}

type Start = unsafe extern "C" fn(P, S, *const S);
type End = unsafe extern "C" fn(P, S);
api!(Xml,"libexpat.so",XML_ParserCreateNS(S,c_char)->P,XML_ParserFree(P)->(),XML_SetUserData(P,P)->(),XML_SetElementHandler(P,Start,End)->(),XML_Parse(P,S,i32,i32)->i32);
#[derive(Default)]
struct Tree {
    depth: usize,
    root: bool,
    response: bool,
    href: bool,
    stat: bool,
    valid: bool,
    deep: bool,
}
unsafe extern "C" fn start(p: P, name: S, _: *const S) {
    let t = &mut *p.cast::<Tree>();
    t.depth += 1;
    let tag = CStr::from_ptr(name).to_bytes();
    match t.depth {
        1 => t.root = tag == b"DAV:|multistatus",
        2 => {
            t.response = t.root && tag == b"DAV:|response";
            t.href = false;
            t.stat = false
        }
        3 => {
            t.href |= tag == b"DAV:|href";
            t.stat |= tag == b"DAV:|propstat"
        }
        _ => t.deep |= t.depth > 64,
    }
}
unsafe extern "C" fn end(p: P, _: S) {
    let t = &mut *p.cast::<Tree>();
    t.valid |= t.depth == 2 && t.response && t.href && t.stat;
    t.depth -= 1;
}
pub(super) fn multistatus(body: &[u8]) -> bool {
    let Some(a) = Xml::get() else { return false };
    let Ok(text) = std::str::from_utf8(body) else {
        return false;
    };
    if text.contains("<!DOCTYPE") || text.contains("<!ENTITY") || text.contains('\0') {
        return false;
    }
    let mut tree = Tree::default();
    unsafe {
        let p = (a.XML_ParserCreateNS)(c"UTF-8".as_ptr(), b'|' as c_char);
        if p.is_null() {
            return false;
        }
        (a.XML_SetUserData)(p, (&mut tree as *mut Tree).cast());
        (a.XML_SetElementHandler)(p, start, end);
        let result = (a.XML_Parse)(p, body.as_ptr().cast(), body.len() as i32, 1);
        (a.XML_ParserFree)(p);
        result == 1 && tree.valid && !tree.deep
    }
}
