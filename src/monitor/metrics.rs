use super::{Meter, Usage, cpu_temp, gpu, network};
use crate::{Metric, i18n::choose, storage::Storage, workspace::Outcome};
use std::sync::mpsc::{self, Receiver, SyncSender};

const KEY: &str = "monitor.metrics";
const ALL: u32 = 255;
const ORDER: [usize; 8] = [0, 1, 2, 3, 7, 4, 5, 6];
#[derive(Default)]
struct Sample {
    cpu: Option<i32>,
    gpu: gpu::Reading,
    speed: Option<(f64, f64)>,
}
pub(super) struct Sensors {
    request: SyncSender<()>,
    response: Receiver<Sample>,
    latest: Sample,
}
impl Sensors {
    fn start(mask: u32) -> Self {
        let (request, rx) = mpsc::sync_channel(1);
        let (tx, response) = mpsc::channel();
        std::thread::spawn(move || {
            let gpu = (mask & 28 != 0).then(gpu::Gpu::open).flatten();
            let mut cpu = cpu_temp::Probe::default();
            let mut net = network::Network::default();
            while rx.recv().is_ok() {
                let sample = Sample {
                    cpu: if mask & 128 != 0 { cpu.sample() } else { None },
                    gpu: gpu.as_ref().map(|g| g.read(mask)).unwrap_or_default(),
                    speed: if mask & 96 != 0 { net.sample() } else { None },
                };
                if tx.send(sample).is_err() {
                    break;
                }
            }
        });
        Self {
            request,
            response,
            latest: Sample::default(),
        }
    }
}
fn labels() -> [&'static str; 8] {
    [
        "CPU",
        choose("内存", "RAM"),
        "GPU",
        choose("显存", "VRAM"),
        choose("GPU 温度", "GPU temp"),
        choose("下载速度", "Download"),
        choose("上传速度", "Upload"),
        choose("CPU 温度", "CPU temp"),
    ]
}
impl Meter {
    pub fn load(db: &Storage) -> Result<Self, String> {
        Ok(Self {
            mask: db
                .get(KEY)?
                .and_then(|s| s.parse().ok())
                .filter(|m| (1..=ALL).contains(m))
                .unwrap_or(ALL),
            ..Default::default()
        })
    }
    pub fn menu(&self) -> Vec<(u32, String, bool)> {
        let labels = labels();
        ORDER
            .into_iter()
            .map(|i| (1 << i, labels[i].into(), self.mask & (1 << i) != 0))
            .collect()
    }
    pub fn toggle(&mut self, db: &Storage, bit: u32) -> Outcome {
        if bit > ALL || !bit.is_power_of_two() {
            return Ok(());
        }
        let next = self.mask ^ bit;
        if next == 0 {
            return Err(choose("至少保留一项监控指标", "Keep at least one metric").into());
        }
        db.set(KEY, &next.to_string())?;
        self.mask = next;
        self.sensors = None;
        self.next = None;
        Ok(())
    }
    pub(super) fn populate(&mut self, usage: &mut Usage) {
        let empty = Sample::default();
        let data = if self.mask & !3 != 0 {
            let worker = self
                .sensors
                .get_or_insert_with(|| Sensors::start(self.mask));
            while let Ok(sample) = worker.response.try_recv() {
                worker.latest = sample;
            }
            let _ = worker.request.try_send(());
            &worker.latest
        } else {
            &empty
        };
        let mut rows = Vec::new();
        let names = labels();
        usage.primary = (self.mask & 15).count_ones() as i32;
        usage.temperatures = (self.mask & 144).count_ones() as i32;
        for i in ORDER {
            let name = names[i];
            if self.mask & (1 << i) == 0 {
                continue;
            }
            let mut label = name;
            let mut detail = String::new();
            let mut level = -1;
            let mut value = None;
            match i {
                0 => level = usage.cpu,
                1 => {
                    level = usage.ram;
                    detail = usage.memory.to_string();
                }
                2 => level = data.gpu.load.map_or(-1, |n| n as i32),
                3 => {
                    if let Some((used, total)) = data.gpu.memory {
                        level = (100. * used as f64 / total as f64).round() as i32;
                        detail = format!(
                            "{:.1} / {:.1} GB",
                            used as f64 / 1073741824.,
                            total as f64 / 1073741824.
                        );
                    }
                }
                7 => {
                    label = choose("CPU 温度", "CPU temp");
                    value = data.cpu.map(|n| format!("{n} °C"));
                    level = data.cpu.unwrap_or(-1);
                }
                4 => {
                    label = choose("GPU 温度", "GPU temp");
                    value = data.gpu.temperature.map(|n| format!("{n} °C"));
                    level = data.gpu.temperature.map_or(-1, |n| n as i32);
                }
                _ => {
                    label = if i == 5 { "↓" } else { "↑" };
                    value = data
                        .speed
                        .map(|(down, up)| network::rate(if i == 5 { down } else { up }));
                }
            }
            if i < 4 && level >= 0 {
                value = Some(format!("{level}%"));
            }
            rows.push(Metric {
                label: label.into(),
                value: value.unwrap_or_else(|| "—".into()).into(),
                detail: detail.into(),
                level,
                kind: i as i32,
            });
        }
        usage.metrics = std::rc::Rc::new(slint::VecModel::from(rows)).into();
    }
}
#[test]
fn metric_choices_survive_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Storage::open(tmp.path()).unwrap();
    let mut m = Meter::load(&db).unwrap();
    for bit in [1, 2, 4, 8, 16, 32, 128] {
        m.toggle(&db, bit).unwrap();
    }
    assert!(m.toggle(&db, 64).is_err());
    assert_eq!(Meter::load(&db).unwrap().mask, 64);
}
