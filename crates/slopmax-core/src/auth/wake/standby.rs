//! Whether a Windows machine is awake enough to send a refresh token.
//!
//! A laptop with Modern Standby (S0 low-power idle) wakes by itself for a
//! few seconds at a time with the display off, as a Mac does in a
//! DarkWake, and any machine's network takes a few seconds to come back
//! after a resume. Windows says when it sleeps, wakes and turns the display
//! on or off by callback rather than on request, so slopmax listens from
//! the first refresh it weighs and keeps what it heard.
//!
//! Modern Standby keeps the network up, though, and slopmax may go on
//! serving an agent left running with the screen off. A provider that
//! answered a request sent well after the machine went to stand by, and
//! lately, shows it awake and reaching that provider, so its refreshes go
//! ahead; held, they would wait until the tokens expired, and the agent's
//! requests would fail.
//!
//! The display Windows reports is the console's. A machine used over Remote
//! Desktop keeps it off with someone at work, and one used only that way
//! keeps it off for good, so an active remote session counts as someone
//! there, as the console display coming on does.

use std::time::{Duration, Instant};

use crate::provider::ProviderId;

/// How long the network gets to come back after a resume.
const SETTLE: Duration = Duration::from_secs(15);

/// How lately a provider must have answered for a machine standing by to
/// count as serving it.
const LATELY: Duration = Duration::from_secs(5 * 60);

/// What Windows reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Event {
    /// The machine is going to sleep.
    Suspend,
    /// It woke by itself: a timer, maintenance, or the network.
    ResumeAutomatic,
    /// Someone woke it.
    ResumeByUser,
    /// The console display came on (or dimmed), or went off.
    Display(bool),
}

/// What Windows has reported so far. Before any report the machine counts
/// as awake.
#[derive(Debug)]
struct Power {
    /// On Modern Standby the display going off is the machine going to
    /// sleep, and it wakes by itself in that state for maintenance.
    modern_standby: bool,
    suspended: bool,
    /// Woke by itself, with nobody at the screen since.
    unattended: bool,
    /// Whether the display is on, once Windows has said.
    display: Option<bool>,
    /// Whether the display came on since the machine last went to sleep.
    seen: bool,
    /// When the machine last resumed, until the network has settled.
    resumed: Option<Instant>,
    /// When it last went to stand by: the display off on Modern Standby,
    /// sleep, or a wake by itself.
    since: Option<Instant>,
    /// The last request each provider answered while the machine stood by:
    /// when it was sent, and when the answer came.
    answers: Vec<(ProviderId, Instant, Instant)>,
}

impl Power {
    const fn new() -> Self {
        Self {
            modern_standby: false,
            suspended: false,
            unattended: false,
            display: None,
            seen: false,
            resumed: None,
            since: None,
            answers: Vec::new(),
        }
    }

    /// Whether the machine is standing by, as far as Windows has said.
    fn standing_by(&self) -> bool {
        self.suspended || self.unattended || (self.modern_standby && self.display == Some(false))
    }

    /// Notes that `provider` answered at `now` a request sent at `sent`.
    /// Only a request sent once the network had settled from the machine
    /// standing by counts.
    fn answered(&mut self, provider: ProviderId, sent: Instant, now: Instant) {
        if !self.modern_standby || !self.standing_by() {
            return;
        }
        if self.since.is_some_and(|since| sent < since + SETTLE) {
            return;
        }
        self.answers.retain(|(p, ..)| *p != provider);
        self.answers.push((provider, sent, now));
    }

    /// Whether `provider` answered lately a request sent since the machine
    /// went to stand by.
    fn serving(&self, provider: ProviderId, now: Instant) -> bool {
        self.answers.iter().any(|&(p, sent, at)| {
            p == provider
                && now.saturating_duration_since(at) <= LATELY
                && self.since.is_none_or(|since| sent >= since + SETTLE)
        })
    }

    /// Notes the machine going to stand by at `now`.
    fn stand_by(&mut self, now: Instant) {
        self.since = Some(now);
    }

    /// Someone is at the machine: it no longer stands by.
    fn attended(&mut self) {
        self.since = None;
        self.answers.clear();
    }

