//! Primary navigation routes (specs/desktop-ux.md Screens).

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Route {
    #[default]
    Overview,
    Cpu,
    Processes,
    Ports,
    Runs,
    Settings,
}

impl Route {
    /// Sidebar order; index + 1 is the Ctrl+<n> shortcut.
    pub const ALL: [Route; 6] = [
        Route::Overview,
        Route::Cpu,
        Route::Processes,
        Route::Ports,
        Route::Runs,
        Route::Settings,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Route::Overview => "Overview",
            Route::Cpu => "CPU",
            Route::Processes => "Processes",
            Route::Ports => "Ports",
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
            Route::Runs => "ctrl-5",
            Route::Settings => "ctrl-6",
        }
    }
}
