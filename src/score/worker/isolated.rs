//! Windows AppContainer for an explicitly verified, standalone FX executable.
//! A fresh profile is destroyed after the worker stops. Source files are untouched.
use super::{
    stream::{self, Peer},
    *,
};
use std::{
    ffi::OsStr,
    mem::{size_of, zeroed},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle},
        process::ExitStatusExt,
    },
    process::ExitStatus,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::*,
    Security::{Authorization::*, Isolation::*, *},
    System::{
        Memory::LocalFree, Pipes::CreatePipe, Threading::*,
        WindowsProgramming::PROCESS_CREATION_CHILD_PROCESS_RESTRICTED,
    },
};

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}
fn ok(success: BOOL) -> io::Result<()> {
    if success == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

struct Stage(PathBuf);
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        let _ = fs::remove_dir(self.0.parent().unwrap());
    }
}

struct Sid(PSID, Vec<u16>);
impl Drop for Sid {
    fn drop(&mut self) {
        unsafe {
            let hr = DeleteAppContainerProfile(self.1.as_ptr());
            if hr < 0 {
                let _ = writeln!(
                    io::stderr(),
                    "FX AppContainer cleanup failed: {} ({hr:#x})",
                    String::from_utf16_lossy(&self.1[..self.1.len() - 1])
                );
            }
            FreeSid(self.0);
        }
    }
}
impl Sid {
    fn new(name: &str) -> io::Result<Self> {
        let mut sid = null_mut();
        let id = wide(name);
        let hr = unsafe {
            CreateAppContainerProfile(id.as_ptr(), id.as_ptr(), id.as_ptr(), null(), 0, &mut sid)
        };
        if hr < 0 {
            return Err(io::Error::from_raw_os_error(hr & 65535));
        }

        Ok(Self(sid, id))
    }
    // Scope RX access to this invocation. No other application package receives it.
    fn grant(&self, path: &Path) -> io::Result<()> {
        unsafe {
            let mut text = null_mut();
            ok(ConvertSidToStringSidW(self.0, &mut text))?;
            let mut len = 0;
            while *text.add(len) != 0 {
                len += 1;
            }
            let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
            LocalFree(text as isize);
            let acl = wide(format!("D:P(A;;FA;;;OW)(A;;FRFX;;;{sid})"));
            let mut sd = null_mut();
            ok(ConvertStringSecurityDescriptorToSecurityDescriptorW(
                acl.as_ptr(),
                1,
                &mut sd,
                null_mut(),
            ))?;
            let result = ok(SetFileSecurityW(
                wide(path).as_ptr(),
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                sd,
            ));
            LocalFree(sd as isize);
            result
        }
    }
}

struct Attributes(Vec<usize>);
impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.0.as_mut_ptr().cast()) }
    }
}
impl Attributes {
    fn new() -> io::Result<Self> {
        unsafe {
            let mut size = 0;
            InitializeProcThreadAttributeList(null_mut(), 3, 0, &mut size);
            if size == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut data = vec![0usize; size / size_of::<usize>() + 1];
            ok(InitializeProcThreadAttributeList(
                data.as_mut_ptr().cast(),
                3,
                0,
                &mut size,
            ))?;
            Ok(Self(data))
        }
    }
    // Values must outlive the list.
    unsafe fn add<T>(&mut self, key: u32, value: &T) -> io::Result<()> {
        ok(UpdateProcThreadAttribute(
            self.0.as_mut_ptr().cast(),
            0,
            key as usize,
            (value as *const T).cast(),
            size_of::<T>(),
            null_mut(),
            null(),
        ))
    }
}

fn pipe() -> io::Result<(File, File)> {
    unsafe {
        let (mut r, mut w) = (0, 0);
        ok(CreatePipe(&mut r, &mut w, null(), 0))?;
        Ok((File::from_raw_handle(r as _), File::from_raw_handle(w as _)))
    }
}

struct Process {
    handle: File,
    io: Option<(File, File)>,
}
impl Peer for Process {
    type Input = File;
    type Output = File;
    fn pipes(&mut self) -> (File, File) {
        self.io.take().unwrap()
    }
    fn poll(&mut self) -> io::Result<Option<ExitStatus>> {
        unsafe {
            let handle = self.handle.as_raw_handle() as HANDLE;
            match WaitForSingleObject(handle, 0) {
                WAIT_OBJECT_0 => {
                    let mut code = 0;
                    ok(GetExitCodeProcess(handle, &mut code))?;
                    Ok(Some(ExitStatus::from_raw(code)))
                }
                WAIT_TIMEOUT => Ok(None),
                _ => Err(io::Error::last_os_error()),
            }
        }
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        unsafe {
            let handle = self.handle.as_raw_handle() as HANDLE;
            if WaitForSingleObject(handle, 0) == WAIT_TIMEOUT {
                TerminateProcess(handle, 1);
                WaitForSingleObject(handle, 1000);
            }
        }
    }
}

