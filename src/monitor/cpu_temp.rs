//! CPU sensors published by local hardware monitors. Never infer a CPU reading from an unnamed ACPI zone.
use std::time::{Duration, Instant};
use windows::{
    Win32::System::{
        Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
        Variant::VARIANT,
        Wmi::{
            IWbemClassObject, IWbemLocator, IWbemServices, WBEM_FLAG_FORWARD_ONLY,
            WBEM_FLAG_RETURN_IMMEDIATELY, WbemLocator,
        },
    },
    core::{BSTR, PCWSTR, w},
};

fn candidate(id: &str, name: &str, value: f64) -> Option<(u8, i32)> {
    let hardware = id.split('/').nth(1)?.to_ascii_lowercase();
    if !matches!(hardware.as_str(), "intelcpu" | "amdcpu" | "cpu") || !(0.1..=125.).contains(&value)
    {
        return None;
    }
    let name = name.to_ascii_lowercase();
    let rank = if name.contains("package") || name.contains("tdie") || name.contains("tctl") {
        2
    } else if name.contains("core") && !name.contains("distance") && !name.contains("tjmax") {
        1
    } else {
        return None;
    };
    Some((rank, value.round() as i32))
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}
struct Provider {
    services: IWbemServices,
    _com: Apartment,
}
impl Provider {
    fn open(namespace: &str) -> Option<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
            let com = Apartment;
            let locator: IWbemLocator =
                CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).ok()?;
            let empty = BSTR::new();
            let services = locator
                .ConnectServer(
                    &BSTR::from(namespace),
                    &empty,
                    &empty,
                    &empty,
                    0,
                    &empty,
                    None,
                )
                .ok()?;
            Some(Self {
                services,
                _com: com,
            })
        }
    }
    fn read(&self) -> Option<i32> {
        fn field(row: &IWbemClassObject, key: PCWSTR) -> Option<VARIANT> {
            let mut value = VARIANT::default();
            unsafe { row.Get(key, 0, &mut value, None, None) }.ok()?;
            Some(value)
        }
        let rows = unsafe {
            self.services.ExecQuery(
                &BSTR::from("WQL"),
                &BSTR::from(
                    "SELECT Identifier, Name, Value FROM Sensor WHERE SensorType='Temperature'",
                ),
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            )
        }
        .ok()?;
        let mut best = None;
        for _ in 0..256 {
            let mut row = [None];
            let mut n = 0;
            let hr = unsafe { rows.Next(250, &mut row, &mut n) };
            if hr.is_err() || n == 0 {
                break;
            }
            let Some(row) = row[0].as_ref() else { break };
            let item = (|| {
                let id = BSTR::try_from(&field(row, w!("Identifier"))?).ok()?;
                let name = BSTR::try_from(&field(row, w!("Name"))?).ok()?;
                let value = f64::try_from(&field(row, w!("Value"))?).ok()?;
                candidate(&id.to_string(), &name.to_string(), value)
            })();
            best = best.max(item);
        }
        best.map(|(_, temp)| temp)
    }
}

#[derive(Default)]
pub struct Probe {
    provider: Option<Provider>,
    retry: Option<Instant>,
}
impl Probe {
    pub fn sample(&mut self) -> Option<i32> {
        if self.retry.is_some_and(|t| Instant::now() < t) {
            return None;
        }
        if let Some(temp) = self.provider.as_ref().and_then(Provider::read) {
            return Some(temp);
        }
        self.provider = None;
        for ns in [r"ROOT\LibreHardwareMonitor", r"ROOT\OpenHardwareMonitor"] {
            if let Some(p) = Provider::open(ns)
                && let Some(t) = p.read()
            {
                self.provider = Some(p);
                return Some(t);
            }
        }
        self.retry = Some(Instant::now() + Duration::from_secs(30));
        None
    }
}
#[test]
fn prefer_package_then_hottest_core_and_ignore_unrelated_sensors() {
    let cpu = "/intelcpu/0/temperature/1";
    let core = candidate(cpu, "CPU Core #1", 71.);
    assert!(candidate(cpu, "CPU Package", 54.) > core);
    assert!(candidate(cpu, "CPU Core #2", 82.) > core);
    assert_eq!(candidate(cpu, "CPU Core #1 Distance to TjMax", 60.), None);
    assert_eq!(
        candidate("/gpu-nvidia/0/temperature/0", "GPU Core", 42.),
        None
    );
    assert_eq!(candidate("/acpi/0", "TZ00", 30.), None);
    assert_eq!(
        candidate("/amdcpu/0/temperature/0", "Core (Tctl/Tdie)", 61.8),
        Some((2, 62))
    );
    assert_eq!(candidate(cpu, "CPU Package", f64::NAN), None);
}
