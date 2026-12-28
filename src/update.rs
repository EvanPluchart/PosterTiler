//! Mises à jour, sur le modèle de Kerno (github.com/EvanPluchart/kerno, même auteur, MIT) :
//! une requête `HEAD` vers `releases/latest` au lancement puis toutes les 6 heures, sans
//! identifiant ; l'installeur téléchargé n'est lancé que si son SHA-256 est celui de
//! `SHA256SUMS` ; une copie qui ne peut pas s'installer ouvre la page de la release.
//!
//! Les programmes externes passent par [`Runner`] : les tests n'utilisent jamais le réseau.

use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest as _, Sha256};

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
/// Première vérification, une fois la fenêtre ouverte ; puis une toutes les `EVERY` d'horloge
/// murale, regardée à chaque `TICK` (les minuteries s'arrêtent quand le PC est en veille).
pub const FIRST: Duration = Duration::from_secs(3);
pub const EVERY: Duration = Duration::from_secs(6 * 3600);
pub const TICK: Duration = Duration::from_secs(60);

const LATEST_URL: &str = "https://github.com/EvanPluchart/PosterTiler/releases/latest";
const TAG_PREFIX: &str = "https://github.com/EvanPluchart/PosterTiler/releases/tag/";
const DOWNLOAD_PREFIX: &str = "https://github.com/EvanPluchart/PosterTiler/releases/download/";
const SUMS_MAX_BYTES: u64 = 64 * 1024;
const SETUP_MAX_BYTES: u64 = 512 * 1024 * 1024;
const FOLDER_PREFIX: &str = "postertiler-update-";
const PENDING: &str = "update-pending.txt";
const SETUP_LOG: &str = "update-setup.log";
const SKIPPED: &str = "skipped-version.txt";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(u32, u32, u32);

impl Version {
    /// `2026.12.1` ou `v2026.12.1` ; rien d'autre (pas de préversion).
    pub fn parse(text: &str) -> Option<Version> {
        let text = text.trim();
        let mut parts = text.strip_prefix('v').unwrap_or(text).split('.');
        let mut next = || {
            let part = parts.next()?;
            let digits = !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
            digits.then(|| part.parse::<u32>().ok()).flatten()
        };
        let version = Version(next()?, next()?, next()?);
        parts.next().is_none().then_some(version)
    }

    pub fn page(self) -> String {
        format!("{TAG_PREFIX}v{self}")
    }

    fn download_url(self, file: &str) -> String {
        format!("{DOWNLOAD_PREFIX}v{self}/{file}")
    }

    /// Même nom que dans `scripts/bundle-windows.sh`.
    fn setup_name(self) -> String {
        format!("PosterTiler-{self}-windows-x86_64-setup.exe")
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// La version nommée par la redirection de [`LATEST_URL`] ; `None` pour toute autre réponse.
fn latest_from_head(head: &str) -> Option<Version> {
    // Un proxy répond d'abord à `CONNECT` : la réponse du serveur est le dernier bloc.
    let head = head.replace("\r\n", "\n");
    let block = head.split("\n\n").filter(|b| !b.trim().is_empty()).last()?;
    let mut lines = block.lines();
    let mut status = lines.next()?.split_whitespace();
    if !status.next()?.starts_with("HTTP/") || status.next()? != "302" {
        return None;
    }
    let location = lines.find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("location")
            .then(|| value.trim())
    })?;
    Version::parse(location.strip_prefix(TAG_PREFIX)?.trim_end_matches('/'))
}

