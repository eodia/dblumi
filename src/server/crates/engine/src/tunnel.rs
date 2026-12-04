//! SSH tunnels: a connection whose database is only reachable from a bastion
//! is reached through `ssh -N -L 127.0.0.1:<local>:<db host>:<db port>`, run
//! with the system OpenSSH client (`DBLUMI_SSH_BIN`). The driver then connects
//! to the local end; the tunnel lives as long as the pool (see the manager).
//!
//! Secrets never appear on a command line: a password or a key passphrase is
//! handed to ssh through `SSH_ASKPASS`, which points at the dblumi-server
//! binary itself (it prints `DBLUMI_ASKPASS_SECRET` and exits), and a private
//! key is written to a file only the server account can read, deleted as soon
//! as the tunnel is up (or has failed).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use dblumi_driver::{ConnectContext, DbDriver, DriverError, DriverResult, PoolOptions, SshAuth, SshTunnel};
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};

/// The environment variable the askpass mode of dblumi-server prints.
pub const ASKPASS_ENV: &str = "DBLUMI_ASKPASS_SECRET";

/// How long ssh may take to connect, authenticate and listen.
const READY_TIMEOUT: Duration = Duration::from_secs(15);

static SSH_BIN: OnceLock<String> = OnceLock::new();

/// Records `DBLUMI_SSH_BIN` (the first configuration wins: there is one per process).
pub fn configure(ssh_bin: &str) {
    let _ = SSH_BIN.set(ssh_bin.to_string());
}

fn ssh_bin() -> &'static str {
    SSH_BIN.get().map(String::as_str).unwrap_or("ssh")
}

/// Whether a connection of this driver/host can go through a tunnel: not a
/// file (SQLite), not a cloud endpoint (Snowflake), not a MongoDB URI (whose
/// hosts come from the URI or DNS seed lists).
pub fn supports_ssh(driver: DbDriver, host: Option<&str>) -> bool {
    match driver {
        DbDriver::Sqlite | DbDriver::Snowflake | DbDriver::Http => false,
        DbDriver::Mongodb => !crate::catalog::is_mongo_uri(host),
        _ => true,
    }
}

/// The port a driver uses when none is set.
pub fn default_port(driver: DbDriver) -> u16 {
    match driver {
        DbDriver::Postgresql => 5432,
        DbDriver::Mysql => 3306,
        DbDriver::Oracle => 1521,
        DbDriver::Mssql => 1433,
        DbDriver::Trino => 8080,
        DbDriver::Mongodb => 27017,
        DbDriver::Redis => 6379,
        DbDriver::Sqlite | DbDriver::Snowflake | DbDriver::Http => 0,
    }
}

