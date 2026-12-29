//! Safe wrappers over the system calls. All the `unsafe` code of the crate is
//! here.
//!
//! The rule that keeps overlapped I/O sound: the system writes to the
//! `OVERLAPPED` and to the buffer until the operation is complete, so
//! [`Pipe::overlapped`], the only function that starts one, never returns
//! before that.

#![allow(unsafe_code)]
#![warn(clippy::undocumented_unsafe_blocks)]

use std::cell::UnsafeCell;
use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{
    AsHandle, AsRawHandle, BorrowedHandle, FromRawHandle, HandleOrNull, OwnedHandle,
};
use std::path::{Path, PathBuf};
use std::process;
use std::ptr::{self, null, null_mut};
use std::time::Duration;

use windows_sys::Wdk::Storage::FileSystem::{
    FILE_PIPE_CLOSING_STATE, FILE_PIPE_DISCONNECTED_STATE, FILE_PIPE_LOCAL_INFORMATION,
    FilePipeLocalInformation, NtQueryInformationFile,
};
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_NO_DATA,
    ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
    LocalFree, STATUS_SUCCESS, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Globalization::{LCMAP_UPPERCASE, LCMapStringEx, LOCALE_NAME_INVARIANT};
use windows_sys::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertSidToStringSidW,
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
    SE_KERNEL_OBJECT,
};
use windows_sys::Win32::Security::{
    DACL_SECURITY_INFORMATION, GetTokenInformation, OBJECT_SECURITY_INFORMATION,
    OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY,
    TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, OPEN_EXISTING,
    PIPE_ACCESS_DUPLEX, ReadFile, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
};
use windows_sys::Win32::System::IO::{
    CancelIoEx, GetOverlappedResult, IO_STATUS_BLOCK, OVERLAPPED,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeServerProcessId, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    WaitNamedPipeW,
};
use windows_sys::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CreateEventW, CreateProcessW, DETACHED_PROCESS, GetCurrentProcess,
    GetExitCodeProcess, GetProcessId, INFINITE, OpenProcess, OpenProcessToken,
    PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, STARTF_FORCEOFFFEEDBACK, STARTF_USESTDHANDLES, STARTUPINFOW,
    SetEvent, TerminateProcess, WaitForMultipleObjects, WaitForSingleObject,
};
use windows_sys::core::{BOOL, PWSTR};

/// Bytes each direction of a pipe holds before a write waits.
pub const BUFFER_SIZE: usize = 64 * 1024;

/// A manual-reset event.
pub struct Event(OwnedHandle);

impl Event {
    /// Not set.
    pub fn new() -> io::Result<Self> {
        // SAFETY: no pointer is passed.
        let handle = unsafe { CreateEventW(null(), 1, 0, null()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the handle is valid and nobody else owns it.
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(handle) }))
    }

    pub fn set(&self) {
        // SAFETY: the handle is valid as long as `self`.
        let set = unsafe { SetEvent(self.0.as_raw_handle()) };
        debug_assert_ne!(set, 0, "an owned event can be set");
    }
}

/// One end of an instance of a named pipe: a byte stream, not inheritable by
/// child processes.
pub struct Pipe(OwnedHandle);

