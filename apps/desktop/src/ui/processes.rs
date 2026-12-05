//! Processes route: live filter over a virtualized, sortable table.

use crate::state::{
    host::Host,
    processes::{ProcColumn, ProcessQuery, arrange, arrange_tree, cell_text},
};
use crate::ui::actions::{ActionPanel, Target};
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _,
    button::Button,
    h_flex,
    input::{Input, InputEvent, InputState},
    table::{Column, ColumnSort, DataTable, TableDelegate, TableEvent, TableState},
    v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use monitor_core::{ProcessId, ProcessRow};
use std::sync::Arc;

pub struct ProcessDelegate {
    rows: Arc<[ProcessRow]>,
    /// Display order: indices into `rows`.
    order: Arc<[u32]>,
    /// Tree depth per shown row; empty in flat mode.
    depth: Arc<[u16]>,
    view: WeakEntity<ProcessesView>,
}

impl ProcessDelegate {
    fn row(&self, row_ix: usize) -> Option<&ProcessRow> {
        self.order.get(row_ix).map(|&i| &self.rows[i as usize])
    }

    #[cfg(test)]
    pub fn rows_count_for_test(&self) -> usize {
        self.order.len()
    }

    #[cfg(test)]
    pub fn id_at(&self, row_ix: usize) -> Option<ProcessId> {
        self.row(row_ix).map(|r| r.id)
    }

    #[cfg(test)]
    pub fn depths_for_test(&self) -> Arc<[u16]> {
        self.depth.clone()
    }
}

impl TableDelegate for ProcessDelegate {
    fn columns_count(&self, _: &App) -> usize {
        ProcColumn::ALL.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.order.len()
    }

    fn column(&self, col_ix: usize, _: &App) -> Column {
        let col = ProcColumn::ALL[col_ix];
        let c = Column::new(col.title(), col.title()).sortable();
        let c = match col {
            ProcColumn::Pid => c.width(px(80.)),
            ProcColumn::Name => c.width(px(260.)),
            ProcColumn::User => c.width(px(110.)),
            ProcColumn::Cpu => c.width(px(90.)).descending(),
            ProcColumn::Memory => c.width(px(120.)),
            ProcColumn::DiskIo => c.width(px(110.)),
            ProcColumn::Group => c.width(px(180.)),
        };
        if col.numeric() { c.text_right() } else { c }
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        let col = ProcColumn::ALL[col_ix];
        let _ = self.view.update(cx, |view, cx| {
            match sort {
                ColumnSort::Default => view.query.sort = ProcessQuery::default().sort,
                ColumnSort::Ascending | ColumnSort::Descending => view.query.sort = col,
            }
            view.query.descending = !matches!(sort, ColumnSort::Ascending);
            view.refresh(cx);
        });
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let col = ProcColumn::ALL[col_ix];
        let text = self
            .row(row_ix)
            .map(|r| cell_text(r, col))
            .unwrap_or_default();
        let depth = self.depth.get(row_ix).copied().unwrap_or(0);
        div()
            .when(col.numeric(), |d| {
                d.w_full().text_right().font_family("monospace")
            })
            .when(col == ProcColumn::Name && depth > 0, |d| {
                d.pl(px(14. * depth as f32)).child(
                    div()
                        .text_color(gpui_kit::hsla(0., 0., 0.5, 1.))
                        .child("└ "),
                )
            })
            .child(text)
    }

    fn cell_label(&self, row_ix: usize, col_ix: usize, _: &App) -> Option<SharedString> {
        self.row(row_ix)
            .map(|r| cell_text(r, ProcColumn::ALL[col_ix]).into())
    }
}

pub struct ProcessesView {
    host: Entity<Host>,
    pub table: Entity<TableState<ProcessDelegate>>,
    filter: Entity<InputState>,
    nice: Entity<InputState>,
    cpus: Entity<InputState>,
    pub query: ProcessQuery,
    /// Selection is kept by identity, so it follows the process across refreshes and re-sorts.
    pub selected: Option<ProcessId>,
    /// On-demand details for `selected`: `None` inside means the process is gone.
    details: Option<(ProcessId, Option<collectors::ProcessDetails>)>,
    details_task: Option<Task<()>>,
    /// Hidden views skip refresh work; [`Self::set_visible`] catches up on show.
    visible: bool,
    seen_readout: u64,
    /// Latest background arrange; replacing it cancels the previous one.
    pending: Option<Task<()>>,
    pub actions: Entity<ActionPanel>,
    _subscriptions: Vec<Subscription>,
}

