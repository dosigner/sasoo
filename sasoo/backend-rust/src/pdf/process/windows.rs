//! One no-capability AppContainer per PDF. Never change the installed executable's
//! ACL or give the child access to the parent's library or process journal.
use std::{
    ffi::{OsStr, OsString},
    fs, io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::ExitStatusExt,
    },
    path::{Path, PathBuf},
    process::ExitStatus,
    ptr::{null, null_mut},
};
use uuid::Uuid;
use windows_sys::Win32::{
    Foundation::{
        GENERIC_ALL, HANDLE_FLAG_INHERIT, LocalFree, SetHandleInformation, WAIT_OBJECT_0,
        WAIT_TIMEOUT,
    },
    Globalization::lstrlenW,
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SDDL_REVISION_1,
        },
        FreeSid, GetTokenInformation,
        Isolation::*,
        PSID, SECURITY_ATTRIBUTES, SECURITY_CAPABILITIES, TOKEN_QUERY, TOKEN_USER, TokenUser,
    },
    System::{
        Com::CoTaskMemFree, StationsAndDesktops::*, Threading::*,
        WindowsProgramming::PROCESS_CREATION_CHILD_PROCESS_RESTRICTED,
    },
    UI::Shell::{
        FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_RoamingAppData, FOLDERID_Windows,
        SHGetKnownFolderPath,
    },
    UI::WindowsAndMessaging::CWF_CREATE_ONLY,
};

fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain([0]).collect()
}

fn checked(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn hresult(api: &str, code: i32) -> io::Result<()> {
    if code < 0 {
        Err(io::Error::other(format!("{api} HRESULT {code:#x}")))
    } else {
        Ok(())
    }
}

struct Profile {
    name: Vec<u16>,
    sid: PSID,
}
impl Profile {
    fn create() -> io::Result<Self> {
        let name = wide(format!("Sasoo.Pdf.{}", Uuid::new_v4().simple()));
        let mut sid = null_mut();
        // The name is unique. Never reuse a profile, even if creation fails.
        unsafe {
            hresult(
                "CreateAppContainerProfile",
                CreateAppContainerProfile(
                    name.as_ptr(),
                    name.as_ptr(),
                    name.as_ptr(),
                    null(),
                    0,
                    &mut sid,
                ),
            )?;
        }
        Ok(Self { name, sid })
    }

    fn directory(&self) -> io::Result<PathBuf> {
        let mut text = null_mut();
        let mut path = null_mut();
        // Both returned strings are NUL terminated. Each API has its own allocator.
        unsafe {
            checked(ConvertSidToStringSidW(self.sid, &mut text))?;
            let result = GetAppContainerFolderPath(text, &mut path);
            LocalFree(text.cast());
            hresult("GetAppContainerFolderPath", result)?;
            let value =
                OsString::from_wide(std::slice::from_raw_parts(path, lstrlenW(path) as usize));
            CoTaskMemFree(path.cast());
            Ok(PathBuf::from(value).join("LocalState"))
        }
    }
}
impl Drop for Profile {
    fn drop(&mut self) {
        unsafe {
            FreeSid(self.sid);
            DeleteAppContainerProfile(self.name.as_ptr());
        }
    }
}

// Rust 1.94 cannot pass a security capabilities attribute through Command.
struct Attributes(Vec<usize>);
impl Attributes {
    fn new() -> io::Result<Self> {
        let mut bytes = 0;
        unsafe {
            InitializeProcThreadAttributeList(null_mut(), 3, 0, &mut bytes);
            if bytes == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut words = vec![0usize; bytes.div_ceil(size_of::<usize>())];
            checked(InitializeProcThreadAttributeList(
                words.as_mut_ptr().cast(),
                3,
                0,
                &mut bytes,
            ))?;
            Ok(Self(words))
        }
    }
    // The values must stay alive and at the same address until the list is dropped.
    unsafe fn add<T>(&mut self, key: u32, value: &T) -> io::Result<()> {
        unsafe {
            checked(UpdateProcThreadAttribute(
                self.0.as_mut_ptr().cast(),
                0,
                key as usize,
                std::ptr::from_ref(value).cast(),
                size_of::<T>(),
                null_mut(),
                null(),
            ))
            .map_err(|e| io::Error::other(format!("UpdateProcThreadAttribute {key}: {e}")))
        }
    }
}
impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.0.as_mut_ptr().cast()) };
    }
}