impl Pipe {
    /// A new instance, to which a client can connect from now on.
    ///
    /// `security` is in SDDL and applies if no other instance exists, which
    /// `first` requires.
    pub fn create(name: &str, security: &str, first: bool) -> io::Result<Self> {
        let descriptor = SecurityDescriptor::parse(security)?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: 0,
        };
        let first = if first {
            FILE_FLAG_FIRST_PIPE_INSTANCE
        } else {
            0
        };
        let name = wide(name);
        // SAFETY: the name is null-terminated; name, attributes and the
        // descriptor they point to outlive the call.
        let handle = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | first,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                BUFFER_SIZE as u32,
                BUFFER_SIZE as u32,
                0,
                &attributes,
            )
        };
        Self::from_new_handle(handle)
    }

    /// Connects to a listening instance. The server can learn who the client
    /// is, but not impersonate it.
    pub fn open(name: &str) -> io::Result<Self> {
        let name = wide(name);
        // SAFETY: the name is null-terminated and outlives the call.
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                null_mut(),
            )
        };
        Self::from_new_handle(handle)
    }

    /// Wraps the result of a call that has just been made.
    fn from_new_handle(handle: HANDLE) -> io::Result<Self> {
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the callers pass a handle they have just created.
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(handle) }))
    }

    /// Waits until a client is connected to this instance. It may already have
    /// left; what it wrote can still be read.
    ///
    /// `done` must not be in use elsewhere, here and in the other operations.
    pub fn accept(&self, done: &mut Event) -> io::Result<()> {
        let start = |pipe, overlapped| {
            // SAFETY: `overlapped` passes the two arguments and keeps them
            // valid until the operation is complete.
            unsafe { ConnectNamedPipe(pipe, overlapped) }
        };
        // SAFETY: `start` starts one operation, without buffers.
        match unsafe { self.overlapped(done, None, None, start) } {
            Err(error)
                if matches!(
                    error.raw_os_error().map(i32::cast_unsigned),
                    Some(ERROR_PIPE_CONNECTED | ERROR_NO_DATA)
                ) =>
            {
                Ok(())
            }
            result => result.map(drop),
        }
    }

    /// Waits for some bytes, or fails with `ERROR_OPERATION_ABORTED` when
    /// `cancel` is set.
    pub fn read(&self, buffer: &mut [u8], done: &mut Event, cancel: &Event) -> io::Result<usize> {
        let length = buffer.len().min(BUFFER_SIZE) as u32;
        let buffer = buffer.as_mut_ptr();
        let start = |pipe, overlapped| {
            // SAFETY: as in `accept`; the buffer is borrowed by the caller for
            // the whole of `read` and has at least `length` bytes.
            unsafe { ReadFile(pipe, buffer, length, null_mut(), overlapped) }
        };
        // SAFETY: `start` starts one operation, and its buffer is valid until
        // `read` returns.
        unsafe { self.overlapped(done, Some(cancel), None, start) }
    }

    /// Waits until all the bytes, at most [`BUFFER_SIZE`], are in the pipe, or
    /// fails with `ERROR_OPERATION_ABORTED` when `cancel` is set or `timeout`
    /// expires.
    pub fn write(
        &self,
        bytes: &[u8],
        done: &mut Event,
        cancel: &Event,
        timeout: Option<Duration>,
    ) -> io::Result<usize> {
        debug_assert!(bytes.len() <= BUFFER_SIZE);
        let start = |pipe, overlapped| {
            // SAFETY: as in `read`.
            unsafe {
                WriteFile(
                    pipe,
                    bytes.as_ptr(),
                    bytes.len() as u32,
                    null_mut(),
                    overlapped,
                )
            }
        };
        // SAFETY: as in `read`.
        unsafe { self.overlapped(done, Some(cancel), timeout, start) }
    }

    /// Runs an overlapped operation to its end and returns the bytes
    /// transferred. If it is cancelled but completes anyway, it succeeds.
    ///
    /// # Safety
    ///
    /// `start` must start at most one operation, on the pipe and with the
    /// `OVERLAPPED` it receives, and return the result of the system call,
    /// without changing the last error. The buffers of the operation must stay
    /// valid until this function returns.
    unsafe fn overlapped(
        &self,
        done: &mut Event,
        cancel: Option<&Event>,
        timeout: Option<Duration>,
        start: impl FnOnce(HANDLE, *mut OVERLAPPED) -> BOOL,
    ) -> io::Result<usize> {
        let pipe = self.0.as_raw_handle();
        // The system changes it behind the back of the compiler.
        let overlapped = UnsafeCell::new(OVERLAPPED {
            hEvent: done.0.as_raw_handle(),
            ..Default::default()
        });
        let overlapped = overlapped.get();

        if start(pipe, overlapped) == 0 {
            // SAFETY: always safe to call.
            let error = unsafe { GetLastError() };
            if error != ERROR_IO_PENDING {
                return Err(io::Error::from_raw_os_error(error.cast_signed()));
            }
            // From here to the end of the block nothing can return or panic.
            let first = match cancel {
                Some(cancel) => wait_any(&[&*done, cancel], timeout),
                None => wait_any(&[&*done], timeout),
            };
            if first != Some(0) {
                // SAFETY: the handle is valid and `overlapped` alive. Failing
                // to find the operation means that it is complete.
                unsafe { CancelIoEx(pipe, overlapped) };
                // The cancellation is only a request.
                wait_any(&[&*done], None);
            }
        }

        let mut count = 0;
        // SAFETY: the operation was started on this handle with this
        // `OVERLAPPED`, and is complete.
        if unsafe { GetOverlappedResult(pipe, overlapped, &mut count, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(count as usize)
    }

    /// The id of the process at the other end, for a pipe that was
    /// [opened](Self::open). It may have been given to another process since.
    pub fn server_id(&self) -> io::Result<u32> {
        let mut id = 0;
        // SAFETY: the handle is valid and `id` outlives the call.
        if unsafe { GetNamedPipeServerProcessId(self.0.as_raw_handle(), &mut id) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(id)
    }

    /// Whether the other end is closed, as far as the system tells.
    pub fn peer_is_gone(&self) -> bool {
        peer_is_gone(self.0.as_handle()) == Some(true)
    }

    /// The SID of the owner of the pipe, which all its instances share.
    pub fn owner(&self) -> io::Result<String> {
        let mut owner = null_mut();
        let _descriptor = self.descriptor(OWNER_SECURITY_INFORMATION, &mut owner)?;
        // SAFETY: `owner` points into the descriptor, which is still alive, or
        // is null, which is an invalid SID for the function.
        unsafe { sid_to_string(owner) }
    }

    /// Owner and access list of the pipe, in SDDL.
    pub fn security(&self) -> io::Result<String> {
        let parts = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
        let descriptor = self.descriptor(parts, &mut null_mut())?;
        let mut text = null_mut();
        // SAFETY: the descriptor is valid and `text` receives a new string.
        let converted = unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor.0,
                SDDL_REVISION_1,
                parts,
                &mut text,
                null_mut(),
            )
        };
        if converted == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the call succeeded, so `text` is a string to be freed.
        Ok(unsafe { take_string(text) })
    }

    /// `owner` receives a pointer into the returned descriptor.
    fn descriptor(
        &self,
        parts: OBJECT_SECURITY_INFORMATION,
        owner: &mut PSID,
    ) -> io::Result<SecurityDescriptor> {
        let mut descriptor = null_mut();
        // SAFETY: the handle is valid; the outputs are either valid or null,
        // which means not wanted.
        let error = unsafe {
            GetSecurityInfo(
                self.0.as_raw_handle(),
                SE_KERNEL_OBJECT,
                parts,
                owner,
                null_mut(),
                null_mut(),
                null_mut(),
                &mut descriptor,
            )
        };
        if error != 0 {
            return Err(io::Error::from_raw_os_error(error.cast_signed()));
        }
        Ok(SecurityDescriptor(descriptor))
    }
}

