//! Updating the desktop app from GitHub releases.
//!
//! A release carries `pinepods-desktop.json`: the version and, per platform, the
//! package's URL and its minisign signature (the format the Tauri app's updater
//! uses, signed with the same key). Packages are checked against the key built into
//! the app before anything runs.
//!
//! - macOS: a `.app.tar.gz` replaces the running bundle, then the app starts again.
//! - Windows: the setup `.exe` runs once the app has quit.
//! - Linux: an AppImage replaces itself; a `.deb` opens in the software installer.
//!   Any other install only hears that there's a new version.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use minisign_verify::{PublicKey, Signature};
use serde::Deserialize;
use tokio::io::AsyncWriteExt as _;

/// Where the latest release's manifest lives. `PINEPODS_UPDATE_MANIFEST` points
/// elsewhere, to try an update before publishing it.
pub const MANIFEST_URL: &str = "https://github.com/madeofpendletonwool/PinePods/releases/latest/download/pinepods-desktop.json";

/// The updater's public key, the one the Tauri app checks too. A build can be made
/// to trust another key with `PINEPODS_UPDATE_PUBKEY` at compile time, for testing.
const PUBLIC_KEY: &str = match option_env!("PINEPODS_UPDATE_PUBKEY") {
    Some(key) => key,
    None => {
        "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEVDRDNENDlDMjVBRDNGNkEKUldScVA2MGxuTlRUN0xiVDVUOEgyRGFlSFJ5SXVNZ0J6eE44czdCdjhSYmtjcDdSTEVsOTVxdEQK"
    }
};

const TIMEOUT: Duration = Duration::from_secs(30);

pub fn manifest_url() -> String {
    std::env::var("PINEPODS_UPDATE_MANIFEST")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| MANIFEST_URL.to_string())
}

#[derive(Debug, Deserialize)]
struct Manifest {
    version: String,
    #[serde(default)]
    notes: Option<String>,
    platforms: HashMap<String, Asset>,
}

#[derive(Debug, Clone, Deserialize)]
struct Asset {
    url: String,
    signature: String,
}

/// How this copy was installed, which decides what an update looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A `.app` bundle on macOS.
    MacApp,
    /// The NSIS installer on Windows.
    WindowsSetup,
    /// An AppImage, replaced in place.
    AppImage,
    /// A Debian package, handed to the system installer.
    Deb,
    /// Linux, installed some way this can't update: a distribution's own package, a
    /// copied binary, an AppImage in a folder that can't be written to.
    Other,
}

/// The name of the `.deb` package.
const PACKAGE: &str = "pinepods-desktop";
const DPKG_INFO: &str = "/var/lib/dpkg/info";

impl Kind {
    /// This copy's kind, if it can be updated at all.
    pub fn current() -> Option<Self> {
        if cfg!(target_os = "macos") {
            Some(Self::MacApp)
        } else if cfg!(windows) {
            Some(Self::WindowsSetup)
        } else if cfg!(target_os = "linux") {
            static KIND: LazyLock<Kind> = LazyLock::new(|| {
                let env = |name| std::env::var_os(name).map(PathBuf::from);
                let exe = std::env::current_exe().unwrap_or_default();
                Kind::linux(&exe, env("APPIMAGE"), env("APPDIR"), Path::new(DPKG_INFO))
            });
            Some(*KIND)
        } else {
            None
        }
    }

    fn linux(
        exe: &Path,
        appimage: Option<PathBuf>,
        appdir: Option<PathBuf>,
        dpkg_info: &Path,
    ) -> Self {
        // The variables are inherited, so they may be about another AppImage that
        // started this copy.
        let ours = appdir
            .and_then(|dir| dir.canonicalize().ok())
            .is_some_and(|dir| exe.starts_with(dir));
        if let Some(file) = appimage.filter(|f| ours && f.is_file()) {
            // Replacing it takes a new file beside it.
            let writable = file
                .parent()
                .is_some_and(|dir| tempfile::tempfile_in(dir).is_ok());
            return if writable {
                Self::AppImage
            } else {
                Self::Other
            };
        }
        let installed = std::fs::read_to_string(dpkg_info.join(format!("{PACKAGE}.list")));
        if installed.is_ok_and(|files| files.lines().any(|f| Path::new(f) == exe)) {
            Self::Deb
        } else {
            Self::Other
        }
    }

    /// The manifest's key for this kind on this machine.
    fn platform_key(self, arch: &str) -> String {
        match self {
            Self::MacApp => format!("darwin-{arch}"),
            Self::WindowsSetup => format!("windows-{arch}"),
            Self::AppImage => format!("linux-{arch}-appimage"),
            Self::Deb => format!("linux-{arch}-deb"),
            Self::Other => format!("linux-{arch}"),
        }
    }

