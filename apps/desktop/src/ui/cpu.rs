//! CPU route and pop-out (specs/desktop-ux.md CPU; AC-001 pop-out teardown): one small chart per
//! logical processor in virtualized rows, drawn from the host's shared history.

use crate::state::host::{Host, Point};
use crate::ui::chart::{HoverHandler, LineChart, Series};
use crate::ui::header::{Header, window_action_handlers};
use crate::ui::overview::{SPAN, percent};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, TitleBar, button::Button, h_flex, v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use monitor_core::Reading;
use std::{collections::VecDeque, rc::Rc, time::Duration};

const CELL_W: f32 = 220.;
const ROW_H: f32 = 88.;
/// Sidebar and content padding in the main window.
const MAIN_CHROME: f32 = 180. + 32.;

pub struct CpuView {
    host: Entity<Host>,
    /// Shown in a pop-out window, which has no sidebar and no Pop out button.
    popout: bool,
    seen: Option<Duration>,
    _observe: Subscription,
}

impl CpuView {
    pub fn new(host: Entity<Host>, popout: bool, cx: &mut Context<Self>) -> Self {
        // Redraw on the graph clock only, like the Overview charts.
        let observe = cx.observe(&host, |this: &mut Self, host, cx| {
            let until = host.read(cx).model.graph_until;
            if until != this.seen {
                this.seen = until;
                cx.notify();
            }
        });
        Self {
            host,
            popout,
            seen: None,
            _observe: observe,
        }
    }
}

fn core_series(history: &VecDeque<Point>, from: Duration, cpu: usize, color: Hsla) -> Series {
    Series {
        samples: history
            .iter()
            .filter(|p| p.at >= from)
            .map(|p| (p.at, p.per_cpu.get(cpu).and_then(Reading::value)))
            .collect(),
        color,
        dashed: false,
    }
}

fn cpu_row(host: &Host, row: usize, cols: usize, n: usize, cx: &App) -> Div {
    let theme = cx.theme();
    let m = &host.model;
    let until = m.graph_until.unwrap_or_default();
    let window = (until.saturating_sub(SPAN), until);
    let from = window.0.saturating_sub(m.cadence.sample * 2);
    let max_gap = m.cadence.sample * 5 / 2;
    let no_hover: HoverHandler = Rc::new(|_, _, _| {});
    h_flex()
        .h(px(ROW_H))
        .gap_2()
        .children((row * cols..((row + 1) * cols).min(n)).map(|cpu| {
            let now = m
                .history
                .back()
                .and_then(|p| p.per_cpu.get(cpu))
                .map_or_else(|| "unavailable".into(), percent);
            let label = format!("CPU {cpu} · {now}");
            v_flex()
                .w(px(CELL_W - 8.))
                .flex_shrink_0()
                .p_1()
                .border_1()
                .border_color(theme.border)
                .rounded(theme.radius)
                .child(
                    div()
                        .text_xs()
                        .font_family("monospace")
                        .child(label.clone()),
                )
                .child(div().h(px(56.)).w_full().child(LineChart {
                    id: ElementId::NamedInteger("cpu-chart".into(), cpu as u64),
                    label: format!("{label}, over the last {} seconds", SPAN.as_secs()).into(),
                    series: vec![core_series(&m.history, from, cpu, theme.chart_1)],
                    window,
                    max_gap,
                    y_max: 100.0,
                    grid: theme.border,
                    cursor: None,
                    cursor_color: theme.foreground,
                    markers: Vec::new(),
                    on_hover: no_hover.clone(),
                }))
        }))
}

impl Render for CpuView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let host_entity = self.host.clone();
        let host = self.host.read(cx);
        let n = host.model.history.back().map_or(0, |p| p.per_cpu.len());
        let chrome = if self.popout { 32. } else { MAIN_CHROME };
        let width = f32::from(window.viewport_size().width) - chrome;
        let cols = ((width / CELL_W).floor() as usize).clamp(1, 16);
        let summary = match host.model.readout.as_ref() {
            None => "Waiting for first sample…".to_string(),
            Some(r) => format!(
                "{n} logical processors · total {} · {}",
                percent(&r.cpu_total),
                r.busiest.map_or("busiest unavailable".into(), |(i, v)| {
                    format!("busiest CPU {i} at {v:.1}%")
                })
            ),
        };
        let pop = self.host.clone();
        v_flex()
            .size_full()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .justify_between()
                    .child(div().text_sm().font_family("monospace").child(summary))
                    .when(!self.popout, |d| {
                        d.child(
                            Button::new("cpu-pop-out")
                                .small()
                                .outline()
                                .label("Pop out")
                                .tooltip("Open the per-processor charts in their own window")
                                .on_click(move |_, _, cx| {
                                    if let Err(e) = open_popout(pop.clone(), cx) {
                                        eprintln!("load-scope: cannot open CPU window: {e}");
                                    }
                                }),
                        )
                    }),
            )
            .child(
                uniform_list("cpu-rows", n.div_ceil(cols), move |range, _, cx| {
                    let host = host_entity.read(cx);
                    range.map(|row| cpu_row(host, row, cols, n, cx)).collect()
                })
                .flex_1(),
            )
    }
}