#[cfg(test)]
impl AsRawHandle for Pipe {
    fn as_raw_handle(&self) -> HANDLE {
        self.0.as_raw_handle()
    }
}

/// Which event is set first, the lowest if more than one, or `None` when the
/// timeout expires.
fn wait_any<const N: usize>(events: &[&Event; N], timeout: Option<Duration>) -> Option<usize> {
    let handles = events.map(|event| event.0.as_raw_handle());
    let timeout = timeout.map_or(INFINITE, milliseconds);
    // SAFETY: the handles are valid as long as the events.
    let result = unsafe { WaitForMultipleObjects(N as u32, handles.as_ptr(), 0, timeout) };
    match result {
        WAIT_TIMEOUT => None,
        _ if (result.wrapping_sub(WAIT_OBJECT_0) as usize) < N => Some(result as usize),
        // Waiting on valid events does not fail. If it did, there would be no
        // way of knowing when the system is done with our memory.
        _ => process::abort(),
    }
}

/// Rounded up. Beyond 49 days, forever.
fn milliseconds(duration: Duration) -> u32 {
    u32::try_from(duration.as_nanos().div_ceil(1_000_000)).unwrap_or(INFINITE)
}

/// Whether at least one instance of the pipe exists. Does not connect.
pub fn exists(name: &str) -> bool {
    let name = wide(name);
    // SAFETY: the name is null-terminated and outlives the call.
    let available = unsafe { WaitNamedPipeW(name.as_ptr(), 1) };
    // SAFETY: always safe to call.
    available != 0 || unsafe { GetLastError() } != ERROR_FILE_NOT_FOUND
}

/// Waits until an instance of the pipe may be free, or cannot become so, or
/// the timeout expires. The caller finds out by opening it.
pub fn wait_for_instance(name: &str, timeout: Duration) {
    let name = wide(name);
    // Zero would mean the default of the pipe.
    let timeout = milliseconds(timeout).max(1);
    // SAFETY: the name is null-terminated and outlives the call.
    unsafe { WaitNamedPipeW(name.as_ptr(), timeout) };
}

