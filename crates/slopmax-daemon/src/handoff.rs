//! Moving the proxy to another slopmax binary, such as an update, without
//! refusing or cutting off a connection.
//!
//! The running daemon starts the new binary with its listening socket and
//! its home's lock, and waits for it to say it is ready. Then it stops
//! taking connections and finishes the requests it has, streams and
//! Codex's turns included, while the new one takes every connection from
//! then on: the socket never closes, so agents never see the move.
//!
//! What supervises the proxy has to keep seeing it run. systemd is told
//! the new process is the service's main one (`MAINPID=`), and has it as
//! its own child, as it stops only those gracefully. launchd can't
//! be told, but it keeps the socket ([`crate::supervisor`]): once drained,
//! the process it started exits for it to start the service's binary
//! again, and that one, taking launchd's socket, has the process the proxy
//! was handed to make way ([`make_way`]): save the state, let go of the
//! home, and drain in turn. Anything else (`slopmaxw.exe`, a terminal)
//! watches the process it started, so that one stays: once drained it
//! waits for the new process, passes on the signals it gets, and exits as
//! the new one does.
//!
//! Windows has no way to hand a socket to a child that slopmax uses, so a
//! move there is a restart: `slopmaxw.exe` starts the binary again at once.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use anyhow::{Context, Result, bail};

use crate::log;
use crate::proxy::App;
use crate::update::install::{self, FileId, Install};
use crate::update::{self, Version};

/// What a handing-off daemon sets for the new one:
/// `<parent pid>:<listener fd>:<lock fd>:<ready fd>`. The parent is the
/// handing-off daemon, or systemd ([`systemd`]).
#[cfg(unix)]
const ENV: &str = "SLOPMAX_HANDOFF";
/// Set for the new daemon when the socket handed over is launchd's.
#[cfg(unix)]
const LAUNCHD_ENV: &str = "SLOPMAX_HANDOFF_LAUNCHD";
/// How long the new binary has to start and say it is ready.
#[cfg(unix)]
const READY_WAIT: Duration = Duration::from_secs(30);
/// How long the new process waits, in milliseconds, for systemd to adopt it.
#[cfg(unix)]
const ADOPTION_TRIES: u32 = 2000;
/// How long the old daemon lets its requests run once the new one serves:
/// long enough for any answer an agent waits for.
pub const DRAIN: Duration = Duration::from_secs(30 * 60);

/// What a handing-off daemon passed this one.
pub struct Inherited {
    pub listener: std::net::TcpListener,
    pub lock: std::fs::File,
    ready: std::fs::File,
    /// The socket is launchd's ([`crate::supervisor::keep_nonblocking`]).
    pub launchd: bool,
}

impl Inherited {
    /// What the parent handed this process, if it is a daemon handing off.
    /// The variable names the parent's pid, so a process that only
    /// inherited the environment further down takes nothing.
    #[cfg(unix)]
    #[allow(unsafe_code)]
    pub fn take() -> Option<Self> {
        use std::os::fd::FromRawFd;
        let value = std::env::var(ENV).ok()?;
        let fields: Vec<i32> = value.split(':').filter_map(|f| f.parse().ok()).collect();
        let &[parent, listener, lock, ready] = fields.as_slice() else {
            return None;
        };
        // SAFETY: getppid has no preconditions.
        if parent != unsafe { libc::getppid() } {
            return None;
        }
        for fd in [listener, lock, ready] {
            // SAFETY: fcntl on any number is safe; an fd that is not open
            // fails with EBADF. Marked close-on-exec again, so they do not
            // leak into what this process starts.
            if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
                log::warn!("{ENV} names fd {fd}, which is not open; starting afresh");
                return None;
            }
        }
        // SAFETY: each fd is open, was handed to this process alone, and is
        // owned from here on by exactly one value.
        let (listener, lock, ready) = unsafe {
            (
                std::net::TcpListener::from_raw_fd(listener),
                std::fs::File::from_raw_fd(lock),
                std::fs::File::from_raw_fd(ready),
            )
        };
        Some(Self {
            listener,
            lock,
            ready,
            launchd: std::env::var_os(LAUNCHD_ENV).is_some_and(|v| v == "1"),
        })
    }

    #[cfg(not(unix))]
    pub fn take() -> Option<Self> {
        None
    }

    /// Tells the old daemon this one serves: it stops taking connections.
    pub fn ready(self) -> (std::net::TcpListener, std::fs::File, Ready) {
        if self.launchd
            && let Ok(copy) = self.listener.try_clone()
        {
            crate::supervisor::keep_nonblocking(copy);
        }
        (self.listener, self.lock, Ready(self.ready))
    }
}