/// A pop-out window around a [`CpuView`]. Closing it drops the view and its observers; the host
/// keeps sampling for the other windows.
pub struct CpuWindow {
    header: Entity<Header>,
    pub view: Entity<CpuView>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl CpuWindow {
    fn new(host: Entity<Host>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let id = window.window_handle().window_id();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        host.update(cx, |h, _| h.set_window_visible(id, Some(true)));
        let subscriptions = vec![
            cx.observe_window_visibility(window, {
                let host = host.clone();
                move |_, visibility, _, cx| {
                    host.update(cx, |h, _| {
                        h.set_window_visible(id, Some(visibility.is_visible()))
                    });
                }
            }),
            cx.on_release({
                let host = host.clone();
                move |_, cx| host.update(cx, |h, _| h.set_window_visible(id, None))
            }),
        ];
        Self {
            header: cx.new(|_| Header::new("load-scope · CPU")),
            view: cx.new(|cx| CpuView::new(host, true, cx)),
            focus,
            _subscriptions: subscriptions,
        }
    }
}

impl Render for CpuWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window_action_handlers(div().track_focus(&self.focus))
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.header.clone())
            .child(div().flex_1().min_h_0().p_4().child(self.view.clone()))
    }
}

pub fn open_popout(
    host: Entity<Host>,
    cx: &mut App,
) -> Result<(AnyWindowHandle, Entity<CpuWindow>)> {
    let options = WindowOptions {
        app_id: Some("dev.caffcore.LoadScope".into()),
        window_decorations: Some(WindowDecorations::Client),
        ..TitleBar::window_options()
    };
    open_window(options, cx, |window, cx| {
        cx.new(|cx| CpuWindow::new(host, window, cx))
    })
}

#[cfg(test)]
mod tests {
    use super::open_popout;
    use crate::state::navigation::Route;
    use crate::ui::shell::tests::open_shell;
    use gpui::{AppContext as _, TestAppContext, VisualTestContext, WindowVisibility};

    /// AC-001 pop-out teardown and AC-004: the pop-out shares the host, keeps sampling while the
    /// main window is hidden, and closing it releases its view while sampling follows the
    /// remaining window.
    #[gpui::test]
    fn popout_shares_host_and_tears_down(cx: &mut TestAppContext) {
        let (mut cx, shell) = open_shell(cx);
        cx.simulate_keystrokes(Route::Cpu.shortcut());
        assert_eq!(shell.read_with(&cx, |s, _| s.route), Route::Cpu);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let host = shell.read_with(&cx, |s, _| s.host.clone());
        let samples = |cx: &mut VisualTestContext, ms: u64| {
            let start = host.read_with(cx, |h, _| h.model.samples);
            for _ in 0..ms {
                cx.run_until_parked();
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            host.read_with(cx, |h, _| h.model.samples) - start
        };
        assert!(samples(&mut cx, 1500) >= 1);

        let (handle, popout) = cx
            .update(|_, cx| open_popout(host.clone(), cx))
            .expect("pop-out opens");
        cx.run_until_parked();
        let view = popout.read_with(&cx, |w, _| w.view.downgrade());
        cx.update(|_, cx| {
            cx.update_window(handle, |_, window, cx| window.draw(cx).clear(cx))
                .unwrap()
        });
        drop(popout);

        cx.simulate_visibility_change(WindowVisibility::Hidden);
        samples(&mut cx, 50);
        assert!(
            samples(&mut cx, 1500) >= 1,
            "pop-out still visible: keep sampling"
        );

        cx.update(|_, cx| {
            cx.update_window(handle, |_, window, _| window.remove_window())
                .unwrap()
        });
        cx.run_until_parked();
        assert!(
            view.upgrade().is_none(),
            "closing the pop-out releases its view"
        );
        samples(&mut cx, 50);
        assert_eq!(samples(&mut cx, 1200), 0, "only a hidden window remains");
        cx.simulate_visibility_change(WindowVisibility::Visible);
        assert!(samples(&mut cx, 3000) >= 1);
    }
}