    /// Whether installing quits the app (and, where it can, starts it again).
    pub fn restarts(self) -> bool {
        !matches!(self, Self::Deb | Self::Other)
    }

    /// Whether the app can fetch and install an update itself.
    pub fn installs(self) -> bool {
        self != Self::Other
    }
}

/// A newer version than this one, ready to download.
#[derive(Debug, Clone)]
pub struct Update {
    pub version: String,
    pub notes: Option<String>,
    pub kind: Kind,
    url: String,
    signature: String,
}

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("updates aren't available for this system")]
    Unsupported,
    #[error("couldn't reach the update server: {0}")]
    Network(String),
    #[error("the update server's answer didn't make sense: {0}")]
    Manifest(String),
    #[error("the download's signature didn't match, so it was thrown away")]
    BadSignature,
    #[error("{0}")]
    Install(String),
}

pub type UpdateResult<T> = Result<T, UpdateError>;

fn client() -> UpdateResult<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(crate::identity::user_agent())
        .connect_timeout(TIMEOUT)
        .read_timeout(TIMEOUT)
        .build()
        .map_err(|e| UpdateError::Network(e.to_string()))
}

/// Asks for the latest release. `None` when this copy is up to date, or the release
/// has nothing for this platform yet.
pub async fn check(current: &str) -> UpdateResult<Option<Update>> {
    let kind = Kind::current().ok_or(UpdateError::Unsupported)?;
    let response = client()?
        .get(manifest_url())
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(|e| UpdateError::Network(e.without_url().to_string()))?;
    // A release without a desktop build yet.
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let response = response
        .error_for_status()
        .map_err(|e| UpdateError::Network(e.without_url().to_string()))?;
    let manifest: Manifest = response
        .json()
        .await
        .map_err(|e| UpdateError::Manifest(e.without_url().to_string()))?;
    pick(manifest, current, kind, std::env::consts::ARCH)
}

fn pick(manifest: Manifest, current: &str, kind: Kind, arch: &str) -> UpdateResult<Option<Update>> {
    let latest = parse_version(&manifest.version)
        .ok_or_else(|| UpdateError::Manifest(format!("bad version {:?}", manifest.version)))?;
    let current = parse_version(current)
        .ok_or_else(|| UpdateError::Manifest(format!("bad current version {current:?}")))?;
    if latest <= current {
        return Ok(None);
    }
    let key = kind.platform_key(arch);
    let mut assets = manifest.platforms.iter();
    let asset = if kind.installs() {
        manifest.platforms.get(&key)
    } else {
        assets.find(|(k, _)| k.starts_with(&key)).map(|(_, a)| a)
    };
    let Some(asset) = asset else {
        return Ok(None);
    };
    Ok(Some(Update {
        version: latest.to_string(),
        notes: manifest.notes,
        kind,
        url: asset.url.clone(),
        signature: asset.signature.clone(),
    }))
}

/// Release tags look like `0.9.3` or `v0.9.3`.
fn parse_version(text: &str) -> Option<semver::Version> {
    semver::Version::parse(text.trim().trim_start_matches('v')).ok()
}

/// The key and signature, decoded from the base64-wrapped minisign text the signer
/// writes.
fn decode_signature(signature: &str) -> UpdateResult<(PublicKey, Signature)> {
    use base64::Engine as _;
    let text = |b64: &str| {
        base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
    };
    let key = text(PUBLIC_KEY)
        .and_then(|k| PublicKey::decode(&k).ok())
        .ok_or_else(|| UpdateError::Install("the built-in update key is broken".into()))?;
    let signature = text(signature)
        .and_then(|s| Signature::decode(&s).ok())
        .ok_or(UpdateError::BadSignature)?;
    Ok((key, signature))
}