/// The old daemon's line, written once this one takes connections.
pub struct Ready(std::fs::File);

impl Ready {
    pub fn tell(mut self) {
        if let Err(e) = std::io::Write::write_all(&mut self.0, b"r") {
            log::warn!("telling the old proxy this one is ready: {e}");
        }
    }
}

/// The descriptors a handoff passes on: the listener and the lock, while
/// this daemon holds them.
#[derive(Debug, Clone, Copy)]
pub struct Handles {
    #[cfg(unix)]
    pub listener: std::os::fd::RawFd,
    #[cfg(unix)]
    pub lock: std::os::fd::RawFd,
}

/// The binary this daemon runs, to notice when its install has a newer one.
#[derive(Debug)]
pub struct Running {
    pub path: PathBuf,
    id: Option<FileId>,
    install: Install,
}

impl Running {
    /// The command that updates the install this binary came from.
    pub fn update_command(&self) -> String {
        self.install
            .update_command()
            .unwrap_or_else(|| "slopmax update".to_owned())
    }

    pub fn now() -> Option<Self> {
        let path = std::env::current_exe().ok()?.canonicalize().ok()?;
        Some(Self {
            id: FileId::of(&path),
            install: Install::of(&path),
            path,
        })
    }
}

/// Hands the proxy to the slopmax at `exe`, which must answer `--version`;
/// with `newer`, only to a version newer than this one. Returns once the
/// new process serves; this one then drains and stops. On failure this one
/// carries on as before.
pub async fn hand_off(app: &Arc<App>, exe: &Path, newer: bool) -> Result<()> {
    if app.handing_off.swap(true, Ordering::SeqCst) {
        bail!("the proxy is already moving to another binary");
    }
    let result = attempt(app, exe, newer).await;
    if let Err(e) = &result {
        log::warn!("not moving to {}: {e:#}", exe.display());
        app.frozen.store(false, Ordering::SeqCst);
        app.handing_off.store(false, Ordering::SeqCst);
    }
    result
}

async fn attempt(app: &Arc<App>, exe: &Path, newer: bool) -> Result<()> {
    let target = exe.to_path_buf();
    let version = crate::blocking::run(move || update::binary_version(&target))
        .await
        .with_context(|| format!("{} is not a slopmax that runs here", exe.display()))?;
    if newer && version <= Version::current() {
        bail!(
            "{} is slopmax {version}, not newer than this one",
            exe.display()
        );
    }
    let handles = app
        .handles
        .get()
        .copied()
        .context("the proxy is not serving yet")?;
    // From here until the new process takes over, nothing this one learns
    // is saved: the new one reads the state as it is written now, and two
    // writers would undo each other. Refreshes in flight finish first, so
    // a rotated token is on disk before the new process reads it.
    app.frozen.store(true, Ordering::SeqCst);
    crate::auth::settle(Duration::from_secs(5)).await;
    let saver = Arc::clone(app);
    crate::blocking::run(move || crate::save_state_now(&saver)).await;
    let detach = app.launchd_socket.load(Ordering::SeqCst);
    let pid = start(exe, handles, detach).await?;
    log::info!(
        "slopmax {version} (pid {pid}) serves from {}; finishing what this one started",
        exe.display()
    );
    let adopted = crate::supervisor::notify(&format!("MAINPID={pid}"));
    *app.successor.lock().unwrap_or_else(|p| p.into_inner()) = Some((pid, adopted));
    // While this one drains, a stop it is sent goes to the new process,
    // and once that ends nothing here is worth keeping.
    let watcher = Arc::clone(app);
    tokio::spawn(async move {
        let code = wait_for(pid).await;
        *watcher
            .successor_exit
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(code);
        watcher.cut.cancel();
    });
    // The service runs the new binary from now on; `exe` may be the link
    // itself, so what it resolves to.
    if install::linked(&app.home).is_some()
        && let Ok(real) = exe.canonicalize()
        && let Err(e) = install::link(&app.home, &Install::of(&real).entry(&real))
    {
        log::warn!("pointing the service at {}: {e}", exe.display());
    }
    app.handed_over.store(true, Ordering::SeqCst);
    app.stop.cancel();
    let_go(app).await;
    Ok(())
}

