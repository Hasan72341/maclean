//! One shared AuthorizationRef for every privileged action in the app.
//!
//! macOS asks for the administrator password on the first call. The granted
//! right is kept in this library for as long as the app has it loaded, so
//! later administrator actions reuse the grant instead of prompting again.
//!
//! The app loads this as a cdylib and calls the two exported C functions. It
//! is in Rust (rather than the app's Swift) because
//! `AuthorizationExecuteWithPrivileges` is unavailable to Swift on current
//! SDKs, and one shared reference has to outlive every individual command.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::fs::File;
use std::io::Write;
use std::ptr;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

type AuthorizationRef = *mut c_void;
type OSStatus = i32;

#[repr(C)]
struct AuthorizationItem {
    name: *const c_char,
    value_length: usize,
    value: *mut c_void,
    flags: u32,
}

#[repr(C)]
struct AuthorizationItemSet {
    count: u32,
    items: *mut AuthorizationItem,
}

/// `kAuthorizationRightExecute` from AuthorizationTags.h.
const RIGHT_EXECUTE: &[u8] = b"system.privilege.admin\0";
const FLAG_INTERACTION_ALLOWED: u32 = 1 << 0;
const FLAG_EXTEND_RIGHTS: u32 = 1 << 1;
const FLAG_DESTROY_RIGHTS: u32 = 1 << 3;
const FLAG_PREAUTHORIZE: u32 = 1 << 4;

#[link(name = "Security", kind = "framework")]
extern "C" {
    fn AuthorizationCreate(
        rights: *const AuthorizationItemSet,
        environment: *const AuthorizationItemSet,
        flags: u32,
        authorization: *mut AuthorizationRef,
    ) -> OSStatus;

    fn AuthorizationCopyRights(
        authorization: AuthorizationRef,
        rights: *const AuthorizationItemSet,
        environment: *const AuthorizationItemSet,
        flags: u32,
        authorized: *mut AuthorizationItemSet,
    ) -> OSStatus;

    fn AuthorizationFree(authorization: AuthorizationRef, flags: u32) -> OSStatus;

    fn AuthorizationExecuteWithPrivileges(
        authorization: AuthorizationRef,
        path_to_tool: *const c_char,
        options: u32,
        arguments: *const *mut c_char,
        communications_pipe: *mut *mut libc::FILE,
    ) -> OSStatus;
}

struct Grant {
    reference: AuthorizationRef,
    granted: bool,
}

// The reference is only touched while the mutex below is held.
unsafe impl Send for Grant {}

static GRANT: OnceLock<Mutex<Grant>> = OnceLock::new();

fn grant() -> &'static Mutex<Grant> {
    GRANT.get_or_init(|| {
        Mutex::new(Grant {
            reference: ptr::null_mut(),
            granted: false,
        })
    })
}

unsafe fn forget_locked(grant: &mut Grant) {
    if !grant.reference.is_null() {
        AuthorizationFree(grant.reference, FLAG_DESTROY_RIGHTS);
        grant.reference = ptr::null_mut();
    }
    grant.granted = false;
}

unsafe fn authorize_locked(grant: &mut Grant) -> OSStatus {
    if grant.granted && !grant.reference.is_null() {
        return 0;
    }
    if grant.reference.is_null() {
        let status = AuthorizationCreate(ptr::null(), ptr::null(), 0, &mut grant.reference);
        if status != 0 {
            grant.reference = ptr::null_mut();
            return status;
        }
    }

    let mut item = AuthorizationItem {
        name: RIGHT_EXECUTE.as_ptr().cast(),
        value_length: 0,
        value: ptr::null_mut(),
        flags: 0,
    };
    let rights = AuthorizationItemSet {
        count: 1,
        items: &mut item,
    };
    let status = AuthorizationCopyRights(
        grant.reference,
        &rights,
        ptr::null(),
        FLAG_INTERACTION_ALLOWED | FLAG_EXTEND_RIGHTS | FLAG_PREAUTHORIZE,
        ptr::null_mut(),
    );
    if status == 0 {
        grant.granted = true;
    } else {
        forget_locked(grant);
    }
    status
}

/// errAuthorizationCanceled: Touch ID was cancelled, or sudo fell back to a
/// password prompt, which this bridge never feeds.
const CANCELLED: i32 = -60005;

