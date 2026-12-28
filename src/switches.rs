//! Windows settings behind single Control Center buttons. Each has a getter that
//! returns None when this PC cannot do it, and a setter that is only called on a press.
use std::ffi::c_void;
use windows::{
    Win32::{
        Devices::Display::*,
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Foundation::*,
        Media::Audio::*,
        System::{Com::*, Registry::*},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::*,
};

const THEME: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
const CDP: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\CDP");

fn read(key: PCWSTR, name: PCWSTR) -> Option<u32> {
    let (mut value, mut size) = (0u32, 4u32);
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            name,
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    }
    .ok()
    .ok()?;
    Some(value)
}
fn write(key: PCWSTR, name: PCWSTR, value: u32) -> Option<()> {
    let data = (&raw const value).cast();
    unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, key, name, REG_DWORD.0, Some(data), 4) }
        .ok()
        .ok()
}

/// Windows draws light when the value is missing.
pub fn dark() -> Option<bool> {
    Some(read(THEME, w!("AppsUseLightTheme")) == Some(0))
}
pub fn set_dark(on: bool) -> Option<()> {
    for name in [w!("AppsUseLightTheme"), w!("SystemUsesLightTheme")] {
        write(THEME, name, u32::from(!on))?;
    }
    let area = w!("ImmersiveColorSet");
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(area.0 as isize),
            SMTO_ABORTIFHUNG,
            100,
            None,
        );
    }
    Some(())
}

pub fn sharing() -> u8 {
    read(CDP, w!("NearShareChannelUserAuthzPolicy")).map_or(0, |v| v.min(2) as u8)
}
pub fn set_sharing(audience: u8) -> Option<()> {
    let value = u32::from(audience);
    write(CDP, w!("NearShareChannelUserAuthzPolicy"), value)?;
    write(CDP, w!("CdpSessionUserAuthzPolicy"), value)
}

pub fn taskbar_hidden() -> bool {
    let mut data = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        ..Default::default()
    };
    unsafe { SHAppBarMessage(ABM_GETSTATE, &mut data) as u32 & ABS_AUTOHIDE != 0 }
}
pub fn set_taskbar_hidden(on: bool) -> Option<()> {
    unsafe {
        let mut data = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: FindWindowW(w!("Shell_TrayWnd"), None).ok()?,
            lParam: LPARAM(if on { ABS_AUTOHIDE as isize } else { 0 }),
            ..Default::default()
        };
        SHAppBarMessage(ABM_SETSTATE, &mut data);
    }
    (taskbar_hidden() == on).then_some(())
}

// Do Not Disturb has no public API. This is the interface that the Windows
// notification settings themselves use.
#[interface("6bff4732-81ec-4ffb-ae67-b6c1bc29631f")]
unsafe trait IQuietHoursSettings: IUnknown {
    fn selected(&self, profile: *mut PWSTR) -> HRESULT;
    fn select(&self, profile: PCWSTR) -> HRESULT;
}
const QUIET: GUID = GUID::from_u128(0xf53321fa_34f8_4b7f_b9a3_361877cb94cf);
fn quiet() -> Option<IQuietHoursSettings> {
    unsafe { CoCreateInstance(&QUIET, None, CLSCTX_ALL).ok() }
}
pub fn focus() -> Option<bool> {
    let mut name = PWSTR::null();
    unsafe {
        quiet()?.selected(&mut name).ok().ok()?;
        let text = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as *const c_void));
        let kind = text?;
        let kind = kind.strip_prefix("Microsoft.QuietHoursProfile.")?;
        Some(kind != "Unrestricted")
    }
}
pub fn set_focus(on: bool) -> Option<()> {
    let profile = if on {
        w!("Microsoft.QuietHoursProfile.PriorityOnly")
    } else {
        w!("Microsoft.QuietHoursProfile.Unrestricted")
    };
    unsafe { quiet()?.select(profile).ok().ok()? };
    (focus() == Some(on)).then_some(())
}