/// Waits until this process takes no more connections, so whoever hears
/// the proxy moved reaches the new process with their next one.
async fn let_go(app: &App) {
    let _ = tokio::time::timeout(Duration::from_secs(2), app.let_go.cancelled()).await;
}

/// Makes way for a process that already listens on this proxy's socket
/// and waits for its home: launchd's, started once the process that handed
/// the proxy to this one exited. This one saves the state and lets go of
/// the home, then stops taking connections and finishes the ones it has;
/// connections that come meanwhile wait in the socket's queue.
pub async fn make_way(app: &Arc<App>) -> Result<()> {
    if app.handing_off.swap(true, Ordering::SeqCst) {
        bail!("the proxy is already moving to another process");
    }
    app.frozen.store(true, Ordering::SeqCst);
    crate::auth::settle(Duration::from_secs(5)).await;
    let saver = Arc::clone(app);
    crate::blocking::run(move || crate::save_state_now(&saver)).await;
    app.handed_over.store(true, Ordering::SeqCst);
    drop(app.serving.lock().unwrap_or_else(|p| p.into_inner()).take());
    log::info!("another slopmax takes over this proxy's socket; finishing what this one started");
    app.stop.cancel();
    let_go(app).await;
    Ok(())
}

/// The pid of the systemd that supervises this process: a user's manager
/// says its own (`MANAGERPID`), the system's is 1.
///
/// systemd takes any process of the service as its main one, but remembers
/// whether that was its own child when told of it. One that wasn't gets no
/// time to stop: SIGKILL follows SIGTERM at once, which cuts the requests
/// under way and loses a token being refreshed.
#[cfg(unix)]
fn systemd() -> Option<u32> {
    if !cfg!(target_os = "linux") || std::env::var_os("NOTIFY_SOCKET").is_none() {
        return None;
    }
    std::env::var("MANAGERPID").map_or(Some(1), |pid| pid.parse().ok())
}

/// The systemd that supervises this process, a proxy just handed over, if
/// this isn't its child but still that of the process that handed over, as
/// slopmax 0.29.2 and older start it. [`settle_under`] puts that right.
#[cfg(unix)]
pub fn unsettled() -> Option<u32> {
    systemd().filter(|&manager| manager != std::os::unix::process::parent_id())
}

/// Moves the proxy once more, to a fresh process that is `manager`'s child
/// from the start. Waits for the process that handed over to exit first:
/// it drains only for as long as this one runs.
#[cfg(unix)]
pub async fn settle_under(manager: u32, app: Arc<App>) {
    while std::os::unix::process::parent_id() != manager {
        tokio::select! {
            () = tokio::time::sleep(Duration::from_secs(2)) => {}
            () = app.stop.cancelled() => return,
        }
    }
    if let Some(running) = &app.running {
        log::info!("moving to a process of systemd's own, which it stops gracefully");
        let _ = hand_off(&app, &running.path, false).await;
    }
}

/// Starts `exe serve` with this daemon's socket and lock, and waits until
/// it says it is ready. Its pid. `detach`: the socket is launchd's, so the
/// new daemon runs in a session of its own, to outlive this process
/// (launchd ends a job's process group with it), and is told so. Under
/// systemd the new daemon is systemd's child, or this one's if that fails.
#[cfg(unix)]
async fn start(exe: &Path, handles: Handles, detach: bool) -> Result<u32> {
    if let Some(manager) = systemd() {
        match spawn(exe, handles, detach, Some(manager)) {
            Ok(started) => return started.wait_ready(exe).await,
            Err(e) => log::warn!("starting the new proxy as systemd's: {e:#}"),
        }
    }
    spawn(exe, handles, detach, None)?.wait_ready(exe).await
}

