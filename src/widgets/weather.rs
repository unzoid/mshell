//! Weather data for the desktop widget: Open-Meteo geocoding and forecast over
//! WinHTTP, with a small on-disk cache. Nothing is requested until the user has
//! chosen a place (`set_place`) or searched for one (`search`).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use windows::Win32::Networking::WinHttp as wh;
use windows::core::{PCWSTR, w};

const GEO_HOST: &str = "geocoding-api.open-meteo.com";
const API_HOST: &str = "api.open-meteo.com";
const TIMEOUT_MS: i32 = 10_000;
const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_BODY: usize = 2 * 1024 * 1024;
const MAX_CACHE: u64 = 4 * 1024 * 1024;
const MAX_QUERY: usize = 128;
const PLACES: usize = 8;
/// Full hours shown after the current one.
const HOURS: usize = 6;
const REFRESH_SECS: i64 = 20 * 60;
const CACHE_SECS: i64 = 6 * 3600;
const SKEW_SECS: i64 = 300;

/// A city: the only thing kept from a search.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Place {
    pub name: String,
    #[serde(default)]
    pub region: String,
    pub latitude: f64,
    pub longitude: f64,
}

impl Place {
    /// Read `{name, region, latitude, longitude}`; `region` may be missing.
    pub fn from_json(v: &Value) -> Option<Place> {
        let mut place: Place = serde_json::from_value(v.clone()).ok()?;
        place.name = place.name.trim().to_owned();
        place.region = place.region.trim().to_owned();
        let inside = (-90.0..=90.0).contains(&place.latitude);
        (inside && (-180.0..=180.0).contains(&place.longitude) && !place.name.is_empty())
            .then_some(place)
    }

    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Sky {
    Clear,
    PartlyCloudy,
    Cloudy,
    Fog,
    Drizzle,
    Rain,
    Snow,
    Thunder,
}

impl Sky {
    pub fn from_wmo(code: u8) -> Sky {
        match code {
            0 => Sky::Clear,
            1 | 2 => Sky::PartlyCloudy,
            3 => Sky::Cloudy,
            45 | 48 => Sky::Fog,
            51 | 53 | 55 | 56 | 57 => Sky::Drizzle,
            61 | 63 | 65 | 66 | 67 | 80 | 81 | 82 => Sky::Rain,
            71 | 73 | 75 | 77 | 85 | 86 => Sky::Snow,
            95 | 96 | 99 => Sky::Thunder,
            _ => Sky::Cloudy,
        }
    }

    /// The condition as macOS names it.
    pub fn title(self, is_day: bool) -> &'static str {
        match self {
            Sky::Clear if is_day => "Sunny",
            Sky::Clear => "Clear",
            Sky::PartlyCloudy => "Partly Cloudy",
            Sky::Cloudy => "Mostly Cloudy",
            Sky::Fog => "Fog",
            Sky::Drizzle => "Drizzle",
            Sky::Rain => "Rain",
            Sky::Snow => "Snow",
            Sky::Thunder => "Thunderstorms",
        }
    }
}

pub fn fahrenheit(c: f32) -> f32 {
    c * 9.0 / 5.0 + 32.0
}

/// A temperature as macOS writes it: whole degrees, never "-0°".
pub fn degrees(celsius: f32, fahrenheit: bool) -> String {
    let own = if fahrenheit {
        self::fahrenheit(celsius)
    } else {
        celsius
    };
    let n = own.round() as i32;
    format!("{n}°")
}