/// Whether the other end of a pipe is closed, or `None` if the system does not
/// tell, for example because it is not a pipe. Moves no data. Waits for a
/// synchronous operation in progress on the same end.
pub fn peer_is_gone(pipe: BorrowedHandle<'_>) -> Option<bool> {
    let mut status = IO_STATUS_BLOCK::default();
    let mut information = FILE_PIPE_LOCAL_INFORMATION::default();
    // SAFETY: the handle is valid as long as it is borrowed; the two outputs
    // outlive the call, which completes before it returns, and the length is
    // that of the second.
    let result = unsafe {
        NtQueryInformationFile(
            pipe.as_raw_handle(),
            &mut status,
            (&raw mut information).cast(),
            size_of_val(&information) as u32,
            FilePipeLocalInformation,
        )
    };
    (result == STATUS_SUCCESS).then_some(matches!(
        information.NamedPipeState,
        FILE_PIPE_CLOSING_STATE | FILE_PIPE_DISCONNECTED_STATE
    ))
}

/// A process, running or ended. Its id is not given to another one as long as
/// this value exists.
#[derive(Debug)]
pub struct Process(OwnedHandle);

impl Process {
    /// The process that has this id now.
    ///
    /// # Errors
    ///
    /// If there is none, or if this user cannot end it.
    pub fn open(id: u32) -> io::Result<Self> {
        let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE;
        // SAFETY: no pointer is passed. The result is null or a new handle.
        let handle = unsafe { HandleOrNull::from_raw_handle(OpenProcess(access, 0, id)) };
        OwnedHandle::try_from(handle)
            .map(Self)
            .map_err(|_| io::Error::last_os_error())
    }

    /// Starts a program, without arguments, that has nothing to do with this
    /// process: it gets no console, no standard streams and no handles, its
    /// current directory is its own, and it does not belong to the job of this
    /// process, unless the job forbids to leave it.
    ///
    /// # Errors
    ///
    /// If the program cannot be started.
    pub fn launch(program: &Path) -> io::Result<Self> {
        match Self::launch_with(program, DETACHED_PROCESS | CREATE_BREAKAWAY_FROM_JOB) {
            // Also when the program cannot be executed, but then the second
            // attempt says so.
            Err(error) if error.raw_os_error() == Some(ERROR_ACCESS_DENIED.cast_signed()) => {
                Self::launch_with(program, DETACHED_PROCESS)
            }
            result => result,
        }
    }