/// A new daemon that runs, but may not serve yet.
#[cfg(unix)]
struct Started {
    pid: u32,
    /// The process, when it is this one's child.
    child: Option<std::process::Child>,
    ready: std::fs::File,
}

/// Starts `exe serve`: as the child of `manager`, which adopts the orphans
/// below it, else of this process.
#[cfg(unix)]
#[allow(unsafe_code)]
fn spawn(exe: &Path, handles: Handles, detach: bool, manager: Option<u32>) -> Result<Started> {
    use std::io::Read;
    use std::os::fd::FromRawFd;
    use std::os::unix::process::CommandExt;

    let mut pipe = [0; 2];
    // SAFETY: `pipe` has room for the two fds pipe(2) writes.
    if unsafe { libc::pipe(pipe.as_mut_ptr()) } == -1 {
        return Err(std::io::Error::last_os_error()).context("making the ready pipe");
    }
    let [read_fd, write_fd] = pipe;
    // SAFETY: both fds were just made by pipe(2) and are owned here.
    let (mut ready, writer) = unsafe {
        (
            std::fs::File::from_raw_fd(read_fd),
            std::fs::File::from_raw_fd(write_fd),
        )
    };
    for fd in [read_fd, write_fd] {
        // SAFETY: fcntl on an fd this process owns.
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    let passed = [handles.listener, handles.lock, write_fd];
    let mut command = std::process::Command::new(exe);
    command
        .arg("serve")
        .env(
            ENV,
            format!(
                "{}:{}:{}:{}",
                manager.unwrap_or_else(std::process::id),
                handles.listener,
                handles.lock,
                write_fd
            ),
        )
        // systemd's sockets were this process's to take.
        .env_remove(LAUNCHD_ENV)
        .env_remove("LISTEN_PID")
        .env_remove("LISTEN_FDS")
        .env_remove("LISTEN_FDNAMES")
        .stdin(std::process::Stdio::null());
    // SAFETY: the closure runs in the forked child before exec, where it is
    // the only thread, and makes only plain system calls.
    unsafe {
        command.pre_exec(move || {
            if detach && libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            for fd in passed {
                if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            // Forks once more and lets the process between exit, which
            // leaves this one an orphan for the manager to adopt.
            if let Some(manager) = manager {
                match libc::fork() {
                    -1 => return Err(std::io::Error::last_os_error()),
                    0 => {}
                    _ => libc::_exit(0),
                }
                let mut tries = 0;
                while libc::getppid() as u32 != manager {
                    if tries == ADOPTION_TRIES {
                        return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
                    }
                    tries += 1;
                    libc::usleep(1000);
                }
            }
            // The old daemon can't know the pid otherwise.
            let pid = (libc::getpid() as u32).to_ne_bytes();
            if libc::write(write_fd, pid.as_ptr().cast(), pid.len()) != pid.len() as isize {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    if detach {
        command.env(LAUNCHD_ENV, "1");
    }
    let mut child = command
        .spawn()
        .with_context(|| format!("starting {}", exe.display()))?;
    drop(writer);
    if manager.is_some() {
        // The process between, which has exited.
        child.wait().context("starting the new proxy")?;
    }
    let mut pid = [0; 4];
    ready
        .read_exact(&mut pid)
        .context("reading the new proxy's pid")?;
    Ok(Started {
        pid: u32::from_ne_bytes(pid),
        child: manager.is_none().then_some(child),
        ready,
    })
}

#[cfg(unix)]
impl Started {
    /// Waits until the new daemon says it is ready, or ends it. Its pid.
    async fn wait_ready(self, exe: &Path) -> Result<u32> {
        use std::io::Read;
        let Self {
            pid,
            child,
            mut ready,
        } = self;
        let said = tokio::task::spawn_blocking(move || {
            let mut byte = [0u8; 1];
            ready.read(&mut byte).map(|n| n == 1)
        });
        let outcome = tokio::time::timeout(READY_WAIT, said).await;
        if let Ok(Ok(Ok(true))) = outcome {
            return Ok(pid);
        }
        // It never took over: end it, which also ends the wait.
        signal_process(pid, libc::SIGKILL);
        match child {
            Some(mut child) => drop(child.wait()),
            // systemd collects it.
            None => {
                for _ in 0..200 {
                    if !signal_process(pid, 0) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }
        }
        match outcome {
            Err(_) => bail!(
                "{} did not say it was ready within {} s",
                exe.display(),
                READY_WAIT.as_secs()
            ),
            _ => bail!("{} stopped before it was ready", exe.display()),
        }
    }
}

/// Sends `pid` a signal, or with 0 none. Whether there was one to send to.
#[cfg(unix)]
#[allow(unsafe_code)]
fn signal_process(pid: u32, signal: libc::c_int) -> bool {
    // SAFETY: kill(2) has no preconditions.
    unsafe { libc::kill(pid as libc::pid_t, signal) == 0 }
}

#[cfg(not(unix))]
async fn start(_exe: &Path, _handles: Handles, _detach: bool) -> Result<u32> {
    bail!("handing the socket to another process isn't supported on this system")
}

/// Waits for the process the proxy moved to, as the one its supervisor
/// started, passing on the signals that stop it. Its exit code, or 0 when
/// it is systemd's child, whose code only systemd gets.
#[cfg(unix)]
#[allow(unsafe_code)]
pub async fn wait_for(pid: u32) -> i32 {
    use tokio::signal::unix::{SignalKind, signal};
    let mut terminate = signal(SignalKind::terminate()).ok();
    let mut interrupt = signal(SignalKind::interrupt()).ok();
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    loop {
        let mut status = 0;
        // SAFETY: waitpid with WNOHANG fails for what is not a child.
        match unsafe { libc::waitpid(pid as libc::pid_t, &mut status, libc::WNOHANG) } {
            0 => {}
            -1 if signal_process(pid, 0) => {}
            -1 => return 0,
            _ if libc::WIFEXITED(status) => return libc::WEXITSTATUS(status),
            _ => return 128 + libc::WTERMSIG(status),
        }
        let forward = tokio::select! {
            _ = tick.tick() => None,
            Some(()) = async { terminate.as_mut()?.recv().await } => Some(libc::SIGTERM),
            Some(()) = async { interrupt.as_mut()?.recv().await } => Some(libc::SIGINT),
        };
        if let Some(sig) = forward {
            signal_process(pid, sig);
        }
    }
}

#[cfg(not(unix))]
pub async fn wait_for(_pid: u32) -> i32 {
    0
}

/// The newest slopmax its install holds, when that is not the one running
/// and is newer: an upgrade made by mise, the install script, Homebrew, or
/// `slopmax update`, which the proxy then moves to. mise is asked only
/// when its files changed.
pub async fn look_for_newer(app: &Arc<App>) -> Option<PathBuf> {
    let running = app.running.as_ref()?;
    let mut seen = app.install_seen.lock().await;
    if let Install::Mise { root, .. } = &running.install {
        let stamp = mise_stamp(root);
        if seen.stamp == Some(stamp) {
            return None;
        }
        seen.stamp = Some(stamp);
    }
    let install = running.install.clone();
    let path = running.path.clone();
    let candidate = crate::blocking::run(move || install.current(&path)).await?;
    let id = FileId::of(&candidate);
    if id.is_none() || (candidate == running.path && id == running.id) || seen.tried == id {
        return None;
    }
    seen.tried = id;
    let probe = candidate.clone();
    let version = crate::blocking::run(move || update::binary_version(&probe)).await?;
    (version > Version::current()).then_some(candidate)
}

/// When a mise install was last changed: its tool directory (a version
/// added or removed) and the global config (a pin moved).
fn mise_stamp(root: &Path) -> (Option<std::time::SystemTime>, Option<std::time::SystemTime>) {
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let global = std::env::home_dir().map(|h| h.join(".config/mise/config.toml"));
    (modified(root), global.as_deref().and_then(modified))
}

/// What the follow job has looked at.
#[derive(Debug, Default)]
pub struct Seen {
    stamp: Option<(Option<std::time::SystemTime>, Option<std::time::SystemTime>)>,
    /// The last binary tried, so one that cannot take over is not tried
    /// every minute.
    tried: Option<FileId>,
}