impl ProcessesView {
    pub fn new(host: Entity<Host>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let delegate = ProcessDelegate {
            rows: Arc::from([]),
            order: Arc::from([]),
            depth: Arc::from([]),
            view: cx.weak_entity(),
        };
        let table = cx.new(|cx| TableState::new(delegate, window, cx).col_movable(false));
        let filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter by name, user or PID"));
        let nice = cx.new(|cx| InputState::new(window, cx).placeholder("-20…19"));
        let cpus = cx.new(|cx| InputState::new(window, cx).placeholder("e.g. 0-3,8"));
        let subscriptions = vec![
            cx.observe(&host, |this: &mut Self, host, cx| {
                let updates = host.read(cx).model.readout_updates;
                if updates != this.seen_readout {
                    this.seen_readout = updates;
                    this.refresh(cx);
                }
            }),
            cx.subscribe(&table, |this: &mut Self, table, e: &TableEvent, cx| {
                if let TableEvent::SelectRow(ix) = e {
                    let id = table.read(cx).delegate().row(*ix).map(|r| r.id);
                    if id != this.selected {
                        this.selected = id;
                        this.load_details(cx);
                    }
                }
            }),
            cx.subscribe(&filter, |this: &mut Self, input, e: &InputEvent, cx| {
                if let InputEvent::Change = e {
                    this.query.filter = input.read(cx).value().to_string();
                    this.refresh(cx);
                }
            }),
        ];
        Self {
            host,
            table,
            filter,
            nice,
            cpus,
            query: ProcessQuery::default(),
            selected: None,
            details: None,
            details_task: None,
            visible: false,
            seen_readout: 0,
            pending: None,
            actions: cx.new(|_| ActionPanel::new()),
            _subscriptions: subscriptions,
        }
    }

    fn load_details(&mut self, cx: &mut Context<Self>) {
        self.details = None;
        let Some(id) = self.selected else {
            return;
        };
        if self.host.read(cx).source != "Live" {
            return;
        }
        self.details_task = Some(cx.spawn(async move |this, cx| {
            let details = cx
                .background_spawn(async move { collectors::process_details(id) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.selected == Some(id) {
                    this.details = Some((id, details));
                    cx.notify();
                }
            });
        }));
    }

    /// Only live processes can be acted on: fixture PIDs may name unrelated real processes.
    fn action_target(&self, cx: &App) -> Option<Target> {
        let id = self.selected?;
        if self.host.read(cx).source != "Live" {
            return None;
        }
        let delegate = self.table.read(cx).delegate();
        let row = delegate.rows.iter().find(|r| r.id == id)?;
        Some(Target {
            id,
            name: row.name.to_string().into(),
            port: None,
        })
    }

    fn details_text(&self, cx: &App) -> Option<String> {
        let id = self.selected?;
        if self.host.read(cx).source != "Live" {
            return Some(format!(
                "PID {} · details are not available for fixture data",
                id.pid
            ));
        }
        let text = |r: &monitor_core::Reading<Arc<str>>| match r {
            monitor_core::Reading::Value(v) => v.to_string(),
            monitor_core::Reading::Denied => "denied (owned by another user)".into(),
            monitor_core::Reading::Unavailable => "unavailable".into(),
            monitor_core::Reading::Stale => "stale".into(),
            monitor_core::Reading::Error(e) => format!("error: {e}"),
        };
        let group = self
            .host
            .read(cx)
            .model
            .readout
            .as_ref()
            .and_then(|r| r.processes.iter().find(|p| p.id == id))
            .map_or(String::new(), |p| match &p.group {
                monitor_core::Reading::Value(g) => {
                    format!(" · group {} ({})", g.label, g.evidence)
                }
                monitor_core::Reading::Denied => " · group unknown (access denied)".into(),
                _ => " · group unknown (no recording, container or project found)".into(),
            });
        Some(match &self.details {
            Some((d_id, Some(d))) if *d_id == id => format!(
                "PID {}{} · nice {} · processors {} · working directory {} · command {}{group}",
                id.pid,
                if d.suspended == monitor_core::Reading::Value(true) {
                    " (suspended)"
                } else {
                    ""
                },
                crate::ui::overview::fmt_reading(&d.nice, |n| n.to_string()),
                text(&d.cpus),
                text(&d.cwd),
                text(&d.cmdline)
            ),
            Some((d_id, None)) if *d_id == id => {
                format!("PID {} has exited or its PID was reused", id.pid)
            }
            _ => format!("PID {} · loading details…", id.pid),
        })
    }