    fn on(&mut self, event: Event, now: Instant) {
        match event {
            Event::Suspend => {
                if !self.suspended {
                    self.stand_by(now);
                }
                self.suspended = true;
                self.unattended = false;
                self.seen = false;
            }
            Event::ResumeAutomatic => {
                self.suspended = false;
                self.resumed = Some(now);
                // On Modern Standby a wake with nobody at the screen is
                // maintenance, held until someone is. A desktop or server
                // woken by a timer or the network may stay unattended, so
                // only the settle applies there: its refreshes must not
                // wait for good.
                if self.modern_standby && !self.seen {
                    self.unattended = true;
                    self.stand_by(now);
                }
            }
            Event::ResumeByUser => {
                self.suspended = false;
                self.unattended = false;
                self.resumed = Some(now);
                self.attended();
            }
            Event::Display(on) => {
                let was_off = self.display == Some(false);
                self.display = Some(on);
                if !on {
                    if self.modern_standby && !was_off {
                        self.stand_by(now);
                    }
                    return;
                }
                self.seen = true;
                self.attended();
                // Waking from sleep, or leaving Modern Standby, starts the
                // settle; a desktop's screen coming back on does not.
                if self.suspended || self.unattended || (self.modern_standby && was_off) {
                    self.suspended = false;
                    self.unattended = false;
                    self.resumed = Some(now);
                }
            }
        }
    }

    /// Why a refresh of `provider`'s token should wait at `now`, or `None`
    /// when it may go ahead. `remote` says someone is signed in to an
    /// active Remote Desktop session.
    fn held(&mut self, provider: ProviderId, now: Instant, remote: bool) -> Option<String> {
        // On Modern Standby, a machine serving the provider is awake enough.
        let serving = self.modern_standby && self.serving(provider, now);
        if self.suspended && !serving {
            return Some("token refresh deferred: Windows is going to sleep".into());
        }
        // Someone at the machine over Remote Desktop leaves its console
        // display off, but it is no more standing by than with them at it.
        let attended = serving || remote;
        if self.unattended && !attended {
            return Some("token refresh deferred: Windows woke by itself for maintenance".into());
        }
        if self.modern_standby && self.display == Some(false) && !attended {
            return Some("token refresh deferred: Windows is in Modern Standby".into());
        }
        let since = now.saturating_duration_since(self.resumed?);
        if since < SETTLE {
            let left = (SETTLE - since).as_secs().max(1);
            return Some(format!(
                "token refresh deferred: the network is settling after Windows resumed ({left}s left)"
            ));
        }
        self.resumed = None;
        None
    }
}

/// Whether a session's window station name is a remote one's: Remote
/// Desktop's `RDP-Tcp#0`, or Citrix's `ICA-…`. The console's is `Console`.
fn remote_station(name: &str) -> bool {
    let name = name.trim().to_ascii_lowercase();
    name.starts_with("rdp-") || name.starts_with("ica-")
}

#[cfg(windows)]
pub use self::windows::{answered, deferral};