/// Hour label: "18" or "06" on a 24-hour clock, "6PM" or "12AM" on a 12-hour one.
pub fn hour_label(hour: u8, hour24: bool) -> String {
    let h = hour % 24;
    if hour24 {
        format!("{h:02}")
    } else {
        let half = if h < 12 { "AM" } else { "PM" };
        format!("{}{half}", (h + 11) % 12 + 1)
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Hour {
    /// Local hour of the place, 0..24.
    pub label_hour: u8,
    pub epoch: i64,
    pub temperature: f32,
    pub sky: Sky,
    pub is_day: bool,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Forecast {
    pub place: Place,
    pub temperature: f32,
    pub sky: Sky,
    pub is_day: bool,
    /// Today's high and low at the place.
    pub high: f32,
    pub low: f32,
    /// The next six full hours in the place's own time, starting at the next full hour.
    pub hours: Vec<Hour>,
    pub fetched: i64,
}

impl Forecast {
    /// Fixed, made-up forecast (Cupertino, a winter afternoon) for demos and tests.
    #[cfg(test)]
    pub fn sample() -> Forecast {
        let base = 1_798_394_400; // 2026-12-27 10:00 in Cupertino (UTC-8)
        let skies: [Sky; HOURS] = [
            Sky::PartlyCloudy,
            Sky::PartlyCloudy,
            Sky::Clear,
            Sky::Clear,
            Sky::PartlyCloudy,
            Sky::Cloudy,
        ];
        let hours = (0..HOURS).map(|i| Hour {
            label_hour: 11 + i as u8,
            epoch: base + (i as i64 + 1) * 3600,
            temperature: 15.2 + i as f32 * 0.3,
            sky: skies[i],
            is_day: true,
        });
        Forecast {
            place: Place {
                name: "Cupertino".into(),
                region: "California".into(),
                latitude: 37.323,
                longitude: -122.0322,
            },
            temperature: 14.6,
            sky: Sky::PartlyCloudy,
            is_day: true,
            high: 17.0,
            low: 8.0,
            hours: hours.collect(),
            fetched: base,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Off,
    Loading,
    Ready,
    Offline,
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn local_hour(epoch: i64, offset: i64) -> u8 {
    (epoch.saturating_add(offset).div_euclid(3_600)).rem_euclid(24) as u8
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn geocode_path(query: &str) -> String {
    let trimmed: String = query.trim().chars().take(MAX_QUERY).collect();
    format!(
        "/v1/search?name={}&count={PLACES}&language=en&format=json",
        percent_encode(&trimmed)
    )
}

fn sanitize_coord(v: f64, limit: f64) -> f64 {
    if v.is_finite() {
        v.clamp(-limit, limit)
    } else {
        0.0
    }
}

fn forecast_path(place: &Place) -> String {
    let lat = sanitize_coord(place.latitude, 90.0);
    let lon = sanitize_coord(place.longitude, 180.0);
    format!(
        "/v1/forecast?latitude={lat}&longitude={lon}&current=temperature_2m,is_day,weather_code\
         &hourly=temperature_2m,weather_code,is_day&daily=temperature_2m_max,temperature_2m_min\
         &timezone=auto&forecast_days=2&forecast_hours=8&temperature_unit=celsius&timeformat=unixtime"
    )
}

// ----- HTTPS (WinHTTP) -----

struct Handle(*mut core::ffi::c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the handle came from WinHTTP and is closed once.
            unsafe {
                let _ = wh::WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// A numeric response header; `None` when the server did not send one.
fn header<T: Default>(request: *mut core::ffi::c_void, query: u32) -> Option<T> {
    let mut value = T::default();
    let mut size = size_of::<T>() as u32;
    let data = Some((&mut value as *mut T).cast());
    // SAFETY: `T` is u32 or u64, matching the NUMBER flag of `query`; `data` is valid for writes.
    unsafe {
        wh::WinHttpQueryHeaders(
            request,
            query,
            PCWSTR::null(),
            data,
            &mut size,
            std::ptr::null_mut(),
        )
    }
    .ok()?;
    Some(value)
}

/// GET an HTTPS path from one of the two Open-Meteo hosts. The only header is a
/// generic user agent, every phase times out after 10 s, and bodies over 2 MB
/// are refused.
fn http_get(host: &str, path: &str) -> anyhow::Result<Vec<u8>> {
    anyhow::ensure!(
        host.ends_with(".open-meteo.com") && path.starts_with('/'),
        "refusing url {host}{path}"
    );
    let (host_w, path_w) = (wide(host), wide(path));
    let headers: Vec<u16> = "User-Agent: Mozilla/5.0\r\n".encode_utf16().collect();
    let started = Instant::now();
    let error = || windows::core::Error::from_thread();
    // SAFETY: every pointer is valid for its call, and every non-null handle is
    // owned by a `Handle` that closes it on every path.
    unsafe {
        let null = PCWSTR::null();
        let auto = wh::WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY;
        let mut raw = wh::WinHttpOpen(null, auto, null, null, 0);
        if raw.is_null() {
            raw = wh::WinHttpOpen(null, wh::WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, null, null, 0);
        }
        let session = Handle(raw);
        anyhow::ensure!(!session.0.is_null(), "WinHttpOpen: {}", error());
        wh::WinHttpSetTimeouts(session.0, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS)
            .context("timeouts")?;

        let port = wh::INTERNET_DEFAULT_HTTPS_PORT;
        let connect = Handle(wh::WinHttpConnect(
            session.0,
            PCWSTR(host_w.as_ptr()),
            port,
            0,
        ));
        anyhow::ensure!(!connect.0.is_null(), "WinHttpConnect: {}", error());
        let (verb, flags, none) = (w!("GET"), wh::WINHTTP_FLAG_SECURE, std::ptr::null());
        let path_w = PCWSTR(path_w.as_ptr());
        let request = Handle(wh::WinHttpOpenRequest(
            connect.0, verb, path_w, null, null, none, flags,
        ));
        anyhow::ensure!(!request.0.is_null(), "WinHttpOpenRequest: {}", error());
        wh::WinHttpSendRequest(request.0, Some(&headers), None, 0, 0, 0).context("send")?;
        wh::WinHttpReceiveResponse(request.0, std::ptr::null_mut()).context("response")?;

        let status_query = wh::WINHTTP_QUERY_STATUS_CODE | wh::WINHTTP_QUERY_FLAG_NUMBER;
        let status: u32 = header(request.0, status_query).context("status")?;
        anyhow::ensure!((200..300).contains(&status), "http status {status}");
        let length_query = wh::WINHTTP_QUERY_CONTENT_LENGTH | wh::WINHTTP_QUERY_FLAG_NUMBER64;
        let length: Option<u64> = header(request.0, length_query);
        anyhow::ensure!(
            length.is_none_or(|n| n <= MAX_BODY as u64),
            "response of {length:?} bytes is too large"
        );

        let mut body = Vec::new();
        let mut buf = [0u8; 16 * 1024];
        loop {
            anyhow::ensure!(started.elapsed() < TIMEOUT, "request timed out");
            let mut read = 0u32;
            wh::WinHttpReadData(
                request.0,
                buf.as_mut_ptr().cast(),
                buf.len() as u32,
                &mut read,
            )
            .context("read")?;
            if read == 0 {
                break;
            }
            anyhow::ensure!(
                body.len() + read as usize <= MAX_BODY,
                "response is larger than {MAX_BODY} bytes"
            );
            body.extend_from_slice(&buf[..read as usize]);
        }
        Ok(body)
    }
}

// ----- Parsing -----

fn parse_places(body: &[u8]) -> Option<Vec<Place>> {
    if body.len() > MAX_BODY {
        return None;
    }
    let raw: Value = serde_json::from_slice(body).ok()?;
    let mut places = Vec::new();
    for item in raw
        .get("results")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let lat = item.get("latitude").and_then(Value::as_f64);
        let lon = item.get("longitude").and_then(Value::as_f64);
        let (Some(lat), Some(lon)) = (lat, lon) else {
            continue;
        };
        if name.is_empty() || !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
            continue;
        }
        let clean = |k: &str| {
            let s = item.get(k).and_then(Value::as_str).map(str::trim);
            s.filter(|s| !s.is_empty() && *s != name).map(str::to_owned)
        };
        places.push(Place {
            region: clean("admin1")
                .or_else(|| clean("country"))
                .unwrap_or_default(),
            name,
            latitude: lat,
            longitude: lon,
        });
        if places.len() == PLACES {
            break;
        }
    }
    Some(places)
}

fn at(values: Option<&Value>, i: usize) -> Option<&Value> {
    values?.get(i)
}

fn f32_of(v: f64) -> f32 {
    let f = v as f32;
    if f.is_nan() {
        0.0
    } else if f.is_finite() {
        f
    } else if f.is_sign_positive() {
        f32::MAX
    } else {
        f32::MIN
    }
}

fn wmo_code(code: i64) -> u8 {
    u8::try_from(code).unwrap_or(u8::MAX)
}

/// Turn an Open-Meteo forecast response into a `Forecast` for `place`. Returns
/// `None` when the response is not a usable forecast.
fn parse_forecast(body: &[u8], place: &Place, now: i64) -> Option<Forecast> {
    if body.len() > MAX_BODY {
        return None;
    }
    let raw: Value = serde_json::from_slice(body).ok()?;
    let current = raw.get("current")?;
    let current_temp = current.get("temperature_2m")?.as_f64()?;
    let code = current.get("weather_code")?.as_i64()?;
    let sky = Sky::from_wmo(wmo_code(code));
    let is_day = current.get("is_day").and_then(Value::as_i64).unwrap_or(0) != 0;
    let offset = raw
        .get("utc_offset_seconds")
        .and_then(Value::as_i64)
        .unwrap_or(0);

    let hourly = raw.get("hourly")?;
    let times = hourly.get("time")?.as_array()?;
    // The next full hour after `now`, in absolute time: where the list starts.
    let next = now
        .div_euclid(3_600)
        .saturating_mul(3_600)
        .saturating_add(3_600);
    let first = times.partition_point(|t| t.as_i64().is_some_and(|t| t < next));
    let end = times.len().min(first.saturating_add(HOURS));
    let mut hours = Vec::with_capacity(HOURS);
    for (i, time) in times.iter().enumerate().take(end).skip(first) {
        let epoch = time.as_i64()?;
        let code = at(hourly.get("weather_code"), i).and_then(Value::as_i64);
        let temperature = at(hourly.get("temperature_2m"), i)
            .and_then(Value::as_f64)
            .unwrap_or(current_temp);
        let is_day = at(hourly.get("is_day"), i)
            .and_then(Value::as_i64)
            .unwrap_or(0)
            != 0;
        hours.push(Hour {
            label_hour: local_hour(epoch, offset),
            epoch,
            temperature: f32_of(temperature),
            sky: code.map_or(sky, |c| Sky::from_wmo(wmo_code(c))),
            is_day,
        });
    }
    if hours.is_empty() {
        return None;
    }

    // Today's high and low: the daily entry for `now`'s local day.
    let daily = raw.get("daily")?;
    let days = daily.get("time")?.as_array()?;
    if days.is_empty() {
        return None;
    }
    let today = now.saturating_add(offset).div_euclid(86_400);
    let local_day = |t: &Value| {
        t.as_i64()
            .map(|t| t.saturating_add(offset).div_euclid(86_400))
    };
    let index = days
        .iter()
        .position(|t| local_day(t) == Some(today))
        .unwrap_or(0);
    let value = |k: &str| {
        daily
            .get(k)
            .and_then(|v| v.get(index))
            .and_then(Value::as_f64)
    };
    let (max, min) = (value("temperature_2m_max"), value("temperature_2m_min"));
    let mut high = f32_of(max.or(min).unwrap_or(current_temp));
    let mut low = f32_of(min.or(max).unwrap_or(current_temp));
    if low > high {
        std::mem::swap(&mut low, &mut high);
    }
    Some(Forecast {
        place: place.clone(),
        temperature: f32_of(current_temp),
        sky,
        is_day,
        high,
        low,
        hours,
        fetched: now,
    })
}

fn fetch_forecast(place: &Place) -> Option<Forecast> {
    let body = http_get(API_HOST, &forecast_path(place)).ok()?;
    parse_forecast(&body, place, unix_now())
}

fn fetch_places(query: &str) -> Option<Vec<Place>> {
    let body = http_get(GEO_HOST, &geocode_path(query)).ok()?;
    parse_places(&body)
}

// ----- Cache -----

fn cache_is_fresh(fetched: i64, now: i64) -> bool {
    (-SKEW_SECS..CACHE_SECS).contains(&now.saturating_sub(fetched))
}

fn load_cache(path: &Path, now: i64) -> Option<Forecast> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_CACHE {
        return None;
    }
    let reader = std::io::BufReader::new(fs::File::open(path).ok()?);
    let forecast: Forecast = serde_json::from_reader(reader).ok()?;
    let finite = |f: f32| f.is_finite();
    let inside = (-90.0..=90.0).contains(&forecast.place.latitude);
    let sane = cache_is_fresh(forecast.fetched, now)
        && (1..=HOURS).contains(&forecast.hours.len())
        && forecast
            .hours
            .iter()
            .all(|h| h.label_hour < 24 && finite(h.temperature))
        && finite(forecast.temperature)
        && finite(forecast.high)
        && finite(forecast.low)
        && inside
        && (-180.0..=180.0).contains(&forecast.place.longitude);
    sane.then_some(forecast)
}

fn write_cache(path: &Option<PathBuf>, forecast: &Forecast) {
    let Some(path) = path else { return };
    let Ok(bytes) = serde_json::to_vec(forecast) else {
        return;
    };
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && fs::create_dir_all(parent).is_err()
    {
        return;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    if fs::write(&tmp, &bytes).is_ok() && fs::rename(&tmp, path).is_err() {
        let _ = fs::remove_file(&tmp);
    }
}

fn remove_cache(path: &Option<PathBuf>) {
    if let Some(path) = path {
        let _ = fs::remove_file(path);
    }
}

// ----- Shared state and workers -----

#[derive(Clone, Copy)]
struct Timing {
    refresh: Duration,
    backoff: [Duration; 3],
    debounce: Duration,
}

const TIMING: Timing = Timing {
    refresh: Duration::from_secs(REFRESH_SECS as u64),
    backoff: [
        Duration::from_secs(30),
        Duration::from_secs(120),
        Duration::from_secs(600),
    ],
    debounce: Duration::from_millis(250),
};

fn backoff(failures: u32, timing: &Timing) -> Duration {
    let last = timing.backoff.len() - 1;
    timing.backoff[(failures.saturating_sub(1) as usize).min(last)]
}

struct Published {
    latest: Option<Arc<Forecast>>,
    status: Status,
    results: Arc<(String, Vec<Place>)>,
}

struct Shared {
    published: Mutex<Published>,
    notify: Arc<dyn Fn() + Send + Sync>,
    search_seq: AtomicU64,
}

impl Shared {
    fn new(notify: Arc<dyn Fn() + Send + Sync>) -> Shared {
        let results = Arc::new((String::new(), Vec::new()));
        Shared {
            published: Mutex::new(Published {
                latest: None,
                status: Status::Off,
                results,
            }),
            notify,
            search_seq: AtomicU64::new(0),
        }
    }

    fn read(&self) -> MutexGuard<'_, Published> {
        self.published.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Apply a change; `notify` runs after the lock is released, and only when
    /// something observable really changed.
    fn update(&self, change: impl FnOnce(&mut Published) -> bool) {
        let changed = change(&mut self.read());
        if changed {
            (self.notify)();
        }
    }
}

fn set_latest(published: &mut Published, latest: Option<Arc<Forecast>>) -> bool {
    match (&published.latest, &latest) {
        (None, None) => false,
        (Some(old), Some(new)) if Arc::ptr_eq(old, new) => false,
        _ => {
            published.latest = latest;
            true
        }
    }
}

fn set_status(published: &mut Published, status: Status) -> bool {
    let changed = published.status != status;
    published.status = status;
    changed
}

enum Command {
    SetPlace(Option<Place>),
    #[cfg(test)]
    Refresh,
}

struct SearchCmd {
    seq: u64,
    query: String,
    at: Instant,
}

struct Worker {
    place: Option<Place>,
    forecast: Option<Arc<Forecast>>,
    status: Status,
    next: Option<Instant>,
    failures: u32,
    cache: Option<PathBuf>,
}

impl Worker {
    fn set_place(&mut self, shared: &Shared, place: Option<Place>) {
        if place.is_some() && place == self.place {
            return;
        }
        let on = place.is_some();
        self.place = place;
        self.forecast = None;
        self.status = if on { Status::Loading } else { Status::Off };
        self.failures = 0;
        self.next = on.then(Instant::now);
        remove_cache(&self.cache);
        let status = self.status;
        shared.update(|p| {
            let cleared = set_latest(p, None);
            let changed = set_status(p, status);
            cleared || changed
        });
    }

    fn fetch(
        &mut self,
        shared: &Shared,
        timing: &Timing,
        get: &dyn Fn(&Place) -> Option<Forecast>,
        manual: bool,
    ) {
        let Some(place) = self.place.clone() else {
            self.next = None;
            return;
        };
        if manual || self.forecast.is_none() {
            self.status = Status::Loading;
            shared.update(|p| set_status(p, Status::Loading));
        }
        let result = get(&place).map(|mut forecast| {
            forecast.place = place.clone();
            forecast.fetched = unix_now();
            forecast
        });
        match result {
            Some(forecast) => {
                let forecast = Arc::new(forecast);
                self.forecast = Some(forecast.clone());
                self.status = Status::Ready;
                self.failures = 0;
                self.next = Some(Instant::now() + timing.refresh);
                write_cache(&self.cache, &forecast);
                shared.update(|p| {
                    let newer = set_latest(p, Some(forecast.clone()));
                    let ready = set_status(p, Status::Ready);
                    newer || ready
                });
            }
            None => {
                self.failures = self.failures.saturating_add(1);
                self.status = Status::Offline;
                self.next = Some(Instant::now() + backoff(self.failures, timing));
                shared.update(|p| set_status(p, Status::Offline));
            }
        }
    }
}

fn forecast_loop(
    rx: Receiver<Command>,
    shared: Arc<Shared>,
    cache: Option<PathBuf>,
    initial: Worker,
    timing: Timing,
    get: &dyn Fn(&Place) -> Option<Forecast>,
) {
    let mut worker = Worker { cache, ..initial };
    loop {
        // Sleep on the channel until the next refresh is due; `None` means a fetch is due now.
        let command = match worker.next {
            Some(due) => match rx.recv_timeout(due.saturating_duration_since(Instant::now())) {
                Ok(command) => Some(command),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            },
            None => match rx.recv() {
                Ok(command) => Some(command),
                Err(_) => break,
            },
        };
        match command {
            Some(Command::SetPlace(place)) => worker.set_place(&shared, place),
            #[cfg(test)]
            Some(Command::Refresh) if worker.place.is_some() => {
                worker.fetch(&shared, &timing, get, true)
            }
            #[cfg(test)]
            Some(Command::Refresh) => {}
            None if worker.place.is_some() => worker.fetch(&shared, &timing, get, false),
            None => worker.next = None,
        }
    }
}

fn offer_search(pending: &mut Option<SearchCmd>, command: SearchCmd) {
    if pending.as_ref().is_none_or(|old| old.seq < command.seq) {
        *pending = Some(command);
    }
}

fn run_search(shared: &Shared, command: SearchCmd, fetch: &dyn Fn(&str) -> Option<Vec<Place>>) {
    let current = || command.seq == shared.search_seq.load(Ordering::SeqCst);
    if !current() {
        return;
    }
    let query = command.query.trim();
    let places = if query.is_empty() {
        Vec::new()
    } else {
        fetch(query).unwrap_or_default()
    };
    // A newer search started while this one was on the wire: drop the answer.
    if !current() {
        return;
    }
    let next = Arc::new((command.query, places));
    shared.update(|p| {
        if *p.results == *next {
            false
        } else {
            p.results = next;
            true
        }
    });
}

fn search_loop(
    rx: Receiver<SearchCmd>,
    shared: Arc<Shared>,
    timing: Timing,
    fetch: &dyn Fn(&str) -> Option<Vec<Place>>,
) {
    let mut pending: Option<SearchCmd> = None;
    loop {
        let command = match &pending {
            Some(waiting) => {
                let wait = (waiting.at + timing.debounce).saturating_duration_since(Instant::now());
                match rx.recv_timeout(wait) {
                    Ok(command) => Some(command),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            None => match rx.recv() {
                Ok(command) => Some(command),
                Err(_) => break,
            },
        };
        if let Some(command) = command {
            offer_search(&mut pending, command);
        }
        if pending
            .as_ref()
            .is_some_and(|w| Instant::now() >= w.at + timing.debounce)
            && let Some(command) = pending.take()
        {
            run_search(&shared, command, fetch);
        }
    }
}

/// Cheap, thread-safe handle to the weather service. Clones share the same
/// worker threads; dropping the last clone stops them. The forecast worker
/// sleeps on its channel until a place is chosen, a search is made, or a cache
/// from an earlier run is shown.
#[derive(Clone)]
pub struct Weather {
    shared: Arc<Shared>,
    tx: Sender<Command>,
    search_tx: Sender<SearchCmd>,
}

impl Weather {
    /// Begins with `place`. What was kept of another one isn't used.
    pub fn spawn(
        notify: Arc<dyn Fn() + Send + Sync>,
        cache: Option<PathBuf>,
        place: Option<Place>,
    ) -> Weather {
        let now = unix_now();
        let cached = cache
            .as_deref()
            .and_then(|path| load_cache(path, now))
            .filter(|own| Some(&own.place) == place.as_ref());
        let shared = Arc::new(Shared::new(notify));
        let (tx, rx) = mpsc::channel();
        let (search_tx, search_rx) = mpsc::channel();
        let mut worker = Worker {
            place: None,
            forecast: None,
            status: Status::Off,
            next: None,
            failures: 0,
            cache: cache.clone(),
        };
        if let Some(forecast) = cached {
            let wait = (REFRESH_SECS - now.saturating_sub(forecast.fetched).max(0)).max(0) as u64;
            let forecast = Arc::new(forecast);
            {
                let mut published = shared.read();
                published.latest = Some(forecast.clone());
                published.status = Status::Ready;
            }
            worker.place = Some(forecast.place.clone());
            worker.forecast = Some(forecast);
            worker.status = Status::Ready;
            worker.next = Some(Instant::now() + Duration::from_secs(wait));
        } else if place.is_some() {
            worker.set_place(&shared, place);
        }
        let (forecast_shared, search_shared) = (shared.clone(), shared.clone());
        let forecast_cache = cache;
        std::thread::spawn(move || {
            forecast_loop(
                rx,
                forecast_shared,
                forecast_cache,
                worker,
                TIMING,
                &fetch_forecast,
            )
        });
        std::thread::spawn(move || search_loop(search_rx, search_shared, TIMING, &fetch_places));
        Weather {
            shared,
            tx,
            search_tx,
        }
    }

    pub fn set_place(&self, place: Option<Place>) {
        let _ = self.tx.send(Command::SetPlace(place));
    }

    pub fn latest(&self) -> Option<Arc<Forecast>> {
        self.shared.read().latest.clone()
    }

    pub fn status(&self) -> Status {
        self.shared.read().status
    }

    #[cfg(test)]
    pub fn refresh(&self) {
        let _ = self.tx.send(Command::Refresh);
    }

    pub fn search(&self, query: &str) {
        let seq = self.shared.search_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = self.search_tx.send(SearchCmd {
            seq,
            query: query.to_owned(),
            at: Instant::now(),
        });
    }

    pub fn results(&self) -> Arc<(String, Vec<Place>)> {
        self.shared.read().results.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    fn place(name: &str, latitude: f64, longitude: f64) -> Place {
        Place {
            name: name.into(),
            region: "R".into(),
            latitude,
            longitude,
        }
    }

    fn wait_until(mut ok: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && !ok() {
            std::thread::sleep(Duration::from_millis(2));
        }
        ok()
    }

    fn labels(f: &Forecast) -> Vec<u8> {
        f.hours.iter().map(|h| h.label_hour).collect()
    }
    fn epochs(f: &Forecast) -> Vec<i64> {
        f.hours.iter().map(|h| h.epoch).collect()
    }
    fn temps(f: &Forecast) -> Vec<f32> {
        f.hours.iter().map(|h| h.temperature).collect()
    }
    fn skies(f: &Forecast) -> Vec<Sky> {
        f.hours.iter().map(|h| h.sky).collect()
    }
    fn flags(f: &Forecast) -> Vec<bool> {
        f.hours.iter().map(|h| h.is_day).collect()
    }

    /// A compact answer: hours are (temperature, wmo code, is_day) from `at`; days are (epoch, max, min).
    fn answer(off: i64, at: i64, h: &[(f64, i64, bool)], d: &[(i64, f64, f64)]) -> Vec<u8> {
        let col = |f: &dyn Fn(usize) -> Value, n: usize| (0..n).map(f).collect::<Vec<_>>();
        let n = h.len();
        json!({
            "utc_offset_seconds": off,
            "current": {"time": at, "temperature_2m": 10.0, "is_day": 1, "weather_code": 1},
            "hourly": {"time": col(&|i| json!(at + i as i64 * 3600), n), "is_day": col(&|i| json!(i64::from(h[i].2)), n),
                       "temperature_2m": col(&|i| json!(h[i].0), n), "weather_code": col(&|i| json!(h[i].1), n)},
            "daily": {"time": col(&|i| json!(d[i].0), d.len()), "temperature_2m_min": col(&|i| json!(d[i].2), d.len()),
                      "temperature_2m_max": col(&|i| json!(d[i].1), d.len())},
        })
        .to_string()
        .into_bytes()
    }

    #[test]
    fn wmo_codes_map_to_sky() {
        use Sky::*;
        let cases: [(&[u8], Sky); 9] = [
            (&[0], Clear),
            (&[1, 2], PartlyCloudy),
            (&[3, 4, 255], Cloudy),
            (&[45, 48], Fog),
            (&[51, 53, 55, 56, 57], Drizzle),
            (&[61, 63, 65, 66, 67, 80, 81, 82], Rain),
            (&[71, 73, 75, 77, 85, 86], Snow),
            (&[95, 96, 99], Thunder),
            (&[10, 20, 30, 40, 50, 60, 70, 90, 100, 200], Cloudy),
        ];
        for (codes, sky) in cases {
            assert!(
                codes.iter().all(|&c| Sky::from_wmo(c) == sky),
                "{codes:?} -> {sky:?}"
            );
        }
    }

    #[test]
    fn labels_and_titles() {
        use Sky::*;
        let titles = [
            (Clear, true, "Sunny"),
            (Clear, false, "Clear"),
            (PartlyCloudy, true, "Partly Cloudy"),
            (PartlyCloudy, false, "Partly Cloudy"),
            (Cloudy, true, "Mostly Cloudy"),
            (Cloudy, false, "Mostly Cloudy"),
            (Fog, true, "Fog"),
            (Drizzle, false, "Drizzle"),
            (Rain, true, "Rain"),
            (Snow, false, "Snow"),
            (Thunder, true, "Thunderstorms"),
        ];
        for (sky, day, title) in titles {
            assert_eq!(sky.title(day), title);
        }
        let hours = [
            (0, "12AM", "00"),
            (1, "1AM", "01"),
            (6, "6AM", "06"),
            (11, "11AM", "11"),
            (12, "12PM", "12"),
            (13, "1PM", "13"),
            (18, "6PM", "18"),
            (23, "11PM", "23"),
            (24, "12AM", "00"),
        ];
        for (h, twelve, full) in hours {
            assert_eq!(hour_label(h, false), twelve, "hour {h}");
            assert_eq!(hour_label(h, true), full, "hour {h}");
        }
        let warm = [
            (15.9, false, "16°"),
            (15.4, false, "15°"),
            (-0.4, false, "0°"),
            (-0.6, false, "-1°"),
            (0.0, true, "32°"),
            (-40.0, true, "-40°"),
            (100.0, true, "212°"),
            (36.6, true, "98°"),
            (f32::NAN, false, "0°"),
        ];
        for (c, f, text) in warm {
            assert_eq!(degrees(c, f), text, "{c}");
        }
        assert_eq!(fahrenheit(0.0), 32.0);
        assert!((fahrenheit(36.6) - 97.88).abs() < 1e-3);
    }

    #[test]
    fn places_read_and_write_json() {
        let p = place("Zürich", 47.37, 8.55);
        let v = p.to_json();
        assert_eq!(Place::from_json(&v), Some(p.clone()));
        assert_eq!(
            (v["name"].as_str(), v["region"].as_str()),
            (Some("Zürich"), Some("R"))
        );
        let oslo = json!({"name": " Oslo ", "latitude": 59.91, "longitude": 10.75});
        let region = String::new();
        let trimmed = Place {
            name: "Oslo".into(),
            region,
            latitude: 59.91,
            longitude: 10.75,
        };
        assert_eq!(Place::from_json(&oslo), Some(trimmed));
        for bad in [
            json!(null),
            json!([]),
            json!({"name": "X"}),
            json!({"name": "X", "latitude": 91.0, "longitude": 0.0}),
            json!({"name": "X", "latitude": 0.0, "longitude": 181.0}),
            json!({"name": " ", "latitude": 0.0, "longitude": 0.0}),
            json!({"name": "X", "latitude": "1", "longitude": 0.0}),
            json!({"latitude": 1.0, "longitude": 2.0}),
        ] {
            assert_eq!(Place::from_json(&bad), None, "{bad}");
        }
    }

    #[test]
    fn parse_places_reads_results_and_skips_bad_ones() {
        let body = r#"{"results":[
            {"id":1,"name":"London","latitude":51.50853,"longitude":-0.12574,"country":"United Kingdom","admin1":"England"},
            {"id":2,"name":"London","latitude":42.9849,"longitude":-81.2453,"country":"Canada","admin1":"Ontario"},
            {"id":3,"name":"Tokyo","latitude":35.6895,"longitude":139.6917,"country":"Japan","admin1":"Tokyo"},
            {"id":4,"name":"Singapore","latitude":1.28967,"longitude":103.85007,"country":"Singapore","admin1":"Singapore"},
            {"name":"NoCoords"},{"name":"BadLat","latitude":91.0,"longitude":0.0},
            {"name":"","latitude":1.0,"longitude":1.0},{"name":"  Zürich  ","latitude":47.37,"longitude":8.55}
        ],"generationtime_ms":0.5}"#;
        let places = parse_places(body.as_bytes()).unwrap();
        assert_eq!(places.len(), 5);
        assert_eq!(places[0].name, "London");
        assert_eq!(
            (places[0].latitude, places[0].longitude),
            (51.50853, -0.12574)
        );
        assert_eq!(places[0].region, "England");
        assert_eq!(places[1].region, "Ontario");
        assert_eq!(places[2].region, "Japan"); // admin1 repeats the name, so the country is used
        assert_eq!(places[3].region, ""); // both repeat the name
        assert_eq!(
            (places[4].name.as_str(), places[4].region.as_str()),
            ("Zürich", "")
        );
        assert_eq!(parse_places(br#"{"generationtime_ms":0.05}"#), Some(vec![]));
        assert_eq!(parse_places(br#"{"results":null}"#), Some(vec![]));
        assert_eq!(parse_places(b"not json"), None);
        let many: Vec<String> = (0..20)
            .map(|i| format!(r#"{{"name":"P{i}","latitude":{i}.0,"longitude":1.0}}"#))
            .collect();
        let capped = format!(r#"{{"results":[{}]}}"#, many.join(","));
        assert_eq!(parse_places(capped.as_bytes()).unwrap().len(), PLACES);
    }

    /// A saved-looking answer from Open-Meteo for Amsterdam, 28 December 2026.
    const AMSTERDAM: &str = r#"{
        "latitude": 52.3676, "longitude": 4.9041, "generationtime_ms": 0.083, "utc_offset_seconds": 3600,
        "timezone": "Europe/Amsterdam", "timezone_abbreviation": "CET", "elevation": 0.0,
        "current_units": {"time": "unixtime", "temperature_2m": "°C", "is_day": "", "weather_code": "wmo code"},
        "current": {"time": 1798452900, "interval": 900, "temperature_2m": 7.4, "is_day": 1, "weather_code": 2},
        "hourly": {
            "time": [1798452000, 1798455600, 1798459200, 1798462800, 1798466400, 1798470000, 1798473600, 1798477200],
            "temperature_2m": [6.8, 7.1, 7.9, 8.4, 8.2, 7.6, 6.9, 6.1],
            "weather_code": [2, 2, 3, 61, 61, 80, 1, 0], "is_day": [1, 1, 1, 1, 1, 1, 0, 0]
        },
        "daily": {"time": [1798412400, 1798498800], "temperature_2m_max": [9.1, 8.3], "temperature_2m_min": [3.2, 2.8]}
    }"#;

    #[test]
    fn parses_a_real_answer() {
        use Sky::*;
        // 28 December 2026, 10:13:20 UTC: 11:13 in Amsterdam, so the first hour shown is 12:00.
        let now = 1_798_452_800;
        let amsterdam = place("Amsterdam", 52.3676, 4.9041);
        let f = parse_forecast(AMSTERDAM.as_bytes(), &amsterdam, now).expect("valid forecast");
        assert_eq!(f.place, amsterdam);
        assert_eq!((f.temperature, f.sky, f.is_day), (7.4, PartlyCloudy, true));
        assert_eq!((f.high, f.low, f.fetched), (9.1, 3.2, now));
        assert_eq!(epochs(&f)[0], 1_798_455_600);
        assert!(epochs(&f).windows(2).all(|w| w[1] - w[0] == 3600));
        assert_eq!(labels(&f), [12, 13, 14, 15, 16, 17]);
        assert_eq!(temps(&f), [7.1, 7.9, 8.4, 8.2, 7.6, 6.9]);
        assert_eq!(
            skies(&f),
            [PartlyCloudy, Cloudy, Rain, Rain, Rain, PartlyCloudy]
        );
        assert_eq!(flags(&f), [true, true, true, true, true, false]);
        assert!(f.hours[0].epoch > now && f.hours[0].epoch - now <= 3600);
        assert_eq!(f.sky.title(f.is_day), "Partly Cloudy");
        assert_eq!(degrees(f.temperature, false), "7°");
        assert_eq!(degrees(f.temperature, true), "45°");
    }

    #[test]
    fn first_hour_is_the_next_full_hour() {
        let p = place("X", 0.0, 0.0);
        let day = [(0i64, 12.0, 3.0)];
        let hours = [(5.0, 0, true); 8];
        let start = 1_700_000_000i64.div_euclid(3600) * 3600; // 22:00 UTC
        // Half past: the current hour is skipped and midnight wraps the labels.
        let f = parse_forecast(&answer(0, start, &hours, &day), &p, start + 800).unwrap();
        assert_eq!((f.hours.len(), epochs(&f)[0]), (6, start + 3600));
        assert_eq!(labels(&f), [23, 0, 1, 2, 3, 4]);
        // Exactly on the hour: the next full hour is still the one after it.
        let f = parse_forecast(&answer(0, start, &hours, &day), &p, start).unwrap();
        assert_eq!(f.hours[0].epoch, start + 3600);
        // A late series starts at its first future hour, even when it is short.
        let late = answer(0, start + 2 * 3600, &[(5.0, 0, true); 4], &day);
        let f = parse_forecast(&late, &p, start + 60).unwrap();
        assert_eq!(
            epochs(&f),
            [start + 7200, start + 10800, start + 14400, start + 18000]
        );
        // Nothing in the future: not usable.
        let past = answer(0, start - 5 * 3600, &[(5.0, 0, true); 5], &day);
        assert!(parse_forecast(&past, &p, start).is_none());
        // More than six future hours: cut to six.
        let long = answer(0, start - 3600, &[(5.0, 0, true); 12], &day);
        let f = parse_forecast(&long, &p, start).unwrap();
        assert_eq!(epochs(&f).len(), 6);
        assert_eq!(f.hours[5].epoch, start + 6 * 3600);
    }

    #[test]
    fn hours_wrap_at_local_midnight() {
        use Sky::*;
        let p = place("Cupertino", 37.32, -122.03);
        let base = 1_798_394_400; // 2026-12-27 10:00 in Cupertino (UTC-8)
        let start = base + 13 * 3600; // 23:00 local
        let codes = [0, 1, 2, 3, 45, 51, 61, 95];
        let hours: Vec<_> = (0..8).map(|i| (10.0 + i as f64, codes[i], i < 3)).collect();
        let days = [(base - 10 * 3600, 17.0, 8.0), (base + 14 * 3600, 15.0, 7.0)];
        let f = parse_forecast(&answer(-8 * 3600, start, &hours, &days), &p, start + 1800).unwrap();
        assert_eq!((f.high, f.low), (17.0, 8.0));
        assert_eq!(labels(&f), [0, 1, 2, 3, 4, 5]);
        assert_eq!(epochs(&f)[0], base + 14 * 3600);
        assert_eq!(temps(&f), [11.0, 12.0, 13.0, 14.0, 15.0, 16.0]);
        assert_eq!(
            skies(&f),
            [PartlyCloudy, PartlyCloudy, Cloudy, Fog, Drizzle, Rain]
        );
        assert_eq!(flags(&f), [true, true, false, false, false, false]);
    }

    #[test]
    fn hours_across_dst_changes() {
        let p = place("Amsterdam", 52.37, 4.90);
        let day = [(0i64, 12.0, 4.0)];
        let hours = [(9.0, 0, true); 8];
        // Spring forward, 2026-03-29 01:00 UTC: 02:00 CET becomes 03:00 CEST.
        // Fetched at 01:05 UTC (03:05 CEST): the first hour shown is 04:00, never 02:00.
        let t: i64 = 1_774_746_300;
        let start = t.div_euclid(3600) * 3600;
        let f = parse_forecast(&answer(7200, start, &hours, &day), &p, t).unwrap();
        assert_eq!(labels(&f), [4, 5, 6, 7, 8, 9]);
        assert_eq!(epochs(&f)[0], start + 3600);
        assert!(epochs(&f).windows(2).all(|w| w[1] - w[0] == 3600));
        // Fall back, 2026-10-25 01:00 UTC: 03:00 CEST becomes 02:00 CET.
        // Fetched at 01:05 UTC (02:05 CET, the repeated hour): the list moves on to 03:00.
        let t: i64 = 1_792_890_300;
        let start = t.div_euclid(3600) * 3600;
        let f = parse_forecast(&answer(3600, start, &hours, &day), &p, t).unwrap();
        assert_eq!(labels(&f), [3, 4, 5, 6, 7, 8]);
        assert_eq!(epochs(&f)[0], start + 3600);
        assert!(epochs(&f).windows(2).all(|w| w[1] - w[0] == 3600));
    }

    #[test]
    fn today_is_chosen_across_the_year_change() {
        let p = place("London", 51.5, -0.12);
        let hours = [(4.0, 3, false); 8];
        let dec31 = 1_798_675_200;
        let jan1 = dec31 + 86_400;
        // UTC: 2026-12-31 23:30, next full hour is 2027-01-01 00:00.
        let start = dec31 + 23 * 3600;
        let days = [(dec31, 4.0, -2.5), (jan1, 6.0, -1.0)];
        let f = parse_forecast(&answer(0, start, &hours, &days), &p, start + 1800).unwrap();
        assert_eq!((f.high, f.low, f.hours[0].epoch), (4.0, -2.5, jan1));
        assert_eq!(labels(&f), [0, 1, 2, 3, 4, 5]);
        // New York (UTC-5): 2027-01-01 03:30 UTC is still 2026-12-31 22:30 there.
        let start = jan1 + 3 * 3600;
        let days = [
            (jan1 - 5 * 3600, 3.0, -4.0),
            (jan1 + 86_400 - 5 * 3600, 7.0, 1.0),
        ];
        let f = parse_forecast(&answer(-5 * 3600, start, &hours, &days), &p, start + 1800).unwrap();
        assert_eq!(
            (f.high, f.low, f.hours[0].epoch),
            (3.0, -4.0, jan1 + 4 * 3600)
        );
        assert_eq!(labels(&f), [23, 0, 1, 2, 3, 4]);
    }

    #[test]
    fn rejects_damaged_and_oversized_answers() {
        use Sky::*;
        let p = place("X", 0.0, 0.0);
        let ok = br#"{"utc_offset_seconds":0,"current":{"temperature_2m":1.0,"weather_code":0},"hourly":{"time":[3600]},"daily":{"time":[0]}}"#;
        let f = parse_forecast(ok, &p, 0).unwrap();
        assert_eq!((f.high, f.low), (1.0, 1.0)); // no daily temperatures: today is the current one
        for bad in [
            &b""[..], b"{}", b"not json", br#"{"error":true,"reason":"Latitude must be in range"}"#,
            br#"{"utc_offset_seconds":0,"current":{"temperature_2m":1.0,"weather_code":0}}"#,
            br#"{"current":{"temperature_2m":1.0,"weather_code":0},"hourly":{"time":[3600]}}"#,
            br#"{"current":{"temperature_2m":1.0,"weather_code":0},"hourly":{"time":[3600]},"daily":{"time":[]}}"#,
            br#"{"current":{"temperature_2m":1.0},"hourly":{"time":[3600]},"daily":{"time":[0]}}"#,
            br#"{"current":{"weather_code":0},"hourly":{"time":[3600]},"daily":{"time":[0]}}"#,
            br#"{"current":{"temperature_2m":1.0,"weather_code":0},"hourly":{"temperature_2m":[1.0]},"daily":{"time":[0]}}"#,
            br#"{"current":{"temperature_2m":1.0,"weather_code":0},"hourly":{"time":["x"]},"daily":{"time":[0]}}"#,
            &[0xff, 0xfe, 0x00],
        ] {
            assert!(parse_forecast(bad, &p, 0).is_none(), "{:?}", String::from_utf8_lossy(bad));
        }
        let huge = vec![b' '; MAX_BODY + 1];
        assert!(parse_forecast(&huge, &p, 0).is_none() && parse_places(&huge).is_none());

        // Wild values fall back instead of panicking.
        let wild = br#"{"utc_offset_seconds":null,"current":{"temperature_2m":1e300,"is_day":0,"weather_code":1000000000000},
            "hourly":{"time":[3600,7200,10800],"temperature_2m":[null,5.0],"weather_code":[null,999,-5],"is_day":[null,1]},
            "daily":{"time":[0,86400],"temperature_2m_max":[null,-5.0],"temperature_2m_min":[null,10.0]}}"#;
        let f = parse_forecast(wild, &p, 0).unwrap();
        assert_eq!(
            (f.temperature, f.high, f.low),
            (f32::MAX, f32::MAX, f32::MAX)
        );
        assert_eq!((f.sky, f.is_day), (Cloudy, false));
        assert_eq!(temps(&f), [f32::MAX, 5.0, f32::MAX]);
        assert_eq!(skies(&f), [Cloudy, Cloudy, Cloudy]);
        assert_eq!(flags(&f), [false, true, false]);
        // A minimum above the maximum is swapped.
        let swap = answer(0, 3600, &[(1.0, 0, true); 2], &[(0, -5.0, 10.0)]);
        let f = parse_forecast(&swap, &p, 0).unwrap();
        assert_eq!((f.high, f.low), (10.0, -5.0));
    }

    #[test]
    fn cache_roundtrip_freshness_and_damage() {
        let now = 1_800_000_000;
        assert!(cache_is_fresh(now, now) && cache_is_fresh(now - 6 * 3600 + 1, now));
        assert!(!cache_is_fresh(now - 6 * 3600, now) && !cache_is_fresh(now + SKEW_SECS + 1, now));
        assert!(cache_is_fresh(now + SKEW_SECS, now));
        assert!(!cache_is_fresh(i64::MIN, now) && !cache_is_fresh(i64::MAX, now));

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("weather.json");
        let cache = Some(path.clone());
        let mut f = Forecast::sample();
        f.place = place("Zürich", 47.37, 8.55);
        f.fetched = now - 60;
        write_cache(&cache, &f);
        assert!(path.exists() && !path.with_extension("json.tmp").exists());
        assert_eq!(load_cache(&path, now), Some(f.clone()));
        assert_eq!(load_cache(&path, now + 6 * 3600), None);
        assert_eq!(load_cache(&dir.path().join("missing.json"), now), None);
        assert_eq!(load_cache(dir.path(), now), None);

        let good = serde_json::to_value(&f).unwrap();
        let changes: [fn(&mut Value); 8] = [
            |v| v["hours"][0]["sky"] = json!("Storm"),
            |v| v["hours"][0]["label_hour"] = json!(24),
            |v| v["hours"][0]["temperature"] = json!(null),
            |v| v["hours"] = json!([]),
            |v| v["hours"] = json!([1, 2, 3, 4, 5, 6, 7]),
            |v| v["place"]["latitude"] = json!(100.0),
            |v| v["temperature"] = json!("warm"),
            |v| v["is_day"] = json!(1),
        ];
        for change in changes {
            let mut v = good.clone();
            change(&mut v);
            fs::write(&path, v.to_string()).unwrap();
            assert_eq!(load_cache(&path, now), None);
        }
        let mut stale = good.clone();
        stale["fetched"] = json!(now - 7 * 3600);
        fs::write(&path, stale.to_string()).unwrap();
        assert_eq!(load_cache(&path, now), None);
        for bytes in [&b"{broken"[..], b"", b"null", b"[]"] {
            fs::write(&path, bytes).unwrap();
            assert_eq!(load_cache(&path, now), None);
        }
        fs::write(&path, vec![b' '; MAX_CACHE as usize + 1]).unwrap();
        assert_eq!(load_cache(&path, now), None);
        let mut bad = f.clone();
        bad.place.latitude = f64::NAN;
        fs::write(&path, serde_json::to_vec(&bad).unwrap()).unwrap();
        assert_eq!(load_cache(&path, now), None);
        let mut bad = f.clone();
        bad.hours[0].temperature = f32::INFINITY;
        fs::write(&path, serde_json::to_vec(&bad).unwrap()).unwrap();
        assert_eq!(load_cache(&path, now), None);

        write_cache(&cache, &f);
        remove_cache(&cache);
        assert!(!path.exists());
        remove_cache(&cache);
        write_cache(&None, &f);
        remove_cache(&None);
    }

    // ----- Worker threads (no network: fetch is injected) -----

    fn quick(refresh: u64, backoff: [u64; 3], debounce: u64) -> Timing {
        let ms = Duration::from_millis;
        Timing {
            refresh: ms(refresh),
            backoff: backoff.map(ms),
            debounce: ms(debounce),
        }
    }

    fn counter() -> (Arc<AtomicUsize>, Arc<dyn Fn() + Send + Sync>) {
        let notes = Arc::new(AtomicUsize::new(0));
        let count = notes.clone();
        (
            notes,
            Arc::new(move || {
                count.fetch_add(1, Ordering::SeqCst);
            }),
        )
    }

    #[test]
    fn backoff_grows_and_caps() {
        let t = TIMING;
        let waits: Vec<u64> = (0..=5).map(|n| backoff(n, &t).as_secs()).collect();
        assert_eq!(waits, [30, 30, 120, 600, 600, 600]);
        assert_eq!(backoff(u32::MAX, &t), Duration::from_secs(600));
    }

    #[test]
    fn handles_are_send_sync_clone() {
        fn check<T: Send + Sync + Clone>() {}
        check::<Weather>();
        check::<Arc<Forecast>>();
        check::<Place>();
    }

    fn off(cache: Option<PathBuf>) -> Worker {
        Worker {
            place: None,
            forecast: None,
            status: Status::Off,
            next: None,
            failures: 0,
            cache,
        }
    }

    type Get = Arc<dyn Fn(&Place) -> Option<Forecast> + Send + Sync>;

    /// A fetch that counts calls and returns the call count as the temperature.
    fn counting(ok: Arc<AtomicBool>) -> (Arc<AtomicUsize>, Get) {
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let get = move |p: &Place| {
            let n = count.fetch_add(1, Ordering::SeqCst) + 1;
            let mut f = Forecast::sample();
            f.place = p.clone();
            f.temperature = n as f32;
            ok.load(Ordering::SeqCst).then_some(f)
        };
        (calls, Arc::new(get))
    }

    #[test]
    fn forecast_worker_lifecycle() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("weather.json");
        let ok = Arc::new(AtomicBool::new(true));
        let (calls, get) = counting(ok.clone());
        let (notes, notify) = counter();
        let shared = Arc::new(Shared::new(notify));
        let (tx, rx) = mpsc::channel();
        let loop_shared = shared.clone();
        let thread_cache = cache.clone();
        let worker = off(Some(cache.clone()));
        let timing = quick(10_000, [20, 30, 40], 20);
        let thread = std::thread::spawn(move || {
            forecast_loop(rx, loop_shared, Some(thread_cache), worker, timing, &*get)
        });
        let (status, latest) = (|| shared.read().status, || shared.read().latest.clone());
        let notified = || notes.load(Ordering::SeqCst);
        let call_count = || calls.load(Ordering::SeqCst);

        // Nothing happens before a place is chosen; refresh without one does nothing.
        std::thread::sleep(Duration::from_millis(30));
        tx.send(Command::Refresh).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(
            (call_count(), status(), notified(), latest().is_some()),
            (0, Status::Off, 0, false)
        );

        // Choosing a place: Loading, then Ready with the forecast and the cache.
        let first = place("Alpha", 10.0, 20.0);
        tx.send(Command::SetPlace(Some(first.clone()))).unwrap();
        assert!(wait_until(|| status() == Status::Ready));
        let got = latest().unwrap();
        assert_eq!((got.place.clone(), got.temperature), (first.clone(), 1.0));
        assert!(unix_now() - got.fetched <= 2, "worker stamps fetched");
        assert_eq!((call_count(), notified()), (1, 2));
        assert_eq!(
            load_cache(&cache, unix_now()).map(|f| f.place),
            Some(first.clone())
        );

        // The same place again changes nothing.
        tx.send(Command::SetPlace(Some(first.clone()))).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!((call_count(), notified()), (1, 2));

        // A manual refresh goes through Loading, then Ready with a new forecast.
        tx.send(Command::Refresh).unwrap();
        assert!(wait_until(|| latest()
            .is_some_and(|f| f.temperature == 2.0)
            && status() == Status::Ready));
        assert_eq!(
            (
                notified(),
                load_cache(&cache, unix_now()).map(|f| f.temperature)
            ),
            (4, Some(2.0))
        );

        // A failed refresh keeps the last forecast and reports Offline once.
        ok.store(false, Ordering::SeqCst);
        tx.send(Command::Refresh).unwrap();
        assert!(wait_until(|| status() == Status::Offline));
        let kept = latest().unwrap();
        assert_eq!((kept.temperature, notified()), (2.0, 6));
        // Further failures retry with backoff, keep the forecast and stay quiet.
        let failed = call_count();
        assert!(wait_until(|| call_count() >= failed + 3));
        assert_eq!((status(), notified()), (Status::Offline, 6));
        assert!(Arc::ptr_eq(&latest().unwrap(), &kept));

        // Recovery: Ready with the new forecast, without a Loading state in between.
        ok.store(true, Ordering::SeqCst);
        assert!(wait_until(|| status() == Status::Ready));
        let n = call_count();
        assert_eq!((latest().unwrap().temperature, notified()), (n as f32, 7));

        // Changing the place drops the old forecast and cache, then loads the new one.
        let second = place("Beta", -30.0, 40.0);
        tx.send(Command::SetPlace(Some(second.clone()))).unwrap();
        assert!(wait_until(
            || status() == Status::Ready && latest().is_some_and(|f| f.place == second)
        ));
        assert_eq!(
            (notified(), load_cache(&cache, unix_now()).map(|f| f.place)),
            (9, Some(second))
        );

        // Turning it off clears everything and removes the cache.
        tx.send(Command::SetPlace(None)).unwrap();
        assert!(wait_until(|| status() == Status::Off));
        assert!(latest().is_none() && !cache.exists());
        assert_eq!(notified(), 10);
        let at_off = call_count();
        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(
            (call_count(), notified(), status()),
            (at_off, 10, Status::Off)
        );
        drop(tx);
        thread.join().unwrap();
    }

    #[test]
    fn forecast_worker_refreshes_periodically_and_backs_off() {
        let ok = Arc::new(AtomicBool::new(true));
        let (calls, get) = counting(ok.clone());
        let (notes, notify) = counter();
        let shared = Arc::new(Shared::new(notify));
        let (tx, rx) = mpsc::channel();
        let loop_shared = shared.clone();
        let timing = quick(300, [15, 25, 35], 20);
        let thread = std::thread::spawn(move || {
            forecast_loop(rx, loop_shared, None, off(None), timing, &*get)
        });
        let (status, latest) = (|| shared.read().status, || shared.read().latest.clone());
        let notified = || notes.load(Ordering::SeqCst);

        tx.send(Command::SetPlace(Some(place("Alpha", 0.0, 0.0))))
            .unwrap();
        assert!(wait_until(|| status() == Status::Ready));
        assert_eq!(latest().unwrap().temperature, 1.0);
        // The refresh timer fires by itself and publishes a new forecast.
        assert!(wait_until(|| latest().is_some_and(|f| f.temperature >= 2.0)));
        assert_eq!((status(), notified()), (Status::Ready, 3));

        // Failures keep the last forecast, go Offline once and then retry.
        ok.store(false, Ordering::SeqCst);
        assert!(wait_until(|| status() == Status::Offline));
        let kept = latest().unwrap();
        let quiet = notified();
        let failed = calls.load(Ordering::SeqCst);
        assert!(wait_until(|| calls.load(Ordering::SeqCst) >= failed + 3));
        assert_eq!((status(), notified()), (Status::Offline, quiet));
        assert!(Arc::ptr_eq(&latest().unwrap(), &kept));

        // Recovery.
        ok.store(true, Ordering::SeqCst);
        assert!(wait_until(|| status() == Status::Ready));
        assert!(latest().unwrap().temperature > kept.temperature);
        assert_eq!(notified(), quiet + 1);
        drop(tx);
        thread.join().unwrap();
    }

    #[test]
    fn forecast_worker_retries_when_the_first_fetch_fails() {
        let ok = Arc::new(AtomicBool::new(false));
        let (calls, get) = counting(ok.clone());
        let (notes, notify) = counter();
        let shared = Arc::new(Shared::new(notify));
        let (tx, rx) = mpsc::channel();
        let loop_shared = shared.clone();
        let timing = quick(10_000, [15, 25, 35], 20);
        let thread = std::thread::spawn(move || {
            forecast_loop(rx, loop_shared, None, off(None), timing, &*get)
        });
        let (status, latest) = (|| shared.read().status, || shared.read().latest.clone());
        let notified = || notes.load(Ordering::SeqCst);

        tx.send(Command::SetPlace(Some(place("Gamma", 0.0, 0.0))))
            .unwrap();
        assert!(wait_until(|| status() == Status::Offline));
        assert!(latest().is_none());
        assert_eq!(notified(), 2); // Loading, Offline
        // The retry shows Loading again (still nothing to show) and then Offline.
        assert!(wait_until(
            || calls.load(Ordering::SeqCst) >= 2 && notified() >= 4
        ));
        ok.store(true, Ordering::SeqCst);
        assert!(wait_until(
            || status() == Status::Ready && latest().is_some()
        ));
        drop(tx);
        thread.join().unwrap();
    }

    #[test]
    fn spawn_without_a_place_is_off_and_silent() {
        let (notes, notify) = counter();
        let weather = Weather::spawn(notify, None, None);
        let clone = weather.clone();
        drop(weather);
        std::thread::sleep(Duration::from_millis(30));
        assert!(clone.latest().is_none());
        assert_eq!(
            (clone.status(), notes.load(Ordering::SeqCst)),
            (Status::Off, 0)
        );
        assert_eq!(*clone.results(), (String::new(), Vec::new()));
        clone.set_place(None);
        clone.refresh();
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(
            (clone.status(), notes.load(Ordering::SeqCst)),
            (Status::Off, 0)
        );
    }

    #[test]
    fn spawn_shows_a_fresh_cache_and_clears_it_when_turned_off() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("weather.json");
        let mut forecast = Forecast::sample();
        forecast.place = place("Testville", 1.0, 2.0);
        forecast.fetched = unix_now();
        write_cache(&Some(path.clone()), &forecast);
        let (notes, notify) = counter();
        let weather = Weather::spawn(notify, Some(path.clone()), Some(forecast.place.clone()));
        assert_eq!(
            (
                weather.status(),
                weather.latest().as_deref(),
                notes.load(Ordering::SeqCst)
            ),
            (Status::Ready, Some(&forecast), 0)
        );

        // The same place is a no-op: the cache stays and nothing is fetched.
        weather.set_place(Some(place("Testville", 1.0, 2.0)));
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(weather.status(), Status::Ready);
        assert_eq!(weather.latest().as_deref(), Some(&forecast));
        assert_eq!(notes.load(Ordering::SeqCst), 0);

        weather.set_place(None);
        assert!(wait_until(|| weather.status() == Status::Off));
        assert!(weather.latest().is_none() && !path.exists());
        assert_eq!(notes.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn spawn_ignores_a_stale_cache() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("weather.json");
        let mut forecast = Forecast::sample();
        forecast.fetched = unix_now() - 7 * 3600;
        write_cache(&Some(path.clone()), &forecast);
        let weather = Weather::spawn(Arc::new(|| {}), Some(path.clone()), None);
        assert_eq!(
            (weather.status(), weather.latest().is_some(), path.exists()),
            (Status::Off, false, true)
        );
    }

    #[test]
    fn what_was_kept_of_another_place_asks_for_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("weather.json");
        let mut forecast = Forecast::sample();
        // This one would be asked for again at once.
        forecast.fetched = unix_now() - 3600;
        write_cache(&Some(path.clone()), &forecast);
        let (notes, notify) = counter();
        let weather = Weather::spawn(notify, Some(path), None);
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(weather.status(), Status::Off);
        assert!(weather.latest().is_none());
        assert_eq!(notes.load(Ordering::SeqCst), 0);
    }

    type Find = Arc<dyn Fn(&str) -> Option<Vec<Place>> + Send + Sync>;

    #[test]
    fn search_debounces_and_keeps_only_the_newest_query() {
        let queries = Arc::new(Mutex::new(Vec::<String>::new()));
        let fetched = Arc::new(Mutex::new(None::<Instant>));
        let get: Find = {
            let (queries, fetched) = (queries.clone(), fetched.clone());
            Arc::new(move |q: &str| {
                queries.lock().unwrap().push(q.to_owned());
                *fetched.lock().unwrap() = Some(Instant::now());
                Some(vec![place(q, 1.0, 2.0)])
            })
        };
        let (notes, notify) = counter();
        let shared = Arc::new(Shared::new(notify));
        let (tx, rx) = mpsc::channel();
        let loop_shared = shared.clone();
        let thread =
            std::thread::spawn(move || search_loop(rx, loop_shared, quick(0, [0; 3], 40), &*get));
        let results = || shared.read().results.clone();
        let search = |query: &str, seq: u64| {
            shared.search_seq.store(seq, Ordering::SeqCst);
            tx.send(SearchCmd {
                seq,
                query: query.into(),
                at: Instant::now(),
            })
            .unwrap();
        };

        search("L", 1);
        std::thread::sleep(Duration::from_millis(5));
        search("Lo", 2);
        std::thread::sleep(Duration::from_millis(5));
        let sent = Instant::now();
        search("London", 3);
        assert!(results().0.is_empty());
        assert!(wait_until(|| results().0 == "London"));
        assert_eq!(results().1, vec![place("London", 1.0, 2.0)]);
        assert_eq!(*queries.lock().unwrap(), ["London"]);
        let waited = fetched.lock().unwrap().unwrap().duration_since(sent);
        assert!(
            waited >= Duration::from_millis(35),
            "waited for the debounce"
        );
        assert_eq!(notes.load(Ordering::SeqCst), 1);

        // The same query with the same answer again: a new fetch, no second notification.
        search("London", 4);
        assert!(wait_until(|| queries.lock().unwrap().len() == 2));
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(notes.load(Ordering::SeqCst), 1);
        drop(tx);
        thread.join().unwrap();

        // Only the highest sequence number stays pending.
        let mut pending = None;
        let cmd = |seq, query: &str| SearchCmd {
            seq,
            query: query.into(),
            at: Instant::now(),
        };
        offer_search(&mut pending, cmd(2, "b"));
        offer_search(&mut pending, cmd(1, "a"));
        assert_eq!(
            pending.as_ref().map(|c| (c.seq, c.query.as_str())),
            Some((2, "b"))
        );
        offer_search(&mut pending, cmd(3, "c"));
        assert_eq!(
            pending.as_ref().map(|c| (c.seq, c.query.as_str())),
            Some((3, "c"))
        );
    }

    #[test]
    fn search_drops_stale_answers_and_handles_empty_and_failed_queries() {
        let queries = Arc::new(Mutex::new(Vec::<String>::new()));
        let slow_done = Arc::new(AtomicBool::new(false));
        let get: Find = {
            let (queries, slow_done) = (queries.clone(), slow_done.clone());
            Arc::new(move |q: &str| {
                queries.lock().unwrap().push(q.to_owned());
                match q {
                    "fail" => None,
                    "slow" => {
                        std::thread::sleep(Duration::from_millis(45));
                        slow_done.store(true, Ordering::SeqCst);
                        Some(vec![place("slow", 0.0, 0.0)])
                    }
                    other => Some(vec![place(other, 0.0, 0.0)]),
                }
            })
        };
        let (notes, notify) = counter();
        let shared = Arc::new(Shared::new(notify));
        let (tx, rx) = mpsc::channel();
        let loop_shared = shared.clone();
        let thread =
            std::thread::spawn(move || search_loop(rx, loop_shared, quick(0, [0; 3], 15), &*get));
        let results = || shared.read().results.clone();
        let mut seq = 0;
        let mut search = |query: &str| {
            seq += 1;
            shared.search_seq.store(seq, Ordering::SeqCst);
            tx.send(SearchCmd {
                seq,
                query: query.into(),
                at: Instant::now(),
            })
            .unwrap();
        };

        search("slow");
        assert!(wait_until(|| queries
            .lock()
            .unwrap()
            .contains(&"slow".to_owned())));
        search("fast");
        assert!(wait_until(|| results().0 == "fast"));
        assert!(wait_until(|| slow_done.load(Ordering::SeqCst)));
        std::thread::sleep(Duration::from_millis(10));
        let got = (
            results().0.clone(),
            results().1[0].name.clone(),
            notes.load(Ordering::SeqCst),
        );
        assert_eq!(got, ("fast".into(), "fast".into(), 1));

        // Whitespace only: answered with nothing, no fetch.
        search("   ");
        assert!(wait_until(|| results().0 == "   "));
        assert!(results().1.is_empty());
        // Surrounding spaces are trimmed for the fetch, the raw query is kept.
        search("  Zürich  ");
        assert!(wait_until(|| results().0 == "  Zürich  "));
        assert_eq!(results().1[0].name, "Zürich");
        // Failure answers the newest query with an empty list.
        let before = notes.load(Ordering::SeqCst);
        search("fail");
        assert!(wait_until(|| results().0 == "fail"));
        assert!(results().1.is_empty());
        assert_eq!(notes.load(Ordering::SeqCst), before + 1);
        // Clearing the field publishes an empty answer without a fetch.
        search("");
        assert!(wait_until(
            || results().0.is_empty() && results().1.is_empty()
        ));
        assert_eq!(notes.load(Ordering::SeqCst), before + 2);
        assert_eq!(*queries.lock().unwrap(), ["slow", "fast", "Zürich", "fail"]);
        drop(tx);
        thread.join().unwrap();
    }

    // ----- Real network: run only by its full name -----

    #[test]
    #[ignore = "uses the real network"]
    fn live_open_meteo_amsterdam() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cache = dir.path().join("weather.json");
        let weather = Weather::spawn(Arc::new(|| {}), Some(cache.clone()), None);
        assert_eq!(
            (weather.status(), weather.latest().is_some()),
            (Status::Off, false)
        );

        weather.search("Amsterdam");
        let deadline = Instant::now() + Duration::from_secs(20);
        while weather.results().0 != "Amsterdam" && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(25));
        }
        let results = weather.results();
        let place = results.1.first().cloned().expect("a place for Amsterdam");
        println!(
            "search: answered={} places={} first={}, {}",
            results.0 == "Amsterdam",
            results.1.len(),
            place.name,
            place.region
        );

        weather.set_place(Some(place.clone()));
        let deadline = Instant::now() + Duration::from_secs(25);
        while weather.status() != Status::Ready && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(weather.status(), Status::Ready, "forecast arrived");
        let f = weather.latest().expect("forecast");
        println!(
            "place={} temp={} sky={:?} day={} high={} low={} fetched={}",
            f.place.name, f.temperature, f.sky, f.is_day, f.high, f.low, f.fetched
        );
        for h in &f.hours {
            println!(
                "hour label={} epoch={} temp={} sky={:?} day={}",
                h.label_hour, h.epoch, h.temperature, h.sky, h.is_day
            );
        }
        assert_eq!(f.place, place);
        assert!(
            f.temperature.is_finite() && f.high.is_finite() && f.low.is_finite() && f.low <= f.high
        );
        assert_eq!(f.hours.len(), HOURS);
        assert!(epochs(&f).windows(2).all(|w| w[1] - w[0] == 3600));
        assert!(f.hours[0].epoch > f.fetched - 3600 && f.hours[0].epoch <= f.fetched + 3600);
        assert!(cache.exists());

        let second = Weather::spawn(
            Arc::new(|| {}),
            Some(cache.clone()),
            weather.latest().map(|own| own.place.clone()),
        );
        println!(
            "cache at start: latest={} status={:?}",
            second.latest().is_some(),
            second.status()
        );
        assert_eq!(
            (second.status(), second.latest().is_some()),
            (Status::Ready, true)
        );
    }
}
