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
        // Unit tests never touch either of the system playback keys.
        #[cfg(test)]
        let key = tests::private_key(key);
        let id = unsafe { libc::shmget(key, 0, 0o444) };
        if id < 0 {
            self.mapping = None;
            return false;
        }
        let mut changed = self.mapping.as_ref().is_none_or(|m| m.id != id);
        if changed {
            self.mapping = None;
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
        for (i, sample) in self.pcm.iter_mut().take(m.len).enumerate() {
            let v = unsafe { m.ptr.add(i).read_volatile() };
            changed |= *sample != v;
            *sample = v;
        }
        changed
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
// YaJarvis may stop the process during installation without sending shutdown.
// Keep only the last clock and face frames in RAM across process restarts.
const CACHE: &str = "/tmp/jarvisd/plum-faces-frame";
fn remember(start: u64, clock: &Screen, face: &Screen) {
    let mut bytes = [0u8; 70];
    bytes[..8].copy_from_slice(&start.to_le_bytes());
    bytes[8..39].copy_from_slice(clock);
    bytes[39..].copy_from_slice(face);
    let tmp = format!("{CACHE}.{}", std::process::id());
    if let Ok(mut f) = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
    {
        if f.write_all(&bytes).is_ok() && fs::rename(&tmp, CACHE).is_ok() {
            return;
        }
        let _ = fs::remove_file(tmp);
    }
}
fn previous() -> Option<(u64, Screen, Screen)> {
    let bytes: [u8; 70] = fs::read(CACHE).ok()?.try_into().ok()?;
    let start = u64::from_le_bytes(bytes[..8].try_into().ok()?);
    let clock: Screen = bytes[8..39].try_into().ok()?;
    time(&clock)?;
    if minutes().checked_sub(start)? > 1440 {
        return None;
    }
    Some((start, clock, bytes[39..].try_into().ok()?))
}
// A partial clock refresh touches only changed segments. A volume indicator,
// timer or other unrelated frame must keep control of the display.
fn mixed(cur: &Screen, last: &Screen, clock: &Screen, expected: &Screen) -> bool {
    let mut face_left = false;
    for i in 0..28 {
        if cur[i] == last[i] {
            face_left |= cur[i] != 0;
        } else if cur[i] != clock[i] && cur[i] != expected[i] {
            return false;
        }
    }
    face_left
}
#[derive(Default)]
pub struct Clock {
    saved: Option<(u64, Screen)>,
    last: Screen,
    next_check: Option<Instant>,
    checked_cache: bool,
}
impl Clock {
    pub fn release(&mut self) {
        if let Some((start, saved)) = self.saved.take() {
            let restore = advanced(saved, minutes().saturating_sub(start));
            let _ = fs::remove_file(CACHE);
            if !snapshot().is_some_and(|cur| {
                cur[..28] == self.last[..28] || mixed(&cur, &self.last, &saved, &restore)
            }) {
                return;
            }
            for (i, &v) in restore.iter().enumerate() {
                if v != self.last[i] && segment(i) == Some(self.last[i]) {
                    write_led(i, v);
                }
            }
        }
    }
    pub fn show(&mut self, frame: Screen) -> bool {
        let now = Instant::now();
        let mut redraw = false;
        if self.next_check.is_none_or(|at| at <= now) || self.saved.is_none() {
            if self.saved.is_none() && self.next_check.is_some_and(|at| at > now) {
                return false;
            }
            self.next_check = Some(now + Duration::from_millis(160));
            let Some(cur) = snapshot() else { return false };
            if !self.checked_cache {
                self.checked_cache = true;
                if let Some((start, clock, face)) = previous()
                    && mixed(
                        &cur,
                        &face,
                        &clock,
                        &advanced(clock, minutes().saturating_sub(start)),
                    )
                {
                    self.saved = Some((start, clock));
                    self.last = cur;
                    redraw = true;
                }
            }
            if self.saved.is_none() || cur != self.last {
                let minute = minutes();
                if time(&cur).is_some() && self.last[..28] != cur[..28] {
                    self.saved = Some((minute, cur));
                } else if !self.saved.is_some_and(|(start, clock)| {
                    mixed(
                        &cur,
                        &self.last,
                        &clock,
                        &advanced(clock, minute.saturating_sub(start)),
                    )
                }) {
                    self.saved = None;
                    return false;
                }
                self.last = cur;
                redraw = true;
            }
        }
        if redraw || frame != self.last {
            if let Some((start, clock)) = self.saved {
                remember(start, &clock, &frame);
            }
            // Clear unused strokes before lighting new ones, including the colon.
            for dark in [true, false] {
                for (i, &v) in frame.iter().enumerate() {
                    if (v == 0) == dark && (redraw || self.last[i] != v) && write_led(i, v) {
                        self.last[i] = v;
                    }
                }
            }
            if redraw {
                self.next_check = Some(now + Duration::from_millis(45));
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

fn sensor_lux(root: &Path) -> Option<f32> {
    for entry in fs::read_dir(root).ok()?.flatten() {
        if !entry
            .file_name()
            .to_string_lossy()
            .starts_with("iio:device")
        {
            continue;
        }
        let dir = entry.path();
        if !fs::read_to_string(dir.join("name")).is_ok_and(|s| s.trim() == "ltr308als01") {
            continue;
        }
        let read = |field: &str| {
            fs::read_to_string(dir.join(format!("in_intensity_{field}")))
                .ok()?
                .trim()
                .parse::<f32>()
                .ok()
        };
        if let (Some(1.), Some(raw), Some(scale)) = (read("en"), read("raw"), read("scale"))
            && raw >= 0.
            && scale > 0.
            && (raw * scale).is_finite()
        {
            return Some(raw * scale);
        }
    }
    None
}
pub fn lux() -> Option<f32> {
    sensor_lux(Path::new("/sys/bus/iio/devices"))
}
#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    pub(super) fn private_key(key: i32) -> i32 {
        0x54000000 + (std::process::id() as i32 & 0x7ffff) * 2 + (key & 1)
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn playback_mapping_and_reconnect() {
        struct TestShm(i32, *mut i32);
        impl Drop for TestShm {
            fn drop(&mut self) {
                unsafe {
                    libc::shmctl(self.0, libc::IPC_RMID, std::ptr::null_mut());
                    libc::shmdt(self.1.cast());
                }
            }
        }
        fn create(key: i32, bytes: usize) -> TestShm {
            let id = unsafe {
                libc::shmget(
                    private_key(key),
                    bytes,
                    libc::IPC_CREAT | libc::IPC_EXCL | 0o600,
                )
            };
            assert!(id >= 0);
            let ptr = unsafe { libc::shmat(id, std::ptr::null(), 0) };
            let block = TestShm(id, ptr.cast());
            assert_ne!(ptr as isize, -1);
            block
        }
        let mut audio = Audio::default();
        for (src, key, bytes) in [(0, 1025, 61440), (1, 672212, 30720)] {
            let wrong = create(key, 4096);
            assert!(!audio.refresh(src));
            drop(wrong);
            for _ in 0..2 {
                let area = create(key, bytes);
                assert!(audio.refresh(src));
                assert!(!audio.refresh(src));
                assert_eq!(audio.pcm.len(), bytes / 4);
                let samples = unsafe { std::slice::from_raw_parts_mut(area.1, bytes / 4) };
                samples[1] = 100;
                assert!(audio.refresh(src));
                assert!(!audio.refresh(src));
                for (i, v) in samples.iter_mut().enumerate() {
                    *v = ((i as f32 * 0.006).sin() * 4500.) as i32;
                }
                assert!(audio.refresh(src));
                drop(area);
                assert!(!audio.refresh(src));
            }
        }
    }

    use super::*;
    #[cfg(target_os = "linux")]
    #[test]
    fn sensor_may_have_another_index() {
        let dir = std::env::temp_dir().join(format!(
            "{}-lux-{}",
            env!("CARGO_PKG_NAME"),
            std::process::id()
        ));
        fs::create_dir(&dir).unwrap();
        let other = dir.join("iio:device0");
        let sensor = dir.join("iio:device3");
        fs::create_dir(&other).unwrap();
        fs::write(other.join("name"), "other").unwrap();
        assert_eq!(sensor_lux(&dir), None);
        fs::create_dir(&sensor).unwrap();
        for (k, v) in [
            ("name", "ltr308als01"),
            ("in_intensity_en", "1"),
            ("in_intensity_raw", "40"),
            ("in_intensity_scale", "0.5"),
        ] {
            fs::write(sensor.join(k), v).unwrap();
        }
        assert_eq!(sensor_lux(&dir), Some(20.));
        fs::write(sensor.join("in_intensity_en"), "0").unwrap();
        assert_eq!(sensor_lux(&dir), None);
        fs::remove_dir_all(dir).unwrap();
    }
    fn frames() -> (Screen, Screen) {
        let clock = crate::frame(0, [6, 127, 102, 63], 65, false, 0);
        let cat = crate::frame(9, crate::FACES[9], 120, false, 0);
        (clock, cat)
    }
    #[test]
    fn half_drawn_clock_is_not_a_new_scene() {
        let (clock, face) = frames();
        let mut cur = face;
        cur[2] = clock[2];
        cur[29] = 65;
        assert!(time(&cur).is_none());
        assert!(mixed(&cur, &face, &clock, &clock));
        assert!(mixed(&face, &face, &clock, &clock));
    }
    #[test]
    fn minute_rollover() {
        let (clock, face) = frames();
        let next = advanced(clock, 1);
        assert_eq!(time(&next), Some(18 * 60 + 41));
        let mut cur = face;
        cur[21..28].copy_from_slice(&next[21..28]);
        assert!(mixed(&cur, &face, &clock, &next));
    }
    #[test]
    fn leave_unrelated_scene_alone() {
        let (clock, face) = frames();
        let mut cur = face;
        cur[3] = 190;
        assert!(!mixed(&cur, &face, &clock, &clock));
        assert!(!mixed(&[0; 31], &face, &clock, &clock));
    }
}