fn sid_string(sid: PSID) -> io::Result<String> {
    let mut text = null_mut();
    unsafe {
        checked(ConvertSidToStringSidW(sid, &mut text))?;
        let result =
            String::from_utf16_lossy(std::slice::from_raw_parts(text, lstrlenW(text) as usize));
        LocalFree(text.cast());
        Ok(result)
    }
}

fn user_sid() -> io::Result<String> {
    let mut handle = null_mut();
    unsafe {
        checked(OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_QUERY,
            &mut handle,
        ))?;
        let token = OwnedHandle::from_raw_handle(handle);
        let mut size = 0;
        GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut size);
        if (size as usize) < size_of::<TOKEN_USER>() {
            return Err(io::Error::last_os_error());
        }
        let mut words = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
        checked(GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            words.as_mut_ptr().cast(),
            size,
            &mut size,
        ))?;
        sid_string((*words.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    }
}

struct Descriptor(*mut std::ffi::c_void);
impl Drop for Descriptor {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}

struct Desktop {
    station: HWINSTA,
    desk: HDESK,
    path: Vec<u16>,
}
impl Drop for Desktop {
    fn drop(&mut self) {
        unsafe {
            if !self.desk.is_null() {
                CloseDesktop(self.desk);
            }
            CloseWindowStation(self.station);
        }
    }
}

impl Desktop {
    fn create(profile: &Profile) -> io::Result<Self> {
        // Service window stations do not let low-integrity USER32 initialize.
        // Grant access only on new private objects, never on the user's desktop.
        let user = user_sid()?;
        let package = sid_string(profile.sid)?;
        let sddl = wide(format!(
            "D:P(A;;GA;;;SY)(A;;GA;;;{user})(A;;GA;;;RC)(A;;GA;;;{package})S:(ML;;NW;;;LW)"
        ));
        let name = format!("SasooPdf{}", Uuid::new_v4().simple());
        let station_name = wide(&name);
        let desk_name = wide("Default");
        let mut descriptor = Descriptor(null_mut());
        unsafe {
            checked(ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor.0,
                null_mut(),
            ))
            .map_err(|e| io::Error::other(format!("PDF desktop descriptor: {e}")))?;
            let attributes = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor.0,
                bInheritHandle: 0,
            };
            let station = CreateWindowStationW(
                station_name.as_ptr(),
                CWF_CREATE_ONLY,
                GENERIC_ALL,
                &attributes,
            );
            if station.is_null() {
                return Err(io::Error::other(format!(
                    "CreateWindowStationW: {}",
                    io::Error::last_os_error()
                )));
            }
            let mut desktop = Self {
                station,
                desk: null_mut(),
                path: wide(format!("{name}\\Default")),
            };
            // CreateDesktopW uses a process-wide setting. Serialize the switch
            // and restore the original station even when creation fails.
            static SWITCH: std::sync::Mutex<()> = std::sync::Mutex::new(());
            let _guard = SWITCH
                .lock()
                .map_err(|_| io::Error::other("PDF desktop lock poisoned"))?;
            let original = GetProcessWindowStation();
            if original.is_null() {
                return Err(io::Error::last_os_error());
            }
            checked(SetProcessWindowStation(station))
                .map_err(|e| io::Error::other(format!("SetProcessWindowStation: {e}")))?;
            desktop.desk = CreateDesktopW(
                desk_name.as_ptr(),
                null(),
                null(),
                0,
                GENERIC_ALL,
                &attributes,
            );
            let error = io::Error::last_os_error();
            checked(SetProcessWindowStation(original))
                .map_err(|e| io::Error::other(format!("Restore window station: {e}")))?;
            if desktop.desk.is_null() {
                return Err(io::Error::other(format!("CreateDesktopW: {error}")));
            }
            Ok(desktop)
        }
    }
}

