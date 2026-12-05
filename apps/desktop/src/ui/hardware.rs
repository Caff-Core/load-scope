//! Hardware route (AC-008): GPU, Drives and Sensors tabs. Read every few seconds off the UI thread,
//! only while the route is shown; missing, denied and not-yet-measured values say so.

use crate::ui::overview::{fmt_reading, rate};
use collectors::gpu::{GpuReader, Gpus};
use collectors::linux::hardware::{Hardware, HardwareReader, Health, SensorKind};
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _, button::Button, h_flex, v_flex,
};
use gpui_kit::*;
use monitor_core::Reading;
use std::{
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

/// Hardware cadence (specs/performance-and-tests.md: 2–5 s hardware readings).
const EVERY: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Gpu,
    Drives,
    Sensors,
}

pub struct HardwareView {
    /// `None` for fixture data: no real hardware is read.
    reader: Option<Arc<Mutex<HardwareReader>>>,
    /// Loaded on the first background read: driver initialization can block.
    gpu: Option<Arc<OnceLock<GpuReader>>>,
    pub data: Option<Hardware>,
    pub gpus: Option<Gpus>,
    pub tab: Tab,
    started: Instant,
    poll: Option<Task<()>>,
}

impl HardwareView {
    pub fn new(reader: Option<HardwareReader>, gpu: bool) -> Self {
        Self {
            reader: reader.map(|r| Arc::new(Mutex::new(r))),
            gpu: gpu.then(Arc::default),
            data: None,
            gpus: None,
            tab: Tab::Drives,
            started: Instant::now(),
            poll: None,
        }
    }