/// True when `/etc/pam.d/sudo_local` enables `pam_tid.so` before a comment.
fn touch_id_enabled() -> bool {
    match std::fs::read_to_string("/etc/pam.d/sudo_local") {
        Ok(content) => content.lines().any(|line| match line.find("pam_tid.so") {
            Some(index) => !line[..index].contains('#'),
            None => false,
        }),
        Err(_) => false,
    }
}

fn has_password_prompt(output: &[u8]) -> bool {
    String::from_utf8_lossy(output).contains("Password:")
}

fn has_sentinel(output: &[u8]) -> bool {
    output.windows(16).any(|window| window == b"__MACLEAN_EXIT__")
}

fn terminate(pid: libc::pid_t) {
    unsafe { libc::kill(pid, libc::SIGKILL); }
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let mut status: libc::c_int = 0;
        let waited = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
        if waited == pid || waited < 0 || Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Run the command through `sudo` on a real pseudo-terminal.
///
/// `pam_tid` only offers Touch ID when sudo has a terminal; the previous
/// `sudo -A` askpass path had none, so it fell through to the password sheet.
/// This PTY gives sudo the terminal it needs. The bridge never types a
/// password: if Touch ID is cancelled sudo falls through to its password
/// prompt, which times out and is killed rather than surfacing a sheet.
fn run_touch_id(command: &CStr, stdout_path: &CStr, timeout: Duration) -> i32 {
    let sudo = CString::new("/usr/bin/sudo").unwrap();
    let shell = CString::new("/bin/sh").unwrap();
    let dash_c = CString::new("-c").unwrap();
    let command = match CString::new(command.to_bytes()) {
        Ok(value) => value,
        Err(_) => return -1,
    };
    let argv = [
        sudo.as_ptr(),
        shell.as_ptr(),
        dash_c.as_ptr(),
        command.as_ptr(),
        std::ptr::null(),
    ];

    let mut master: libc::c_int = -1;
    let pid = unsafe {
        libc::forkpty(
            &mut master,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if pid < 0 {
        return -1;
    }
    if pid == 0 {
        unsafe {
            libc::execv(sudo.as_ptr(), argv.as_ptr());
            libc::_exit(127);
        }
    }

    unsafe {
        let flags = libc::fcntl(master, libc::F_GETFL);
        let _ = libc::fcntl(master, libc::F_SETFL, flags | libc::O_NONBLOCK);
    }

    let deadline = Instant::now() + timeout;
    let mut output = Vec::new();
    let mut status: libc::c_int = 0;
    let mut finished = false;
    let mut timed_out = false;
    let mut cancelled = false;

    loop {
        let mut buffer = [0u8; 4096];
        let read = unsafe {
            libc::read(
                master,
                buffer.as_mut_ptr() as *mut libc::c_void,
                buffer.len(),
            )
        };
        if read > 0 {
            output.extend_from_slice(&buffer[..read as usize]);
            if !cancelled && has_password_prompt(&output) && !has_sentinel(&output) {
                cancelled = true;
                terminate(pid);
                break;
            }
        } else if read < 0 {
            let error = unsafe { *libc::__error() };
            if error != libc::EAGAIN && error != libc::EWOULDBLOCK && error != libc::EINTR {
                finished = true;
            }
        }

        if !finished {
            let waited = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
            if waited == pid {
                finished = true;
            }
        }
        if finished {
            break;
        }
        if Instant::now() >= deadline {
            timed_out = true;
            terminate(pid);
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    // Whatever the child wrote before exiting is still in the terminal buffer.
    loop {
        let mut buffer = [0u8; 4096];
        let read = unsafe {
            libc::read(
                master,
                buffer.as_mut_ptr() as *mut libc::c_void,
                buffer.len(),
            )
        };
        if read > 0 {
            output.extend_from_slice(&buffer[..read as usize]);
        } else {
            break;
        }
    }
    unsafe { libc::close(master); }

    if let Ok(mut file) = File::create(stdout_path.to_string_lossy().as_ref()) {
        let _ = file.write_all(&output);
    } else {
        return -3;
    }
    if cancelled {
        return CANCELLED;
    }
    if timed_out {
        return -4;
    }
    if has_sentinel(&output) {
        0
    } else {
        CANCELLED
    }
}

fn drain(pipe: *mut libc::FILE, mut output: File, timeout: Duration) -> Result<(), bool> {
    unsafe {
        let fd = libc::fileno(pipe);
        let deadline = Instant::now() + timeout;
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let now = Instant::now();
            if now >= deadline {
                return Err(true);
            }
            let remaining = deadline.saturating_duration_since(now);
            let wait_ms = remaining.as_millis().min(60_000) as c_int;
            let mut descriptor = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let ready = libc::poll(&mut descriptor, 1, wait_ms);
            if ready < 0 {
                if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                return Err(false);
            }
            if ready == 0 {
                continue;
            }
            let count = libc::read(fd, buffer.as_mut_ptr().cast(), buffer.len());
            if count <= 0 {
                return Ok(());
            }
            if output.write_all(&buffer[..count as usize]).is_err() {
                return Err(false);
            }
        }
    }
}

/// Run `command` through `/bin/sh` as root, writing stdout to `stdout_path`.
///
/// Returns 0 when the shell finished (its exit status is in the caller's
/// sentinel in the output), errAuthorizationCanceled/Denied and other
/// Authorization statuses when the user could not be authorized, -2 when the
/// tool could not start, -3 when the output file cannot be written and -4 on
/// timeout.
///
/// # Safety
/// `command` and `stdout_path` must be valid, NUL-terminated C strings.
#[no_mangle]
pub extern "C" fn maclean_admin_run(
    command: *const c_char,
    stdout_path: *const c_char,
    timeout_seconds: i32,
) -> i32 {
    if command.is_null() || stdout_path.is_null() {
        return -1;
    }
    let command = unsafe { CStr::from_ptr(command) };
    let stdout_path = unsafe { CStr::from_ptr(stdout_path) };
    let timeout = Duration::from_secs(if timeout_seconds > 0 {
        timeout_seconds as u64
    } else {
        60
    });

    // Touch ID for sudo is the only path when pam_tid is enabled: the PTY
    // lets pam_tid show the fingerprint, and cancelling returns CANCELLED
    // rather than falling back to the password sheet. The password grant below
    // is used only when Touch ID is off (including enabling it the first time).
    if touch_id_enabled() {
        return run_touch_id(command, stdout_path, timeout);
    }

    let mut grant = match grant().lock() {
        Ok(grant) => grant,
        Err(_) => return -1,
    };

    let status = unsafe { authorize_locked(&mut grant) };
    if status != 0 {
        return status;
    }

    let tool = CString::new("/bin/sh").unwrap_or_default();
    let flag = CString::new("-c").unwrap_or_default();
    let body = CString::new(command.to_bytes()).unwrap_or_default();
    let arguments: [*mut c_char; 3] = [
        flag.as_ptr() as *mut c_char,
        body.as_ptr() as *mut c_char,
        ptr::null_mut(),
    ];
    let mut pipe: *mut libc::FILE = ptr::null_mut();
    let status = unsafe {
        AuthorizationExecuteWithPrivileges(
            grant.reference,
            tool.as_ptr(),
            0,
            arguments.as_ptr(),
            &mut pipe,
        )
    };
    if status != 0 || pipe.is_null() {
        unsafe { forget_locked(&mut grant) };
        return if status != 0 { status } else { -2 };
    }

    let output = match File::create(stdout_path.to_string_lossy().as_ref()) {
        Ok(output) => output,
        Err(_) => {
            unsafe { libc::fclose(pipe) };
            return -3;
        }
    };

    let drained = drain(pipe, output, timeout);
    unsafe { libc::fclose(pipe) };
    match drained {
        Ok(()) => 0,
        Err(true) => -4,
        Err(false) => -2,
    }
}

/// Drop the cached authorization. The next run asks for the password again.
#[no_mangle]
pub extern "C" fn maclean_admin_forget() {
    if let Ok(mut grant) = grant().lock() {
        unsafe { forget_locked(&mut grant) };
    }
}


#[cfg(test)]
mod cancel_tests {
    use super::*;

    #[test]
    fn sudo_password_prompt_is_a_cancellation() {
        assert!(has_password_prompt(b"[sudo] Password:"));
        assert!(!has_password_prompt(b"done\n__MACLEAN_EXIT__0"));
    }
}