/// A host or user name safe to hand to ssh: no white space or control
/// character, never starting with `-` (it would be read as an option).
pub fn is_safe_name(s: &str) -> bool {
    !s.is_empty() && !s.starts_with('-') && !s.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// The database end of the tunnel, as the ssh server must reach it. A SQL
/// Server instance name (`srv\SQLEXPRESS`) cannot be resolved through a tunnel
/// (SQL Browser is UDP): the server and the port are used.
pub fn target_of(opts: &PoolOptions) -> DriverResult<(String, u16)> {
    let raw = opts.host.as_deref().unwrap_or("").trim();
    let host = if opts.driver == DbDriver::Mssql { raw.split('\\').next().unwrap_or("") } else { raw };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if !is_safe_name(host) {
        return Err(DriverError::new("Tunnel SSH : hôte de la base invalide."));
    }
    let port = match opts.port {
        Some(p) if p > 0 => u16::try_from(p).map_err(|_| DriverError::new("Tunnel SSH : port de la base invalide."))?,
        _ => default_port(opts.driver),
    };
    Ok((host.to_string(), port))
}

/// `-o Key=value`, quoted when the value holds a space (ssh splits `-o` values).
fn path_option(key: &str, path: &Path) -> String {
    let p = path.to_string_lossy().replace('\\', "/");
    if p.contains(' ') {
        format!("{key}=\"{p}\"")
    } else {
        format!("{key}={p}")
    }
}

/// The ssh command line (without the program).
pub fn build_args(
    ssh: &SshTunnel,
    target_host: &str,
    target_port: u16,
    local_port: u16,
    known_hosts: &Path,
    key_file: Option<&Path>,
) -> Vec<String> {
    let target = if target_host.contains(':') { format!("[{target_host}]") } else { target_host.to_string() };
    let mut args: Vec<String> = vec![
        "-N".into(),
        "-F".into(),
        "none".into(),
        "-L".into(),
        format!("127.0.0.1:{local_port}:{target}:{target_port}"),
        "-p".into(),
        ssh.port.to_string(),
        "-l".into(),
        ssh.user.clone(),
    ];
    let mut opt = |o: String| {
        args.push("-o".into());
        args.push(o);
    };
    opt("ExitOnForwardFailure=yes".into());
    opt("ServerAliveInterval=30".into());
    opt("ServerAliveCountMax=3".into());
    opt("ConnectTimeout=10".into());
    opt("StrictHostKeyChecking=accept-new".into());
    opt(path_option("UserKnownHostsFile", known_hosts));
    opt("NumberOfPasswordPrompts=1".into());
    match &ssh.auth {
        SshAuth::Password(_) => {
            opt("BatchMode=no".into());
            opt("PreferredAuthentications=password,keyboard-interactive".into());
            opt("PubkeyAuthentication=no".into());
        }
        SshAuth::Key { passphrase, .. } => {
            let batch = if passphrase.as_deref().is_some_and(|p| !p.is_empty()) { "no" } else { "yes" };
            opt(format!("BatchMode={batch}"));
            opt("PreferredAuthentications=publickey".into());
            opt("IdentitiesOnly=yes".into());
        }
    }
    if let Some(key) = key_file {
        args.push("-i".into());
        args.push(key.to_string_lossy().to_string());
    }
    args.push("--".into());
    args.push(ssh.host.clone());
    args
}

/// The secret ssh asks for through askpass, if any.
fn askpass_secret(auth: &SshAuth) -> Option<&str> {
    match auth {
        SshAuth::Password(p) => Some(p.as_str()),
        SshAuth::Key { passphrase, .. } => passphrase.as_deref().filter(|p| !p.is_empty()),
    }
}

/// What ssh wrote on stderr, as one readable line: noise (known_hosts notices,
/// banners of a closed connection) left out, the `ssh: ` prefix removed.
pub fn clean_stderr(stderr: &str) -> String {
    let lines: Vec<String> = stderr
        .lines()
        .map(|l| l.trim().trim_start_matches("ssh: ").trim().to_string())
        .filter(|l| !l.is_empty())
        .filter(|l| !l.starts_with("Warning: Permanently added") && !l.starts_with("Pseudo-terminal"))
        .collect();
    let start = lines.len().saturating_sub(3);
    lines[start..].join(" — ")
}

fn tunnel_error(detail: &str) -> DriverError {
    DriverError::new(format!("Tunnel SSH : {detail}")).with_code("SSH_TUNNEL")
}

/// The private key, on disk for the time ssh reads it.
struct KeyFile(PathBuf);

impl Drop for KeyFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Where the tunnels keep their files: `ssh/` next to the catalog.
fn ssh_dir(ctx: &ConnectContext) -> PathBuf {
    let parent = Path::new(&ctx.database_path).parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let dir = parent.join("ssh");
    std::path::absolute(&dir).unwrap_or(dir)
}

fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// OpenSSH wants LF line ends and a final newline.
pub fn normalize_key(key: &str) -> String {
    let mut k = key.replace("\r\n", "\n").replace('\r', "\n").trim().to_string();
    k.push('\n');
    k
}

async fn write_key_file(dir: &Path, key: &str) -> DriverResult<KeyFile> {
    let path = dir.join(format!("key-{}", uuid::Uuid::new_v4()));
    let file = KeyFile(path.clone());
    let content = normalize_key(key);
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?;
        f.write_all(content.as_bytes())?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(&path, content.as_bytes())?;
        restrict_to_current_user(&path).await?;
    }
    Ok(file)
}