#[cfg(windows)]
mod windows {
    use std::ffi::c_void;
    use std::sync::{Mutex, MutexGuard, Once, PoisonError};
    use std::time::Instant;

    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Power::{
        DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, GetPwrCapabilities, POWERBROADCAST_SETTING,
        PowerRegisterSuspendResumeNotification, PowerSettingRegisterNotification,
        SYSTEM_POWER_CAPABILITIES,
    };
    use windows_sys::Win32::System::RemoteDesktop::{
        WTS_CURRENT_SERVER_HANDLE, WTS_SESSION_INFOW, WTSActive, WTSClientProtocolType,
        WTSEnumerateSessionsW, WTSFreeMemory, WTSQuerySessionInformationW,
    };
    use windows_sys::Win32::System::SystemServices::GUID_CONSOLE_DISPLAY_STATE;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DEVICE_NOTIFY_CALLBACK, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND,
        PBT_POWERSETTINGCHANGE,
    };

    use super::{Event, Power, remote_station};
    use crate::provider::ProviderId;

    static POWER: Mutex<Power> = Mutex::new(Power::new());
    static LISTEN: Once = Once::new();

    /// Why a refresh should wait, or `None` when it may go ahead. A machine
    /// whose reports can't be had never holds a refresh back.
    pub fn deferral(provider: ProviderId) -> Option<String> {
        LISTEN.call_once(listen);
        let why = power().held(provider, Instant::now(), false)?;
        // Windows is asked about sessions only for a refresh that would
        // wait, and outside the lock its sleep reports take.
        if !remote_session() {
            return Some(why);
        }
        power().held(provider, Instant::now(), true)
    }

    /// Whether someone is signed in to an active Remote Desktop session.
    /// Sessions that can't be listed count as none.
    #[allow(unsafe_code)]
    pub(super) fn remote_session() -> bool {
        let mut sessions: *mut WTS_SESSION_INFOW = std::ptr::null_mut();
        let mut count = 0u32;
        // SAFETY: both out-pointers are live; on success Windows points
        // `sessions` at `count` entries, freed below.
        let listed = unsafe {
            WTSEnumerateSessionsW(WTS_CURRENT_SERVER_HANDLE, 0, 1, &mut sessions, &mut count)
        };
        if listed == 0 || sessions.is_null() {
            return false;
        }
        // SAFETY: Windows wrote `count` entries at `sessions`.
        let list = unsafe { std::slice::from_raw_parts(sessions, count as usize) };
        // Session 0 holds the services, nobody's desktop.
        let remote = list
            .iter()
            .any(|s| s.State == WTSActive && s.SessionId != 0 && remote_protocol(s));
        // SAFETY: the list came from WTSEnumerateSessionsW and is freed once.
        unsafe { WTSFreeMemory(sessions.cast()) };
        remote
    }

    /// Whether `session` came in over a remote protocol: its client's
    /// protocol is 0 on the console. A session whose protocol can't be read
    /// goes by its window station's name.
    #[allow(unsafe_code)]
    fn remote_protocol(session: &WTS_SESSION_INFOW) -> bool {
        let mut buffer: windows_sys::core::PWSTR = std::ptr::null_mut();
        let mut bytes = 0u32;
        // SAFETY: both out-pointers are live; on success Windows points
        // `buffer` at `bytes` bytes, freed below.
        let asked = unsafe {
            WTSQuerySessionInformationW(
                WTS_CURRENT_SERVER_HANDLE,
                session.SessionId,
                WTSClientProtocolType,
                &mut buffer,
                &mut bytes,
            )
        };
        if asked != 0 && !buffer.is_null() {
            // SAFETY: the protocol is a USHORT, read only when Windows
            // returned that many bytes; the buffer is freed once.
            let protocol = unsafe {
                let protocol = (bytes >= 2).then(|| buffer.cast::<u16>().read_unaligned());
                WTSFreeMemory(buffer.cast());
                protocol
            };
            if let Some(protocol) = protocol {
                return protocol != 0;
            }
        }
        let name = session.pWinStationName;
        if name.is_null() {
            return false;
        }
        // SAFETY: the name is a NUL-terminated wide string in the list,
        // which outlives this call.
        let name = unsafe {
            let len = (0..).take_while(|&i| *name.add(i) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(name, len))
        };
        remote_station(&name)
    }

    /// Notes that `provider` answered a request sent at `sent`.
    pub fn answered(provider: ProviderId, sent: Instant) {
        power().answered(provider, sent, Instant::now());
    }

    fn power() -> MutexGuard<'static, Power> {
        POWER.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Asks Windows for sleep, wake and display reports, for the life of
    /// the process. Windows reports the display's state at once.
    #[allow(unsafe_code)]
    fn listen() {
        let mut capabilities = SYSTEM_POWER_CAPABILITIES::default();
        // SAFETY: the pointer is to a live, writable SYSTEM_POWER_CAPABILITIES.
        if unsafe { GetPwrCapabilities(&mut capabilities) } {
            power().modern_standby = capabilities.AoAc;
        }
        // Windows keeps the parameters' address for as long as the
        // registration lasts, which is the life of the process.
        let subscribe = |callback: extern "system" fn(*const c_void, u32, *const c_void) -> u32| {
            Box::into_raw(Box::new(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
                Callback: Some(callback),
                Context: std::ptr::null_mut(),
            }))
            .cast::<c_void>()
        };
        let mut handle = std::ptr::null_mut();
        // SAFETY: the parameters are leaked, so they outlive the
        // registration, and `handle` is a live out-pointer.
        let status = unsafe {
            PowerRegisterSuspendResumeNotification(
                DEVICE_NOTIFY_CALLBACK,
                subscribe(on_sleep),
                &mut handle,
            )
        };
        debug_assert_eq!(status, ERROR_SUCCESS, "sleep and wake reports");
        let mut handle = std::ptr::null_mut();
        // SAFETY: as above; the GUID is a live constant.
        let status = unsafe {
            PowerSettingRegisterNotification(
                &GUID_CONSOLE_DISPLAY_STATE,
                DEVICE_NOTIFY_CALLBACK,
                subscribe(on_setting),
                &mut handle,
            )
        };
        debug_assert_eq!(status, ERROR_SUCCESS, "display reports");
    }

    /// Sleep and wake.
    extern "system" fn on_sleep(_: *const c_void, event: u32, _: *const c_void) -> u32 {
        let event = match event {
            PBT_APMSUSPEND => Event::Suspend,
            PBT_APMRESUMEAUTOMATIC => Event::ResumeAutomatic,
            PBT_APMRESUMESUSPEND => Event::ResumeByUser,
            _ => return 0,
        };
        power().on(event, Instant::now());
        0
    }

    /// The console display: 0 off, 1 on, 2 dimmed.
    #[allow(unsafe_code)]
    extern "system" fn on_setting(_: *const c_void, event: u32, setting: *const c_void) -> u32 {
        if event != PBT_POWERSETTINGCHANGE || setting.is_null() {
            return 0;
        }
        let setting = setting.cast::<POWERBROADCAST_SETTING>();
        // SAFETY: for a setting change Windows passes a POWERBROADCAST_SETTING
        // followed by `DataLength` bytes of data, read here through the raw
        // pointer and only as far as that length.
        let state = unsafe {
            let guid = (*setting).PowerSetting;
            let display = GUID_CONSOLE_DISPLAY_STATE;
            let ours = (guid.data1, guid.data2, guid.data3, guid.data4)
                == (display.data1, display.data2, display.data3, display.data4);
            if !ours || (*setting).DataLength < 4 {
                return 0;
            }
            (&raw const (*setting).Data).cast::<u32>().read_unaligned()
        };
        power().on(Event::Display(state != 0), Instant::now());
        0
    }

    #[cfg(test)]
    pub(super) fn reported() -> Option<bool> {
        power().display
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: ProviderId = ProviderId::Claude;

    fn at(start: Instant, seconds: u64) -> Instant {
        start + Duration::from_secs(seconds)
    }

    #[test]
    fn a_modern_standby_maintenance_wake_holds_refreshes_until_someone_is_there() {
        let start = Instant::now();
        let mut power = Power {
            modern_standby: true,
            ..Power::new()
        };
        power.on(Event::Display(true), start);
        assert_eq!(power.held(P, start, false), None);
        // The lid closes: the display goes off, and the laptop is asleep.
        power.on(Event::Display(false), at(start, 1));
        assert_eq!(
            power.held(P, at(start, 1), false).as_deref(),
            Some("token refresh deferred: Windows is in Modern Standby")
        );
        power.on(Event::Suspend, at(start, 2));
        // Hours later it wakes for maintenance, display still off.
        power.on(Event::ResumeAutomatic, at(start, 9000));
        assert_eq!(
            power.held(P, at(start, 9100), false).as_deref(),
            Some("token refresh deferred: Windows woke by itself for maintenance")
        );
        // The lid opens: the display comes on and the network settles.
        power.on(Event::Display(true), at(start, 20_000));
        assert_eq!(
            power.held(P, at(start, 20_005), false).as_deref(),
            Some(
                "token refresh deferred: the network is settling after Windows resumed (10s left)"
            )
        );
        assert_eq!(power.held(P, at(start, 20_015), false), None);
        assert_eq!(power.held(P, at(start, 20_016), false), None);
    }

    #[test]
    fn a_desktop_woken_by_a_timer_waits_only_for_the_network() {
        let start = Instant::now();
        let mut power = Power::new();
        power.on(Event::Display(false), start);
        assert_eq!(
            power.held(P, start, false),
            None,
            "a screen off is not sleep"
        );
        power.on(Event::Suspend, at(start, 1));
        assert!(
            power.held(P, at(start, 1), false).is_some(),
            "going to sleep"
        );
        power.on(Event::ResumeAutomatic, at(start, 3600));
        assert!(power.held(P, at(start, 3610), false).is_some(), "settling");
        assert_eq!(
            power.held(P, at(start, 3615), false),
            None,
            "nobody needs to come"
        );
    }

    #[test]
    fn someone_waking_the_machine_lets_refreshes_go_after_the_settle() {
        let start = Instant::now();
        let mut power = Power {
            modern_standby: true,
            ..Power::new()
        };
        power.on(Event::Suspend, start);
        power.on(Event::ResumeAutomatic, at(start, 60));
        assert!(power.held(P, at(start, 600), false).is_some());
        power.on(Event::ResumeByUser, at(start, 700));
        assert!(power.held(P, at(start, 701), false).is_some(), "settling");
        assert_eq!(power.held(P, at(start, 715), false), None);
    }

    #[test]
    fn a_desktop_screen_coming_back_does_not_hold_refreshes() {
        let start = Instant::now();
        let mut power = Power::new();
        power.on(Event::Display(false), start);
        power.on(Event::Display(true), at(start, 60));
        assert_eq!(power.held(P, at(start, 61), false), None);
    }

    #[test]
    fn a_laptop_serving_with_its_screen_off_refreshes_what_it_serves() {
        let start = Instant::now();
        let mut power = Power {
            modern_standby: true,
            ..Power::new()
        };
        power.on(Event::Display(true), start);
        // The screen goes off with an agent still running: Modern Standby,
        // the network still up.
        power.on(Event::Display(false), at(start, 100));
        // A request already on its way when it went off proves nothing, nor
        // one sent while the network may still be settling.
        power.answered(P, at(start, 90), at(start, 130));
        power.answered(P, at(start, 110), at(start, 130));
        assert!(power.held(P, at(start, 130), false).is_some());
        // Claude answers a request sent after that: its refresh goes ahead,
        // ChatGPT's, which has answered nothing, still waits.
        power.answered(P, at(start, 200), at(start, 230));
        assert_eq!(power.held(P, at(start, 240), false), None);
        assert!(
            power
                .held(ProviderId::Codex, at(start, 240), false)
                .is_some()
        );
        // Five minutes without an answer, and it waits again.
        assert_eq!(power.held(P, at(start, 530), false), None);
        assert!(power.held(P, at(start, 531), false).is_some());
        // Gone to sleep: what it served before no longer counts, but what
        // it serves after it settles does.
        power.answered(P, at(start, 600), at(start, 610));
        power.on(Event::Suspend, at(start, 620));
        assert!(power.held(P, at(start, 621), false).is_some());
        power.answered(P, at(start, 640), at(start, 650));
        assert_eq!(power.held(P, at(start, 651), false), None);
        // A maintenance wake starts over too.
        power.on(Event::ResumeAutomatic, at(start, 9000));
        assert!(power.held(P, at(start, 9001), false).is_some());
        // Someone comes back: the usual settle, and nothing kept from
        // standing by.
        power.on(Event::Display(true), at(start, 20_000));
        power.answered(P, at(start, 20_001), at(start, 20_002));
        assert!(
            power.held(P, at(start, 20_005), false).is_some(),
            "settling"
        );
        assert_eq!(power.held(P, at(start, 20_015), false), None);
        assert!(power.answers.is_empty());
    }

    #[test]
    fn a_desktop_asleep_waits_whatever_it_served() {
        let start = Instant::now();
        let mut power = Power::new();
        power.on(Event::Suspend, start);
        power.answered(P, at(start, 60), at(start, 61));
        assert!(power.held(P, at(start, 62), false).is_some());
    }

    #[test]
    fn someone_on_remote_desktop_is_at_the_machine() {
        let start = Instant::now();
        // A laptop used only over Remote Desktop: its console display is
        // off from the start, and never comes on.
        let mut power = Power {
            modern_standby: true,
            ..Power::new()
        };
        power.on(Event::Display(false), start);
        assert_eq!(
            power.held(P, at(start, 60), false).as_deref(),
            Some("token refresh deferred: Windows is in Modern Standby")
        );
        assert_eq!(power.held(P, at(start, 60), true), None);
        // Asleep, a remote session is no proof: its connection is gone.
        power.on(Event::Suspend, at(start, 100));
        assert!(power.held(P, at(start, 101), true).is_some());
        // Woken by itself, with someone signed back in over Remote
        // Desktop: the usual settle, then the refresh goes ahead.
        power.on(Event::ResumeAutomatic, at(start, 9000));
        assert_eq!(
            power.held(P, at(start, 9005), false).as_deref(),
            Some("token refresh deferred: Windows woke by itself for maintenance")
        );
        assert!(power.held(P, at(start, 9005), true).is_some(), "settling");
        assert_eq!(power.held(P, at(start, 9015), true), None);
        assert!(power.held(P, at(start, 9016), false).is_some());
    }

    #[test]
    fn remote_desktop_stations_read_as_remote() {
        assert!(remote_station("RDP-Tcp#0"));
        assert!(remote_station("rdp-sxs123"));
        assert!(remote_station("ICA-TCP#2"));
        assert!(!remote_station("Console"));
        assert!(!remote_station("Services"));
        assert!(!remote_station(""));
    }

    #[test]
    fn nothing_reported_holds_nothing_back() {
        assert_eq!(Power::new().held(P, Instant::now(), false), None);
    }

    /// The test machine is awake, and Windows tells a listener the
    /// display's state as soon as it asks: the callbacks are wired up.
    #[cfg(windows)]
    #[test]
    fn this_windows_machine_reads_as_awake() {
        assert_eq!(deferral(P), None);
        let asked = Instant::now();
        while windows::reported().is_none() && asked.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(windows::reported().is_some(), "no display report");
        assert_eq!(deferral(P), None);
    }

    /// Windows lists the sessions; the runner's own may or may not be a
    /// remote one.
    #[cfg(windows)]
    #[test]
    fn this_windows_machine_lists_its_sessions() {
        let remote = windows::remote_session();
        eprintln!("an active remote session: {remote}");
    }
}