pub(super) struct Child {
    process: OwnedHandle,
    pid: u32,
    pub(super) stdin: Option<io::PipeWriter>,
    pub(super) directory: PathBuf,
    // Retain the output files until the parent has verified their contents.
    _desktop: Desktop,
    _profile: Profile,
}

impl Child {
    pub(super) fn id(&self) -> u32 {
        self.pid
    }
    pub(super) fn kill(&mut self) -> io::Result<()> {
        unsafe { checked(TerminateProcess(self.process.as_raw_handle(), 74)) }
    }
    pub(super) fn try_wait(&self) -> io::Result<Option<ExitStatus>> {
        self.poll(0)
    }
    pub(super) fn wait(&self) -> io::Result<ExitStatus> {
        self.poll(INFINITE)?
            .ok_or_else(|| io::Error::other("PDF child wait timed out"))
    }
    fn poll(&self, timeout: u32) -> io::Result<Option<ExitStatus>> {
        let handle = self.process.as_raw_handle();
        unsafe {
            match WaitForSingleObject(handle, timeout) {
                WAIT_TIMEOUT => Ok(None),
                WAIT_OBJECT_0 => {
                    let mut code = 0;
                    checked(GetExitCodeProcess(handle, &mut code))?;
                    Ok(Some(ExitStatus::from_raw(code)))
                }
                _ => Err(io::Error::last_os_error()),
            }
        }
    }
}

fn known_folder(id: &windows_sys::core::GUID) -> io::Result<OsString> {
    let mut path = null_mut();
    // The Electron launcher intentionally strips user environment variables.
    unsafe {
        let status = SHGetKnownFolderPath(id, 0, null_mut(), &mut path);
        let result = hresult("SHGetKnownFolderPath", status).map(|_| {
            OsString::from_wide(std::slice::from_raw_parts(path, lstrlenW(path) as usize))
        });
        CoTaskMemFree(path.cast());
        result
    }
}

fn child_environment(directory: &Path) -> io::Result<Vec<u16>> {
    // Windows redirects these paths when starting the AppContainer. An empty
    // environment can cause ERROR_ENVVAR_NOT_FOUND. Never inherit credentials.
    let system = known_folder(&FOLDERID_Windows)?;
    let mut block = Vec::new();
    for (key, value) in [
        ("APPDATA=", known_folder(&FOLDERID_RoamingAppData)?),
        ("LOCALAPPDATA=", known_folder(&FOLDERID_LocalAppData)?),
        ("SystemRoot=", system.clone()),
        ("TEMP=", directory.as_os_str().to_owned()),
        ("TMP=", directory.as_os_str().to_owned()),
        ("USERPROFILE=", known_folder(&FOLDERID_Profile)?),
        ("windir=", system),
    ] {
        block.extend(key.encode_utf16());
        block.extend(wide(value));
    }
    block.push(0);
    Ok(block)
}