const NIGHT: PCWSTR = w!(
    "Software\\Microsoft\\Windows\\CurrentVersion\\CloudStore\\Store\\DefaultAccount\\Current\\default$windows.data.bluelightreduction.bluelightreductionstate\\windows.data.bluelightreduction.bluelightreductionstate"
);
const HEADER: [u8; 4] = [0x43, 0x42, 1, 0];
const ACTIVE: [u8; 2] = [0x10, 0];
/// Night light is a record in a record. The outer one holds the time of the
/// last change and the length of the inner one, which starts with ACTIVE when on.
struct Night {
    before: Vec<u8>,
    stamp: usize,
    inner: Vec<u8>,
    after: Vec<u8>,
}
fn varint(data: &[u8]) -> Option<(u64, usize)> {
    let mut value = 0;
    for (i, &b) in data.iter().take(10).enumerate() {
        value |= u64::from(b & 127) << (7 * i);
        if b < 128 {
            return Some((value, i + 1));
        }
    }
    None
}
impl Night {
    fn parse(data: &[u8]) -> Option<Self> {
        let start = data
            .strip_prefix(&HEADER)?
            .strip_prefix(&[0x0a, 2, 1, 0, 0x2a, 6]);
        let (_, n) = varint(start?)?;
        let at = 10 + n;
        data.get(at..)?.strip_prefix(&[0x2a, 0x2b, 0x0e])?;
        let len = usize::from(*data.get(at + 3)?);
        let inner = data.get(at + 4..at + 4 + len)?;
        (len < 120 && inner.starts_with(&HEADER)).then(|| Self {
            before: data[..10].to_vec(),
            stamp: n,
            inner: inner.to_vec(),
            after: data[at + 4 + len..].to_vec(),
        })
    }
    fn on(&self) -> bool {
        self.inner[4..].starts_with(&ACTIVE)
    }
    fn set(&mut self, on: bool) {
        if self.on() && !on {
            self.inner.drain(4..6);
        } else if on && !self.on() {
            self.inner.splice(4..4, ACTIVE);
        }
    }
    fn bytes(&self, mut now: u64) -> Vec<u8> {
        let mut out = self.before.clone();
        for i in 0..self.stamp {
            let more = i + 1 < self.stamp;
            out.push((now & 127) as u8 | if more { 128 } else { 0 });
            now >>= 7;
        }
        out.extend([0x2a, 0x2b, 0x0e, self.inner.len() as u8]);
        out.extend(&self.inner);
        out.extend(&self.after);
        out
    }
}
fn night_state() -> Option<Night> {
    let mut data = [0u8; 256];
    let mut size = data.len() as u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            NIGHT,
            w!("Data"),
            RRF_RT_REG_BINARY,
            None,
            Some(data.as_mut_ptr().cast()),
            Some(&mut size),
        )
    }
    .ok()
    .ok()?;
    Night::parse(&data[..size as usize])
}
pub fn night() -> Option<bool> {
    night_state().map(|n| n.on())
}
pub fn set_night(on: bool) -> Option<()> {
    let mut state = night_state()?;
    state.set(on);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    let data = state.bytes(now);
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            NIGHT,
            w!("Data"),
            REG_BINARY.0,
            Some(data.as_ptr().cast()),
            data.len() as u32,
        )
    }
    .ok()
    .ok()
}

/// HDR of the primary display, which Windows places at the origin.
fn color() -> Option<(DISPLAYCONFIG_DEVICE_INFO_HEADER, u32)> {
    unsafe {
        let (mut n, mut m) = (0, 0);
        GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut n, &mut m)
            .ok()
            .ok()?;
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); n as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); m as usize];
        QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut n,
            paths.as_mut_ptr(),
            &mut m,
            modes.as_mut_ptr(),
            None,
        )
        .ok()
        .ok()?;
        let path = paths[..n as usize].iter().find(|p| {
            modes[..m as usize].iter().any(|mode| {
                mode.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE
                    && mode.id == p.sourceInfo.id
                    && mode.adapterId == p.sourceInfo.adapterId
                    && mode.Anonymous.sourceMode.position == POINTL::default()
            })
        })?;
        let mut info = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
                size: size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32,
                adapterId: path.targetInfo.adapterId,
                id: path.targetInfo.id,
            },
            ..Default::default()
        };
        (DisplayConfigGetDeviceInfo(&mut info.header) == 0)
            .then_some((info.header, info.Anonymous.value))
    }
}
pub fn hdr() -> Option<bool> {
    let (_, bits) = color()?;
    (bits & 1 != 0).then_some(bits & 2 != 0)
}
pub fn set_hdr(on: bool) -> Option<()> {
    let (mut header, _) = color()?;
    header.r#type = DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE;
    header.size = size_of::<DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE>() as u32;
    let state = DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE {
        header,
        Anonymous: DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE_0 {
            value: u32::from(on),
        },
    };
    (unsafe { DisplayConfigSetDeviceInfo(&state.header) } == 0).then_some(())
}

// Choosing the default output has no public API either. The sound control panel
// and every audio switcher go through this interface.
#[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    fn unused0(&self) -> HRESULT;
    fn unused1(&self) -> HRESULT;
    fn unused2(&self) -> HRESULT;
    fn unused3(&self) -> HRESULT;
    fn unused4(&self) -> HRESULT;
    fn unused5(&self) -> HRESULT;
    fn unused6(&self) -> HRESULT;
    fn unused7(&self) -> HRESULT;
    fn unused8(&self) -> HRESULT;
    fn unused9(&self) -> HRESULT;
    fn set_default(&self, device: PCWSTR, role: ERole) -> HRESULT;
}
const POLICY: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

