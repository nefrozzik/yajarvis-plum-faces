type Screen = [u8; 31];
use std::{
    fs,
    io::Write,
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const LED: &str = "/sys/class/leds/plum:white:clock";
fn path(i: usize) -> String {
    let part = if i < 28 {
        format!("{}{}", (b'A' + (i % 7) as u8) as char, i / 7)
    } else {
        ["DH", "DM", "DL"][i - 28].into()
    };
    format!("{LED}{part}/brightness")
}

pub fn supported() -> bool {
    (0..31).all(|n| Path::new(&path(n)).exists())
}
// Only map the two known ALSA *playback* sums, read-only. Validate sizes and
// re-check the id on each poll because ALSA recreates it between streams.
#[derive(Default)]
pub struct Audio {
    #[cfg(target_os = "linux")]
    mapping: Option<Mapping>,
    #[cfg(target_os = "linux")]
    hash: Option<u64>,
    pub pcm: Vec<i32>,
}
#[cfg(target_os = "linux")]
struct Mapping {
    id: i32,
    ptr: *const i32,
    len: usize,
}
#[cfg(target_os = "linux")]
impl Drop for Mapping {
    fn drop(&mut self) {
        unsafe {
            libc::shmdt(self.ptr.cast());
        }
    }
}
impl Audio {
    #[cfg(target_os = "linux")]
    pub fn refresh(&mut self, source: usize) -> bool {
        let (key, bytes) = if source == 1 {
            (672212, 30720)
        } else {
            (1025, 61440)
        };
        let id = unsafe { libc::shmget(key, 0, 0o444) };
        if id < 0 {
            self.mapping = None;
            self.hash = None;
            return false;
        }
        if self.mapping.as_ref().is_none_or(|m| m.id != id) {
            self.mapping = None;
            self.hash = None;
            let mut ds: libc::shmid_ds = unsafe { std::mem::zeroed() };
            if unsafe { libc::shmctl(id, libc::IPC_STAT, &mut ds) } != 0 || ds.shm_segsz != bytes {
                return false;
            }
            let ptr = unsafe { libc::shmat(id, std::ptr::null(), libc::SHM_RDONLY) };
            if ptr as isize == -1 || ptr.is_null() {
                return false;
            }
            self.mapping = Some(Mapping {
                id,
                ptr: ptr.cast(),
                len: bytes / 4,
            });
            self.pcm.resize(bytes / 4, 0);
        }
        let m = self.mapping.as_ref().unwrap();
        let mut h = 0u64;
        for (i, sample) in self.pcm.iter_mut().take(m.len).enumerate() {
            let v = unsafe { m.ptr.add(i).read_volatile() };
            *sample = v;
            if i % 31 == 0 {
                h = h.rotate_left(7) ^ (v as u32 as u64);
            }
        }
        self.hash.replace(h) != Some(h)
    }
    #[cfg(not(target_os = "linux"))]
    pub fn refresh(&mut self, _source: usize) -> bool {
        false
    }
}
const DIGITS: [u8; 10] = [63, 6, 91, 79, 102, 109, 125, 7, 127, 111];
fn time(frame: &Screen) -> Option<u64> {
    let mut t = 0;
    for i in 0..4 {
        let mask = (0..7).fold(0, |bits, k| bits | (((frame[7 * i + k] > 0) as u8) << k));
        t = t * 10
            + if i == 0 && mask == 0 {
                0
            } else {
                DIGITS.iter().position(|&m| m == mask)? as u64
            };
    }
    (t / 100 < 24 && t % 100 < 60).then_some((t / 100) * 60 + t % 100)
}
fn minutes() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        / 60
}
fn advanced(mut frame: Screen, elapsed: u64) -> Screen {
    if elapsed > 0
        && let Some(base) = time(&frame)
    {
        let now = (base + elapsed) % 1440;
        let level = *frame[..28].iter().max().unwrap();
        let blank = frame[..7].iter().all(|&x| x == 0);
        for (i, d) in [now / 600, (now / 60) % 10, now % 60 / 10, now % 10]
            .into_iter()
            .enumerate()
        {
            for j in 0..7 {
                frame[7 * i + j] =
                    if DIGITS[d as usize] & (1 << j) != 0 && !(blank && i == 0 && d == 0) {
                        level
                    } else {
                        0
                    };
            }
        }
    }
    frame
}
fn segment(i: usize) -> Option<u8> {
    fs::read_to_string(path(i)).ok()?.trim().parse().ok()
}
fn snapshot() -> Option<Screen> {
    let mut frame = [0; 31];
    for (i, v) in frame.iter_mut().enumerate() {
        *v = segment(i)?;
    }
    Some(frame)
}
fn write_led(i: usize, v: u8) -> bool {
    fs::OpenOptions::new()
        .write(true)
        .open(path(i))
        .and_then(|mut f| f.write_all(v.to_string().as_bytes()))
        .is_ok()
}
#[derive(Default)]
pub struct Clock {
    saved: Option<(u64, Screen)>,
    last: Screen,
    next_check: Option<Instant>,
}
impl Clock {
    pub fn release(&mut self) {
        if let Some((start, saved)) = self.saved.take() {
            let restore = advanced(saved, minutes().saturating_sub(start));
            for (i, &v) in restore.iter().enumerate() {
                if v != self.last[i] && segment(i) == Some(self.last[i]) {
                    write_led(i, v);
                }
            }
        }
    }
    pub fn show(&mut self, frame: Screen) -> bool {
        let now = Instant::now();
        if self.next_check.is_none_or(|at| at <= now) || self.saved.is_none() {
            if self.saved.is_none() && self.next_check.is_some_and(|at| at > now) {
                return false;
            }
            self.next_check = Some(now + Duration::from_millis(160));
            let Some(cur) = snapshot() else { return false };
            if self.saved.is_none() || cur != self.last {
                if time(&cur).is_none() {
                    // A colon update alone does not replace the face.
                    if self.saved.is_none() || cur[..28] != self.last[..28] {
                        self.saved = None;
                        return false;
                    }
                } else {
                    self.saved = Some((minutes(), cur));
                }
                self.last = cur;
            }
        }
        for (i, &v) in frame.iter().enumerate() {
            if self.last[i] != v && write_led(i, v) {
                self.last[i] = v;
            }
        }
        self.last == frame
    }
}
impl Drop for Clock {
    fn drop(&mut self) {
        self.release();
    }
}

const SENSOR: &str = "/sys/bus/iio/devices/iio:device0";
pub fn lux() -> Option<f32> {
    if fs::read_to_string(format!("{SENSOR}/name")).ok()?.trim() != "ltr308als01" {
        return None;
    }
    let read = |k: &str| {
        fs::read_to_string(format!("{SENSOR}/in_intensity_{k}"))
            .ok()?
            .trim()
            .parse::<f32>()
            .ok()
    };
    let raw = read("raw")?;
    let scale = read("scale")?;
    (read("en") == Some(1.) && raw >= 0. && scale > 0.).then_some(raw * scale)
}
