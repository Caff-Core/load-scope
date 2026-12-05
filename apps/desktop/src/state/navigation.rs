//! Primary navigation routes (specs/desktop-ux.md Screens).

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Route {
    #[default]
    Overview,
    Cpu,
    Processes,
    Ports,
    Hardware,
    Runs,
    Settings,
}

impl Route {
    /// Sidebar order; index + 1 is the Ctrl+<n> shortcut.
    pub const ALL: [Route; 7] = [
        Route::Overview,
        Route::Cpu,
        Route::Processes,
        Route::Ports,
        Route::Hardware,
        Route::Runs,
        Route::Settings,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Route::Overview => "Overview",
            Route::Cpu => "CPU",
            Route::Processes => "Processes",
            Route::Ports => "Ports",
            Route::Hardware => "Hardware",
            Route::Runs => "Runs",
            Route::Settings => "Settings",
        }
    }

    pub fn shortcut(self) -> &'static str {
        match self {
            Route::Overview => "ctrl-1",
            Route::Cpu => "ctrl-2",
            Route::Processes => "ctrl-3",
            Route::Ports => "ctrl-4",
            Route::Hardware => "ctrl-5",
            Route::Runs => "ctrl-6",
            Route::Settings => "ctrl-7",
        }
    }
}
