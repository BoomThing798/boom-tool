use semver::Version;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::process::Command;

const FILE: &str = "Boom-Desktop-x64.exe";
const MAX: u64 = 150 * 1024 * 1024;
pub struct Package {
    pub version: Version,
    pub bytes: Vec<u8>,
}

fn fetch(url: &str, limit: u64) -> Result<Vec<u8>, ()> {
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

fn resolve(
    data: &Value,
    current: &Version,
    get: impl FnOnce(&str, u64) -> Result<Vec<u8>, ()>,
) -> Result<Option<Package>, ()> {
    if data["draft"] != false || data["prerelease"] != false {
        return Ok(None);
    }
    let tag = data["tag_name"]
        .as_str()
        .and_then(|t| t.strip_prefix('v'))
        .ok_or(())?;
    let version = Version::parse(tag).map_err(|_| ())?;
    if !version.pre.is_empty() || !version.build.is_empty() || version <= *current {
        return Ok(None);
    }
    let asset = data["assets"]
        .as_array()
        .and_then(|a| a.iter().find(|x| x["name"] == FILE))
        .ok_or(())?;
    let size = asset["size"]
        .as_u64()
        .filter(|s| (1..=MAX).contains(s))
        .ok_or(())?;
    let hash = asset["digest"]
        .as_str()
        .and_then(|s| s.strip_prefix("sha256:"))
        .ok_or(())?;
    let bytes = get(
        &format!("https://github.com/BoomThing798/boom-tool/releases/download/v{version}/{FILE}"),
        size,
    )?;
    if bytes.len() as u64 != size || format!("{:x}", Sha256::digest(&bytes)) != hash {
        return Err(());
    }
    Ok(Some(Package { version, bytes }))
}
pub fn check() -> Result<Option<Package>, ()> {
    let json = fetch(
        "https://api.github.com/repos/BoomThing798/boom-tool/releases/latest",
        1024 * 1024,
    )?;
    resolve(
        &serde_json::from_slice(&json).map_err(|_| ())?,
        &Version::parse(env!("CARGO_PKG_VERSION")).unwrap(),
        fetch,
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_new_verified_stable_assets() {
        let mut d = serde_json::json!({"draft":false,"prerelease":false,"tag_name":"v0.10.0","assets":[{"name":FILE,"size":3,"digest":format!("sha256:{:x}",Sha256::digest(b"abc"))}]});
        let v = Version::new(0, 9, 0);
        assert!(
            resolve(&d, &v, |_, _| Ok(b"abc".to_vec()))
                .unwrap()
                .is_some()
        );
        assert!(resolve(&d, &v, |_, _| Ok(b"bad".to_vec())).is_err());
        assert!(
            resolve(&d, &Version::new(0, 10, 0), |_, _| panic!())
                .unwrap()
                .is_none()
        );
        d["prerelease"] = true.into();
        assert!(resolve(&d, &v, |_, _| panic!()).unwrap().is_none());
    }
}