/// Downloads the update into the cache and checks its signature as it arrives.
/// `progress` gets (bytes so far, total if known). Returns the verified file.
pub async fn download(
    update: &Update,
    mut progress: impl FnMut(u64, Option<u64>),
) -> UpdateResult<PathBuf> {
    let (key, signature) = decode_signature(&update.signature)?;
    let mut verifier = key
        .verify_stream(&signature)
        .map_err(|_| UpdateError::BadSignature)?;

    let dir = crate::paths::cache_dir()
        .map(|d| d.join("updates"))
        .map_err(|e| UpdateError::Install(e.to_string()))?;
    // Only the latest update is worth keeping.
    let _ = tokio::fs::remove_dir_all(&dir).await;
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| UpdateError::Install(e.to_string()))?;
    let name = file_name(&update.url);
    let path = dir.join(&name);
    let part = dir.join(format!("{name}.part"));

    let mut response = client()?
        .get(&update.url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| UpdateError::Network(e.without_url().to_string()))?;
    let total = response.content_length();
    let mut file = tokio::fs::File::create(&part)
        .await
        .map_err(|e| UpdateError::Install(e.to_string()))?;
    let mut received = 0u64;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| UpdateError::Network(e.without_url().to_string()))?
    {
        verifier.update(&chunk);
        file.write_all(&chunk)
            .await
            .map_err(|e| UpdateError::Install(e.to_string()))?;
        received += chunk.len() as u64;
        progress(received, total);
    }
    file.flush()
        .await
        .map_err(|e| UpdateError::Install(e.to_string()))?;
    drop(file);
    if verifier.finalize().is_err() {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(UpdateError::BadSignature);
    }
    tokio::fs::rename(&part, &path)
        .await
        .map_err(|e| UpdateError::Install(e.to_string()))?;
    Ok(path)
}

/// The last path segment of `url`, made safe to use as a file name.
fn file_name(url: &str) -> String {
    let last = url
        .split(['?', '#'])
        .next()
        .unwrap_or(url)
        .rsplit('/')
        .next()
        .unwrap_or_default();
    let clean: String = last
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    if clean.trim_matches('.').is_empty() {
        "update".into()
    } else {
        clean
    }
}

/// Puts the downloaded update in place. For kinds that [`Kind::restarts`], the
/// caller quits straight after: a helper waits for this process to end, then starts
/// the new version (or the Windows installer).
pub fn install(kind: Kind, file: &Path) -> UpdateResult<()> {
    match kind {
        Kind::MacApp => install_mac(file),
        Kind::WindowsSetup => after_exit(file, &[]),
        Kind::AppImage => install_appimage(file),
        Kind::Deb => open_with_system(file),
        Kind::Other => Err(UpdateError::Unsupported),
    }
}

/// The `.app` this process runs from.
#[cfg(target_os = "macos")]
fn current_bundle() -> UpdateResult<PathBuf> {
    let exe = std::env::current_exe().map_err(|e| UpdateError::Install(e.to_string()))?;
    exe.ancestors()
        .nth(3)
        .filter(|p| p.extension().is_some_and(|e| e == "app"))
        .map(Path::to_path_buf)
        .ok_or_else(|| UpdateError::Install("PinePods isn't running from an app bundle".into()))
}

#[cfg(target_os = "macos")]
fn install_mac(archive: &Path) -> UpdateResult<()> {
    use std::process::Command;
    let bundle = current_bundle()?;
    let parent = bundle
        .parent()
        .ok_or_else(|| UpdateError::Install("no folder above the app".into()))?;
    // Unpack beside the app so the swap is a rename on the same disk.
    let staging = tempfile::Builder::new()
        .prefix(".pinepods-update")
        .tempdir_in(parent)
        .map_err(|e| UpdateError::Install(format!("can't write to {}: {e}", parent.display())))?;
    let status = Command::new("/usr/bin/tar")
        .arg("-xzf")
        .arg(archive)
        .arg("-C")
        .arg(staging.path())
        .status()
        .map_err(|e| UpdateError::Install(e.to_string()))?;
    if !status.success() {
        return Err(UpdateError::Install("couldn't unpack the update".into()));
    }
    let new_app = std::fs::read_dir(staging.path())
        .map_err(|e| UpdateError::Install(e.to_string()))?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .ok_or_else(|| UpdateError::Install("the update has no app in it".into()))?;
    let old = staging.path().join("previous.app");
    std::fs::rename(&bundle, &old).map_err(|e| UpdateError::Install(e.to_string()))?;
    if let Err(e) = std::fs::rename(&new_app, &bundle) {
        let _ = std::fs::rename(&old, &bundle);
        return Err(UpdateError::Install(e.to_string()));
    }
    // The staging folder, with the old app in it, goes when `staging` drops.
    after_exit(Path::new("/usr/bin/open"), &[bundle.as_os_str()])
}

#[cfg(not(target_os = "macos"))]
fn install_mac(_: &Path) -> UpdateResult<()> {
    Err(UpdateError::Unsupported)
}

/// The AppImage this process runs from, as its runtime reports it.
fn appimage_path() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
}

