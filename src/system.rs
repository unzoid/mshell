//! Desktop integrations live on an MTA worker. A slow physical monitor or
//! media session must never stall pointer input. No device writes on refresh.
use crate::{
    controls::{Link, MAX_ROWS, Status, Widget},
    switches,
};
use std::sync::mpsc::{self, Receiver, Sender};
use windows::{
    Devices::{Bluetooth::*, Enumeration::DeviceInformation, Radios::*},
    Media::Control::{
        GlobalSystemMediaTransportControlsSessionManager as Media,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Playback,
    },
    Networking::{
        Connectivity::{NetworkEncryptionType, NetworkInformation},
        NetworkOperators::*,
    },
    Win32::{
        Devices::Display::*,
        Foundation::{HWND, LPARAM, POINT, WPARAM},
        Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint},
        Media::Audio::{
            Endpoints::IAudioEndpointVolume, IMMDeviceEnumerator, MMDeviceEnumerator, eMultimedia,
            eRender,
        },
        System::{
            Com::{CLSCTX_ALL, CoCreateInstance},
            WinRT::*,
        },
        UI::WindowsAndMessaging::{PostMessageW, WM_APP},
    },
    core::Result,
};

pub const UPDATED: u32 = WM_APP + 3;

/// Does something for which the Shell of Windows may run a message loop, on a thread of its own.
/// Nobody waits for it.
pub fn aside(does: impl FnOnce() + Send + 'static) {
    let own = std::thread::Builder::new()
        .name("aside".into())
        .spawn(move || {
            in_apartment(does);
        });
    if let Err(err) = own {
        eprintln!("Could not start a thread: {err}");
    }
}

/// The same, and this thread stands still until it is done.
pub fn beside<T: Send + 'static>(
    does: impl FnOnce() -> std::result::Result<T, String> + Send + 'static,
) -> std::result::Result<T, String> {
    let own = std::thread::Builder::new()
        .name("beside".into())
        .spawn(move || in_apartment(does))
        .map_err(|err| err.to_string())?;
    own.join().unwrap_or_else(|_| Err("It ended early".into()))
}

fn in_apartment<T>(does: impl FnOnce() -> T) -> T {
    use windows::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };
    unsafe {
        let ready = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok();
        let out = does();
        if ready {
            CoUninitialize();
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Poll,
    NetworkOnly,
    Set(Widget, u8),
    Press(Widget),
    // Lists can change under the pointer, so these carry what was chosen.
    Output(String),
    Share(u8),
}
struct Report {
    seq: u64,
    status: Status,
    // A slider whose device stopped answering.
    failed: Option<Widget>,
}
pub struct Worker {
    tx: Sender<(u64, Command)>,
    rx: Receiver<Report>,
    seq: u64,
    busy: bool,
}
impl Worker {
    pub fn new(hwnd: HWND) -> Self {
        let handle = hwnd.0 as usize;
        let (tx, requests) = mpsc::channel::<(u64, Command)>();
        let (out, rx) = mpsc::channel();
        std::thread::spawn(move || {
            if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
                return;
            }
            let mut devices = Devices::default();
            let mut pending = None;
            while let Some((mut seq, mut command)) = pending.take().or_else(|| requests.recv().ok())
            {
                // A slow display can accumulate many mouse positions. Send
                // the newest one without reordering actions on other devices.
                if let Command::Set(id, _) = command {
                    while let Ok((i, next)) = requests.try_recv() {
                        if !matches!(next, Command::Set(k,_) if k==id) {
                            pending = Some((i, next));
                            break;
                        }
                        seq = i;
                        command = next;
                    }
                }
                let failed = devices.apply(command);
                if out
                    .send(Report {
                        seq,
                        status: devices.status.clone(),
                        failed,
                    })
                    .is_err()
                {
                    break;
                }
                unsafe {
                    let _ =
                        PostMessageW(Some(HWND(handle as *mut _)), UPDATED, WPARAM(0), LPARAM(0));
                }
            }
            drop(devices);
            unsafe {
                RoUninitialize();
            }
        });
        Self {
            tx,
            rx,
            seq: 0,
            busy: false,
        }
    }
    pub fn send(&mut self, cmd: Command) {
        if matches!(cmd, Command::Poll | Command::NetworkOnly) && self.busy {
            return;
        }
        self.seq += 1;
        self.busy = self.tx.send((self.seq, cmd)).is_ok();
    }
    pub fn take(&mut self) -> Option<(Status, Option<Widget>)> {
        while let Ok(report) = self.rx.try_recv() {
            if report.seq == self.seq {
                self.busy = false;
                return Some((report.status, report.failed));
            }
        }
        None
    }
}