    /// Reads while shown; hiding the route drops the polling task.
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        let Some(reader) = self.reader.clone().filter(|_| visible) else {
            self.poll = None;
            return;
        };
        if self.poll.is_some() {
            return;
        }
        let started = self.started;
        let gpu = self.gpu.clone();
        self.poll = Some(cx.spawn(async move |this, cx| {
            loop {
                let (reader, gpu) = (reader.clone(), gpu.clone());
                let (hw, gpus) = cx
                    .background_spawn(async move {
                        let mut r = reader.lock().unwrap_or_else(|e| e.into_inner());
                        (
                            r.read(started.elapsed()),
                            gpu.map(|g| g.get_or_init(GpuReader::default).read()),
                        )
                    })
                    .await;
                let alive = this.update(cx, |this, cx| {
                    this.data = Some(hw);
                    this.gpus = gpus;
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
                cx.background_executor().timer(EVERY).await;
            }
        }));
    }
}

fn health(h: &Reading<Health>) -> String {
    match h {
        Reading::Value(Health::Passed) => "passed".into(),
        Reading::Value(Health::Failed) => "FAILED".into(),
        Reading::Denied => "needs administrator rights".into(),
        Reading::Unavailable => "unavailable (smartctl missing or unsupported)".into(),
        r => fmt_reading(r, |_| String::new()),
    }
}

pub fn sensor_value(kind: SensorKind, v: &Reading<f64>) -> String {
    match kind {
        SensorKind::Temperature => fmt_reading(v, |c| format!("{c:.1} °C")),
        SensorKind::Fan => fmt_reading(v, |r| format!("{r:.0} RPM")),
        SensorKind::Power => fmt_reading(v, |w| format!("{w:.1} W")),
    }
}

fn row(cells: Vec<(String, f32)>) -> Div {
    h_flex().gap_2().py_1().children(
        cells
            .into_iter()
            .map(|(text, w)| div().w(px(w)).flex_shrink_0().child(text)),
    )
}

impl Render for HardwareView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let tab = |id: &'static str, t: Tab, label: &'static str| {
            Button::new(id)
                .small()
                .outline()
                .label(label)
                .selected(self.tab == t)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tab = t;
                    cx.notify();
                }))
        };
        let tabs = h_flex()
            .gap_1()
            .child(tab("tab-gpu", Tab::Gpu, "GPU"))
            .child(tab("tab-drives", Tab::Drives, "Drives"))
            .child(tab("tab-sensors", Tab::Sensors, "Sensors"));
        let body = match (&self.reader, &self.data) {
            (None, _) => div().child("Hardware readings are not available for fixture data."),
            (Some(_), None) => div().child("Reading hardware…"),
            (Some(_), Some(hw)) => match self.tab {
                Tab::Gpu => match &self.gpus {
                    None => div().child("GPU readings are not enabled."),
                    Some(Gpus::Absent(why)) => div().child(format!("No NVIDIA GPU listed: {why}.")),
                    Some(Gpus::Devices(gpus)) => v_flex()
                        .font_family("monospace")
                        .text_sm()
                        .child(
                            row(vec![
                                ("GPU".into(), 260.),
                                ("Utilization".into(), 110.),
                                ("Memory".into(), 200.),
                                ("Temperature".into(), 110.),
                                ("Power".into(), 100.),
                            ])
                            .text_color(theme.muted_foreground),
                        )
                        .children(gpus.iter().map(|g| {
                            let gib = |v: u64| v as f64 / (1u64 << 30) as f64;
                            let memory = match (&g.memory_used, &g.memory_total) {
                                (Reading::Value(u), Reading::Value(t)) => {
                                    format!("{:.1} of {:.1} GiB", gib(*u), gib(*t))
                                }
                                (r, _) => fmt_reading(r, |_| String::new()),
                            };
                            row(vec![
                                (g.name.to_string(), 260.),
                                (fmt_reading(&g.utilization, |u| format!("{u:.0}%")), 110.),
                                (memory, 200.),
                                (sensor_value(SensorKind::Temperature, &g.temperature), 110.),
                                (sensor_value(SensorKind::Power, &g.power), 100.),
                            ])
                        })),
                },
                Tab::Drives if hw.drives.is_empty() => div().child("No drives found."),
                Tab::Drives => v_flex()
                    .font_family("monospace")
                    .text_sm()
                    .child(
                        row(vec![
                            ("Drive".into(), 110.),
                            ("Model".into(), 260.),
                            ("Read".into(), 110.),
                            ("Write".into(), 110.),
                            ("Temperature".into(), 110.),
                            ("Health".into(), 260.),
                        ])
                        .text_color(theme.muted_foreground),
                    )
                    .children(hw.drives.iter().map(|d| {
                        row(vec![
                            (d.name.to_string(), 110.),
                            (d.model.as_deref().unwrap_or("unknown").into(), 260.),
                            (rate(&d.read), 110.),
                            (rate(&d.write), 110.),
                            (sensor_value(SensorKind::Temperature, &d.temperature), 110.),
                            (health(&d.health), 260.),
                        ])
                    })),
                Tab::Sensors if hw.sensors.is_empty() => div().child("No sensors found."),
                Tab::Sensors => v_flex()
                    .font_family("monospace")
                    .text_sm()
                    .child(
                        row(vec![
                            ("Chip".into(), 160.),
                            ("Sensor".into(), 260.),
                            ("Value".into(), 140.),
                        ])
                        .text_color(theme.muted_foreground),
                    )
                    .children(hw.sensors.iter().map(|s| {
                        row(vec![
                            (s.chip.to_string(), 160.),
                            (s.label.to_string(), 260.),
                            (sensor_value(s.kind, &s.value), 140.),
                        ])
                    })),
            },
        };
        v_flex()
            .id("hardware")
            .size_full()
            .gap_2()
            .overflow_y_scroll()
            .child(tabs)
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::{HardwareView, Tab};
    use collectors::gpu::Gpus;
    use collectors::linux::hardware::{HardwareReader, Health};
    use gpui::TestAppContext;
    use monitor_core::Reading;
    use std::fs;

    /// AC-008: drives and sensors show while the route is visible, absent sources say so, and
    /// hiding the route stops reading.
    #[gpui::test]
    fn reads_while_visible_and_stops_when_hidden(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        cx.update(gpui_kit::init);
        let root = std::env::temp_dir().join(format!("load-scope-hwui-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let w = |p: &str, v: &str| {
            let p = root.join(p);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, v).unwrap();
        };
        w("sys/class/hwmon/hwmon0/name", "coretemp");
        w("sys/class/hwmon/hwmon0/temp1_input", "50000");
        w("sys/block/sda/device/model", "DISK");
        w("proc/diskstats", " 8 0 sda 1 0 8 0 0 0 0 0 0 0 0\n");
        let reader = HardwareReader::new(root.join("sys"), root.join("proc"), |_| {
            Reading::Value(Health::Passed)
        });
        let (view, cx) = cx.add_window_view(|_, _| HardwareView::new(Some(reader), true));
        view.update(cx, |v, cx| v.set_visible(true, cx));
        for _ in 0..2000 {
            cx.run_until_parked();
            if view.read_with(cx, |v, _| v.data.is_some()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        view.read_with(cx, |v, _| {
            let hw = v.data.as_ref().expect("read while visible");
            assert_eq!(&*hw.drives[0].name, "sda");
            assert_eq!(hw.drives[0].read, Reading::Unavailable);
            assert_eq!(hw.sensors[0].value, Reading::Value(50.0));
            // No NVIDIA hardware on CI: the reason is shown instead of zeros.
            assert!(matches!(
                v.gpus,
                Some(Gpus::Absent(_)) | Some(Gpus::Devices(_))
            ));
        });
        view.update(cx, |v, cx| {
            v.tab = Tab::Gpu;
            cx.notify();
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        view.update(cx, |v, cx| {
            v.tab = Tab::Sensors;
            cx.notify();
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        view.update(cx, |v, cx| v.set_visible(false, cx));
        assert!(view.read_with(cx, |v, _| v.poll.is_none()));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn values_name_units_and_missing_reasons() {
        use collectors::linux::hardware::SensorKind;
        assert_eq!(
            super::sensor_value(SensorKind::Temperature, &Reading::Value(41.25)),
            "41.2 °C"
        );
        assert_eq!(
            super::sensor_value(SensorKind::Power, &Reading::Denied),
            "denied"
        );
        assert_eq!(
            super::health(&Reading::Denied),
            "needs administrator rights"
        );
    }
}
