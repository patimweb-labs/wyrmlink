//! Starts the small program with more rights and makes sure that nobody else
//! answers in its place. Every system asks the person in a window of its own.
#[cfg(target_os = "macos")]
use anyhow::bail;
use anyhow::{Context, Result, ensure};
use std::path::Path;
use tokio::io::{AsyncRead, AsyncWrite};

pub(crate) const REFUSED: &str = "Ohne deine Erlaubnis kann kein Netzwerkadapter entstehen";
type From = Box<dyn AsyncRead + Unpin + Send>;
type To = Box<dyn AsyncWrite + Unpin + Send>;

/// The program inherits the pipes, so there is nothing to find or to guess.
#[cfg(target_os = "linux")]
pub(crate) async fn start(program: &Path) -> Result<(From, To)> {
    use std::os::unix::fs::MetadataExt;
    use std::process::Stdio;
    use tokio::process::Command;
    // Already allowed, for example inside a test network.
    let mut c = if std::fs::metadata("/proc/self")?.uid() == 0 {
        Command::new(program)
    } else {
        let mut c = Command::new("pkexec");
        c.arg("--disable-internal-agent").arg(program);
        c
    };
    let c = c.stdin(Stdio::piped()).stdout(Stdio::piped());
    let mut child = c.stderr(Stdio::null()).spawn().context(REFUSED)?;
    let to = child.stdin.take().context(REFUSED)?;
    let from = child.stdout.take().context(REFUSED)?;
    // Collects the program when it has ended. It ends by itself.
    tokio::spawn(async move { child.wait().await });
    Ok((Box::new(from), Box::new(to)))
}
/// Passes nothing on, so the program connects to a socket in a folder that only
/// this user can enter, and has to be the administrator.
#[cfg(target_os = "macos")]
pub(crate) async fn start(program: &Path) -> Result<(From, To)> {
    use std::os::unix::fs::DirBuilderExt;
    use tokio::process::Command;
    struct Folder(std::path::PathBuf);
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let folder = Folder(std::env::temp_dir().join(format!("wl-{}", random()?)));
    std::fs::DirBuilder::new().mode(0o700).create(&folder.0)?;
    let at = folder.0.join("s");
    let door = tokio::net::UnixListener::bind(&at)?;
    let mut c = if unsafe { libc::geteuid() } == 0 {
        let mut c = Command::new(program);
        c.arg(&at);
        c
    } else {
        // Paths are arguments of the script, never part of its text.
        const SCRIPT: &str = "on run {p, s}\ndo shell script (quoted form of p) & \" \" & (quoted form of s) with administrator privileges\nend run";
        let mut c = Command::new("/usr/bin/osascript");
        c.args(["-e", SCRIPT]).arg(program).arg(&at);
        c
    };
    let mut child = c.spawn().context(REFUSED)?;
    let stream = tokio::select! {
        s = door.accept() => s?.0,
        _ = child.wait() => bail!(REFUSED),
    };
    tokio::spawn(async move { child.wait().await });
    ensure!(stream.peer_cred()?.uid() == 0, REFUSED);
    let (from, to) = stream.into_split();
    Ok((Box::new(from), Box::new(to)))
}
/// The program connects to a pipe with a random name. Only the very process
/// that was started here may do that.
#[cfg(windows)]
pub(crate) async fn start(program: &Path) -> Result<(From, To)> {
    use std::os::windows::io::AsRawHandle;
    use tokio::net::windows::named_pipe::ServerOptions;
    use windows_sys::Win32::System::Pipes::GetNamedPipeClientProcessId;
    let name = format!("{PIPE}{}", random()?);
    let pipe = ServerOptions::new()
        .first_pipe_instance(true)
        .reject_remote_clients(true)
        .max_instances(1)
        .create(&name)?;
    let program = program.to_owned();
    // Returns when the person has answered.
    let started = tokio::task::spawn_blocking(move || elevated(&program, &name)).await??;
    let wait = std::time::Duration::from_secs(20);
    let connected = tokio::time::timeout(wait, pipe.connect()).await;
    connected.ok().and_then(|c| c.ok()).context(REFUSED)?;
    let mut who = 0;
    let handle = pipe.as_raw_handle();
    let known = unsafe { GetNamedPipeClientProcessId(handle as _, &mut who) } != 0;
    ensure!(known && who == started, REFUSED);
    let (from, to) = tokio::io::split(pipe);
    Ok((Box::new(from), Box::new(to)))
}
#[cfg(windows)]
fn elevated(program: &Path, pipe: &str) -> Result<u32> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::GetProcessId;
    use windows_sys::Win32::UI::Shell::{
        SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
    };
    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain([0]).collect::<Vec<u16>>();
    let (verb, file, args) = (
        wide("runas".as_ref()),
        wide(program.as_os_str()),
        // Our own name without spaces or quotes.
        wide(pipe.as_ref()),
    );
    let mut i: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    i.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    i.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
    i.lpVerb = verb.as_ptr();
    i.lpFile = file.as_ptr();
    i.lpParameters = args.as_ptr();
    // nShow stays 0: hidden.
    ensure!(unsafe { ShellExecuteExW(&mut i) } != 0, REFUSED);
    ensure!(!i.hProcess.is_null(), REFUSED);
    let id = unsafe { GetProcessId(i.hProcess) };
    unsafe { CloseHandle(i.hProcess) };
    ensure!(id != 0, REFUSED);
    Ok(id)
}
#[cfg(windows)]
const PIPE: &str = r"\\.\pipe\wyrmlink-";
#[cfg(not(target_os = "linux"))]
fn random() -> Result<String> {
    let mut b = [0; 16];
    getrandom::fill(&mut b).map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(hex::encode(b))
}
/// The other end, inside the program with the rights.
#[cfg(target_os = "linux")]
pub(crate) async fn answer(argument: Option<&str>) -> Result<(From, To)> {
    ensure!(argument.is_none(), "Kein Argument erwartet");
    Ok((Box::new(tokio::io::stdin()), Box::new(tokio::io::stdout())))
}
#[cfg(target_os = "macos")]
pub(crate) async fn answer(argument: Option<&str>) -> Result<(From, To)> {
    let at = argument.context("Nur von WyrmLink aus zu starten")?;
    let (from, to) = tokio::net::UnixStream::connect(at).await?.into_split();
    Ok((Box::new(from), Box::new(to)))
}
#[cfg(windows)]
pub(crate) async fn answer(argument: Option<&str>) -> Result<(From, To)> {
    let name = argument.context("Nur von WyrmLink aus zu starten")?;
    let rest = name.strip_prefix(PIPE).unwrap_or_default();
    let fine = rest.len() == 32 && rest.bytes().all(|b| b.is_ascii_hexdigit());
    ensure!(fine, "Nur von WyrmLink aus zu starten");
    // The other side may learn who we are, but not act in our name.
    let pipe = tokio::net::windows::named_pipe::ClientOptions::new().open(name)?;
    let (from, to) = tokio::io::split(pipe);
    Ok((Box::new(from), Box::new(to)))
}