fn checksum_for(sums: &str, file: &str) -> Option<[u8; 32]> {
    let hex = sums.lines().find_map(|line| {
        let (hex, name) = line.trim().split_once(char::is_whitespace)?;
        (name.trim_start().trim_start_matches('*') == file).then_some(hex)
    })?;
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

pub trait Runner: Send + Sync {
    /// Lance `program` et attend : sa sortie standard, ou la raison de l'échec.
    fn output(&self, program: &Path, args: &[OsString]) -> Result<Vec<u8>, String>;
    /// Lance `program` sans attendre, avec ces variables définies ou retirées.
    fn start(
        &self,
        program: &Path,
        args: &[OsString],
        env: &[(String, Option<OsString>)],
    ) -> Result<(), String>;
}

pub struct System;

impl Runner for System {
    fn output(&self, program: &Path, args: &[OsString]) -> Result<Vec<u8>, String> {
        let mut command = std::process::Command::new(program);
        command.args(args).stdin(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            // CREATE_NO_WINDOW : pas de console qui clignote.
            command.creation_flags(0x0800_0000);
        }
        let output = command.output().map_err(|e| e.to_string())?;
        if output.status.success() {
            return Ok(output.stdout);
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(format!(
            "{} ({})",
            stderr.lines().next().unwrap_or("échec").trim(),
            output.status
        ))
    }

    fn start(
        &self,
        program: &Path,
        args: &[OsString],
        env: &[(String, Option<OsString>)],
    ) -> Result<(), String> {
        let mut command = std::process::Command::new(program);
        for (name, value) in env {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }
        command
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(drop)
            .map_err(|e| e.to_string())
    }
}

/// Un programme de Windows, jamais cherché dans le `PATH` ni le dossier courant.
fn system_program(name: &str) -> Result<PathBuf, String> {
    let path = Path::new(r"C:\Windows\System32").join(name);
    if path.is_file() {
        Ok(path)
    } else {
        Err(format!("{name} est introuvable"))
    }
}

fn os_args<const N: usize>(args: [&str; N]) -> Vec<OsString> {
    args.map(OsString::from).into()
}

fn check_args() -> Vec<OsString> {
    let agent = format!("PosterTiler/{CURRENT}");
    os_args([
        "--disable",
        "--silent",
        "--head",
        "--max-time",
        "10",
        "--proto",
        "=https",
        "--max-redirs",
        "0",
        "--user-agent",
        &agent,
        "--",
        LATEST_URL,
    ])
}

fn download_args(url: &str, output: &Path, max_bytes: u64) -> Vec<OsString> {
    let agent = format!("PosterTiler/{CURRENT}");
    let max_bytes = max_bytes.to_string();
    let mut args = os_args([
        "--disable",
        "--silent",
        "--show-error",
        "--fail",
        "--location",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--max-time",
        "600",
        "--max-filesize",
        &max_bytes,
        "--user-agent",
        &agent,
        "--output",
    ]);
    args.push(output.into());
    args.extend(os_args(["--", url]));
    args
}

/// La dernière version si elle est plus récente que `current` ; `Err` si on ne peut pas savoir.
pub fn check(runner: &dyn Runner, current: &str) -> Result<Option<Version>, String> {
    let head = runner.output(&system_program("curl.exe")?, &check_args())?;
    let latest = latest_from_head(&String::from_utf8_lossy(&head))
        .ok_or("GitHub n'indique aucune version")?;
    Ok(Version::parse(current)
        .filter(|current| *current < latest)
        .map(|_| latest))
}

/// Ouvre `path` et vérifie son SHA-256 à travers ce descripteur : tant qu'il vit, personne ne
/// peut modifier ni remplacer le fichier sous Windows.
fn open_checked(path: &Path, expected: [u8; 32]) -> Result<fs::File, String> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        // FILE_SHARE_READ seulement.
        options.share_mode(1);
    }
    let mut file = options.open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 16];
    loop {
        let read = file.read(&mut buffer).map_err(|e| e.to_string())?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let actual: [u8; 32] = hasher.finalize().into();
    if actual != expected {
        return Err("le téléchargement ne correspond pas à sa somme de contrôle".into());
    }
    Ok(file)
}

fn expected_sum(folder: &Path, name: &str) -> Result<[u8; 32], String> {
    let sums = fs::read_to_string(folder.join("SHA256SUMS")).map_err(|e| e.to_string())?;
    checksum_for(&sums, name).ok_or_else(|| format!("aucune somme de contrôle pour {name}"))
}

/// Comment cette copie se met à jour.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Install {
    /// Posée par l'installeur ou sortie du zip (les licences sont à côté) : l'installeur de la
    /// nouvelle version fait le travail.
    Setup(PathBuf),
    /// Un .exe seul, ou lancé en administrateur : la page de la release.
    Page,
}