    /// Selects a process by identity (from Port Finder), clearing any filter that hides it.
    pub fn select(&mut self, id: ProcessId, cx: &mut Context<Self>) {
        self.selected = Some(id);
        self.query.filter.clear();
        self.load_details(cx);
        self.refresh(cx);
    }

    pub fn set_filter(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.filter.update(cx, |input, cx| {
            input.set_value(text.to_string(), window, cx)
        });
        self.query.filter = text.to_string();
        self.refresh(cx);
    }

    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.visible = visible;
        if visible {
            self.refresh(cx);
        }
    }

    /// Re-filters and re-sorts the latest process list off the UI thread.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if !self.visible {
            return;
        }
        let Some(rows) = self
            .host
            .read(cx)
            .model
            .readout
            .as_ref()
            .map(|r| r.processes.clone())
        else {
            return;
        };
        let query = self.query.clone();
        self.pending = Some(cx.spawn(async move |this, cx| {
            let (order, depth) = cx
                .background_spawn({
                    let rows = rows.clone();
                    async move {
                        if query.tree {
                            arrange_tree(&rows, &query)
                        } else {
                            (arrange(&rows, &query), Vec::new())
                        }
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.apply(rows, order.into(), depth.into(), cx)
            });
        }));
    }

    fn apply(
        &mut self,
        rows: Arc<[ProcessRow]>,
        order: Arc<[u32]>,
        depth: Arc<[u16]>,
        cx: &mut Context<Self>,
    ) {
        let selected_ix = self
            .selected
            .and_then(|id| order.iter().position(|&i| rows[i as usize].id == id));
        self.table.update(cx, |table, cx| {
            let d = table.delegate_mut();
            d.rows = rows;
            d.order = order;
            d.depth = depth;
            match selected_ix {
                Some(ix) => table.set_selected_row(ix, cx),
                None => table.clear_selection(cx),
            }
            cx.notify();
        });
        cx.notify();
    }
}

impl Render for ProcessesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.table.read(cx).delegate().order.len();
        let total = self.table.read(cx).delegate().rows.len();
        v_flex()
            .size_full()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.filter).cleanable(true)),
                    )
                    .child(
                        Button::new("tree-mode")
                            .outline()
                            .label("Tree")
                            .selected(self.query.tree)
                            .tooltip("Show children under their parent process")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.query.tree = !this.query.tree;
                                this.refresh(cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{shown} of {total} processes")),
            )
            .child(
                div().flex_1().min_h_0().child(
                    DataTable::new(&self.table)
                        .stripe(true)
                        .accessibility_label("Processes"),
                ),
            )
            .child(self.actions.clone())
            .children(self.details_text(cx).map(|t| {
                h_flex()
                    .gap_2()
                    .p_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(div().flex_1().text_sm().font_family("monospace").child(t))
                    .children(self.action_target(cx).map(|target| {
                        let act = |id: &'static str, action: process_control::Action| {
                            let (target, actions) = (target.clone(), self.actions.clone());
                            Button::new(id)
                                .small()
                                .outline()
                                .label(action.label())
                                .on_click(move |_, _, cx| {
                                    actions
                                        .update(cx, |a, cx| a.request(target.clone(), action, cx))
                                })
                        };
                        // Typed inputs become actions only after parsing; bad input is explained.
                        let tune = |id: &'static str,
                                    input: &Entity<InputState>,
                                    parse: fn(&str) -> Result<process_control::Action, String>| {
                            let (target, actions, input) =
                                (target.clone(), self.actions.clone(), input.clone());
                            Button::new(id).small().outline().label("Set").on_click(
                                move |_, _, cx| {
                                    let value = input.read(cx).value().to_string();
                                    actions.update(cx, |a, cx| match parse(&value) {
                                        Ok(action) => a.request(target.clone(), action, cx),
                                        Err(e) => a.reject(e, cx),
                                    })
                                },
                            )
                        };
                        v_flex()
                            .gap_1()
                            .child(
                                h_flex()
                                    .gap_1()
                                    .child(act("end-task", process_control::Action::EndTask))
                                    .child(act("kill", process_control::Action::Kill))
                                    .child(act("suspend", process_control::Action::Suspend))
                                    .child(act("resume", process_control::Action::Resume)),
                            )
                            .child(
                                h_flex()
                                    .gap_1()
                                    .text_xs()
                                    .child("Priority")
                                    .child(div().w(px(70.)).child(Input::new(&self.nice).small()))
                                    .child(tune("set-priority", &self.nice, parse_nice))
                                    .child("Processors")
                                    .child(div().w(px(110.)).child(Input::new(&self.cpus).small()))
                                    .child(tune("set-affinity", &self.cpus, parse_cpus)),
                            )
                    }))
            }))
    }
}