fn install_appimage(file: &Path) -> UpdateResult<()> {
    let target = appimage_path().ok_or(UpdateError::Unsupported)?;
    let dir = target
        .parent()
        .ok_or_else(|| UpdateError::Install("no folder above the AppImage".into()))?;
    let staged = dir.join(".pinepods-update.AppImage");
    std::fs::copy(file, &staged)
        .map_err(|e| UpdateError::Install(format!("can't write to {}: {e}", dir.display())))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| UpdateError::Install(e.to_string()))?;
    }
    std::fs::rename(&staged, &target).map_err(|e| UpdateError::Install(e.to_string()))?;
    after_exit(&target, &[])
}

fn open_with_system(file: &Path) -> UpdateResult<()> {
    std::process::Command::new("xdg-open")
        .arg(file)
        .spawn()
        .map(drop)
        .map_err(|e| UpdateError::Install(format!("couldn't open the installer: {e}")))
}

/// Starts `program` once this process has exited, so it doesn't meet this copy's
/// single-instance lock or files in use.
#[cfg(unix)]
fn after_exit(program: &Path, args: &[&std::ffi::OsStr]) -> UpdateResult<()> {
    use std::process::{Command, Stdio};
    let pid = std::process::id().to_string();
    Command::new("/bin/sh")
        .arg("-c")
        .arg(r#"pid=$1; shift; while kill -0 "$pid" 2>/dev/null; do sleep 0.2; done; exec "$@""#)
        .arg("pinepods-update")
        .arg(pid)
        .arg(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|e| UpdateError::Install(e.to_string()))
}

#[cfg(windows)]
fn after_exit(program: &Path, args: &[&std::ffi::OsStr]) -> UpdateResult<()> {
    use std::os::windows::process::CommandExt as _;
    use std::process::Command;
    // Without a console window; the installer waits for the app to close itself.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let pid = std::process::id();
    let mut script = format!(
        "Wait-Process -Id {pid} -ErrorAction SilentlyContinue; Start-Process -FilePath '{}'",
        program.display().to_string().replace('\'', "''")
    );
    if !args.is_empty() {
        let list: Vec<String> = args
            .iter()
            .map(|a| format!("'{}'", a.to_string_lossy().replace('\'', "''")))
            .collect();
        script.push_str(&format!(" -ArgumentList {}", list.join(",")));
    }
    Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(drop)
        .map_err(|e| UpdateError::Install(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(version: &str) -> Manifest {
        serde_json::from_value(serde_json::json!({
            "version": version,
            "notes": "https://example.com/notes",
            "platforms": {
                "darwin-aarch64": { "url": "https://example.com/PinePods.app.tar.gz", "signature": "sig" },
                "linux-x86_64-deb": { "url": "https://example.com/p.deb", "signature": "sig" }
            }
        }))
        .unwrap()
    }

    #[test]
    fn newer_versions_for_this_platform_are_offered() {
        let update = pick(manifest("v0.9.3"), "0.9.2", Kind::MacApp, "aarch64")
            .unwrap()
            .unwrap();
        assert_eq!(update.version, "0.9.3");
        assert_eq!(update.url, "https://example.com/PinePods.app.tar.gz");
        assert!(
            pick(manifest("0.9.3"), "0.9.2", Kind::Deb, "x86_64")
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn same_older_or_missing_platforms_are_not() {
        assert!(
            pick(manifest("0.9.2"), "0.9.2", Kind::MacApp, "aarch64")
                .unwrap()
                .is_none()
        );
        assert!(
            pick(manifest("0.9.1"), "0.9.2", Kind::MacApp, "aarch64")
                .unwrap()
                .is_none()
        );
        assert!(
            pick(manifest("1.0.0"), "0.9.2", Kind::MacApp, "x86_64")
                .unwrap()
                .is_none()
        );
        assert!(
            pick(manifest("1.0.0"), "0.9.2", Kind::AppImage, "x86_64")
                .unwrap()
                .is_none()
        );
        assert!(pick(manifest("latest"), "0.9.2", Kind::MacApp, "aarch64").is_err());
    }

    #[test]
    fn a_linux_install_gets_the_update_that_fits_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let info = root.join("info");
        let mount = root.join("mount");
        std::fs::create_dir_all(&info).unwrap();
        std::fs::create_dir_all(&mount).unwrap();
        let image = root.join("PinePods.AppImage");
        std::fs::write(&image, "").unwrap();
        let kind = |exe: &Path, image: Option<&PathBuf>, mount: Option<&PathBuf>| {
            Kind::linux(exe, image.cloned(), mount.cloned(), &info)
        };
        let installed = Path::new("/usr/bin/pinepods");

        // A distribution's own package, or a copied binary.
        assert_eq!(kind(installed, None, None), Kind::Other);
        std::fs::write(
            info.join("pinepods-desktop.list"),
            "/.\n/usr/bin\n/usr/bin/pinepods\n",
        )
        .unwrap();
        assert_eq!(kind(installed, None, None), Kind::Deb);
        assert_eq!(kind(Path::new("/opt/pinepods"), None, None), Kind::Other);

        let inside = mount.join("usr/bin/pinepods");
        assert_eq!(kind(&inside, Some(&image), Some(&mount)), Kind::AppImage);
        // Started by some other AppImage, which must be left alone.
        assert_eq!(kind(installed, Some(&image), Some(&mount)), Kind::Deb);
        let gone = root.join("gone.AppImage");
        assert_eq!(kind(&inside, Some(&gone), Some(&mount)), Kind::Other);
    }

    #[test]
    fn an_install_it_cannot_update_still_hears_of_a_new_version() {
        let found = pick(manifest("1.0.0"), "0.9.2", Kind::Other, "x86_64").unwrap();
        assert!(!found.unwrap().kind.installs());
        let found = pick(manifest("1.0.0"), "0.9.2", Kind::Other, "riscv64").unwrap();
        assert!(found.is_none());
        let found = pick(manifest("0.9.2"), "0.9.2", Kind::Other, "x86_64").unwrap();
        assert!(found.is_none());
    }

    #[test]
    fn file_names_come_from_the_url() {
        assert_eq!(
            file_name("https://x/releases/download/0.9.3/PinePods_0.9.3_aarch64.app.tar.gz?x=1"),
            "PinePods_0.9.3_aarch64.app.tar.gz"
        );
        assert_eq!(file_name("https://x/../"), "update");
    }

    #[test]
    fn the_built_in_key_decodes() {
        // Any well-formed signature: this checks the key, not the signature.
        let signature = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIGNhcmdvLXBhY2thZ2VyIHNlY3JldCBrZXkKUlVSSmhZVG4zOHY4Mk9xRGljOEdCVjBDUmFMV1dMTVFzUVFIbWdhSWRQQnA4UjIwL3ZuOXFCczRDT01QYWtmNURXMjdCSDV2MnZXOThCSHF0dWZjblN2aFJPUFhuTUpnc1FNPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk1ODc0MjMzCWZpbGU6cGF5bG9hZC50eHQKYTZpWkNac1RFbW5WczNQNXlrQzBvM003dHNvR2pLSDFPNHFQTGtIY3pydWpRODhEK2hCdFpRa1ZSTGZQYW1zQzgvbzI5enVzRytSakVqL1hvam1VQ1E9PQo=";
        decode_signature(signature).unwrap();
        assert!(decode_signature("bm90IGEgc2lnbmF0dXJl").is_err());
    }

    /// A signature made by `cargo packager signer sign` with a throwaway key, the
    /// same format the release workflow writes.
    #[test]
    fn signer_output_verifies() {
        use base64::Engine as _;
        let b64 = |s: &str| {
            String::from_utf8(base64::engine::general_purpose::STANDARD.decode(s).unwrap()).unwrap()
        };
        let key = PublicKey::decode(&b64("dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEQ4RkNDQkRGRTc4NDg1NDkKUldSSmhZVG4zOHY4MkprNkpjMFhITU5jZHZFUmttcWpzMVQzNmg3NlZSZ0tjZDRIRktTMHFKbGMK")).unwrap();
        let signature = Signature::decode(&b64("dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIGNhcmdvLXBhY2thZ2VyIHNlY3JldCBrZXkKUlVSSmhZVG4zOHY4Mk9xRGljOEdCVjBDUmFMV1dMTVFzUVFIbWdhSWRQQnA4UjIwL3ZuOXFCczRDT01QYWtmNURXMjdCSDV2MnZXOThCSHF0dWZjblN2aFJPUFhuTUpnc1FNPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk1ODc0MjMzCWZpbGU6cGF5bG9hZC50eHQKYTZpWkNac1RFbW5WczNQNXlrQzBvM003dHNvR2pLSDFPNHFQTGtIY3pydWpRODhEK2hCdFpRa1ZSTGZQYW1zQzgvbzI5enVzRytSakVqL1hvam1VQ1E9PQo=")).unwrap();
        let mut stream = key.verify_stream(&signature).unwrap();
        stream.update(b"pinepods update test\n");
        stream.finalize().unwrap();
        let mut tampered = key.verify_stream(&signature).unwrap();
        tampered.update(b"pinepods update test!\n");
        assert!(tampered.finalize().is_err());
    }
}