fn launch(stage: &Stage, sid: &Sid) -> io::Result<Process> {
    let (input, writer) = pipe()?;
    let (reader, output) = pipe()?;
    let handles = [
        input.as_raw_handle() as HANDLE,
        output.as_raw_handle() as HANDLE,
    ];
    let exe = wide(&stage.0);
    let cwd = wide(stage.0.parent().unwrap());
    let mut cmd = wide(format!("\"{}\"", stage.0.display()));
    let mut env = Vec::new();
    for key in [
        "APPDATA",
        "LOCALAPPDATA",
        "SystemDrive",
        "SystemRoot",
        "TEMP",
        "TMP",
        "USERPROFILE",
        "windir",
    ] {
        if let Some(val) = std::env::var_os(key) {
            env.extend(format!("{key}=").encode_utf16());
            env.extend(wide(val));
        }
    }
    if env.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "missing Windows environment",
        ));
    }
    env.push(0);
    // SAFETY: handles and all attribute values stay alive until CreateProcessW
    // returns. The child can only inherit the two protocol pipe endpoints.
    unsafe {
        for h in handles {
            ok(SetHandleInformation(
                h,
                HANDLE_FLAG_INHERIT,
                HANDLE_FLAG_INHERIT,
            ))?;
        }
        let caps = SECURITY_CAPABILITIES {
            AppContainerSid: sid.0,
            Capabilities: null_mut(),
            CapabilityCount: 0,
            Reserved: 0,
        };
        let child_policy = PROCESS_CREATION_CHILD_PROCESS_RESTRICTED;
        let mut attributes = Attributes::new()?;
        attributes.add(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, &caps)?;
        attributes.add(PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY, &child_policy)?;
        attributes.add(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &handles)?;
        let mut si: STARTUPINFOEXW = zeroed();
        let mut desktop = wide("WinSta0\\Default");
        si.StartupInfo.lpDesktop = desktop.as_mut_ptr();
        si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        si.StartupInfo.hStdInput = handles[0];
        si.StartupInfo.hStdOutput = handles[1];
        si.lpAttributeList = attributes.0.as_mut_ptr().cast();
        let mut info = zeroed();
        ok(CreateProcessW(
            exe.as_ptr(),
            cmd.as_mut_ptr(),
            null(),
            null(),
            1,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | DETACHED_PROCESS,
            env.as_ptr().cast(),
            cwd.as_ptr(),
            &si.StartupInfo,
            &mut info,
        ))?;
        CloseHandle(info.hThread);
        Ok(Process {
            handle: File::from_raw_handle(info.hProcess as _),
            io: Some((writer, reader)),
        })
    }
}

impl Registration {
    /// Run only a verified standalone worker. Never fall back to ordinary launch.
    pub fn process_blocks_isolated(
        &self,
        input: StereoBuffer,
        block: usize,
        timeout: Duration,
    ) -> Result<(StereoBuffer, sourceform_fx_sdk::stream::Timing)> {
        self.isolated_stream(input, block, timeout, None)
    }
    pub(super) fn isolated_stream(
        &self,
        input: StereoBuffer,
        block: usize,
        timeout: Duration,
        settings: Option<&serde_json::Value>,
    ) -> Result<(StereoBuffer, sourceform_fx_sdk::stream::Timing)> {
        if timeout.is_zero()
            || timeout > Duration::from_secs(60)
            || input.sample_rate().get() != fx_sdk::SAMPLE_RATE
        {
            return Err(Error::invalid(
                "FX isolation expects 44100 Hz and timeout (0, 60s]",
            ));
        }
        sourceform_fx_sdk::stream::validate_block(block).map_err(fx_sdk::host_error)?;
        let prefix = stream::prefix(settings)?;
        let mut source = self.check_source(settings.is_some())?;
        io::Seek::rewind(&mut source)?;
        let name = format!(
            "DawFX.{}.{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let sid = Sid::new(&name)?;
        let dir = std::env::temp_dir().join(name);
        fs::create_dir(&dir)?;
        let stage = Stage(dir.join("worker.exe"));
        {
            let mut file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&stage.0)?;
            io::copy(&mut source, &mut file)?;
        }
        sid.grant(&dir)?;
        sid.grant(&stage.0)?;
        let staged = Registration::register(&stage.0, &self.digest, true)?;
        let _lock = staged.check()?;
        let mut process = launch(&stage, &sid)
            .map_err(|err| Error::invalid(format!("AppContainer launch failed: {err}")))?;
        stream::exchange(&mut process, input, block, timeout, prefix)
    }
}