fn endpoint_id(device: &IMMDevice) -> Option<String> {
    unsafe {
        let id = device.GetId().ok()?;
        let text = id.to_string().ok();
        CoTaskMemFree(Some(id.0 as *const c_void));
        text
    }
}
/// Playback devices as ID, name and whether it is the current one.
pub fn outputs() -> Option<Vec<(String, String, bool)>> {
    unsafe {
        let all: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let current = all
            .GetDefaultAudioEndpoint(eRender, eMultimedia)
            .ok()
            .and_then(|d| endpoint_id(&d));
        let list = all.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE).ok()?;
        let mut found = Vec::new();
        for i in 0..list.GetCount().ok()? {
            let device = list.Item(i).ok()?;
            let id = endpoint_id(&device)?;
            let name = device
                .OpenPropertyStore(STGM_READ)
                .and_then(|p| p.GetValue(&PKEY_Device_FriendlyName))
                .map(|v| v.to_string())
                .unwrap_or_default();
            let active = Some(&id) == current.as_ref();
            found.push((id, name, active));
        }
        // The current one must be visible when the list is cut off.
        found.sort_by_key(|d| !d.2);
        Some(found)
    }
}
pub fn set_output(id: &str) -> Option<()> {
    unsafe {
        let policy: IPolicyConfig = CoCreateInstance(&POLICY, None, CLSCTX_ALL).ok()?;
        let id = HSTRING::from(id);
        for role in [eConsole, eMultimedia, eCommunications] {
            policy.set_default(PCWSTR(id.as_ptr()), role).ok().ok()?;
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn night_light_records_round_trip() {
        // A PC that never used night light, and one that did.
        let unused = [
            0x43, 0x42, 1, 0, 0x0a, 2, 1, 0, 0x2a, 6, 0xfd, 0xab, 0xae, 0xd2, 6, 0x2a, 0x2b, 0x0e,
            5, 0x43, 0x42, 1, 0, 0, 0, 0, 0,
        ];
        let used = [
            0x43, 0x42, 1, 0, 0x0a, 2, 1, 0, 0x2a, 6, 0xfd, 0xab, 0xae, 0xd2, 6, 0x2a, 0x2b, 0x0e,
            9, 0x43, 0x42, 1, 0, 0xd0, 0x0a, 2, 0xc6, 0x14, 0, 0, 0,
        ];
        for data in [&unused[..], &used[..]] {
            let time = varint(&data[10..]).unwrap().0;
            let mut night = Night::parse(data).unwrap();
            assert!(!night.on());
            assert_eq!(night.bytes(time), data);
            night.set(true);
            let on = night.bytes(time + 1);
            assert_eq!((on.len(), on[18]), (data.len() + 2, data[18] + 2));
            let mut night = Night::parse(&on).unwrap();
            assert!(night.on());
            night.set(false);
            assert_eq!(night.bytes(time), data);
        }
        assert!(Night::parse(&unused[..15]).is_none() && Night::parse(&[]).is_none());
    }

    /// Flip every switch, read it back and put it back as it was.
    #[test]
    #[ignore = "briefly changes Windows settings and restores them"]
    fn switches_change_windows_and_restore_it() {
        fn round(name: &str, get: impl Fn() -> Option<bool>, set: impl Fn(bool) -> Option<()>) {
            let Some(was) = get() else {
                println!("{name}: not on this PC");
                return;
            };
            let wait = || std::thread::sleep(std::time::Duration::from_millis(500));
            let changed = set(!was);
            wait();
            let now = get();
            let restored = set(was);
            wait();
            println!("{name}: {was} -> {now:?} -> {:?}", get());
            assert!(changed.is_some() && restored.is_some(), "{name} refused");
            assert_eq!((now, get()), (Some(!was), Some(was)), "{name}");
        }
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).unwrap();
        }
        round("dark mode", dark, set_dark);
        round("do not disturb", focus, set_focus);
        round("night light", night, set_night);
        round(
            "taskbar hidden",
            || Some(taskbar_hidden()),
            set_taskbar_hidden,
        );
        println!("hdr: {:?} (not flipped, it blanks the display)", hdr());
        let audience = sharing();
        round(
            "nearby sharing",
            || Some(sharing() != 0),
            |on| set_sharing(if on { audience.max(1) } else { 0 }),
        );
        let list = outputs().unwrap();
        println!("{} sound outputs", list.len());
        if let Some((id, name, _)) = list.iter().find(|d| d.2) {
            assert!(!name.is_empty());
            // Selecting the current device proves the call without moving any sound.
            set_output(id).unwrap();
            assert_eq!(outputs().unwrap()[0].0, *id);
        }
    }
}