fn install_target(exe: &Path) -> Install {
    let named = exe
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("postertiler.exe"));
    let licensed = exe
        .parent()
        .is_some_and(|dir| dir.join("LICENSE-MIT").is_file());
    if named && licensed {
        Install::Setup(exe.to_path_buf())
    } else {
        Install::Page
    }
}

/// Vrai seulement si `whoami /groups` donne le niveau d'intégrité Moyen : un installeur
/// téléchargé n'est jamais lancé avec des droits d'administrateur. Dans le doute, faux.
fn standard_user(groups: &str) -> bool {
    let mut levels = groups.lines().filter_map(|row| {
        let sid = row.trim().split("\",\"").nth(2)?;
        sid.starts_with("S-1-16-").then_some(sid)
    });
    levels.next() == Some("S-1-16-8192") && levels.next().is_none()
}

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Idle,
    Available(Version),
    Downloading(Version),
    Installing(Version),
    Failed(Version, String),
}

/// Le dossier local de PosterTiler et la façon de se mettre à jour.
#[derive(Clone, Debug)]
pub struct Updater {
    pub target: Install,
    data: PathBuf,
}

impl Updater {
    /// `None` quand `POSTERTILER_NO_UPDATE_CHECK` est définie : aucune requête n'est faite.
    pub fn for_this_run() -> Option<Updater> {
        if cfg!(test) || std::env::var_os("POSTERTILER_NO_UPDATE_CHECK").is_some() {
            return None;
        }
        let data = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("PosterTiler");
        let mut target = std::env::current_exe().map_or(Install::Page, |exe| install_target(&exe));
        if target != Install::Page {
            let args = os_args(["/groups", "/fo", "csv", "/nh"]);
            let groups = system_program("whoami.exe").and_then(|w| System.output(&w, &args));
            if !groups.is_ok_and(|g| standard_user(&String::from_utf8_lossy(&g))) {
                target = Install::Page;
            }
        }
        Some(Updater { target, data })
    }

    pub fn skipped(&self) -> Option<Version> {
        Version::parse(&fs::read_to_string(self.data.join(SKIPPED)).ok()?)
    }

    pub fn skip(&self, version: Version) {
        let _ = fs::create_dir_all(&self.data);
        let _ = fs::write(self.data.join(SKIPPED), version.to_string());
    }

