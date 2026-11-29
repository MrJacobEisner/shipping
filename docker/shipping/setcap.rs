//! Minimal `setcap cap_net_bind_service=+ep <file>` used during the image build,
//! so the build does not need `libcap2-bin` from the distro mirrors.
//! Compiled with plain `rustc` (std only, links against glibc's setxattr).
//!
//! Writes a `security.capability` xattr in VFS_CAP_REVISION_2 format with
//! CAP_NET_BIND_SERVICE (bit 10) in the permitted set and the effective flag set.

use std::ffi::CString;
use std::os::raw::{c_char, c_int, c_void};

extern "C" {
    fn setxattr(
        path: *const c_char,
        name: *const c_char,
        value: *const c_void,
        size: usize,
        flags: c_int,
    ) -> c_int;
}

const VFS_CAP_REVISION_2: u32 = 0x0200_0000;
const VFS_CAP_FLAGS_EFFECTIVE: u32 = 0x0000_0001;
const CAP_NET_BIND_SERVICE: u32 = 10;

fn main() {
    let path = std::env::args().nth(1).expect("usage: setcap <file>");
    let words: [u32; 5] = [
        VFS_CAP_REVISION_2 | VFS_CAP_FLAGS_EFFECTIVE,
        1 << CAP_NET_BIND_SERVICE, // permitted, caps 0-31
        0,                         // inheritable, caps 0-31
        0,                         // permitted, caps 32-63
        0,                         // inheritable, caps 32-63
    ];
    let mut value = Vec::with_capacity(20);
    for w in words {
        value.extend_from_slice(&w.to_le_bytes());
    }
    let c_path = CString::new(path.clone()).unwrap();
    let c_name = CString::new("security.capability").unwrap();
    let rc = unsafe {
        setxattr(
            c_path.as_ptr(),
            c_name.as_ptr(),
            value.as_ptr().cast(),
            value.len(),
            0,
        )
    };
    if rc != 0 {
        eprintln!("setxattr({path}): {}", std::io::Error::last_os_error());
        std::process::exit(1);
    }
}
