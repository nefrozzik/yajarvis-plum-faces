mod device;
mod protocol;
mod symbols;

use protocol::{read, write};
use serde_json::{Value, json};
use std::{
    fs, io,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

// A top, B/C right, D base, E/F left, G centre. The two middle digits form one mouth.
const FACES: [[u8; 4]; 10] = [
    [99, 24, 12, 99],
    [99, 24, 12, 64],
    [64, 8, 8, 64],
    [63, 88, 76, 63],
    [35, 24, 12, 35],
    [99, 64, 64, 92],
    [92, 80, 68, 92],
    [54, 72, 72, 54],
    [63, 8, 8, 99],
    [35, 28, 28, 35],
];
fn frame(idx: usize, mut masks: [u8; 4], level: u8, blink: bool, ms: u64) -> [u8; 31] {
    if blink {
        let t = ms % 7300;
        if (2150..2300).contains(&t) || (5570..5740).contains(&t) || (5900..6040).contains(&t) {
            if let (Some(first), Some(last)) = (
                masks.iter().position(|&x| x != 0),
                masks.iter().rposition(|&x| x != 0),
            ) && first != last
            {
                masks[first] = 64;
                masks[last] = 64;
            }
        } else if idx == 2 && t > 6400 {
            masks[0] = 92;
            masks[3] = 92;
        } else if idx == 1 && t > 4200 {
            masks[0] = 64;
            masks[3] = 99;
        }
    }
    std::array::from_fn(|i| {
        if i < 28 && masks[i / 7] & (1 << (i % 7)) != 0 {
            level
        } else {
            0
        }
    })
}
fn seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
struct State {
    labels: Vec<String>,
    selected: usize,
    custom_selected: bool,
    custom: Result<[u8; 4], String>,
    custom_name: String,
    brightness: u8,
    blink: bool,
    auto: bool,
    minimum: u8,
    daylight: f32,
    time: u64,
    music: bool,
    since: Instant,
    until: Instant,
    enabled: bool,
    done: bool,
    status: String,
}
impl State {
    fn new() -> Self {
        let manifest: Value = serde_json::from_str(include_str!("../plugin.json")).unwrap();
        let labels = serde_json::from_value(manifest["settings"][0]["options"].clone()).unwrap();
        let now = Instant::now();
        Self {
            labels,
            selected: 9,
            custom_selected: false,
            custom: symbols::parse(""),
            custom_name: String::new(),
            brightness: 255,
            blink: true,
            auto: true,
            minimum: 13,
            daylight: 200.,
            time: 0,
            music: true,
            since: now,
            until: now,
            enabled: fs::read("faces-state").as_deref().ok() != Some(b"off"),
            done: false,
            status: "Ожидание часов".into(),
        }
    }
    fn configure(&mut self, v: &Value) {
        let n = |key: &str, d: u64, min, max| v[key].as_u64().unwrap_or(d).clamp(min, max);
        if let Some(name) = v["face"].as_str() {
            self.selected = self
                .labels
                .iter()
                .position(|label| name == label)
                .unwrap_or(9);
            self.custom_selected = self.selected == FACES.len();
        }
        if let Some(input) = v["symbols"].as_str() {
            self.set_symbols(input);
        }
        self.brightness = ((n("brightness", 100, 1, 100) * 255 + 50) / 100) as u8;
        self.minimum = (((n("minimum", 5, 1, 100) * 255 + 50) / 100) as u8).min(self.brightness);
        self.daylight = n("daylight", 200, 10, 1000) as f32;
        self.time = n("time", 0, 0, 30);
        self.auto = v["auto"].as_bool().unwrap_or(true);
        self.music = v["music"].as_bool().unwrap_or(true);
        self.blink = v["blink"].as_bool().unwrap_or(true);
        self.since = Instant::now();
    }
    fn set_symbols(&mut self, input: &str) {
        self.custom = symbols::parse(input);
        self.custom_name = input
            .chars()
            .take(4)
            .map(|c| if c.is_whitespace() { '·' } else { c })
            .collect();
    }
    fn restore_choice(&mut self) {
        let Some(v) = fs::read("face-choice.json")
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        else {
            return;
        };
        if let Some(text) = v["symbols"].as_str().filter(|v| symbols::parse(v).is_ok()) {
            self.set_symbols(text);
        }
    }
    fn input_prompt(&self, reason: &str) -> Value {
        let previous = if self.custom.is_ok() {
            format!(" Сохранено «{}».", self.custom_name)
        } else {
            String::new()
        };
        json!({"message":format!("{reason}{previous} Пробел или · оставляет место пустым. Например, ·oo по центру."),
            "prompt":{"step":"symbols","type":"text","label":"Своя рожица из знаков (1–4 знака)"}})
    }
    fn edit_symbols(&mut self, p: &Value) -> Value {
        if p["step"].as_str().unwrap_or("") != "symbols" {
            return self.input_prompt("Введите от 1 до 4 знаков.");
        }
        let text = p["value"].as_str().unwrap_or("");
        if let Err(e) = symbols::parse(text) {
            return self.input_prompt(&e);
        }
        let idx = FACES.len();
        let choice = json!({"face":self.labels[idx],"symbols":text});
        if fs::write("face-choice.json.new", choice.to_string())
            .and_then(|_| fs::rename("face-choice.json.new", "face-choice.json"))
            .is_err()
        {
            return json!({"message":"Не удалось сохранить выражение."});
        }
        self.set_symbols(text);
        if self.custom_selected {
            self.selected = idx;
            json!({"message":self.action("show").unwrap_or_else(|e|e)})
        } else {
            json!({"message":format!("Сохранено «{}». Для показа выберите «Своя рожица» в настройке «Выражение».", self.custom_name)})
        }
    }
    fn masks(&self) -> Option<[u8; 4]> {
        FACES
            .get(self.selected)
            .copied()
            .or_else(|| self.custom.as_ref().ok().copied())
    }
    fn label(&self) -> &str {
        if self.selected == FACES.len() {
            &self.custom_name
        } else {
            &self.labels[self.selected]
        }
    }
    fn target(&self, lux: Option<f32>) -> f32 {
        let max = self.brightness as f32;
        let low = self.minimum as f32;
        match lux {
            Some(l) if self.auto && l.is_finite() && l >= 0. => {
                low + (max - low) * (l.ln_1p() / self.daylight.ln_1p()).min(1.)
            }
            _ => max,
        }
    }
    fn action(&mut self, a: &str) -> Result<String, String> {
        if matches!(a, "status" | "show")
            && self.selected == FACES.len()
            && let Err(e) = &self.custom
        {
            return Ok(format!("{e} Нажмите «Изменить знаки»."));
        }
        if a == "status" {
            return Ok(self.status.clone());
        }
        let on = match a {
            "next" | "show" => true,
            "clock" => false,
            _ => return Err("Нет такой кнопки".into()),
        };
        if self.enabled != on {
            fs::write("faces-state.new", if on { "on" } else { "off" })
                .and_then(|_| fs::rename("faces-state.new", "faces-state"))
                .map_err(|_| "Не удалось сохранить выбор".to_string())?;
            self.enabled = on;
        }
        if a == "next" {
            self.selected = (self.selected + 1) % self.labels.len();
            if self.masks().is_none() {
                self.selected = 0;
            }
        }
        self.since = Instant::now();
        Ok(if on {
            format!("Выбрано выражение «{}»", self.label())
        } else {
            "Экран возвращён часам".into()
        })
    }
    fn event(&mut self, v: &Value) {
        let ms = match v["type"].as_str().unwrap_or("") {
            "dialog.listening" | "dialog.thinking" | "dialog.speaking_start" => 90000,
            "dialog.ended" => 500,
            "dialog.speaking_end" => 12000,
            _ => return,
        };
        self.until = Instant::now() + Duration::from_millis(ms);
    }
}
type Shared = Arc<Mutex<State>>;
fn animate(state: Shared, dry: bool) {
    let mut display = device::Clock::default();
    let mut audio = [device::Audio::default(), device::Audio::default()];
    let mut quiet = Instant::now();
    // Let the outgoing plugin and the installer's short-lived probe finish.
    let start_at = quiet + Duration::from_millis(350);
    let mut poll = quiet;
    let mut sample_at = quiet;
    let mut previous = quiet;
    let mut sensor = None;
    let mut current: Option<f32> = None;

    loop {
        let now = Instant::now();
        let (done, on, paused, music, clock, idx, masks, level, blink, ms, auto) = {
            let s = state.lock().unwrap();
            let age = s.since.elapsed();
            if !s.auto || !s.enabled {
                sensor = None;
                sample_at = now;
            } else if !dry && now >= sample_at {
                sensor = device::lux().filter(|x| x.is_finite() && *x >= 0.);
                sample_at = now + Duration::from_millis(800);
            }
            let target = s.target(sensor);
            let dt = now.duration_since(previous).as_secs_f32();
            previous = now;
            let filtered = if s.auto && s.enabled {
                let old = current.unwrap_or(target);
                (old + (target - old) * (1. - (-dt / 1.5).exp()))
                    .clamp(s.minimum as f32, s.brightness as f32)
            } else {
                target
            };
            current = s.enabled.then_some(filtered);
            (
                s.done,
                s.enabled,
                now < s.until,
                s.music,
                seconds() % 60 < s.time,
                s.selected,
                s.masks(),
                filtered.round() as u8,
                s.blink,
                age.as_millis() as u64,
                s.auto,
            )
        };
        if done {
            break;
        }
        if on && music && !dry && now >= poll {
            poll = now + Duration::from_millis(100);
            for (source, a) in audio.iter_mut().enumerate() {
                if a.refresh(source) && a.pcm.iter().any(|v| v.unsigned_abs() > 4) {
                    quiet = now + Duration::from_millis(1200);
                }
            }
        }
        let idle = if !on {
            Some("Рожицы выключены")
        } else if now < start_at {
            Some("Ожидаю готовности дисплея")
        } else if masks.is_none() {
            Some("Исправьте знаки в настройках рожицы")
        } else if paused {
            Some("Идёт диалог")
        } else if music && now < quiet {
            Some("Экран свободен для музыки")
        } else if clock {
            Some("Показываю время")
        } else {
            None
        };
        let msg = if let Some(m) = idle {
            display.release();
            Some(m)
        } else if dry || display.show(frame(idx, masks.unwrap_or_default(), level, blink, ms)) {
            None
        } else {
            Some("Ожидаю свободный дисплей с часами")
        };
        {
            let mut s = state.lock().unwrap();
            s.status = msg.map(str::to_owned).unwrap_or_else(|| {
                let desc = match (auto, sensor) {
                    (true, Some(x)) => format!("автояркость, {x:.1} лк"),
                    (true, None) => "датчик недоступен".to_string(),
                    _ => "ручная яркость".to_string(),
                };
                format!(
                    "На экране «{}» · {} % · {desc}",
                    s.label(),
                    (u32::from(level) * 100 + 127) / 255
                )
            });
        }
        thread::sleep(Duration::from_millis(if on && idle.is_none() {
            50
        } else {
            100
        }));
    }
    display.release();
}
fn main() -> io::Result<()> {
    let dry = std::env::args().nth(1).as_deref() == Some("--dry-run");
    let (mut r, mut w) = (io::stdin().lock(), io::stdout().lock());
    let init = read(&mut r)?;
    if init["method"] != "init" || init["params"]["api"] != 1 {
        return write(&mut w, json!({"error":"Нужен YaJarvis API 1"}));
    }
    if !dry && !device::supported() {
        return write(&mut w, json!({"error":"Нужна Станция Лайт 2 с часами"}));
    }
    let mut s = State::new();
    s.restore_choice();
    s.configure(&init["params"]["settings"]);
    let state = Arc::new(Mutex::new(s));
    let shared = state.clone();
    let render = thread::spawn(move || animate(shared, dry));
    let result = (|| -> io::Result<()> {
        write(&mut w, json!({"result":{"api":1,"tools":[]}}))?;
        while let Ok(req) = read(&mut r) {
            let p = &req["params"];
            let reply = {
                let mut s = state.lock().unwrap();
                match req["method"].as_str().unwrap_or("") {
                    "shutdown" => break,
                    "panel.action" if p["action"] == "edit-symbols" => {
                        json!({"result":s.edit_symbols(p)})
                    }
                    "panel.action" => match s.action(p["action"].as_str().unwrap_or("")) {
                        Ok(m) => json!({"result":{"message":m}}),
                        Err(e) => json!({"error":e}),
                    },
                    "configure" => {
                        s.configure(p);
                        json!({"result":null})
                    }
                    "event" => {
                        s.event(p);
                        json!({"result":null})
                    }
                    _ => json!({"result":null}),
                }
            };
            write(&mut w, reply)?;
        }
        Ok(())
    })();
    state.lock().unwrap().done = true;
    let _ = render.join();
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expressions() {
        let mut s = State::new();
        assert_eq!(s.labels.len(), FACES.len() + 1);
        for i in 0..FACES.len() {
            s.configure(&json!({"face":s.labels[i],"brightness":255}));
            assert_eq!(s.selected, i);
            assert_eq!(s.brightness, 255);
            let f = frame(i, FACES[i], 54, false, 0);
            assert_eq!(&f[28..], &[0, 0, 0]);
            assert!(f[..28].chunks(7).all(|c| c.contains(&54)));
            for (j, other) in FACES.iter().enumerate().take(i) {
                assert_ne!(f, frame(j, *other, 54, false, 0));
            }
        }
    }
    #[test]
    fn blink() {
        assert_ne!(
            frame(0, FACES[0], 40, true, 2200),
            frame(0, FACES[0], 40, false, 2200)
        );
    }
    #[test]
    fn blink_respects_layout() {
        for txt in ["oo", " oo", "  oo", "o o", "o  o", "o)o", "  o"] {
            let mask = symbols::parse(txt).unwrap();
            let f = frame(FACES.len(), mask, 70, true, 2200);
            for (i, digit) in f[..28].chunks(7).enumerate() {
                assert_eq!(digit.contains(&70), mask[i] != 0);
            }
        }
        let close = frame(FACES.len(), symbols::parse("oo").unwrap(), 70, true, 2200);
        assert_eq!((close[6], close[13], close[20], close[27]), (70, 70, 0, 0));
    }
    #[test]
    fn static_faces() {
        let mut s = State::new();
        for name in s.labels.clone() {
            s.configure(&json!({"face":name,"symbols":"T_T","blink":false,"auto":true}));
            assert!(!s.blink && s.auto);
            let f = |ms| frame(s.selected, s.masks().unwrap(), 90, s.blink, ms);
            for t in (0..7300).step_by(50) {
                assert_eq!(f(t), f(0));
            }
        }
        assert_eq!(s.masks(), Some([7, 8, 49, 0]));
        assert!(s.target(Some(1.)) < s.target(Some(200.)));
    }
    #[test]
    fn bad_custom() {
        let mut s = State::new();
        s.configure(&json!({"face":"Своя рожица","symbols":"?"}));
        assert!(s.masks().is_none());
        assert!(s.action("status").unwrap().contains("Изменить знаки"));
        s.configure(&json!({"face":"Котик","symbols":"?"}));
        assert_eq!(s.masks(), Some(FACES[9]));
    }
    #[test]
    fn explicit_editor() {
        let mut s = State::new();
        s.enabled = true;
        for label in s.labels.clone() {
            s.configure(&json!({"face":label,"symbols":"·oo"}));
            let original = s.masks();
            assert_eq!(s.edit_symbols(&json!({}))["prompt"]["type"], "text");
            for bad in ["", "    ", "?", "12345"] {
                assert_eq!(
                    s.edit_symbols(&json!({"step":"symbols","value":bad}))["prompt"]["step"],
                    "symbols"
                );
                assert_eq!(s.masks(), original);
            }
            assert!(s.action("show").unwrap().contains(s.label()));
        }
        let m: Value = serde_json::from_str(include_str!("../plugin.json")).unwrap();
        assert_eq!(m["settings"][0]["key"], "face");
        assert!(
            m["actions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|a| a["id"] == "edit-symbols" && a["label"] == "Изменить знаки")
        );
    }
    #[test]
    fn fresh_install() {
        let manifest: Value = serde_json::from_str(include_str!("../plugin.json")).unwrap();
        assert_eq!(manifest["version"], env!("CARGO_PKG_VERSION"));
        let mut defaults = json!({});
        for item in manifest["settings"].as_array().unwrap() {
            defaults[item["key"].as_str().unwrap()] = item["default"].clone();
        }
        assert_eq!(
            defaults,
            json!({"face":"Котик","blink":true,"time":0,
            "music":true,"auto":true,"brightness":100,"minimum":5,"daylight":200})
        );
        let mut s = State::new();
        for config in [None, Some(json!({})), Some(defaults)] {
            if let Some(v) = config {
                s.configure(&v);
            }
            assert_eq!(s.label(), "Котик");
            assert_eq!(s.masks(), Some(FACES[9]));
            assert!(s.custom_name.is_empty() && s.music && s.auto && s.blink);
            assert_eq!(s.time, 0);
            assert_eq!(s.daylight, 200.);
            assert_eq!(s.target(Some(0.)), 13.);
            assert_eq!(s.target(Some(200.)), 255.);
        }
    }
    #[test]
    fn clock_is_opt_in() {
        let mut s = State::new();
        s.configure(&json!({"symbols":"oo"}));
        assert_eq!(s.time, 0);
        s.configure(&json!({"time":5}));
        assert_eq!(s.time, 5);
    }
    #[test]
    fn daylight_curve() {
        let mut s = State::new();
        s.configure(&json!({"brightness":100,"minimum":5,"daylight":200}));
        assert_eq!(s.target(Some(0.)), 13.);
        assert_eq!(s.target(Some(200.)), 255.);
        assert!(s.target(Some(5.)) < s.target(Some(50.)));
        assert_eq!(s.target(Some(2000.)), 255.);
        assert_eq!(s.target(None), 255.);
        assert_eq!(s.target(Some(f32::NAN)), 255.);
    }
    #[test]
    fn limits() {
        let mut s = State::new();
        s.configure(&json!({"brightness":10,"minimum":50}));
        assert_eq!(s.target(Some(0.)), 26.);
        s.configure(&json!({"auto":false,"brightness":60}));
        assert_eq!(s.target(Some(0.)), 153.);
    }
    #[test]
    fn ignores_legacy_rotation() {
        let mut s = State::new();
        s.configure(&json!({"face":"Котик","rotate":true,"interval":3}));
        s.since = Instant::now() - Duration::from_secs(46);
        assert_eq!(s.selected, 9);
        assert_eq!(s.labels[s.selected], "Котик");
    }
    #[test]
    fn dialog() {
        let mut s = State::new();
        s.event(&json!({"type":"dialog.listening"}));
        assert!(s.until > Instant::now());
    }
}