pub(super) fn spawn(executable: &Path, input: &[u8], args: &str) -> io::Result<Child> {
    let profile = Profile::create()?;
    let directory = profile.directory()?;
    fs::create_dir_all(&directory)?;
    let image = directory.join("sasoo-pdf.exe");
    fs::copy(executable, &image)?;
    fs::write(directory.join("input.pdf"), input)?;
    let image = wide(image);
    let mut command = wide(format!("sasoo-pdf.exe {args}"));
    let cwd = wide(&directory);
    let (reader, writer) = io::pipe()?;
    let sink = fs::OpenOptions::new().write(true).open("NUL")?;
    let handles = [reader.as_raw_handle(), sink.as_raw_handle()];
    let capabilities = SECURITY_CAPABILITIES {
        AppContainerSid: profile.sid,
        ..Default::default()
    };
    let restrictions = PROCESS_CREATION_CHILD_PROCESS_RESTRICTED;
    let mut attrs = Attributes::new()
        .map_err(|e| io::Error::other(format!("InitializeProcThreadAttributeList: {e}")))?;
    let mut info = PROCESS_INFORMATION::default();
    let mut desktop = Desktop::create(&profile)?;
    // All attributes and handles remain live through CreateProcessW. Only the
    // read end of the lease pipe and the output sink are inherited.
    unsafe {
        for handle in handles {
            checked(SetHandleInformation(
                handle,
                HANDLE_FLAG_INHERIT,
                HANDLE_FLAG_INHERIT,
            ))?;
        }
        attrs.add(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, &capabilities)?;
        attrs.add(PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY, &restrictions)?;
        attrs.add(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &handles)?;
        let start = STARTUPINFOEXW {
            StartupInfo: STARTUPINFOW {
                cb: size_of::<STARTUPINFOEXW>() as u32,
                lpDesktop: desktop.path.as_mut_ptr(),
                dwFlags: STARTF_USESTDHANDLES,
                hStdInput: handles[0],
                hStdOutput: handles[1],
                hStdError: handles[1],
                ..Default::default()
            },
            lpAttributeList: attrs.0.as_mut_ptr().cast(),
        };
        let environment = child_environment(&directory)?;
        checked(CreateProcessW(
            image.as_ptr(),
            command.as_mut_ptr(),
            null(),
            null(),
            1,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
            environment.as_ptr().cast(),
            cwd.as_ptr(),
            &start.StartupInfo,
            &mut info,
        ))
        .map_err(|e| io::Error::other(format!("CreateProcessW (AppContainer): {e}")))?;
        drop(OwnedHandle::from_raw_handle(info.hThread));
        drop(attrs);
        Ok(Child {
            process: OwnedHandle::from_raw_handle(info.hProcess),
            pid: info.dwProcessId,
            stdin: Some(writer),
            directory,
            _desktop: desktop,
            _profile: profile,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn appcontainer_denies_sibling_access_and_process_creation() {
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("sibling.txt");
        fs::write(&secret, "not available").unwrap();
        let executable = std::env::current_exe().unwrap();
        let mut child = spawn(
            &executable,
            b"allowed",
            "--exact pdf::process::windows::tests::inside_container --test-threads=1",
        )
        .unwrap();
        writeln!(child.stdin.take().unwrap(), "{}", secret.display()).unwrap();
        let status = child.poll(30_000).unwrap().unwrap_or_else(|| {
            child.kill().unwrap();
            let _ = child.wait();
            panic!("AppContainer probe timed out")
        });
        assert!(status.success(), "AppContainer probe failed: {status}");
        assert_eq!(
            fs::read(child.directory.join("proof")).unwrap(),
            b"isolated"
        );
        assert_eq!(fs::read(secret).unwrap(), b"not available");
    }

    #[test]
    fn inside_container() {
        if std::env::current_exe().unwrap().file_name().unwrap() != "sasoo-pdf.exe" {
            return;
        }
        assert!(std::env::var_os("SystemRoot").is_some());
        assert!(std::env::var_os("LOCALAPPDATA").is_some());
        assert!(std::env::var_os("SASOO_API_TOKEN").is_none());
        assert!(std::env::var_os("PATH").is_none());
        let mut secret = String::new();
        io::stdin().read_line(&mut secret).unwrap();
        assert!(!secret.trim().is_empty());
        assert_eq!(fs::read("input.pdf").unwrap(), b"allowed");
        assert!(fs::read(secret.trim()).is_err());
        assert!(fs::write(secret.trim(), "changed").is_err());
        assert!(
            std::process::Command::new(std::env::current_exe().unwrap())
                .arg("--list")
                .spawn()
                .is_err()
        );
        fs::write("proof", b"isolated").unwrap();
    }
}