fn parse_nice(s: &str) -> Result<process_control::Action, String> {
    s.trim()
        .parse::<i8>()
        .ok()
        .filter(|n| process_control::NICE_RANGE.contains(n))
        .map(process_control::Action::Priority)
        .ok_or_else(|| "Priority must be a whole number from -20 (first) to 19 (last).".into())
}

fn parse_cpus(s: &str) -> Result<process_control::Action, String> {
    process_control::Cpus::parse(s)
        .map(process_control::Action::Affinity)
        .ok_or_else(|| "Processors must be a list such as 0-3,8.".into())
}

#[cfg(test)]
mod tests {
    use crate::state::processes::ProcColumn;

    #[test]
    fn typed_priority_and_processors_are_validated() {
        use process_control::Action;
        assert_eq!(super::parse_nice(" 5 "), Ok(Action::Priority(5)));
        assert!(super::parse_nice("20").is_err());
        assert!(super::parse_nice("high").is_err());
        assert!(matches!(
            super::parse_cpus("0-3,8"),
            Ok(Action::Affinity(_))
        ));
        assert!(super::parse_cpus("").is_err());
    }
    use crate::ui::shell::tests::open_shell;
    use gpui::{TestAppContext, VisualTestContext};

    fn settle(cx: &mut VisualTestContext, until: impl Fn(&mut VisualTestContext) -> bool) {
        for _ in 0..2000 {
            cx.run_until_parked();
            if until(cx) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        panic!("condition not reached");
    }

    /// Tree mode shows nested rows and keeps the selected process selected.
    #[gpui::test]
    fn tree_mode_nests_rows_and_keeps_selection(cx: &mut TestAppContext) {
        let (mut cx, shell) = open_shell(cx);
        cx.simulate_keystrokes(crate::state::navigation::Route::Processes.shortcut());
        let view = shell.read_with(&cx, |s, _| s.processes.clone());
        let table = view.read_with(&cx, |v, _| v.table.clone());
        settle(&mut cx, |cx| {
            table.read_with(cx, |t, _| t.delegate().rows_count_for_test() > 0)
        });
        table.update(&mut cx, |t, cx| t.set_selected_row(3, cx));
        cx.run_until_parked();
        let picked = view.read_with(&cx, |v, _| v.selected).expect("selected");

        view.update(&mut cx, |v, cx| {
            v.query.tree = true;
            v.refresh(cx);
        });
        settle(&mut cx, |cx| {
            table.read_with(cx, |t, _| {
                let d = t.delegate();
                d.depths_for_test().iter().any(|&x| x > 0)
                    && t.selected_row().and_then(|ix| d.id_at(ix)) == Some(picked)
            })
        });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        view.update(&mut cx, |v, cx| {
            v.query.tree = false;
            v.refresh(cx);
        });
        settle(&mut cx, |cx| {
            table.read_with(cx, |t, _| t.delegate().depths_for_test().is_empty())
        });
    }

    #[gpui::test]
    fn selection_follows_process_identity_across_resort(cx: &mut TestAppContext) {
        let (mut cx, shell) = open_shell(cx);
        cx.simulate_keystrokes(crate::state::navigation::Route::Processes.shortcut());
        let view = shell.read_with(&cx, |s, _| s.processes.clone());
        let table = view.read_with(&cx, |v, _| v.table.clone());
        settle(&mut cx, |cx| {
            table.read_with(cx, |t, _| t.delegate().rows_count_for_test() > 0)
        });

        table.update(&mut cx, |t, cx| t.set_selected_row(5, cx));
        cx.run_until_parked();
        let picked = view
            .read_with(&cx, |v, _| v.selected)
            .expect("selection recorded");

        view.update(&mut cx, |v, cx| {
            v.query.sort = ProcColumn::Pid;
            v.query.descending = true;
            v.refresh(cx);
        });
        settle(&mut cx, |cx| {
            table.read_with(cx, |t, _| {
                t.selected_row().and_then(|ix| t.delegate().id_at(ix)) == Some(picked)
                    && t.selected_row() != Some(5)
            })
        });
    }
}