/// Windows OpenSSH refuses a key others may read: only the server account
/// keeps access (`icacls /inheritance:r /grant:r *<SID>:F`).
#[cfg(not(unix))]
async fn restrict_to_current_user(path: &Path) -> DriverResult<()> {
    let out = Command::new("whoami").args(["/user", "/fo", "csv", "/nh"]).output().await?;
    let line = String::from_utf8_lossy(&out.stdout);
    let sid = line.trim().rsplit(',').next().unwrap_or("").trim_matches('"').to_string();
    if !sid.starts_with("S-") {
        return Err(tunnel_error("impossible de protéger le fichier de la clé privée."));
    }
    let status = Command::new("icacls")
        .arg(path)
        .args(["/inheritance:r", "/grant:r"])
        .arg(format!("*{sid}:F"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await?;
    if !status.success() {
        return Err(tunnel_error("impossible de protéger le fichier de la clé privée."));
    }
    Ok(())
}

/// A free local port (the OS picks it; ssh binds it right after).
fn free_port() -> DriverResult<u16> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    Ok(listener.local_addr()?.port())
}

/// A running `ssh -L`: killed when dropped.
pub struct Tunnel {
    child: Child,
    pub local_port: u16,
}

impl Tunnel {
    /// False once ssh has exited (network loss, server restart…).
    pub fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

impl std::fmt::Debug for Tunnel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tunnel").field("local_port", &self.local_port).finish()
    }
}

/// Opens the tunnel of `opts` (which must have `ssh`) and returns it with the
/// options the driver connects with: `127.0.0.1:<local port>`, no `ssh`.
pub async fn open(opts: &PoolOptions, ctx: &ConnectContext) -> DriverResult<(Tunnel, PoolOptions)> {
    open_with(opts, ctx, ssh_bin()).await
}