fn audio() -> Result<IAudioEndpointVolume> {
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        devices
            .GetDefaultAudioEndpoint(eRender, eMultimedia)?
            .Activate(CLSCTX_ALL, None)
    }
}
fn link() -> Link {
    let Ok(profile) = NetworkInformation::GetInternetConnectionProfile() else {
        return Link::Offline;
    };
    if profile.IsWlanConnectionProfile().unwrap_or(false) {
        let name = profile
            .ProfileName()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default();
        let secure = profile
            .NetworkSecuritySettings()
            .and_then(|s| s.NetworkEncryptionType())
            .is_ok_and(|e| e != NetworkEncryptionType::None && e != NetworkEncryptionType::Unknown);
        Link::Wireless(name, secure)
    } else if profile
        .NetworkAdapter()
        .and_then(|a| a.IanaInterfaceType())
        .ok()
        == Some(6)
    {
        Link::Wired
    } else {
        Link::Other
    }
}
fn radios() -> Vec<Radio> {
    Radio::GetRadiosAsync()
        .and_then(|a| a.join())
        .map(|r| r.into_iter().collect())
        .unwrap_or_default()
}
fn radio_state(radios: &[Radio], kind: RadioKind) -> Option<bool> {
    let state = radios
        .iter()
        .find(|r| r.Kind().ok() == Some(kind))?
        .State()
        .ok()?;
    match state {
        RadioState::On => Some(true),
        RadioState::Off => Some(false),
        _ => None,
    }
}

