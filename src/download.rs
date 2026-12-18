use std::process::Command;
pub(crate) fn fetch(url: &str, limit: u64) -> Result<Vec<u8>, ()> {
    let root = std::env::var_os("SystemRoot").ok_or(())?;
    let mut cmd = Command::new(std::path::PathBuf::from(root).join("System32/curl.exe"));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let out = cmd
        .args([
            "-q",
            "--fail",
            "--silent",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "12",
            "--max-time",
            "300",
            "--max-filesize",
            &limit.to_string(),
            url,
        ])
        .output()
        .map_err(|_| ())?;
    if !out.status.success() || out.stdout.len() as u64 > limit {
        return Err(());
    }
    Ok(out.stdout)
}