async fn open_with(opts: &PoolOptions, ctx: &ConnectContext, bin: &str) -> DriverResult<(Tunnel, PoolOptions)> {
    let ssh = opts.ssh.as_ref().ok_or_else(|| tunnel_error("aucun tunnel configuré."))?;
    if !supports_ssh(opts.driver, opts.host.as_deref()) {
        return Err(tunnel_error(&format!("non disponible pour {}.", opts.driver.label())));
    }
    if !is_safe_name(&ssh.host) || !is_safe_name(&ssh.user) {
        return Err(tunnel_error("hôte ou utilisateur SSH invalide."));
    }
    let (target_host, target_port) = target_of(opts)?;
    let dir = ssh_dir(ctx);
    create_private_dir(&dir).map_err(|e| tunnel_error(&format!("dossier {} inaccessible ({e}).", dir.display())))?;
    let key_file = match &ssh.auth {
        SshAuth::Key { private_key, .. } => Some(write_key_file(&dir, private_key).await?),
        SshAuth::Password(_) => None,
    };
    let local_port = free_port()?;
    let args = build_args(ssh, &target_host, target_port, local_port, &dir.join("known_hosts"), key_file.as_ref().map(|k| k.0.as_path()));

    let mut cmd = Command::new(bin);
    cmd.args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).kill_on_drop(true);
    match askpass_secret(&ssh.auth) {
        Some(secret) => {
            let exe = std::env::current_exe().map_err(|e| tunnel_error(&e.to_string()))?;
            cmd.env("SSH_ASKPASS", exe).env("SSH_ASKPASS_REQUIRE", "force").env(ASKPASS_ENV, secret);
            if std::env::var_os("DISPLAY").is_none() {
                cmd.env("DISPLAY", ":0");
            }
        }
        None => {
            cmd.env_remove("SSH_ASKPASS").env("SSH_ASKPASS_REQUIRE", "never").env_remove(ASKPASS_ENV);
        }
    }
    let mut child = cmd.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => tunnel_error(&format!(
            "client ssh introuvable (« {} »). Installez OpenSSH ou réglez DBLUMI_SSH_BIN.",
            bin
        )),
        _ => tunnel_error(&e.to_string()),
    })?;

    let stderr = Arc::new(Mutex::new(String::new()));
    let reader = child.stderr.take().map(|mut pipe| {
        let buf = stderr.clone();
        tokio::spawn(async move {
            let mut chunk = [0u8; 1024];
            while let Ok(n) = pipe.read(&mut chunk).await {
                if n == 0 {
                    break;
                }
                let mut b = buf.lock().unwrap_or_else(|p| p.into_inner());
                if b.len() < 16 * 1024 {
                    b.push_str(&String::from_utf8_lossy(&chunk[..n]));
                }
            }
        })
    });

    let start = Instant::now();
    let outcome = loop {
        if let Ok(Some(status)) = child.try_wait() {
            if let Some(reader) = reader {
                let _ = tokio::time::timeout(Duration::from_secs(1), reader).await;
            }
            let text = clean_stderr(&stderr.lock().unwrap_or_else(|p| p.into_inner()));
            break Err(if text.is_empty() {
                tunnel_error(&format!("ssh s'est arrêté ({status})."))
            } else {
                tunnel_error(&text)
            });
        }
        let probe = tokio::time::timeout(Duration::from_millis(500), tokio::net::TcpStream::connect(("127.0.0.1", local_port))).await;
        if matches!(probe, Ok(Ok(_))) {
            break Ok(());
        }
        if start.elapsed() > READY_TIMEOUT {
            break Err(tunnel_error(&format!("pas de réponse de {} après {} s.", ssh.host, READY_TIMEOUT.as_secs())));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    // ssh has read the key by now (or given up): it no longer needs the file.
    drop(key_file);
    outcome?;
    log::info!("SSH tunnel up: 127.0.0.1:{local_port} -> {}@{}:{} -> {target_host}:{target_port}", ssh.user, ssh.host, ssh.port);

    let mut local = opts.clone();
    local.host = Some("127.0.0.1".into());
    local.port = Some(i64::from(local_port));
    local.ssh = None;
    Ok((Tunnel { child, local_port }, local))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tunnel(auth: SshAuth) -> SshTunnel {
        SshTunnel { host: "bastion.example.com".into(), port: 2222, user: "deploy".into(), auth }
    }

    #[test]
    fn password_args_never_carry_the_secret() {
        let t = tunnel(SshAuth::Password("s3cret!".into()));
        let args = build_args(&t, "db.internal", 5432, 40000, Path::new("/data/ssh/known_hosts"), None);
        assert!(args.iter().all(|a| !a.contains("s3cret")));
        let line = args.join(" ");
        assert!(line.starts_with("-N -F none -L 127.0.0.1:40000:db.internal:5432 -p 2222 -l deploy"), "{line}");
        assert!(line.contains("-o StrictHostKeyChecking=accept-new"));
        assert!(line.contains("-o UserKnownHostsFile=/data/ssh/known_hosts"));
        assert!(line.contains("-o PubkeyAuthentication=no"));
        assert!(line.contains("-o BatchMode=no"));
        assert!(line.ends_with("-- bastion.example.com"));
        assert_eq!(askpass_secret(&t.auth), Some("s3cret!"));
    }

    #[test]
    fn key_args_use_the_key_file_only() {
        let t = tunnel(SshAuth::Key { private_key: "PRIVATE".into(), passphrase: None });
        let args = build_args(&t, "::1", 3306, 40001, Path::new("C:\\dblumi data\\ssh\\known_hosts"), Some(Path::new("/k/key-1")));
        let line = args.join(" ");
        assert!(line.contains("-L 127.0.0.1:40001:[::1]:3306"));
        assert!(line.contains("-o UserKnownHostsFile=\"C:/dblumi data/ssh/known_hosts\""));
        assert!(line.contains("-o IdentitiesOnly=yes -i /k/key-1 -- bastion.example.com"));
        assert!(line.contains("-o BatchMode=yes"));
        assert!(!line.contains("PRIVATE"));
        assert_eq!(askpass_secret(&t.auth), None);
        let with_pass = SshAuth::Key { private_key: "K".into(), passphrase: Some("pp".into()) };
        assert_eq!(askpass_secret(&with_pass), Some("pp"));
        assert!(build_args(&tunnel(with_pass), "h", 1, 2, Path::new("k"), None).contains(&"BatchMode=no".to_string()));
    }

    #[test]
    fn stderr_is_cleaned() {
        let raw = "Warning: Permanently added 'bastion' (ED25519) to the list of known hosts.\r\n\
                   deploy@bastion: Permission denied (password).\r\n";
        assert_eq!(clean_stderr(raw), "deploy@bastion: Permission denied (password).");
        assert_eq!(clean_stderr("ssh: connect to host h port 22: Connection refused\n"), "connect to host h port 22: Connection refused");
        assert_eq!(clean_stderr("\n  \n"), "");
    }

    #[test]
    fn names_and_targets_are_checked() {
        assert!(is_safe_name("db-1.example.com"));
        assert!(!is_safe_name("-oProxyCommand=calc"));
        assert!(!is_safe_name("a b"));
        assert!(!is_safe_name(""));
        let mut o = PoolOptions::new(DbDriver::Mssql);
        o.host = Some("srv\\SQLEXPRESS".into());
        assert_eq!(target_of(&o).unwrap(), ("srv".to_string(), 1433));
        o.driver = DbDriver::Postgresql;
        o.host = Some("[fe80::1]".into());
        o.port = Some(6543);
        assert_eq!(target_of(&o).unwrap(), ("fe80::1".to_string(), 6543));
        o.port = Some(70000);
        assert!(target_of(&o).is_err());
        assert!(!supports_ssh(DbDriver::Sqlite, None));
        assert!(!supports_ssh(DbDriver::Snowflake, Some("acct")));
        assert!(!supports_ssh(DbDriver::Mongodb, Some("mongodb+srv://c.example.net")));
        assert!(supports_ssh(DbDriver::Mongodb, Some("mongo.local")));
        assert_eq!(normalize_key("A\r\nB\r\n\r\n"), "A\nB\n");
    }

    #[tokio::test]
    async fn a_missing_ssh_client_is_reported() {
        let dir = crate::tests::scratch_dir("tunnel");
        let ctx = ConnectContext { database_path: dir.join("dblumi.db").to_string_lossy().to_string(), sqlite_allowed_dir: None };
        let mut o = PoolOptions::new(DbDriver::Postgresql);
        o.host = Some("db".into());
        o.port = Some(5432);
        o.ssh = Some(tunnel(SshAuth::Password("x".into())));
        let err = open_with(&o, &ctx, "dblumi-no-such-ssh-binary").await.unwrap_err();
        assert!(err.message.starts_with("Tunnel SSH : client ssh introuvable"), "{}", err.message);
        crate::tests::remove_scratch_dir(&dir).await;
    }

    /// With the system OpenSSH client (skipped without one): ssh's own error comes back.
    #[tokio::test]
    async fn ssh_errors_are_reported() {
        if std::process::Command::new("ssh").arg("-V").output().is_err() {
            return;
        }
        let dir = crate::tests::scratch_dir("tunnel-ssh");
        let ctx = ConnectContext { database_path: dir.join("dblumi.db").to_string_lossy().to_string(), sqlite_allowed_dir: None };
        let mut o = PoolOptions::new(DbDriver::Postgresql);
        o.host = Some("db".into());
        o.port = Some(5432);
        o.ssh = Some(SshTunnel { host: "127.0.0.1".into(), port: 1, user: "nobody".into(), auth: SshAuth::Password("x".into()) });
        let err = open_with(&o, &ctx, "ssh").await.unwrap_err();
        assert!(err.message.starts_with("Tunnel SSH : "), "{}", err.message);
        assert!(err.message.to_lowercase().contains("refused"), "{}", err.message);
        crate::tests::remove_scratch_dir(&dir).await;
    }
}