    fn launch_with(program: &Path, flags: PROCESS_CREATION_FLAGS) -> io::Result<Self> {
        let directory = program.parent().unwrap_or(program);
        let directory: Vec<u16> = directory.as_os_str().encode_wide().chain([0]).collect();
        let program: Vec<u16> = program.as_os_str().encode_wide().collect();
        // A path cannot contain quotes.
        let quote = u16::from(b'"');
        let mut command_line = [&[quote], &program[..], &[quote, 0]].concat();
        let program = [&program[..], &[0]].concat();
        let startup = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            // The streams are null: none. No busy cursor, as there will be no
            // window to end it.
            dwFlags: STARTF_USESTDHANDLES | STARTF_FORCEOFFFEEDBACK,
            ..Default::default()
        };
        let mut started = PROCESS_INFORMATION::default();
        // SAFETY: the three texts are null-terminated and, like the two
        // structures, outlive the call; the command line can be written to.
        let created = unsafe {
            CreateProcessW(
                program.as_ptr(),
                command_line.as_mut_ptr(),
                null(),
                null(),
                0,
                flags,
                null(),
                directory.as_ptr(),
                &startup,
                &mut started,
            )
        };
        if created == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the call succeeded, so both are new handles of ours.
        unsafe {
            drop(OwnedHandle::from_raw_handle(started.hThread));
            Ok(Self(OwnedHandle::from_raw_handle(started.hProcess)))
        }
    }

    /// The id of the process.
    pub fn id(&self) -> u32 {
        // SAFETY: the handle is valid as long as `self`.
        unsafe { GetProcessId(self.0.as_raw_handle()) }
    }

    /// The file it executes.
    ///
    /// # Errors
    ///
    /// If the system does not tell, for example because the process has ended.
    pub fn program(&self) -> io::Result<PathBuf> {
        // The longest path that the system supports.
        let mut path = vec![0; 32 * 1024];
        let mut length = path.len() as u32;
        // SAFETY: the handle is valid and the buffer has `length` units.
        let found = unsafe {
            QueryFullProcessImageNameW(
                self.0.as_raw_handle(),
                PROCESS_NAME_WIN32,
                path.as_mut_ptr(),
                &mut length,
            )
        };
        if found == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(OsString::from_wide(&path[..length as usize]).into())
    }

    /// Waits for its end and tells whether it has ended.
    pub fn wait(&self, timeout: Duration) -> bool {
        // SAFETY: the handle is valid as long as `self`.
        let result = unsafe { WaitForSingleObject(self.0.as_raw_handle(), milliseconds(timeout)) };
        result == WAIT_OBJECT_0
    }

    /// `None` as long as it is running.
    pub fn exit_code(&self) -> Option<u32> {
        if !self.wait(Duration::ZERO) {
            return None;
        }
        let mut code = 0;
        // SAFETY: the handle is valid and `code` outlives the call.
        let read = unsafe { GetExitCodeProcess(self.0.as_raw_handle(), &mut code) };
        debug_assert_ne!(read, 0, "an ended process has an exit code");
        Some(code)
    }

    /// The SID of its user.
    pub(super) fn user(&self) -> io::Result<String> {
        user_of(self.0.as_handle())
    }

    /// Ends it, without a chance to clean up. It may take a moment.
    pub(super) fn terminate(&self) -> io::Result<()> {
        // SAFETY: the handle is valid as long as `self`.
        if unsafe { TerminateProcess(self.0.as_raw_handle(), 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// The SID of the user of this process.
pub fn current_user() -> io::Result<String> {
    // SAFETY: the pseudo handle of the process is always valid.
    user_of(unsafe { BorrowedHandle::borrow_raw(GetCurrentProcess()) })
}

/// The SID of the user of a process.
fn user_of(process: BorrowedHandle<'_>) -> io::Result<String> {
    let mut token = null_mut();
    // SAFETY: the handle is valid as long as it is borrowed.
    if unsafe { OpenProcessToken(process.as_raw_handle(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the handle is valid and nobody else owns it.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };

    // A `TOKEN_USER` followed by its SID, whose maximum size is 68 bytes; the
    // type of the elements gives the alignment.
    let mut buffer = [0_u64; 16];
    let mut length = 0;
    // SAFETY: the size is that of the buffer.
    let read = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            &mut length,
        )
    };
    if read == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call wrote a `TOKEN_USER` to the buffer, which is large and
    // aligned enough, and its SID points into the same buffer.
    unsafe { sid_to_string((*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid) }
}

/// Text in upper case with the rules of the file system: independent of the
/// language and one unit for one unit.
pub fn uppercase(text: &OsStr) -> Vec<u16> {
    let text: Vec<u16> = text.encode_wide().collect();
    if text.is_empty() {
        return text;
    }
    let length = i32::try_from(text.len()).expect("a path is shorter than 2 GiB");
    let mut upper = vec![0; text.len()];
    // SAFETY: both buffers have `length` units, and the text needs no
    // terminator because its length is given.
    let written = unsafe {
        LCMapStringEx(
            LOCALE_NAME_INVARIANT,
            LCMAP_UPPERCASE,
            text.as_ptr(),
            length,
            upper.as_mut_ptr(),
            length,
            null(),
            null(),
            0,
        )
    };
    assert_eq!(written, length, "upper case keeps the length");
    upper
}

/// Allocated by the system.
struct SecurityDescriptor(PSECURITY_DESCRIPTOR);

impl SecurityDescriptor {
    fn parse(sddl: &str) -> io::Result<Self> {
        let sddl = wide(sddl);
        let mut descriptor = null_mut();
        // SAFETY: the text is null-terminated and `descriptor` receives a new
        // allocation.
        let parsed = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            )
        };
        if parsed == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(descriptor))
    }
}

impl Drop for SecurityDescriptor {
    fn drop(&mut self) {
        // SAFETY: both functions that produce a descriptor ask to free it
        // this way, and nobody else does.
        unsafe { LocalFree(self.0) };
    }
}

/// # Safety
///
/// `sid` must be null or point to a SID.
unsafe fn sid_to_string(sid: PSID) -> io::Result<String> {
    let mut text = null_mut();
    // SAFETY: the function checks the SID; `text` receives a new string.
    if sid.is_null() || unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(io::Error::other("the system returned an invalid SID"));
    }
    // SAFETY: the call succeeded, so `text` is a string to be freed.
    Ok(unsafe { take_string(text) })
}

/// Copies and frees a string allocated by the system.
///
/// # Safety
///
/// `text` must be null-terminated, allocated with `LocalAlloc` and not used
/// any more.
unsafe fn take_string(text: PWSTR) -> String {
    // SAFETY: the string ends with a null and is not freed before the copy.
    unsafe {
        let length = (0..).take_while(|&i| *text.add(i) != 0).count();
        let copy = String::from_utf16_lossy(&*ptr::slice_from_raw_parts(text, length));
        LocalFree(text.cast());
        copy
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}