fn tethering() -> Option<NetworkOperatorTetheringManager> {
    let profile = NetworkInformation::GetInternetConnectionProfile().ok()?;
    let able =
        NetworkOperatorTetheringManager::GetTetheringCapabilityFromConnectionProfile(&profile)
            .ok()?;
    if able != TetheringCapability::Enabled {
        return None;
    }
    NetworkOperatorTetheringManager::CreateFromConnectionProfile(&profile).ok()
}
fn hotspot() -> Option<bool> {
    match tethering()?.TetheringOperationalState().ok()? {
        TetheringOperationalState::On => Some(true),
        TetheringOperationalState::Off => Some(false),
        _ => None,
    }
}
/// Paired devices, connected ones first.
fn bluetooth_devices() -> Vec<(String, bool)> {
    let find = |connected: bool| {
        let filter = if connected {
            BluetoothDevice::GetDeviceSelectorFromConnectionStatus(
                BluetoothConnectionStatus::Connected,
            )
        } else {
            BluetoothDevice::GetDeviceSelectorFromPairingState(true)
        };
        filter
            .and_then(|f| DeviceInformation::FindAllAsyncAqsFilter(&f))
            .and_then(|a| a.join())
            .map(|list| {
                list.into_iter()
                    .filter_map(|d| Some(d.Name().ok()?.to_string_lossy()))
                    .filter(|name| !name.trim().is_empty())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    let connected = find(true);
    let mut all: Vec<_> = find(false)
        .into_iter()
        .map(|name| (name.clone(), connected.contains(&name)))
        .collect();
    all.sort_by_key(|d| !d.1);
    all.truncate(MAX_ROWS);
    all
}

// Only use DDC/CI on a primary display with a single, readable physical
// brightness range. Never guess which monitor to drive on a cloned desktop.
struct Monitor(Vec<PHYSICAL_MONITOR>);
impl Drop for Monitor {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyPhysicalMonitors(&self.0);
        }
    }
}
fn brightness(write: Option<u8>) -> Option<u8> {
    unsafe {
        let display = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
        let mut count = 0;
        GetNumberOfPhysicalMonitorsFromHMONITOR(display, &mut count).ok()?;
        if count != 1 {
            return None;
        }
        let mut list = vec![PHYSICAL_MONITOR::default(); 1];
        GetPhysicalMonitorsFromHMONITOR(display, &mut list).ok()?;
        let monitors = Monitor(list);
        let handle = monitors.0[0].hPhysicalMonitor;
        let (mut lo, mut cur, mut hi) = (0, 0, 0);
        if GetMonitorBrightness(handle, &mut lo, &mut cur, &mut hi) == 0
            || hi <= lo
            || !(lo..=hi).contains(&cur)
        {
            return None;
        }
        if let Some(value) = write {
            let raw = lo + ((hi - lo) as f64 * f64::from(value) / 100.).round() as u32;
            return (SetMonitorBrightness(handle, raw) != 0).then_some(value);
        }
        Some(((cur - lo) as f64 * 100. / (hi - lo) as f64).round() as u8)
    }
}

#[derive(Default)]
struct Devices {
    status: Status,
    media: Option<Media>,
}
impl Devices {
    fn playback(&self) -> Option<(String, bool)> {
        let session = self.media.as_ref()?.GetCurrentSession().ok()?;
        let state = session.GetPlaybackInfo().ok()?.PlaybackStatus().ok()?;
        if matches!(state, Playback::Closed | Playback::Stopped) {
            return None;
        }
        let p = session.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
        let title = p.Title().ok()?.to_string_lossy();
        Some((
            if title.trim().is_empty() {
                "Media".into()
            } else {
                title
            },
            state == Playback::Playing,
        ))
    }
    fn refresh_network(&mut self) {
        let radios = radios();
        let s = &mut self.status;
        s.link = link();
        s.wifi = radio_state(&radios, RadioKind::WiFi)
            .or_else(|| matches!(s.link, Link::Wireless(..)).then_some(true));
        s.bluetooth = radio_state(&radios, RadioKind::Bluetooth);
        s.devices = if s.bluetooth == Some(true) {
            bluetooth_devices()
        } else {
            Vec::new()
        };
        s.hotspot = hotspot();
    }
    fn refresh(&mut self) {
        self.refresh_network();
        let s = &mut self.status;
        s.volume = audio().ok().and_then(|endpoint| unsafe {
            s.muted = endpoint.GetMute().ok()?.as_bool();
            Some((endpoint.GetMasterVolumeLevelScalar().ok()? * 100.).round() as u8)
        });
        s.brightness = brightness(None);
        if self.media.is_none() {
            self.media = Media::RequestAsync().and_then(|m| m.join()).ok();
        }
        self.status.media = self.playback();
        self.refresh_switches();
    }
    fn refresh_switches(&mut self) {
        let s = &mut self.status;
        s.dark = switches::dark();
        s.night = switches::night();
        s.hdr = switches::hdr();
        s.focus = switches::focus();
        s.taskbar_hidden = switches::taskbar_hidden();
        s.sharing = switches::sharing();
        s.outputs = switches::outputs().unwrap_or_default();
        s.outputs.truncate(MAX_ROWS);
    }
    fn perform(&mut self, cmd: &Command) -> Option<()> {
        use Widget::*;
        match *cmd {
            Command::Poll => self.refresh(),
            Command::NetworkOnly => self.refresh_network(),
            Command::Set(Volume, v) => unsafe {
                let endpoint = audio().ok()?;
                endpoint
                    .SetMasterVolumeLevelScalar(v as f32 / 100., std::ptr::null())
                    .ok()?;
                if endpoint.GetMute().ok()?.as_bool() {
                    endpoint.SetMute(false, std::ptr::null()).ok()?;
                }
                self.status.adjust(Volume, v);
            },
            Command::Set(Brightness, v) => self.status.adjust(Brightness, brightness(Some(v))?),
            Command::Press(Mute) => unsafe {
                let endpoint = audio().ok()?;
                let mute = !endpoint.GetMute().ok()?.as_bool();
                endpoint.SetMute(mute, std::ptr::null()).ok()?;
                self.status.muted = mute;
            },
            Command::Output(ref id) => {
                switches::set_output(id)?;
                self.refresh();
            }
            Command::Share(audience) => {
                switches::set_sharing(audience)?;
                self.refresh_switches();
            }
            Command::Press(
                id @ (Appearance | DarkMode | NightShift | TrueTone | Focus | Taskbar
                | SharingSwitch),
            ) => {
                // Flip what Windows has now, not what an older report said.
                match id {
                    NightShift => switches::set_night(!switches::night()?)?,
                    TrueTone => switches::set_hdr(!switches::hdr()?)?,
                    Focus => switches::set_focus(!switches::focus()?)?,
                    Taskbar => switches::set_taskbar_hidden(!switches::taskbar_hidden())?,
                    SharingSwitch => {
                        switches::set_sharing(if switches::sharing() == 0 { 1 } else { 0 })?
                    }
                    _ => switches::set_dark(!switches::dark()?)?,
                }
                self.refresh_switches();
            }
            Command::Press(Hotspot) => {
                let manager = tethering()?;
                let op = if hotspot()? {
                    manager.StopTetheringAsync()
                } else {
                    manager.StartTetheringAsync()
                };
                (op.ok()?.join().ok()?.Status().ok()? == TetheringOperationStatus::Success)
                    .then_some(())?;
                self.status.hotspot = hotspot();
            }
            Command::Press(id @ (WifiSwitch | BluetoothSwitch)) => {
                let kind = if id == WifiSwitch {
                    RadioKind::WiFi
                } else {
                    RadioKind::Bluetooth
                };
                let radio = radios().into_iter().find(|r| r.Kind().ok() == Some(kind))?;
                let state = match radio.State().ok()? {
                    RadioState::On => RadioState::Off,
                    RadioState::Off => RadioState::On,
                    _ => return None,
                };
                if radio.SetStateAsync(state).ok()?.join().ok()? != RadioAccessStatus::Allowed {
                    return None;
                }
                if id == WifiSwitch {
                    self.status.wifi = Some(state == RadioState::On);
                    self.status.link = link();
                } else {
                    self.status.bluetooth = Some(state == RadioState::On);
                }
            }
            Command::Press(id @ (Previous | Play | Next)) => {
                let session = self.media.as_ref()?.GetCurrentSession().ok()?;
                let op = match id {
                    Previous => session.TrySkipPreviousAsync(),
                    Next => session.TrySkipNextAsync(),
                    _ => session.TryTogglePlayPauseAsync(),
                };
                op.ok()?.join().ok()?.then_some(())?;
                self.status.media = self.playback();
            }
            _ => return None,
        }
        Some(())
    }
    fn apply(&mut self, cmd: Command) -> Option<Widget> {
        if self.perform(&cmd).is_none() {
            // Report the real state, which puts the pressed button back.
            self.refresh();
            if let Command::Set(id, _) = cmd {
                return Some(id);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "read-only check of Windows endpoints and DDC/CI"]
    fn read_devices() {
        unsafe {
            RoInitialize(RO_INIT_MULTITHREADED).unwrap();
        }
        let mut d = Devices::default();
        d.refresh();
        let s = &d.status;
        println!(
            "Ethernet {} | WLAN {} | Bluetooth {} | sound {} | brightness {} | media session {}",
            s.link == Link::Wired,
            s.wifi.is_some(),
            s.bluetooth.is_some(),
            s.volume.is_some(),
            s.brightness.is_some(),
            s.media.is_some()
        );
        assert!(s.volume.is_none_or(|v| v <= 100) && s.brightness.is_none_or(|v| v <= 100));
        drop(d);
        unsafe {
            RoUninitialize();
        }
    }
}
