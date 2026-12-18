use std::{
    fs,
    io::{self, Write},
    process::Command,
};

fn backup(path: &std::path::Path, id: u32) -> std::path::PathBuf {
    path.with_extension(format!("exe.{id}.boom-old"))
}

pub fn restart(bytes: &[u8]) -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let id = std::process::id();
    let old = backup(&exe, id);
    let tmp = exe.with_extension(format!("exe.{id}.boom-new"));
    let mut file = fs::File::create_new(&tmp)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        if old.try_exists()? {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        fs::rename(&exe, &old)?;
        if let Err(err) = fs::rename(&tmp, &exe) {
            fs::rename(&old, &exe)?;
            return Err(err);
        }
        if let Err(err) = Command::new(&exe)
            .arg(format!("--after-update={id}"))
            .spawn()
        {
            fs::rename(&exe, &tmp)?;
            fs::rename(&old, &exe)?;
            return Err(err);
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

pub fn finish() -> io::Result<()> {
    if let Some(id) = std::env::args_os().find_map(|a| {
        a.to_str()?
            .strip_prefix("--after-update=")?
            .parse::<u32>()
            .ok()
    }) {
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::{
                Foundation::{CloseHandle, WAIT_OBJECT_0},
                System::Threading::{OpenProcess, WaitForSingleObject},
            };
            let handle = OpenProcess(0x00100000, 0, id);
            if !handle.is_null() {
                let result = WaitForSingleObject(handle, 30000);
                CloseHandle(handle);
                if result != WAIT_OBJECT_0 {
                    return Err(io::ErrorKind::TimedOut.into());
                }
            }
        }
        let old = backup(&std::env::current_exe()?, id);
        for _ in 0..300 {
            match fs::remove_file(&old) {
                Ok(()) => return Ok(()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(100)),
            }
        }
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(())
}