    /// Télécharge l'installeur dans un dossier neuf et le vérifie. Un échec efface tout.
    pub fn download(&self, runner: &dyn Runner, version: Version) -> Result<PathBuf, String> {
        let curl = system_program("curl.exe")?;
        let updates = self.data.join("updates");
        fs::create_dir_all(&updates).map_err(|e| e.to_string())?;
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let folder = updates.join(format!("{FOLDER_PREFIX}{}-{stamp}", std::process::id()));
        fs::create_dir(&folder).map_err(|e| e.to_string())?;
        let result = (|| {
            let name = version.setup_name();
            let sums = version.download_url("SHA256SUMS");
            let to = folder.join("SHA256SUMS");
            runner.output(&curl, &download_args(&sums, &to, SUMS_MAX_BYTES))?;
            let expected = expected_sum(&folder, &name)?;
            let to = folder.join(&name);
            let url = version.download_url(&name);
            runner.output(&curl, &download_args(&url, &to, SETUP_MAX_BYTES))?;
            open_checked(&to, expected)?;
            Ok(to)
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(&folder);
        }
        result
    }

    /// Lance l'installeur, revérifié et tenu fermé jusqu'à son démarrage. Il attend que ce
    /// processus se termine, installe, puis relance PosterTiler : l'app doit quitter ensuite.
    pub fn install(
        &self,
        runner: &dyn Runner,
        setup: &Path,
        version: Version,
    ) -> Result<(), String> {
        let Install::Setup(exe) = &self.target else {
            return Err("cette copie ne peut pas s'installer elle-même".into());
        };
        let folder = setup.parent().ok_or("téléchargement sans dossier")?;
        let held = open_checked(setup, expected_sum(folder, &version.setup_name())?)?;
        let pending = self.data.join(PENDING);
        fs::write(&pending, format!("{version}\n{}\n", folder.display()))
            .map_err(|e| e.to_string())?;

        let mut args = os_args([
            "/VERYSILENT",
            "/SUPPRESSMSGBOXES",
            "/NORESTART",
            "/NOCLOSEAPPLICATIONS",
            "/relaunch=1",
        ]);
        args.push(format!("/pid={}", std::process::id()).into());
        for (flag, value) in [("/app=", exe), ("/LOG=", &self.data.join(SETUP_LOG))] {
            let mut arg = OsString::from(flag);
            arg.push(value);
            args.push(arg);
        }
        // L'installeur se décompresse dans TEMP : le dossier du téléchargement, plutôt qu'un
        // %TEMP% partagé. packaging/postertiler.iss remet ensuite les valeurs de l'utilisateur.
        let mut env = vec![("POSTERTILER_SETUP_ENV".to_string(), Some("1".into()))];
        for name in ["TEMP", "TMP"] {
            env.push((name.into(), Some(folder.into())));
            env.push((format!("POSTERTILER_SETUP_{name}"), std::env::var_os(name)));
        }
        let started = runner.start(setup, &args, &env);
        if started.is_err() {
            let _ = fs::remove_file(&pending);
        }
        drop(held);
        started
    }

    /// Au démarrage : efface les téléchargements passés ; dit si la dernière mise à jour n'a
    /// pas abouti.
    pub fn after_install(&self, current: &str) -> Option<(Version, String)> {
        let updates = self.data.join("updates");
        let day = Duration::from_secs(24 * 3600);
        for entry in fs::read_dir(&updates).into_iter().flatten().flatten() {
            let ours = entry
                .file_name()
                .to_string_lossy()
                .starts_with(FOLDER_PREFIX);
            // Un dossier récent peut servir à un autre PosterTiler ouvert.
            let old = entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|t| t.elapsed().is_ok_and(|age| age > day));
            if ours && old {
                let _ = fs::remove_dir_all(entry.path());
            }
        }

        let pending = self.data.join(PENDING);
        let note = fs::read_to_string(&pending).ok()?;
        let _ = fs::remove_file(&pending);
        let mut lines = note.lines();
        let version = Version::parse(lines.next()?)?;
        if let Some(folder) = lines.next().map(PathBuf::from)
            && folder.parent() == Some(&updates)
        {
            let _ = fs::remove_dir_all(&folder);
        }
        (Version::parse(current)? < version).then(|| {
            let log = self.data.join(SETUP_LOG);
            let why = format!("l'installeur s'est arrêté, détails dans {}", log.display());
            (version, why)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TAG: &str = "https://github.com/EvanPluchart/PosterTiler/releases/tag/v2026.12.2";

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    #[test]
    fn versions() {
        assert!(v("v2026.12.10") > v("2026.12.9"));
        assert!(v("2027.1.1") > v("2026.12.9"));
        for bad in ["", "v", "1.2", "1.2.3.4", "1.2.3-beta", "1.x.3", "1..3"] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn only_our_release_redirect_is_read() {
        let head = |status: &str, to: &str| format!("HTTP/2 {status}\r\nLocation: {to}\r\n\r\n");
        assert_eq!(latest_from_head(&head("302", TAG)), Some(v("2026.12.2")));
        let proxied = format!("HTTP/1.1 200 OK\r\n\r\n{}", head("302", TAG));
        assert_eq!(latest_from_head(&proxied), Some(v("2026.12.2")));
        for (status, to) in [
            ("200", TAG),
            (
                "302",
                "https://github.com/EvanPluchart/PosterTiler/releases",
            ),
            (
                "302",
                "https://evil.example/PosterTiler/releases/tag/v9999.1.1",
            ),
            (
                "302",
                "https://github.com/EvanPluchart/kerno/releases/tag/v9999.1.1",
            ),
        ] {
            assert_eq!(latest_from_head(&head(status, to)), None, "{status} {to}");
        }
        assert_eq!(latest_from_head(""), None);
    }

    #[test]
    fn integrity_level() {
        let row = |sid: &str| format!("\"g\",\"Label\",\"{sid}\",\"\"\r\n");
        assert!(standard_user(&row("S-1-16-8192")));
        assert!(!standard_user(&row("S-1-16-12288")));
        assert!(!standard_user(""));
    }

    /// Joue curl (écrit les fichiers demandés) et retient ce qui est lancé.
    struct Fake {
        sums: String,
        setup: Vec<u8>,
        started: std::sync::Mutex<Vec<(PathBuf, Vec<OsString>)>>,
    }

    impl Runner for Fake {
        fn output(&self, _: &Path, args: &[OsString]) -> Result<Vec<u8>, String> {
            let Some(at) = args.iter().position(|a| a == "--output") else {
                return Ok(format!("HTTP/2 302\r\nlocation: {TAG}\r\n\r\n").into_bytes());
            };
            let to = PathBuf::from(&args[at + 1]);
            let sums = to.ends_with("SHA256SUMS");
            let bytes = if sums {
                self.sums.as_bytes()
            } else {
                &self.setup
            };
            fs::write(to, bytes).unwrap();
            Ok(Vec::new())
        }

        fn start(
            &self,
            program: &Path,
            args: &[OsString],
            _: &[(String, Option<OsString>)],
        ) -> Result<(), String> {
            let call = (program.to_path_buf(), args.to_vec());
            self.started.lock().unwrap().push(call);
            Ok(())
        }
    }

    fn fake(content: &[u8], served: &[u8]) -> Fake {
        let hex: String = Sha256::digest(content)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        Fake {
            sums: format!("{hex}  {}\n", v("2026.12.2").setup_name()),
            setup: served.to_vec(),
            started: Default::default(),
        }
    }

    fn updater(name: &str) -> Updater {
        let id = std::process::id();
        let data = std::env::temp_dir().join(format!("postertiler-test-{name}-{id}"));
        let _ = fs::remove_dir_all(&data);
        fs::create_dir_all(&data).unwrap();
        let target = Install::Setup(data.join("postertiler.exe"));
        Updater { target, data }
    }

    #[test]
    fn offers_only_newer_versions() {
        let runner = fake(b"", b"");
        assert_eq!(check(&runner, "2026.12.1"), Ok(Some(v("2026.12.2"))));
        assert_eq!(check(&runner, "2026.12.2"), Ok(None));
        assert_eq!(check(&runner, "2027.1.1"), Ok(None));
    }

    #[test]
    fn a_checked_setup_is_started_then_cleaned_up() {
        let (runner, updater) = (fake(b"setup", b"setup"), updater("ok"));
        let version = v("2026.12.2");
        let setup = updater.download(&runner, version).unwrap();
        updater.install(&runner, &setup, version).unwrap();
        let started = runner.started.lock().unwrap();
        assert_eq!(started[0].0, setup);
        assert!(started[0].1.contains(&"/relaunch=1".into()));

        // Toujours l'ancienne version au démarrage suivant : on le dit une fois.
        assert_eq!(updater.after_install("2026.12.1").unwrap().0, version);
        assert!(!setup.exists());
        assert_eq!(updater.after_install("2026.12.1"), None);
        fs::remove_dir_all(&updater.data).unwrap();
    }

    #[test]
    fn a_wrong_checksum_is_deleted_and_a_later_change_is_refused() {
        let updater = updater("bad");
        let version = v("2026.12.2");
        assert!(
            updater
                .download(&fake(b"setup", b"other"), version)
                .is_err()
        );
        let left = fs::read_dir(updater.data.join("updates")).unwrap().count();
        assert_eq!(left, 0);

        let runner = fake(b"setup", b"setup");
        let setup = updater.download(&runner, version).unwrap();
        fs::write(&setup, b"swapped").unwrap();
        assert!(updater.install(&runner, &setup, version).is_err());
        assert!(runner.started.lock().unwrap().is_empty());
        fs::remove_dir_all(&updater.data).unwrap();
    }

    #[test]
    fn a_skipped_version_is_remembered() {
        let updater = updater("skip");
        assert_eq!(updater.skipped(), None);
        updater.skip(v("2026.12.2"));
        assert_eq!(updater.skipped(), Some(v("2026.12.2")));
        fs::remove_dir_all(&updater.data).unwrap();
    }
}
